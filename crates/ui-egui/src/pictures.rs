//! The images of a page as the window holds them (US-L1-06): read from the workspace when they come
//! into sight, decoded on a thread of their own, and read again when their file changes.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};

use egui::{ColorImage, Context, TextureHandle, TextureOptions, Vec2, vec2};
use notecraft_engine::{Picture, Session, Unreadable, read_picture};

/// A larger file is not read to be shown.
const FILE_MAX: u64 = 100 << 20;
/// The longest side of a texture; a larger image is made smaller first.
const SIDE_MAX: usize = 2048;
/// How many images are decoded at a time.
const AT_ONCE: usize = 4;
/// The most bytes of textures kept for images out of sight.
const KEPT_MAX: usize = 256 << 20;

/// What can be shown for an image file.
#[derive(Clone)]
pub(crate) enum Shot {
    Loading,
    Ready {
        texture: TextureHandle,
        /// Its own size, in its own pixels.
        size: Vec2,
    },
    /// Why it is not shown (a translation key).
    Unreadable(&'static str),
    Missing,
}

struct Held {
    stamp: Option<(u64, String)>,
    shot: Shot,
    used: bool,
}

/// What a decoding thread gives back: the file, its stamp, its pixels and its own size.
type Decoded = (String, Option<(u64, String)>, Result<(ColorImage, Vec2), Unreadable>);

pub(crate) struct Pictures {
    held: HashMap<String, Held>,
    sender: Sender<Decoded>,
    receiver: Receiver<Decoded>,
    /// Decode while the frame waits: a capture is one frame.
    at_once: bool,
}

impl Default for Pictures {
    fn default() -> Self {
        let (sender, receiver) = channel();
        Pictures { held: HashMap::new(), sender, receiver, at_once: false }
    }
}

impl std::fmt::Debug for Pictures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pictures({})", self.held.len())
    }
}

/// `picture` with its longest side at most [`SIDE_MAX`]: each pixel is the mean of a square.
fn smaller(picture: Picture) -> ColorImage {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let by = w.max(h).div_ceil(SIDE_MAX).max(1);
    if by == 1 {
        return ColorImage::from_rgba_unmultiplied([w, h], &picture.rgba);
    }
    let (nw, nh) = (w.div_ceil(by), h.div_ceil(by));
    let mut out = Vec::with_capacity(nw * nh * 4);
    for y in 0..nh {
        for x in 0..nw {
            // Weighted by alpha, so that what is transparent gives no colour.
            let (mut sum, mut alpha, mut count) = ([0u64; 3], 0u64, 0u64);
            for row in y * by..((y + 1) * by).min(h) {
                let from = (row * w + x * by) * 4;
                let to = (row * w + ((x + 1) * by).min(w)) * 4;
                for pixel in picture.rgba.get(from..to).unwrap_or(&[]).as_chunks::<4>().0 {
                    let [r, g, b, a] = pixel.map(u64::from);
                    for (s, c) in sum.iter_mut().zip([r, g, b]) {
                        *s += c * a;
                    }
                    alpha += a;
                    count += 1;
                }
            }
            out.extend(sum.map(|s| (s / alpha.max(1)) as u8));
            out.push((alpha / count.max(1)) as u8);
        }
    }
    ColorImage::from_rgba_unmultiplied([nw, nh], &out)
}

/// The pixels of an image file. A decoder that stops unexpectedly is an image that cannot be shown.
fn decoded(bytes: &[u8]) -> Result<(ColorImage, Vec2), Unreadable> {
    let read = std::panic::catch_unwind(|| read_picture(bytes)).unwrap_or(Err(Unreadable::Damaged));
    read.map(|p| {
        let size = vec2(p.width as f32, p.height as f32);
        (smaller(p), size)
    })
}

impl Pictures {
    /// A store that decodes while the frame waits.
    pub(crate) fn at_once() -> Pictures {
        Pictures { at_once: true, ..Pictures::default() }
    }

