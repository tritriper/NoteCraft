//! The window's state and the commands it runs. Panels never change a page themselves: they ask
//! `run_as` to run a registered command by id (rule 14), and the window reloads what it shows
//! after any command that may have changed the workspace. Colours, sizes and type come from the
//! theme's tokens (`Metrics`).

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use craft_theme::{Appearance, ColorToken, Contrast, Mode, SUITE_DEFAULT, Size, TextSize, Tokens, builtins, resolve};
use egui::{Color32, Ui};
use notecraft_engine::{Actor, CmdError, CmdResult, ErrorCode, IndexStatus, Registry, Session};
use serde_json::{Value, json};

use crate::attachments::{FileHelp, Pick};
use crate::b64;
use crate::capture;
use crate::clipboard::RichClipboard;
use crate::commands::{
    UI_ADD_FILE, UI_BLOCK_MENU, UI_CONFLICTS, UI_CREATE_WORKSPACE, UI_FOCUS_NEXT, UI_FOCUS_PREVIOUS, UI_INSPECT, UI_LINK_MENU, UI_OPEN_PAGE,
    UI_OPEN_WORKSPACE, UI_PALETTE, UI_SCREENSHOT, UI_SIDEBAR, UI_SLASH_MENU, UI_SOURCE_MODE, UI_TOGGLE_BLOCK, UI_TRASH,
};
use crate::conflicts::{Conflict, Conflicted, RESCAN};
use crate::editor::{Block, EditorState};
use crate::links::LinkView;
use crate::metrics::Metrics;
use crate::palette::{Mode as PaletteMode, Palette};
use crate::pictures::Pictures;
use crate::shell::ShellLayout;
use crate::shortcut;
use crate::source::Source;
use crate::tree::{DEPTH, Tree};
use crate::watch::FolderWatcher;

/// The empty state's title (the translation key is the English text).
pub const EMPTY_STATE_TITLE: &str = "Open or create a workspace";

/// How long a command run for the window waits for another writer.
const LOCK_WAIT: Duration = Duration::from_millis(200);
/// How often a frame looks whether the background index is built.
const INDEX_POLL: Duration = Duration::from_millis(100);
/// Most bytes of PNG `ui.screenshot` returns inline.
const INLINE_PNG_MAX: usize = 4 << 20;

/// What the status line says of a failed command: a person's words for the codes that have them.
fn say(e: &CmdError) -> String {
    match e.code {
        ErrorCode::WouldCreateCycle => tr("A page can't be moved inside itself").to_owned(),
        _ => e.message.clone(),
    }
}

pub(crate) fn tr(english: &str) -> &str {
    // The translation system is not wired yet (docs/gaps.md): English is the key and the text.
    english
}

/// Where keyboard focus can be sent by command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Tree,
    Page,
    Status,
    Palette,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Page,
    Trash,
    Conflicts,
}

/// What the window knows of the open workspace.
pub(crate) struct WorkspaceInfo {
    pub name: String,
    pub read_only: bool,
}

/// What a page over the size limit says about itself.
pub(crate) const PAGE_CUT: &str = "This page is over 10 MiB: only its first part is shown, and it cannot be changed here.";

/// The page shown in the editor area.
pub(crate) struct OpenPage {
    pub id: String,
    pub title: String,
    pub body: Body,
}

pub(crate) enum Body {
    Blocks(std::sync::Arc<Vec<Block>>),
    /// The first part of a page over the size limit: read-only, with a notice (US-L1-21).
    Cut(std::sync::Arc<Vec<Block>>),
    /// Why the text is not shown (rule 15).
    Missing(String),
    /// A conflicted page: read-only, with a notice (US-L1-13).
    Conflicted(Conflicted),
}

/// A destructive action waiting for its second click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Confirm {
    Delete(String),
    EmptyTrash,
}

