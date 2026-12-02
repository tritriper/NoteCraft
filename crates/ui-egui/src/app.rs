//! The window's content: the empty state with its two actions. Actions are commands looked up in
//! the registry (rule 14); colours come from the theme tokens.

use std::path::{Component, Path, PathBuf};

use craft_theme::{Appearance, ColorToken, Contrast, Mode, SUITE_DEFAULT, Size, TextSize, Tokens, builtins, resolve};
use egui::{Color32, Ui};
use notecraft_engine::{CmdError, CmdResult, ErrorCode, Registry};
use serde_json::{Value, json};

use crate::capture;
use crate::commands::{UI_CREATE_WORKSPACE, UI_INSPECT, UI_OPEN_WORKSPACE, UI_SCREENSHOT};

/// The empty state's title (the translation key is the English text).
pub const EMPTY_STATE_TITLE: &str = "Open or create a workspace";

fn tr(english: &str) -> &str {
    // The translation system is not wired yet (docs/gaps.md): English is the key and the text.
    english
}

/// The app window's state.
pub struct NotecraftApp {
    registry: Registry,
    dark: bool,
    tokens: Option<Tokens>,
    themed: Option<bool>,
    last_command: Option<&'static str>,
    status: String,
    write_root: Option<PathBuf>,
}

impl NotecraftApp {
    pub fn new(registry: Registry) -> NotecraftApp {
        let mut app = NotecraftApp { registry, dark: false, tokens: None, themed: None, last_command: None, status: String::new(), write_root: None };
        app.resolve_theme();
        app
    }

    /// The folder `ui.screenshot` may write below; without one the command is refused.
    pub fn with_write_root(mut self, root: PathBuf) -> NotecraftApp {
        self.write_root = Some(root);
        self
    }

