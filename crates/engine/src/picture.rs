//! Reading the images of a page (US-L1-06, SPEC §5.1.8) with the suite's bounded decoders. What is
//! in the file says what it is, never its name.

use craft_image_codecs::{CodecError, DecodeOptions, Format, Limits, decode_with, detect};

/// The most pixels of an image that is shown: a small file can claim billions of them.
const PIXELS_MAX: u64 = 64_000_000;
const SIDE_MAX: u32 = 30_000;
/// The most memory decoding one takes.
const DECODE_MAX: u64 = 1 << 30;

/// An image, 8 bits a channel, red, green, blue and alpha.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({} x {})", self.width, self.height)
    }
}

/// Why an image cannot be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    /// Not a format this app reads.
    Unsupported,
    /// More pixels than are shown.
    TooLarge,
    /// The data is damaged or cut.
    Damaged,
}

impl Unreadable {
    /// The reason in words, in English (a translation key).
    pub fn message(self) -> &'static str {
        match self {
            Unreadable::Unsupported => "unsupported format",
            Unreadable::TooLarge => "too many pixels",
            Unreadable::Damaged => "the data is damaged",
        }
    }
}

/// The formats a page shows.
fn shown(bytes: &[u8]) -> Option<Format> {
    detect(bytes).filter(|f| matches!(f, Format::Png | Format::Jpeg | Format::Gif | Format::WebP | Format::Bmp))
}

/// Whether `bytes` start as an image a page shows.
pub fn is_picture(bytes: &[u8]) -> bool {
    shown(bytes).is_some()
}

/// Decodes an image, upright; the first frame of an animation.
pub fn read_picture(bytes: &[u8]) -> Result<Picture, Unreadable> {
    shown(bytes).ok_or(Unreadable::Unsupported)?;
    let options = DecodeOptions { limits: Limits::new(SIDE_MAX, SIDE_MAX, PIXELS_MAX, DECODE_MAX), ..DecodeOptions::default() };
    let image = decode_with(bytes, &options).map_err(|e| match e {
        CodecError::LimitExceeded(_) => Unreadable::TooLarge,
        CodecError::UnknownFormat | CodecError::Unsupported { .. } => Unreadable::Unsupported,
        _ => Unreadable::Damaged,
    })?;
    Ok(Picture { width: image.width(), height: image.height(), rgba: image.to_rgba8() })
}