/// The app window's state.
pub struct NotecraftApp {
    pub(crate) registry: Registry,
    pub(crate) session: Session,
    dark: bool,
    tokens: Option<Tokens>,
    pub(crate) metrics: Metrics,
    last_command: Option<&'static str>,
    pub(crate) status: String,
    write_root: Option<PathBuf>,
    pub(crate) workspace: Option<WorkspaceInfo>,
    pub(crate) tree: Tree,
    pub(crate) page: Option<OpenPage>,
    pub(crate) view: View,
    pub(crate) trash: Vec<(String, String)>,
    /// Where focus goes in the trash view after a row left it: a row id, or `None` for the heading.
    pub(crate) trash_focus: Option<Option<String>>,
    pub(crate) confirm: Option<Confirm>,
    pub(crate) sidebar_wide: bool,
    pub(crate) sidebar_narrow: bool,
    pub(crate) narrow: bool,
    pub(crate) palette: Option<Palette>,
    pub(crate) focus_request: Option<Focus>,
    pub(crate) last_focus: Option<Focus>,
    pub(crate) notices: usize,
    pub(crate) layout: ShellLayout,
    pub(crate) preview: bool,
    pub(crate) drag: Option<String>,
    /// The page shown as text instead of blocks (source mode).
    pub(crate) source: Option<Source>,
    /// How many texts source mode has taken from disk; each one starts its own undo history.
    pub(crate) source_loads: u64,
    pub(crate) editor: EditorState,
    pub(crate) conflicts: Vec<Conflict>,
    /// The folder watcher (US-L1-13).
    pub(crate) watcher: FolderWatcher,
    /// The conflicts panel was just shown: its heading takes focus.
    pub(crate) focus_conflicts: bool,
    /// Where focus was before the conflicts panel.
    pub(crate) conflicts_return: Option<Focus>,
    /// Whether the window had focus at the last frame: getting it back reads the files again.
    window_focused: bool,
    /// The session's count of changes made outside, as of what the window shows.
    seen_outside: u64,
    pub(crate) links: LinkView,
    /// The images in sight.
    pub(crate) pictures: Pictures,
    kept_pictures: Option<Pictures>,
    pub(crate) file_help: FileHelp,
    pub(crate) clipboard: Option<Box<dyn RichClipboard>>,
}

impl NotecraftApp {
    pub fn new(registry: Registry) -> NotecraftApp {
        let mut session = Session::new(registry.clone());
        session.set_lock_wait(LOCK_WAIT);
        session.index_in_background();
        let mut app = NotecraftApp {
            registry,
            session,
            dark: false,
            tokens: None,
            metrics: Metrics::FALLBACK,
            last_command: None,
            status: String::new(),
            write_root: None,
            workspace: None,
            tree: Tree::default(),
            page: None,
            view: View::Page,
            trash: Vec::new(),
            trash_focus: None,
            confirm: None,
            sidebar_wide: true,
            sidebar_narrow: false,
            narrow: false,
            palette: None,
            focus_request: None,
            last_focus: None,
            notices: 0,
            layout: ShellLayout::default(),
            preview: false,
            drag: None,
            source: None,
            source_loads: 0,
            editor: EditorState::default(),
            conflicts: Vec::new(),
            watcher: FolderWatcher::default(),
            focus_conflicts: false,
            conflicts_return: None,
            window_focused: true,
            seen_outside: 0,
            links: LinkView::default(),
            pictures: Pictures::default(),
            kept_pictures: None,
            file_help: FileHelp::default(),
            clipboard: None,
        };
        app.resolve_theme();
        app
    }

    /// The folder `ui.screenshot` may write below; without one the command is refused.
    pub fn with_write_root(mut self, root: PathBuf) -> NotecraftApp {
        self.write_root = Some(root);
        self
    }

    /// Replaces the window's session (the control host owns the one the channel shares).
    pub fn attach_session(&mut self, mut session: Session) {
        session.set_lock_wait(LOCK_WAIT);
        session.index_in_background();
        self.session = session;
        self.refresh();
    }

    pub fn session(&self) -> &Session {
        &self.session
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
        self.metrics = self.tokens.as_ref().map_or(Metrics::FALLBACK, Metrics::from_tokens);
    }