    pub fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
        self.resolve_theme();
    }

    fn resolve_theme(&mut self) {
        let theme = builtins().iter().find(|t| t.id.as_str() == SUITE_DEFAULT).or_else(|| builtins().first());
        let appearance = Appearance {
            mode: if self.dark { Mode::Dark } else { Mode::Light },
            contrast: Contrast::Standard,
            size: Size::Compact,
            text_size: TextSize::Small,
            reduced_motion: false,
        };
        self.tokens = theme.map(|t| resolve(t, appearance, None).tokens);
        self.themed = None;
    }

    fn colour(&self, token: ColorToken, fallback: Color32) -> Color32 {
        self.tokens.as_ref().map_or(fallback, |t| {
            let [r, g, b, a] = t.color(token).0;
            Color32::from_rgba_unmultiplied(r, g, b, a)
        })
    }

    /// The window's background colour (the theme's `surface.background`).
    pub fn background(&self) -> Color32 {
        self.colour(ColorToken::SurfaceBackground, if self.dark { Color32::BLACK } else { Color32::WHITE })
    }

    /// The last command the window ran.
    pub fn last_command(&self) -> Option<&'static str> {
        self.last_command
    }

    /// Whether `id` is registered in this window's registry and the window runs it now. The two
    /// folder commands answer "not available yet" when run, so they are not enabled (rule 15).
    pub fn command_enabled(&self, id: &str) -> bool {
        self.registry.get(id).is_some() && matches!(id, UI_SCREENSHOT | UI_INSPECT)
    }

    /// What the window last told the person ("" before anything happened).
    pub fn status(&self) -> &str {
        &self.status
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        if self.themed == Some(self.dark) {
            return;
        }
        let mut visuals = if self.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        visuals.panel_fill = self.background();
        visuals.window_fill = self.colour(ColorToken::SurfacePanel, visuals.window_fill);
        visuals.override_text_color = Some(self.colour(ColorToken::TextNormal, visuals.text_color()));
        visuals.widgets.inactive.weak_bg_fill = self.colour(ColorToken::SurfaceControl, visuals.widgets.inactive.weak_bg_fill);
        visuals.widgets.inactive.bg_fill = visuals.widgets.inactive.weak_bg_fill;
        // A control is told apart by its edge, not by colour alone (rule 21).
        visuals.widgets.inactive.bg_stroke.color = self.colour(ColorToken::LineControlEdge, visuals.widgets.inactive.bg_stroke.color);
        visuals.widgets.inactive.bg_stroke.width = 1.0;
        visuals.widgets.hovered.bg_stroke.color = self.colour(ColorToken::LineFocus, visuals.widgets.hovered.bg_stroke.color);
        visuals.selection.bg_fill = self.colour(ColorToken::AccentSolid, visuals.selection.bg_fill);
        visuals.selection.stroke.color = self.colour(ColorToken::AccentBorder, visuals.selection.stroke.color);
        ctx.set_visuals(visuals);
        self.themed = Some(self.dark);
    }

    /// Draws the empty state into `ui`.
    pub fn ui(&mut self, ui: &mut Ui) {
        self.apply_theme(ui.ctx());
        ui.painter().rect_filled(ui.max_rect(), 0.0, self.background());
        let mut run: Option<&'static str> = None;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 3.0).max(8.0));
            ui.heading(tr(EMPTY_STATE_TITLE));
            ui.add_space(12.0);
            if ui.button(tr("Open…")).clicked() {
                run = Some(UI_OPEN_WORKSPACE);
            }
            if ui.button(tr("Create…")).clicked() {
                run = Some(UI_CREATE_WORKSPACE);
            }
            if !self.status.is_empty() {
                ui.add_space(12.0);
                let said = ui.label(&self.status);
                // A change of the message is announced without moving focus.
                ui.ctx().accesskit_node_builder(said.id, |node| node.set_live(egui::accesskit::Live::Polite));
            }
        });
        if let Some(id) = run {
            // The command says what happened in `status` (both actions are "not available yet").
            let _ = self.run_command(id, &json!({}));
        }
    }

    /// Runs a `ui.*` command by id. Only commands registered in this window's registry run.
    pub fn run_command(&mut self, id: &str, params: &Value) -> CmdResult {
        let Some(spec) = self.registry.get(id).copied() else {
            return Err(CmdError::new(ErrorCode::UnknownCommand, "unknown command").with_detail("id", id.chars().take(100).collect::<String>()));
        };
        spec.params.validate(params)?;
        match spec.id {
            UI_OPEN_WORKSPACE | UI_CREATE_WORKSPACE => {
                self.last_command = Some(spec.id);
                // Folder pickers are out of scope for this story (ADR 0013); say so instead of pretending.
                self.status = tr("Choosing a folder from the window is not available yet. Use `notecraft run workspace.open` or `workspace.create`.")
                    .to_owned();
                Err(CmdError::new(ErrorCode::Unsupported, self.status.clone()).with_detail("reason", "not_available_yet"))
            }
            UI_SCREENSHOT => {
                self.last_command = Some(UI_SCREENSHOT);
                self.screenshot(params)
            }
            UI_INSPECT => {
                self.last_command = Some(UI_INSPECT);
                let int = |key: &str, default: u32| params.get(key).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).unwrap_or(default);
                capture::inspect(self, int("width", 1280), int("height", 720)).map_err(|e| CmdError::invalid(None, e.to_string()))
            }
            _ => Err(CmdError::new(ErrorCode::Unsupported, "the window does not run this command").with_detail("id", spec.id)),
        }
    }

    fn screenshot(&mut self, params: &Value) -> CmdResult {
        let int = |key: &str, default: u32| params.get(key).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).unwrap_or(default);
        let (width, height) = (int("width", 1280), int("height", 720));
        let ppp = params.get("pixelsPerPoint").and_then(Value::as_f64).map_or(1.0, |v| v as f32);
        let rel = params.get("path").and_then(Value::as_str).unwrap_or_default();
        let target = self.screenshot_target(rel)?;
        let png = capture::render_png(self, width, height, ppp).map_err(|e| CmdError::invalid(None, e.to_string()))?;
        std::fs::write(&target, &png).map_err(|e| CmdError::new(ErrorCode::Io, format!("the PNG could not be written: {}", e.kind())))?;
        Ok(json!({ "path": rel, "width": width, "height": height, "bytes": png.len() }))
    }

    /// `rel` resolved below the write root: relative, no `..`, and its folder really inside the root.
    fn screenshot_target(&self, rel: &str) -> Result<PathBuf, CmdError> {
        let outside = || CmdError::new(ErrorCode::OutsideRoots, "the path is outside the folder this window may write to");
        let root = self.write_root.as_deref().ok_or_else(outside)?;
        let path = Path::new(rel);
        let plain = !rel.is_empty() && !rel.contains('\0') && path.components().all(|c| matches!(c, Component::Normal(_)));
        if !plain {
            return Err(outside());
        }
        let target = root.join(path);
        let parent = target.parent().ok_or_else(outside)?;
        let (real_root, real_parent) = (root.canonicalize().map_err(|_| outside())?, parent.canonicalize().map_err(|_| outside())?);
        if real_parent.starts_with(&real_root) { Ok(target) } else { Err(outside()) }
    }
}
