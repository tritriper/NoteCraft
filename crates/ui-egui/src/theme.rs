//! The theme (US-L1-27): light, dark or high contrast, or as the system is. Colours and sizes come
//! from the suite's tokens; [`NotecraftApp::contrasts`] lists what is drawn on what.

use craft_theme::{
    Appearance, ColorToken as C, Contrast, Mode, Rgba, SUITE_DEFAULT, Size, TextSize, builtins, ensure_contrast, resolve, text_contrast_min,
};
use egui::{Color32, SystemTheme, Theme, ViewportCommand};
use notecraft_engine::{CmdError, CmdResult};
use serde_json::{Value, json};

use crate::app::{NotecraftApp, tr};
use crate::metrics::Metrics;

/// What the person chose, by the names `ui.setTheme` takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    /// Light or dark, as the system is.
    #[default]
    System,
    Light,
    Dark,
    /// Stronger contrast, light or dark as the system is.
    HighContrast,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 4] = [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark, ThemeChoice::HighContrast];

    pub fn name(self) -> &'static str {
        match self {
            ThemeChoice::System => "system",
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
            ThemeChoice::HighContrast => "highContrast",
        }
    }

    pub fn named(name: &str) -> Option<ThemeChoice> {
        ThemeChoice::ALL.into_iter().find(|t| t.name() == name)
    }

    /// What the palette and the status line call it.
    pub(crate) fn label(self) -> &'static str {
        match self {
            ThemeChoice::System => "Theme: as the system",
            ThemeChoice::Light => "Theme: light",
            ThemeChoice::Dark => "Theme: dark",
            ThemeChoice::HighContrast => "Theme: high contrast",
        }
    }
}

/// Keeps the choice for the next launch; an error says why it could not.
pub type KeepTheme = Box<dyn FnMut(ThemeChoice) -> Result<(), String>>;

/// A colour drawn on another, for the contrast check.
#[derive(Debug, Clone, Copy)]
pub struct Drawn {
    pub what: &'static str,
    pub colour: Color32,
    pub on: Color32,
    /// Text, or else a control, a mark or an edge that says something.
    pub text: bool,
}

/// The edges and marks that say something: they are drawn in a colour seen on every surface.
const MARKS: [C; 3] = [C::LineFocus, C::LineControlEdge, C::AccentBorder];
const SURFACES: [C; 6] = [C::SurfacePage, C::SurfacePanel, C::SurfaceChrome, C::SurfaceRaised, C::SurfaceSunken, C::SurfaceBackground];

pub(crate) type Marks = [Color32; MARKS.len()];

fn rgba(c: Color32) -> Rgba {
    let [r, g, b, _] = c.to_array();
    Rgba::rgb(r, g, b)
}

impl NotecraftApp {
    /// Draws light or dark whatever was chosen.
    pub fn set_dark(&mut self, dark: bool) {
        self.set_theme(if dark { ThemeChoice::Dark } else { ThemeChoice::Light });
    }

    pub fn set_theme(&mut self, choice: ThemeChoice) {
        self.theme = choice;
        if let ThemeChoice::Light | ThemeChoice::Dark = choice {
            self.dark = choice == ThemeChoice::Dark;
        }
        self.resolve_theme();
    }

    pub fn theme(&self) -> ThemeChoice {
        self.theme
    }