    pub(crate) fn colour(&self, token: ColorToken, fallback: Color32) -> Color32 {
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

    /// The measures the shell lays out with (from the theme's tokens).
    pub fn metrics(&self) -> Metrics {
        self.metrics
    }

    /// The regions of the last frame (empty before the first one).
    pub fn layout(&self) -> ShellLayout {
        self.layout
    }

    /// The title of the page shown in the editor area.
    pub fn open_page_title(&self) -> Option<String> {
        self.page.as_ref().map(|p| p.title.clone())
    }

    /// Whether `id` is registered in this window's registry and the window runs it now. The two
    /// folder commands answer "not available yet" when run, so they are not enabled (rule 15).
    pub fn command_enabled(&self, id: &str) -> bool {
        self.registry.get(id).is_some()
            && match id {
                // The editor can show a page's text only when the engine can read it (rule 15).
                UI_OPEN_PAGE => self.registry.get("page.get").is_some(),
                UI_ADD_FILE => self.file_help.dialogs,
                UI_SCREENSHOT | UI_INSPECT | UI_LINK_MENU | UI_TOGGLE_BLOCK | UI_BLOCK_MENU | UI_SLASH_MENU | UI_SIDEBAR | UI_PALETTE | UI_TRASH
                | UI_CONFLICTS | UI_FOCUS_NEXT | UI_FOCUS_PREVIOUS => true,
                UI_SOURCE_MODE => self.registry.get("page.get").is_some() && self.registry.get("page.setMarkdown").is_some(),
                _ => false,
            }
    }

    /// What the window last told the person ("" before anything happened).
    pub fn status(&self) -> &str {
        &self.status
    }

    /// A capture draws in an egui context of its own: it has images of its own too, decoded at once.
    pub(crate) fn set_preview(&mut self, on: bool) {
        self.preview = on;
        if on {
            self.kept_pictures = Some(std::mem::replace(&mut self.pictures, Pictures::at_once()));
        } else if let Some(kept) = self.kept_pictures.take() {
            self.pictures = kept;
        }
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        let key = egui::Id::unique("notecraft-theme");
        if ctx.data(|d| d.get_temp::<bool>(key)) == Some(self.dark) {
            return;
        }
        let m = self.metrics;
        let mut visuals = if self.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        visuals.panel_fill = self.background();
        visuals.window_fill = self.colour(ColorToken::SurfacePanel, visuals.window_fill);
        visuals.override_text_color = Some(self.colour(ColorToken::TextNormal, visuals.text_color()));
        visuals.widgets.inactive.weak_bg_fill = self.colour(ColorToken::SurfaceControl, visuals.widgets.inactive.weak_bg_fill);
        visuals.widgets.inactive.bg_fill = visuals.widgets.inactive.weak_bg_fill;
        // A control is told apart by its edge, not by colour alone (rule 21).
        visuals.widgets.inactive.bg_stroke.color = self.colour(ColorToken::LineControlEdge, visuals.widgets.inactive.bg_stroke.color);
        visuals.widgets.inactive.bg_stroke.width = m.stroke_thin;
        visuals.widgets.hovered.bg_stroke.color = self.colour(ColorToken::LineFocus, visuals.widgets.hovered.bg_stroke.color);
        visuals.selection.bg_fill = self.colour(ColorToken::AccentSolid, visuals.selection.bg_fill);
        visuals.selection.stroke.color = self.colour(ColorToken::AccentBorder, visuals.selection.stroke.color);
        ctx.set_visuals(visuals);
        ctx.global_style_mut(|s| {
            s.spacing.item_spacing = egui::vec2(m.gap, m.gap);
            s.spacing.button_padding = egui::vec2(m.pad, m.gap / 2.0);
            s.spacing.interact_size.y = m.control_height;
            s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(m.body_size));
            s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(m.body_size));
            s.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(m.heading_size));
            s.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(m.caption_size));
        });
        ctx.data_mut(|d| d.insert_temp(key, self.dark));
    }

    /// Draws the window: the empty state without a workspace, else the shell.
    pub fn ui(&mut self, ui: &mut Ui) {
        self.apply_theme(ui.ctx());
        // Before anything reads the keys.
        let mac = ui.ctx().os().is_mac();
        ui.input_mut(|i| shortcut::text_first(&mut i.events, mac));
        // The index is built on its own thread; a frame only looks whether it has ended.
        if self.session.poll_index() {
            self.links.stale = true;
            if let Some(p) = self.palette.as_mut() {
                p.found = None;
            }
        }
        if self.session.index_status() == IndexStatus::Building {
            ui.ctx().request_repaint_after(INDEX_POLL);
        }
        let focused = ui.input(|i| i.focused);
        // A capture draws on a context of its own, which says nothing about the window.
        if !self.preview {
            let regained = focused && !self.window_focused;
            self.window_focused = focused;
            if regained && self.workspace.is_some() {
                // What it found, or why it failed, is in the status line.
                let _ = self.run_command(RESCAN, &json!({}));
            }
            self.watch_folder(ui.ctx());
        }
        ui.painter().rect_filled(ui.max_rect(), 0.0, self.background());
        if self.workspace.is_none() {
            self.empty_state(ui);
        } else {
            self.shell_ui(ui);
        }
    }

    fn empty_state(&mut self, ui: &mut Ui) {
        self.layout = ShellLayout::default();
        let mut run: Option<&'static str> = None;
        let gap = self.metrics.gap;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 3.0).max(gap));
            ui.heading(tr(EMPTY_STATE_TITLE));
            ui.add_space(gap * 2.0);
            if ui.button(tr("Open…")).clicked() {
                run = Some(UI_OPEN_WORKSPACE);
            }
            if ui.button(tr("Create…")).clicked() {
                run = Some(UI_CREATE_WORKSPACE);
            }
            if !self.status.is_empty() {
                ui.add_space(gap * 2.0);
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

    /// Runs a command by id as the app: `ui.*` in the window, every other command in the session.
    pub fn run_command(&mut self, id: &str, params: &Value) -> CmdResult {
        self.run_as(id, params, &Actor::app())
    }

    /// [`run_command`](Self::run_command) for `actor`. After a command that may have changed the
    /// workspace the window reloads what it shows; an error is said in the status line.
    pub fn run_as(&mut self, id: &str, params: &Value, actor: &Actor) -> CmdResult {
        // Marks chosen on the empty line go as armed ones do: with any change, whoever makes it.
        if self.registry.get(id).is_some_and(|s| s.mutates) {
            self.editor.pending = None;
        }
        let kept = self.kept_caret();
        let shown = self.page.as_ref().map(|p| p.id.clone());
        let selected = self.session.selection();
        let result =
            if id.split_once('.').is_some_and(|(area, _)| area == "ui") { self.run_ui(id, params) } else { self.run_session(id, params, actor) };
        // Whoever ran the command, what it found changed outside is shown: the window does not
        // depend on being the one that rescans.
        let outside = self.session.external_changes();
        if std::mem::replace(&mut self.seen_outside, outside) != outside && id != RESCAN {
            self.refresh();
            self.editor.pending = None;
            // A command that placed the caret, or that opened another page, has the last word on it.
            if self.session.selection() == selected
                && self.page.as_ref().map(|p| &p.id) == shown.as_ref()
                && let Some(kept) = kept
            {
                self.restore_caret(&kept);
            }
            if let Ok(value) = &result {
                self.say_cleared(value);
            }
        }
        // A table block's text is that of the cell the selection is in.
        self.sync_cells();
        result
    }

    /// [`run_as`](Self::run_as) for a command of the session.
    fn run_session(&mut self, id: &str, params: &Value, actor: &Actor) -> CmdResult {
        let mutates = self.registry.get(id).is_some_and(|s| s.mutates) || id.starts_with("workspace.");
        let label = self.registry.get(id).map_or("", |s| s.label);
        // Another workspace would take the page, and with it a text that is not saved.
        if self.source_dirty() && matches!(id, "workspace.open" | "workspace.close" | "workspace.create") {
            let message = tr("Save or discard the text in source mode first.").to_owned();
            self.status.clone_from(&message);
            return Err(CmdError::new(ErrorCode::Disabled, message).with_detail("reason", "unsavedSource"));
        }
        // Typing and block edits change the open page only; nothing else needs reloading.
        let text_edit = id.split_once('.').is_some_and(|(area, _)| area == "text");
        let block_edit = text_edit || id.split_once('.').is_some_and(|(area, _)| area == "block");
        if id == RESCAN {
            return self.rescanned(params, actor);
        }
        let result = self.session.run(id, params, actor);
        match &result {
            Ok(value) => {
                // Nothing read of one workspace's links is kept for another.
                if matches!(id, "workspace.open" | "workspace.close" | "workspace.create") {
                    self.links = LinkView::default();
                    self.editor.close_panels();
                    // The same folder opened again is watched again.
                    if id != "workspace.close" {
                        self.watcher.restart();
                    }
                }
                let notices = value.get("notices").and_then(Value::as_array);
                self.notices += notices.map_or(0, Vec::len);
                if mutates {
                    if block_edit {
                        self.reload_page();
                        self.refresh_source();
                        // An edit of another page can add a link to this one.
                        let open = self.page.as_ref().map(|p| p.id.as_str());
                        self.links.stale |= params.get("page").and_then(Value::as_str).is_some_and(|p| Some(p) != open);
                    } else {
                        self.refresh();
                    }
                    if text_edit {
                        // Each keystroke would be announced; an older message no longer applies.
                        self.status.clear();
                    } else if !id.starts_with("workspace.") {
                        self.status = format!("{}: {}", tr(label), tr("done"));
                        // Said of a text saved with its markers still in it.
                        if value.get("conflicted") == Some(&json!(true)) {
                            self.status = tr("Saved, but the page still holds a conflict").to_owned();
                        }
                    } else if !self.conflicts.is_empty() {
                        self.status = self.conflict_count();
                    }
                    self.say_cleared(value);
                }
            }
            Err(e) => self.status = say(e),
        }
        result
    }

    /// Says in the status line the notices of a result that the person has to read: undo history
    /// cleared or dropped, and a file that is not opened.
    pub(crate) fn say_cleared(&mut self, result: &Value) {
        let cleared: Vec<&str> = result
            .get("notices")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|n| n.get("code").and_then(Value::as_str).is_some_and(|c| c.starts_with("undo_history_") || c == "file_skipped"))
            .filter_map(|n| n.get("message").and_then(Value::as_str))
            .collect();
        if !cleared.is_empty() {
            self.status = cleared.join(". ");
        }
    }

    /// Reloads the workspace's name, the page tree, the open page and the trash.
    pub(crate) fn refresh(&mut self) {
        let actor = Actor::app();
        let Ok(info) = self.session.run("workspace.info", &json!({}), &actor) else {
            self.workspace = None;
            self.tree = Tree::default();
            self.page = None;
            self.source = None;
            self.trash.clear();
            self.conflicts.clear();
            self.view = View::Page;
            self.palette = None;
            return;
        };
        self.workspace = Some(WorkspaceInfo {
            name: info.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
            read_only: info.get("readOnly").and_then(Value::as_bool).unwrap_or(false),
        });
        if let Ok(list) = self.session.run("page.list", &json!({ "depth": DEPTH }), &actor) {
            self.tree.set(list.get("items").unwrap_or(&Value::Null));
        }
        if let Some(open) = self.page.as_ref().map(|p| p.id.clone()) {
            match self.tree.title_of(&open).map(str::to_owned) {
                Some(title) => {
                    if let Some(p) = self.page.as_mut() {
                        p.title = title;
                    }
                }
                None => self.page = None,
            }
        }
        self.reload_conflicts();
        self.links.stale = true;
        self.reload_page();
        self.refresh_source();
        self.reload_trash();
        if let Some(p) = self.palette.as_mut() {
            p.found = None;
        }
    }

    /// Reads the open page's blocks again.
    pub(crate) fn reload_page(&mut self) {
        let Some(id) = self.page.as_ref().map(|p| p.id.clone()) else { return };
        let body = self.load_body(&id);
        if let Some(p) = self.page.as_mut() {
            p.body = body;
            self.links.text_changed = true;
        }
    }

    pub(crate) fn reload_trash(&mut self) {
        let listed = self.session.run("page.list", &json!({ "depth": DEPTH, "includeTrashed": true }), &Actor::app());
        let now = listed.map(|l| Tree::trashed(l.get("items").unwrap_or(&Value::Null))).unwrap_or_default();
        if now != self.trash {
            // A question about the old trash ("empty it?") does not apply to a different one.
            self.confirm = None;
        }
        self.trash = now;
    }

    fn need_workspace(&self, id: &str) -> Result<(), CmdError> {
        if self.workspace.is_some() {
            Ok(())
        } else {
            Err(CmdError::new(ErrorCode::Disabled, format!("{id} needs an open workspace")).with_detail("reason", "no_workspace"))
        }
    }

    /// Runs a `ui.*` command by id. Only commands registered in this window's registry run.
    fn run_ui(&mut self, id: &str, params: &Value) -> CmdResult {
        let Some(spec) = self.registry.get(id).copied() else {
            return Err(CmdError::new(ErrorCode::UnknownCommand, "unknown command").with_detail("id", id.chars().take(100).collect::<String>()));
        };
        spec.params.validate(params)?;
        self.last_command = Some(spec.id);
        let result = match spec.id {
            UI_OPEN_WORKSPACE | UI_CREATE_WORKSPACE => {
                // Folder pickers are out of scope for this story (ADR 0013); say so instead of pretending.
                self.status = tr("Choosing a folder from the window is not available yet. Use `notecraft run workspace.open` or `workspace.create`.")
                    .to_owned();
                Err(CmdError::new(ErrorCode::Unsupported, self.status.clone()).with_detail("reason", "not_available_yet"))
            }
            UI_SCREENSHOT => self.screenshot(params),
            UI_INSPECT => {
                let int = |key: &str, default: u32| params.get(key).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).unwrap_or(default);
                capture::inspect(self, int("width", 1280), int("height", 720)).map_err(|e| CmdError::invalid(None, e.to_string()))
            }
            UI_OPEN_PAGE => {
                self.need_workspace(id)?;
                self.open_page(params.get("page").and_then(Value::as_str).unwrap_or_default())
            }
            UI_SIDEBAR => {
                self.need_workspace(id)?;
                // What is shown now (the last frame's layout), not a remembered flag for one size.
                let shown_now = self.layout.sidebar.is_some();
                let show = params.get("show").and_then(Value::as_bool).unwrap_or(!shown_now);
                self.sidebar_wide = show;
                self.sidebar_narrow = show;
                Ok(json!({ "show": show }))
            }
            UI_PALETTE => {
                self.need_workspace(id)?;
                let mode = match params.get("mode").and_then(Value::as_str) {
                    None | Some("pages") => PaletteMode::Pages,
                    Some("commands") => PaletteMode::Commands,
                    Some(_) => return Err(CmdError::invalid(Some("mode"), "must be pages or commands")),
                };
                match self.palette.as_mut() {
                    Some(p) if p.prompt.is_none() => p.mode = mode,
                    Some(_) => {}
                    None => self.palette = Some(Palette::new(self.last_focus, mode)),
                }
                self.focus_request = Some(Focus::Palette);
                Ok(json!({ "open": true }))
            }
            UI_SOURCE_MODE => {
                self.need_workspace(id)?;
                self.source_mode(params)
            }
            UI_CONFLICTS => {
                self.need_workspace(id)?;
                self.show_conflicts(params)
            }
            UI_LINK_MENU => {
                self.need_workspace(id)?;
                if !self.page_in_sight() {
                    Err(CmdError::new(ErrorCode::Disabled, tr("The page is not on screen.")).with_detail("reason", "not_shown"))
                } else if self.link_menu_at_caret() {
                    Ok(json!({ "open": true }))
                } else {
                    Err(CmdError::new(ErrorCode::Disabled, tr("There is no link at the caret.")).with_detail("reason", "no_link"))
                }
            }
            UI_TOGGLE_BLOCK | UI_BLOCK_MENU => {
                self.need_workspace(id)?;
                let refused = |message: &str, reason: &str| Err(CmdError::new(ErrorCode::Disabled, tr(message)).with_detail("reason", reason));
                if !self.page_in_sight() {
                    refused("The page is not on screen.", "not_shown")
                } else if spec.id == UI_BLOCK_MENU {
                    if self.caret().is_some_and(|c| self.open_block_menu(c.0)) {
                        Ok(json!({ "open": true }))
                    } else {
                        refused("There is no block with options at the caret.", "no_menu")
                    }
                } else {
                    let block = params.get("block").and_then(Value::as_str);
                    match self.toggle_block(block, params.get("open").and_then(Value::as_bool)) {
                        Some(open) => Ok(json!({ "open": open })),
                        None => refused("There is no toggle there.", "no_toggle"),
                    }
                }
            }
            UI_ADD_FILE => {
                self.need_workspace(id)?;
                let pick = if params.get("kind").and_then(Value::as_str) == Some("image") { Pick::Image } else { Pick::File };
                if !self.page_in_sight() {
                    Err(CmdError::new(ErrorCode::Disabled, tr("The page is not on screen.")).with_detail("reason", "not_shown"))
                } else if self.ask_for_file(pick, self.caret().map(|c| c.0)) {
                    Ok(json!({ "open": true }))
                } else {
                    Err(CmdError::new(ErrorCode::Disabled, tr("Files cannot be chosen from here.")).with_detail("reason", "no_dialog"))
                }
            }
            UI_SLASH_MENU => {
                self.need_workspace(id)?;
                if !self.page_in_sight() {
                    Err(CmdError::new(ErrorCode::Disabled, tr("The page is not on screen.")).with_detail("reason", "not_shown"))
                } else if self.open_slash_menu() {
                    Ok(json!({ "open": true }))
                } else {
                    Err(CmdError::new(ErrorCode::Disabled, tr("No block can be inserted at the caret.")).with_detail("reason", "no_menu"))
                }
            }
            UI_TRASH => {
                self.need_workspace(id)?;
                let show = params.get("show").and_then(Value::as_bool).unwrap_or(true);
                self.confirm = None;
                if show {
                    self.view = View::Trash;
                    self.reload_trash();
                } else {
                    self.view = View::Page;
                }
                Ok(json!({ "show": show, "trashed": self.trash.len() }))
            }
            UI_FOCUS_NEXT | UI_FOCUS_PREVIOUS => {
                self.need_workspace(id)?;
                let forward = spec.id == UI_FOCUS_NEXT;
                let next = self.next_focus(forward);
                self.focus_request = Some(next);
                Ok(json!({ "focus": format!("{next:?}").to_lowercase() }))
            }
            _ => Err(CmdError::new(ErrorCode::Unsupported, "the window does not run this command").with_detail("id", spec.id)),
        };
        if let Err(e) = &result
            && spec.id != UI_OPEN_WORKSPACE
            && spec.id != UI_CREATE_WORKSPACE
        {
            self.status = e.message.clone();
        }
        result
    }

    /// The region after (or before) the one that has focus: the tree, the page, the status line.
    fn next_focus(&self, forward: bool) -> Focus {
        let mut ring = Vec::new();
        if self.sidebar_visible() {
            ring.push(Focus::Tree);
        }
        if self.view == View::Conflicts || (self.page.is_some() || self.source.is_some()) && self.view == View::Page {
            ring.push(Focus::Page);
        }
        ring.push(Focus::Status);
        let at = self.last_focus.and_then(|f| ring.iter().position(|r| *r == f));
        let n = ring.len().max(1);
        let to = match (at, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        ring.get(to).copied().unwrap_or(Focus::Tree)
    }

    pub(crate) fn sidebar_visible(&self) -> bool {
        if self.narrow { self.sidebar_narrow } else { self.sidebar_wide }
    }

    pub(crate) fn open_page(&mut self, query: &str) -> CmdResult {
        let id = self.tree.resolve(query).ok_or_else(|| {
            CmdError::new(ErrorCode::NotFound, tr("There is no such page.")).with_detail("page", query.chars().take(100).collect::<String>())
        })?;
        // Opening another page must not drop a text that is not saved.
        if self.source.is_some() && self.page.as_ref().is_none_or(|p| p.id != id) {
            self.leave_source()?;
        }
        // What is open under a block belongs to its page, and so do the marks chosen at its caret.
        if self.page.as_ref().is_none_or(|p| p.id != id) {
            self.editor.close_panels();
            self.pictures.clear();
            self.editor.picked = None;
            self.editor.pending = None;
            self.session.disarm();
        }
        let title = self.tree.title_of(&id).unwrap_or("").to_owned();
        let body = self.load_body(&id);
        let read_only = !matches!(body, Body::Blocks(_)) || !self.workspace_editable();
        self.page = Some(OpenPage { id: id.clone(), title: title.clone(), body });
        self.links.text_changed = true;
        self.tree.cursor = Some(id.clone());
        self.view = View::Page;
        self.sidebar_narrow = false;
        Ok(json!({ "page": id, "title": title, "readOnly": read_only }))
    }

    fn screenshot(&mut self, params: &Value) -> CmdResult {
        let int = |key: &str, default: u32| params.get(key).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).unwrap_or(default);
        let (width, height) = (int("width", 1280), int("height", 720));
        let ppp = params.get("pixelsPerPoint").and_then(Value::as_f64).map_or(1.0, |v| v as f32);
        let rel = params.get("path").and_then(Value::as_str);
        let target = match rel {
            Some(rel) => Some(self.screenshot_target(rel)?),
            None => None,
        };
        let png = capture::render_png(self, width, height, ppp).map_err(|e| CmdError::invalid(None, e.to_string()))?;
        match (target, rel) {
            (Some(target), Some(rel)) => {
                std::fs::write(&target, &png).map_err(|e| CmdError::new(ErrorCode::Io, format!("the PNG could not be written: {}", e.kind())))?;
                Ok(json!({ "path": rel, "width": width, "height": height, "bytes": png.len() }))
            }
            _ if png.len() > INLINE_PNG_MAX => {
                Err(CmdError::invalid(None, "the PNG is too large to return inline; ask for a smaller size or pass a path"))
            }
            _ => Ok(json!({ "mime": "image/png", "base64": b64::encode(&png), "width": width, "height": height, "bytes": png.len() })),
        }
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
