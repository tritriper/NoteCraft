//! Off-screen capture: runs the app's UI for a few frames on a bare `egui::Context` and draws
//! egui's triangles with a small CPU rasteriser. No window, no GPU, no event loop, so it works in CI
//! and over SSH (ADR 0013).

use std::collections::HashMap;

use egui::epaint::{ImageDelta, Primitive};
use egui::{Color32, Context, Pos2, RawInput, Rect, TextureId, ViewportInfo, vec2};
use serde_json::{Value, json};

use crate::app::NotecraftApp;
use crate::error::UiError;

/// Largest side of a capture, in pixels.
pub const MAX_SIDE: u32 = 8192;
/// Largest capture, in pixels (a 4K frame).
pub const MAX_PIXELS: u64 = 3840 * 2160;
/// Frames run before the pixels are taken: layout and focus settle, and the font atlas is uploaded.
const SETTLE_FRAMES: usize = 3;

/// A captured frame: straight (unmultiplied) RGBA, row by row from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

struct Texture {
    size: [usize; 2],
    pixels: Vec<Color32>,
}

/// Draws `app` into a `width` x `height` pixel image at `pixels_per_point`.
pub fn render(app: &mut NotecraftApp, width: u32, height: u32, pixels_per_point: f32) -> Result<Shot, UiError> {
    check_size(width, height, pixels_per_point)?;
    app.set_preview(true);
    let shot = render_frames(app, width, height, pixels_per_point);
    app.set_preview(false);
    shot
}

fn render_frames(app: &mut NotecraftApp, width: u32, height: u32, pixels_per_point: f32) -> Result<Shot, UiError> {
    let ctx = Context::default();
    let points = vec2(width as f32 / pixels_per_point, height as f32 / pixels_per_point);
    let mut textures: HashMap<TextureId, Texture> = HashMap::new();
    let mut last = None;
    for _ in 0..SETTLE_FRAMES {
        let mut input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, points)), ..RawInput::default() };
        let info = ViewportInfo { native_pixels_per_point: Some(pixels_per_point), ..ViewportInfo::default() };
        input.viewports.insert(input.viewport_id, info);
        let output = ctx.run_ui(input, |ui| app.ui(ui));
        let mut textures_delta = output.textures_delta;
        for (id, deltas) in &textures_delta.set {
            for delta in deltas {
                apply_delta(&mut textures, *id, delta);
            }
        }
        // Applied above; egui's guard against forgotten deltas must not fire.
        textures_delta.clear();
        let ppp = output.pixels_per_point;
        last = Some((ctx.tessellate(output.shapes, ppp), ppp));
    }
    let (meshes, ppp) = last.ok_or_else(|| UiError::new("no frame was drawn"))?;
    let background = app.background();
    let mut frame = vec![background; width as usize * height as usize];
    for clipped in &meshes {
        if let Primitive::Mesh(mesh) = &clipped.primitive {
            let tex = textures.get(&mesh.texture_id);
            for tri in mesh.indices.as_chunks::<3>().0 {
                let v = |i: usize| tri.get(i).and_then(|&k| mesh.vertices.get(k as usize));
                if let (Some(a), Some(b), Some(c)) = (v(0), v(1), v(2)) {
                    triangle(&mut frame, width, height, ppp, clipped.clip_rect, [a, b, c], tex);
                }
            }
        }
    }
    let mut rgba = Vec::with_capacity(frame.len() * 4);
    for px in frame {
        rgba.extend_from_slice(&px.to_srgba_unmultiplied());
    }
    Ok(Shot { width, height, rgba })
}

/// The accessibility tree of `app` as JSON: `{"nodes": [{"role", "label"?, "focused"}]}` (what
/// `ui.inspect` returns). Runs the UI for a few frames on a bare context, like [`render`].
pub fn inspect(app: &mut NotecraftApp, width: u32, height: u32) -> Result<Value, UiError> {
    check_size(width, height, 1.0)?;
    app.set_preview(true);
    let tree = inspect_frames(app, width, height);
    app.set_preview(false);
    tree
}

fn inspect_frames(app: &mut NotecraftApp, width: u32, height: u32) -> Result<Value, UiError> {
    let ctx = Context::default();
    ctx.enable_accesskit();
    let points = vec2(width as f32, height as f32);
    let mut tree = None;
    for _ in 0..SETTLE_FRAMES {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, points)), ..RawInput::default() };
        let mut output = ctx.run_ui(input, |ui| app.ui(ui));
        output.textures_delta.clear();
        if let Some(update) = output.platform_output.accesskit_update {
            tree = Some(update);
        }
    }
    let update = tree.ok_or_else(|| UiError::new("the window exposed no accessibility tree"))?;
    let focus = update.focus;
    let nodes: Vec<Value> = update
        .nodes
        .iter()
        .map(|(id, node)| {
            let mut entry = json!({ "role": format!("{:?}", node.role()), "focused": *id == focus });
            if let Some(map) = entry.as_object_mut() {
                for (key, text) in [("label", node.label()), ("value", node.value())] {
                    if let Some(text) = text {
                        map.insert(key.into(), Value::String(text.chars().take(200).collect()));
                    }
                }
            }
            entry
        })
        .collect();
    Ok(json!({ "width": width, "height": height, "nodes": nodes }))
}