    /// Starts with what was kept at the last launch, and keeps what is chosen now.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_prefs(&mut self, kept: crate::prefs::Kept) {
        self.set_theme(kept.theme);
        self.keep_theme = Some(kept.keep);
        if let Some(problem) = kept.problem {
            self.status = problem;
        }
    }

    /// `ui.setTheme`.
    pub(crate) fn choose_theme(&mut self, params: &Value) -> CmdResult {
        let name = params.get("theme").and_then(Value::as_str).unwrap_or_default();
        let choice = ThemeChoice::named(name).ok_or_else(|| CmdError::invalid(Some("theme"), "must be light, dark, highContrast or system"))?;
        self.set_theme(choice);
        let kept = self.keep_theme.as_mut().map_or(Ok(false), |keep| keep(choice).map(|()| true));
        self.status = match &kept {
            Ok(_) => tr(choice.label()).to_owned(),
            Err(why) => format!("{}. {}: {why}", tr(choice.label()), tr("It could not be kept for the next launch")),
        };
        Ok(json!({ "theme": choice.name(), "kept": kept == Ok(true) }))
    }

    pub(crate) fn contrast(&self) -> Contrast {
        if self.theme == ThemeChoice::HighContrast { Contrast::High } else { Contrast::Standard }
    }

    pub(crate) fn resolve_theme(&mut self) {
        let theme = builtins().iter().find(|t| t.id.as_str() == SUITE_DEFAULT).or_else(|| builtins().first());
        let appearance = Appearance {
            mode: if self.dark { Mode::Dark } else { Mode::Light },
            contrast: self.contrast(),
            size: Size::Compact,
            text_size: TextSize::Small,
            reduced_motion: false,
        };
        self.tokens = theme.map(|t| resolve(t, appearance, None).tokens);
        self.metrics = self.tokens.as_ref().map_or(Metrics::FALLBACK, Metrics::from_tokens);
        self.marks = MARKS.map(|token| self.seen_on_all(token));
    }

    /// `token` made strong enough for an edge or a mark on every surface of the window: the same
    /// control stands on several.
    fn seen_on_all(&self, token: C) -> Color32 {
        let min = if self.contrast() == Contrast::High { 4.5 } else { 3.0 };
        let surfaces = SURFACES.map(|s| self.token(s, self.background()));
        let drawn = surfaces.first().map_or(Color32::GRAY, |s| s.blend(self.token(token, Color32::GRAY)));
        // The one farthest from it decides last, so that a colour found for one holds for the others.
        let mut colour = rgba(drawn);
        for _ in 0..2 {
            colour = surfaces.iter().fold(colour, |c, s| ensure_contrast(c, rgba(*s), min));
        }
        let [r, g, b, _] = colour.0;
        Color32::from_rgb(r, g, b)
    }

    pub(crate) fn colour(&self, token: C, fallback: Color32) -> Color32 {
        match MARKS.iter().position(|m| *m == token).and_then(|n| self.marks.get(n)) {
            Some(mark) if self.tokens.is_some() => *mark,
            _ => self.token(token, fallback),
        }
    }

    fn token(&self, token: C, fallback: Color32) -> Color32 {
        self.tokens.as_ref().map_or(fallback, |t| {
            let [r, g, b, a] = t.color(token).0;
            Color32::from_rgba_unmultiplied(r, g, b, a)
        })
    }

    /// `token` made readable as text on each of `surfaces`.
    pub(crate) fn readable(&self, token: C, surfaces: &[Color32]) -> Color32 {
        let min = text_contrast_min(self.contrast());
        let colour = surfaces.iter().fold(rgba(self.colour(token, Color32::GRAY)), |c, s| ensure_contrast(c, rgba(*s), min));
        let [r, g, b, _] = colour.0;
        Color32::from_rgb(r, g, b)
    }

    /// The window's background colour (the theme's `surface.background`).
    pub fn background(&self) -> Color32 {
        self.colour(C::SurfaceBackground, if self.dark { Color32::BLACK } else { Color32::WHITE })
    }

    pub(crate) fn apply_theme(&mut self, ctx: &egui::Context) {
        // A capture draws what the window shows, on a context that knows nothing of the system.
        if !self.preview && matches!(self.theme, ThemeChoice::System | ThemeChoice::HighContrast) {
            let dark = ctx.system_theme().map_or(self.dark, |t| t == Theme::Dark);
            if dark != self.dark {
                self.dark = dark;
                self.resolve_theme();
            }
        }
        let key = egui::Id::unique("notecraft-theme");
        let now = (self.dark, self.theme);
        if ctx.data(|d| d.get_temp::<(bool, ThemeChoice)>(key)) == Some(now) {
            return;
        }
        // The toolkit keeps a style for each: the one written below is the one drawn.
        ctx.set_theme(if self.dark { Theme::Dark } else { Theme::Light });
        ctx.send_viewport_cmd(ViewportCommand::SetTheme(match self.theme {
            ThemeChoice::Light => SystemTheme::Light,
            ThemeChoice::Dark => SystemTheme::Dark,
            ThemeChoice::System | ThemeChoice::HighContrast => SystemTheme::SystemDefault,
        }));
        let m = self.metrics;
        ctx.set_visuals(self.visuals());
        ctx.global_style_mut(|s| {
            s.spacing.item_spacing = egui::vec2(m.gap, m.gap);
            s.spacing.button_padding = egui::vec2(m.pad, m.gap / 2.0);
            s.spacing.interact_size.y = m.control_height;
            s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(m.body_size));
            s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(m.body_size));
            s.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(m.heading_size));
            s.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(m.caption_size));
        });
        ctx.data_mut(|d| d.insert_temp(key, now));
    }

    fn visuals(&self) -> egui::Visuals {
        let mut v = if self.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        let control = self.colour(C::SurfaceControl, v.widgets.inactive.weak_bg_fill);
        let edge = self.colour(C::LineControlEdge, v.widgets.inactive.bg_stroke.color);
        let focus = self.colour(C::LineFocus, v.selection.stroke.color);
        v.panel_fill = self.background();
        v.window_fill = self.colour(C::SurfacePanel, v.window_fill);
        v.extreme_bg_color = self.colour(C::SurfaceSunken, v.extreme_bg_color);
        v.override_text_color = Some(self.colour(C::TextNormal, v.text_color()));
        v.weak_text_color = Some(self.readable(C::TextMuted, &[v.extreme_bg_color, v.window_fill]));
        v.widgets.inactive.weak_bg_fill = control;
        v.widgets.inactive.bg_fill = control;
        // A control is told apart by its edge, not by colour alone (rule 21).
        v.widgets.inactive.bg_stroke = egui::Stroke::new(self.metrics.stroke_thin, edge);
        for (state, token) in
            [(&mut v.widgets.hovered, C::StateHover), (&mut v.widgets.active, C::StateSelected), (&mut v.widgets.open, C::StateSelected)]
        {
            let fill = control.blend(self.colour(token, state.weak_bg_fill));
            (state.weak_bg_fill, state.bg_fill) = (fill, fill);
            state.bg_stroke.color = focus;
        }
        // The entry chosen in a list has this fill under its text.
        let chosen = self.colour(C::SurfaceRaised, v.window_fill).blend(self.colour(C::StateTextSelection, v.selection.bg_fill));
        let [r, g, b, _] = ensure_contrast(rgba(chosen), rgba(v.text_color()), text_contrast_min(Contrast::Standard)).0;
        v.selection.bg_fill = Color32::from_rgb(r, g, b);
        v.selection.stroke.color = focus;
        v
    }

    /// What the window draws on what: its text, and the marks and edges that say something.
    pub fn contrasts(&self) -> Vec<Drawn> {
        let c = |token| self.colour(token, Color32::GRAY);
        let v = self.visuals();
        let (page, panel, chrome, raised, sunken) =
            (c(C::SurfacePage), c(C::SurfacePanel), c(C::SurfaceChrome), c(C::SurfaceRaised), c(C::SurfaceSunken));
        let over = |surface: Color32, token| surface.blend(c(token));
        let text = |what, colour, on| Drawn { what, colour, on, text: true };
        let mark = |what, colour, on| Drawn { what, colour, on, text: false };
        let (normal, muted, hint) = (c(C::TextNormal), c(C::TextMuted), v.weak_text_color());
        let mut all: Vec<Drawn> = self.inline_contrasts().into_iter().map(|(what, colour, on)| text(what, colour, on)).collect();
        all.extend([
            text("welcome screen", normal, self.background()),
            text("list of pages", normal, panel),
            text("page open in the list", normal, over(panel, C::StateSelected)),
            text("page under the pointer", normal, over(panel, C::StateHover)),
            text("selected text", normal, over(page, C::StateTextSelection)),
            text("selected text in code", normal, over(sunken, C::StateTextSelection)),
            text("block kept as written", normal, panel),
            text("hint in an empty block", muted, page),
            text("hint in empty code", muted, sunken),
            text("status line", normal, chrome),
            text("menu or palette", normal, raised),
            text("keys in the shortcut sheet", muted, v.window_fill),
            text("shortcut sheet", normal, v.window_fill),
            text("text field", normal, v.extreme_bg_color),
            text("hint in a text field", hint, v.extreme_bg_color),
            text("button", normal, v.widgets.inactive.weak_bg_fill),
            text("button under the pointer", normal, v.widgets.hovered.weak_bg_fill),
            text("button pressed", normal, v.widgets.active.weak_bg_fill),
            text("entry chosen in a list", normal, v.selection.bg_fill),
            mark("caret and triangles", normal, page),
            mark("divider and quote bar", muted, page),
            mark("callout bar", c(C::AccentText), page),
        ]);
        for (surface, on) in [("page", page), ("list of pages", panel), ("status line", chrome), ("menu", raised), ("window", self.background())] {
            all.push(mark(surface, c(C::LineFocus), on));
            all.push(mark(surface, c(C::LineControlEdge), on));
            all.push(mark(surface, c(C::AccentBorder), on));
        }
        all
    }
}
