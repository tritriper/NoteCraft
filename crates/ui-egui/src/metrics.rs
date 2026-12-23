//! Sizes, spacing and type of the shell, all read from the theme's tokens (rule 14), so every
//! theme and density applies. A theme that failed to resolve falls back to `Metrics::FALLBACK`.

use craft_theme::Tokens;

/// Entries the palette shows before it scrolls.
pub const PALETTE_ROWS: usize = 10;

/// The shell's measures, in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    /// Width of the sidebar when it stands beside the editor.
    pub sidebar_width: f32,
    /// A window narrower than this collapses the sidebar to a toggle.
    pub narrow_below: f32,
    pub status_height: f32,
    pub row_height: f32,
    /// Indent of a tree level.
    pub indent: f32,
    pub gap: f32,
    pub pad: f32,
    pub palette_width: f32,
    pub palette_rows: usize,
    /// Corner radius of rows and panels (`shape.radius.control`) and of popups (`shape.radius.surface`).
    pub radius: f32,
    pub radius_surface: f32,
    /// Hairline width (`stroke.thin`), for edges and the open-page bar.
    pub stroke_thin: f32,
    pub body_size: f32,
    pub heading_size: f32,
    pub caption_size: f32,
    /// Sizes of headings 1 to 3 and of source text (type roles display, heading, title, mono).
    pub h1_size: f32,
    pub h2_size: f32,
    pub h3_size: f32,
    pub mono_size: f32,
    pub focus_width: f32,
    pub control_height: f32,
}

impl Metrics {
    pub const FALLBACK: Metrics = Metrics {
        sidebar_width: 240.0,
        narrow_below: 640.0,
        status_height: 24.0,
        row_height: 24.0,
        indent: 16.0,
        gap: 6.0,
        pad: 8.0,
        palette_width: 480.0,
        palette_rows: PALETTE_ROWS,
        radius: 2.0,
        radius_surface: 4.0,
        stroke_thin: 1.0,
        body_size: 13.0,
        heading_size: 18.0,
        caption_size: 11.0,
        h1_size: 24.0,
        h2_size: 18.0,
        h3_size: 15.0,
        mono_size: 12.0,
        focus_width: 2.0,
        control_height: 24.0,
    };

    pub fn from_tokens(t: &Tokens) -> Metrics {
        let control = t.size.control.md;
        let sidebar_width = t.size.dock.column;
        Metrics {
            sidebar_width,
            // Below twice the sidebar the editor would be narrower than the sidebar beside it.
            narrow_below: sidebar_width * 2.0,
            status_height: t.size.bar.status,
            row_height: t.size.row.menu.max(control),
            indent: t.size.icon.md,
            gap: t.space.gap.item,
            pad: t.space.pad.regular,
            palette_width: t.size.length.field.md.max(t.size.popup_min) * 3.0,
            palette_rows: PALETTE_ROWS,
            radius: t.shape.radius.control,
            radius_surface: t.shape.radius.surface,
            stroke_thin: t.stroke.thin,
            body_size: t.typography.body.size,
            heading_size: t.typography.heading.size,
            caption_size: t.typography.caption.size,
            h1_size: t.typography.display.size,
            h2_size: t.typography.heading.size,
            h3_size: t.typography.title.size,
            mono_size: t.typography.mono.size,
            focus_width: t.stroke.focus,
            control_height: control,
        }
    }
}