/// [`render`], encoded as a PNG.
pub fn render_png(app: &mut NotecraftApp, width: u32, height: u32, pixels_per_point: f32) -> Result<Vec<u8>, UiError> {
    let shot = render(app, width, height, pixels_per_point)?;
    let mut out = Vec::new();
    craft_png::write_8bit(&mut out, shot.width, shot.height, craft_png::Layout::Rgba, &shot.rgba)
        .map_err(|e| UiError::new(format!("the PNG could not be encoded: {e}")))?;
    Ok(out)
}

fn check_size(width: u32, height: u32, ppp: f32) -> Result<(), UiError> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(UiError::new(format!("a capture must be 1 to {MAX_SIDE} pixels a side and at most {MAX_PIXELS} pixels")));
    }
    if !(0.25..=8.0).contains(&ppp) {
        return Err(UiError::new("pixels per point must be between 0.25 and 8"));
    }
    Ok(())
}

fn apply_delta(textures: &mut HashMap<TextureId, Texture>, id: TextureId, delta: &ImageDelta) {
    let egui::ImageData::Color(image) = &delta.image;
    let [w, h] = image.size;
    match delta.pos {
        None => {
            textures.insert(id, Texture { size: image.size, pixels: image.pixels.clone() });
        }
        Some([x0, y0]) => {
            let Some(tex) = textures.get_mut(&id) else { return };
            for row in 0..h {
                for col in 0..w {
                    let (x, y) = (x0.saturating_add(col), y0.saturating_add(row));
                    if x < tex.size[0]
                        && y < tex.size[1]
                        && let (Some(dst), Some(src)) = (tex.pixels.get_mut(y * tex.size[0] + x), image.pixels.get(row * w + col))
                    {
                        *dst = *src;
                    }
                }
            }
        }
    }
}

fn sample(tex: Option<&Texture>, uv: Pos2) -> [f32; 4] {
    let Some(t) = tex else { return [1.0; 4] };
    let x = ((uv.x * t.size[0] as f32) as isize).clamp(0, t.size[0] as isize - 1) as usize;
    let y = ((uv.y * t.size[1] as f32) as isize).clamp(0, t.size[1] as isize - 1) as usize;
    let c = t.pixels.get(y * t.size[0] + x).copied().unwrap_or(Color32::WHITE);
    let [r, g, b, a] = c.to_array();
    [f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0, f32::from(a) / 255.0]
}

fn triangle(frame: &mut [Color32], width: u32, height: u32, ppp: f32, clip: Rect, v: [&egui::epaint::Vertex; 3], tex: Option<&Texture>) {
    let p: [Pos2; 3] = [0, 1, 2].map(|i| v.get(i).map_or(Pos2::ZERO, |v| v.pos * ppp));
    let area = (p[1].x - p[0].x) * (p[2].y - p[0].y) - (p[2].x - p[0].x) * (p[1].y - p[0].y);
    if !area.is_finite() || area.abs() < f32::EPSILON {
        return;
    }
    let lo_x = p.iter().map(|q| q.x).fold(f32::INFINITY, f32::min).max(clip.min.x * ppp).max(0.0);
    let hi_x = p.iter().map(|q| q.x).fold(f32::NEG_INFINITY, f32::max).min(clip.max.x * ppp).min(width as f32);
    let lo_y = p.iter().map(|q| q.y).fold(f32::INFINITY, f32::min).max(clip.min.y * ppp).max(0.0);
    let hi_y = p.iter().map(|q| q.y).fold(f32::NEG_INFINITY, f32::max).min(clip.max.y * ppp).min(height as f32);
    if !(lo_x < hi_x && lo_y < hi_y) {
        return;
    }
    for y in lo_y.floor() as u32..(hi_y.ceil() as u32).min(height) {
        for x in lo_x.floor() as u32..(hi_x.ceil() as u32).min(width) {
            let c = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
            let w0 = ((p[1].x - c.x) * (p[2].y - c.y) - (p[2].x - c.x) * (p[1].y - c.y)) / area;
            let w1 = ((p[2].x - c.x) * (p[0].y - c.y) - (p[0].x - c.x) * (p[2].y - c.y)) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0
                || w1 < 0.0
                || w2 < 0.0
                || c.x < clip.min.x * ppp
                || c.x > clip.max.x * ppp
                || c.y < clip.min.y * ppp
                || c.y > clip.max.y * ppp
            {
                continue;
            }
            let w = [w0, w1, w2];
            let mix = |f: &dyn Fn(&egui::epaint::Vertex) -> f32| -> f32 { v.iter().zip(w).map(|(v, w)| f(v) * w).sum() };
            let uv = Pos2::new(mix(&|v| v.uv.x), mix(&|v| v.uv.y));
            let t = sample(tex, uv);
            let vc = [0, 1, 2, 3].map(|k| mix(&|v| f32::from(v.color.to_array().get(k).copied().unwrap_or(0)) / 255.0));
            let src = [0, 1, 2, 3].map(|k| vc.get(k).copied().unwrap_or(0.0) * t.get(k).copied().unwrap_or(0.0));
            let Some(dst) = frame.get_mut(y as usize * width as usize + x as usize) else { continue };
            let d = dst.to_array();
            let out = [0, 1, 2, 3].map(|k| {
                let s = src.get(k).copied().unwrap_or(0.0);
                let dk = f32::from(d.get(k).copied().unwrap_or(0)) / 255.0;
                ((s + dk * (1.0 - src.get(3).copied().unwrap_or(0.0))).clamp(0.0, 1.0) * 255.0 + 0.5) as u8
            });
            *dst = Color32::from_rgba_premultiplied(out[0], out[1], out[2], out[3]);
        }
    }
}