    /// Another page is shown: nothing of the last one is kept.
    pub(crate) fn clear(&mut self) {
        self.held.clear();
    }

    /// Takes in what was decoded since the last frame, and lets go of images out of sight when they
    /// hold much memory.
    pub(crate) fn next_frame(&mut self, ctx: &Context) {
        self.take_decoded(ctx);
        let bytes = |h: &Held| if let Shot::Ready { texture, .. } = &h.shot { texture.byte_size() } else { 0 };
        let mut kept: usize = self.held.values().filter(|h| !h.used).map(bytes).sum();
        self.held.retain(|_, h| {
            let used = std::mem::take(&mut h.used);
            if used || kept <= KEPT_MAX {
                return true;
            }
            kept -= bytes(h);
            false
        });
    }

    fn take_decoded(&mut self, ctx: &Context) {
        while let Ok((path, stamp, read)) = self.receiver.try_recv() {
            // The file changed, or the page did, while it was decoded.
            let Some(held) = self.held.get_mut(&path).filter(|h| h.stamp == stamp) else { continue };
            held.shot = match read {
                Ok((image, size)) => Shot::Ready { texture: ctx.load_texture(&path, image, TextureOptions::LINEAR), size },
                Err(why) => Shot::Unreadable(why.message()),
            };
        }
    }

    /// What to show for the image at `path`, in sight now. Its file is looked at each time: one that
    /// appears or changes is read.
    pub(crate) fn shot(&mut self, ctx: &Context, session: &Session, path: &str) -> Shot {
        let stamp = match session.file_state(path) {
            Ok(Some(stamp)) => Some(stamp),
            Ok(None) => None,
            Err(_) => return Shot::Unreadable("the file cannot be read"),
        };
        if let Some(held) = self.held.get_mut(path).filter(|h| h.stamp == stamp) {
            held.used = true;
            return held.shot.clone();
        }
        let loading = self.held.values().filter(|h| matches!(h.shot, Shot::Loading)).count();
        let shot = match &stamp {
            None => Shot::Missing,
            Some((size, _)) if *size > FILE_MAX => Shot::Unreadable("the file is too large to be shown"),
            Some(_) if loading >= AT_ONCE => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                return Shot::Loading;
            }
            Some(_) => match session.file_bytes(path, FILE_MAX) {
                Ok(Some(bytes)) => {
                    self.decode(ctx, path, stamp.clone(), bytes);
                    Shot::Loading
                }
                Ok(None) => Shot::Missing,
                Err(_) => Shot::Unreadable("the file cannot be read"),
            },
        };
        self.held.insert(path.to_owned(), Held { stamp, shot: shot.clone(), used: true });
        if self.at_once && matches!(shot, Shot::Loading) {
            self.take_decoded(ctx);
            return self.held.get(path).map_or(shot, |h| h.shot.clone());
        }
        shot
    }

    fn decode(&self, ctx: &Context, path: &str, stamp: Option<(u64, String)>, bytes: Vec<u8>) {
        let (sender, ctx, path) = (self.sender.clone(), ctx.clone(), path.to_owned());
        let work = move || {
            // The window may be gone: then nobody waits for it.
            let _ = sender.send((path, stamp, decoded(&bytes)));
            ctx.request_repaint();
        };
        if self.at_once || cfg!(target_arch = "wasm32") {
            work();
        } else {
            drop(std::thread::spawn(work));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_image_is_made_smaller_and_keeps_its_colours() {
        let (w, h) = (5_000u32, 3u32);
        let rgba: Vec<u8> = (0..w * h).flat_map(|i| if i % w < w / 2 { [200, 0, 0, 255] } else { [0, 0, 200, 0] }).collect();
        let small = smaller(Picture { width: w, height: h, rgba });
        assert!(small.size[0] <= SIDE_MAX && small.size[1] == 1, "{:?}", small.size);
        let (first, last) = (small.pixels[0], small.pixels[small.size[0] - 1]);
        assert_eq!((first.r(), first.a(), last.a()), (200, 255, 0));
    }
}
