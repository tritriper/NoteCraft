//! Source mode (US-L1-22): the whole file of a page, front matter included, as plain text. The
//! text is saved by `page.setMarkdown` with the revision it was loaded at, and is never dropped
//! unless the person discards it: what cannot be saved stays in the editor.
//!
//! The editor works on LF lines without a byte order mark; both are put back on save, so an
//! untouched line keeps its bytes. A file with mixed line endings is edited as it is.

use egui::{Id, Key, Ui};
use notecraft_engine::{Actor, CmdError, CmdResult, ErrorCode};
use serde_json::{Value, json};

use crate::app::{Focus, NotecraftApp, PAGE_CUT, View, tr};
use crate::commands::UI_SOURCE_MODE;
use crate::keymap::{self, Does, Place};

const BOM: char = '\u{FEFF}';
const SET_MARKDOWN: &str = "page.setMarkdown";

/// The id of the source editor, for focus.
pub(crate) fn editor_id() -> Id {
    Id::unique("nc-source-editor")
}

/// A page open in source mode.
pub(crate) struct Source {
    page: String,
    /// The revision of the file the text was loaded from.
    rev: String,
    /// The text as loaded, to tell whether it was edited.
    loaded: String,
    text: String,
    crlf: bool,
    bom: bool,
    /// Only the first part of a page over the size limit: never saved.
    cut: bool,
    /// The number of the load that brought this text in (`NotecraftApp::source_loads`).
    load: u64,
}

impl Source {
    fn new(page: String, raw: &str, rev: String) -> Source {
        let bom = raw.starts_with(BOM);
        let raw = raw.strip_prefix(BOM).unwrap_or(raw);
        let without = raw.replace("\r\n", "");
        let crlf = raw.contains("\r\n") && !without.contains(['\r', '\n']);
        let text = if crlf { raw.replace("\r\n", "\n") } else { raw.to_owned() };
        Source { page, rev, loaded: text.clone(), text, crlf, bom, cut: false, load: 0 }
    }

    /// The text as the file is to hold it.
    fn file_text(&self) -> String {
        let text = if self.crlf { self.text.replace("\r\n", "\n").replace('\n', "\r\n") } else { self.text.clone() };
        if self.bom { format!("{BOM}{text}") } else { text }
    }

    fn dirty(&self) -> bool {
        self.text != self.loaded
    }
}

/// What the status line says of a save that failed.
fn not_saved(e: CmdError) -> CmdError {
    let stale = e.code == ErrorCode::Conflict && (e.details.contains_key("currentRev") || e.details.get("reason") == Some(&json!("changed")));
    let why = if stale {
        tr("the page changed on disk since this text was loaded. Your text is kept here; discard it to load the new version").to_owned()
    } else {
        e.message.clone()
    };
    CmdError { message: format!("{}: {why}", tr("Not saved")), ..e }
}

/// The editor keeps one id, for focus, so `egui` would keep one undo history: it is cleared when
/// the text shown is another load than the one the history was made on, so that undo never brings
/// back another page or an older file. Kept per `egui` context (a screenshot draws in its own).
fn forget_older_text(ctx: &egui::Context, load: u64) {
    let key = Id::unique("nc-source-load");
    if ctx.data(|d| d.get_temp::<u64>(key)) == Some(load) {
        return;
    }
    if let Some(mut state) = egui::text_edit::TextEditState::load(ctx, editor_id()) {
        state.clear_undoer();
        state.store(ctx, editor_id());
    }
    ctx.data_mut(|d| d.insert_temp(key, load));
}

impl NotecraftApp {
    pub(crate) fn source_dirty(&self) -> bool {
        self.source.as_ref().is_some_and(Source::dirty)
    }

    fn load_source(&mut self, page: &str) -> Result<Source, CmdError> {
        let found = self.session.run("page.get", &json!({ "page": page, "format": "source" }), &Actor::app())?;
        // `page.get` also reads the trash; a trashed page is not edited.
        if found.get("trashed").and_then(Value::as_bool) == Some(true) {
            return Err(CmdError::new(ErrorCode::NotFound, tr("There is no such page.")));
        }
        let field = |key: &str| found.get(key).and_then(Value::as_str);
        let (Some(text), Some(rev)) = (field("markdown"), field("rev")) else { return Err(CmdError::internal()) };
        let mut src = Source::new(page.to_owned(), text, rev.to_owned());
        self.source_loads += 1;
        src.load = self.source_loads;
        src.cut = found.get("truncated") == Some(&json!(true));
        Ok(src)
    }

    /// Saves an edited text through `page.setMarkdown`; on success the editor holds the file as
    /// it now is. On failure the text stays and the status line says why.
    fn save_source(&mut self) -> Result<(), CmdError> {
        let Some(src) = self.source.as_ref().filter(|s| s.dirty()) else { return Ok(()) };
        let params = json!({ "page": src.page, "text": src.file_text(), "expectedRev": src.rev });
        match self.run_command(SET_MARKDOWN, &params) {
            Ok(saved) => {
                self.saved(&saved);
                Ok(())
            }
            Err(e) => {
                let e = not_saved(e);
                self.status.clone_from(&e.message);
                Err(e)
            }
        }
    }

    /// Takes what a successful save wrote as the loaded text.
    fn saved(&mut self, result: &Value) {
        let Some(mut src) = self.source.take() else { return };
        src.loaded.clone_from(&src.text);
        if let Some(rev) = result.get("rev").and_then(Value::as_str) {
            src.rev = rev.to_owned();
        }
        // A repaired front matter gives the page its own id again: the window follows it.
        if let Some(id) = result.get("page").and_then(Value::as_str).filter(|id| *id != src.page) {
            src.page = id.to_owned();
            // Source mode is out of the way while the page is opened; its failure is in the status.
            if let Err(e) = self.open_page(id) {
                self.status = e.message;
            }
        }
        self.source = Some(src);
        // The first write of an adopted page adds to the text: show the file.
        self.refresh_source();
    }

    /// Before the window shows another page: saves what source mode holds and closes it. An error
    /// means the text is still here and nothing else may replace it.
    pub(crate) fn leave_source(&mut self) -> Result<(), CmdError> {
        self.save_source()?;
        self.source = None;
        Ok(())
    }

    /// After a command: an unedited text follows the file; an edited one stays as it is, so
    /// saving it over a newer file is a `conflict`.
    pub(crate) fn refresh_source(&mut self) {
        let Some(old) = self.source.take_if(|s| !s.dirty()) else { return };
        self.source = self.load_source(&old.page).ok();
        // The same text again (after a save): the undo history still belongs to it.
        if let Some(src) = self.source.as_mut().filter(|s| s.page == old.page && s.text == old.text) {
            src.load = old.load;
        }
    }

    /// `ui.sourceMode {page?, on?, discard?}` → `{page, on}`.
    pub(crate) fn source_mode(&mut self, params: &Value) -> CmdResult {
        let discard = params.get("discard").and_then(Value::as_bool).unwrap_or(false);
        let asked = params.get("on").and_then(Value::as_bool);
        if discard && asked == Some(true) {
            return Err(CmdError::invalid(Some("discard"), tr("discard only goes with leaving source mode")));
        }
        let shown = self.source.as_ref().map(|s| s.page.clone()).or_else(|| self.page.as_ref().map(|p| p.id.clone()));
        let page = match params.get("page").and_then(Value::as_str) {
            Some(q) => self.tree.resolve(q).ok_or_else(|| CmdError::new(ErrorCode::NotFound, tr("There is no such page.")))?,
            None => shown.ok_or_else(|| CmdError::new(ErrorCode::Disabled, tr("Open a page first.")).with_detail("reason", "no_page"))?,
        };
        let is_on = self.source.as_ref().is_some_and(|s| s.page == page);
        if discard && !is_on && self.source.is_some() {
            return Err(CmdError::invalid(Some("page"), tr("That page is not the one in source mode; nothing was discarded")));
        }
        let on = !discard && asked.unwrap_or(!is_on);
        if on {
            if !is_on {
                self.leave_source()?;
                if self.page.as_ref().is_none_or(|p| p.id != page) {
                    self.open_page(&page)?;
                }
                self.source = Some(self.load_source(&page)?);
            }
            self.view = View::Page;
            self.sidebar_narrow = false;
            self.focus_request = Some(Focus::Page);
        } else if is_on {
            if !discard {
                self.save_source()?;
            }
            self.source = None;
            self.reload_page();
            self.focus_request = Some(Focus::Page);
        }
        Ok(json!({ "page": page, "on": on }))
    }

    /// The editor area of a page in source mode.
    pub(crate) fn source_ui(&mut self, ui: &mut Ui) {
        let Some(mut src) = self.source.take() else { return };
        let m = self.metrics;
        let fixed_workspace = self.workspace.as_ref().is_some_and(|w| w.read_only);
        let read_only = fixed_workspace || src.cut;
        let title = self.page.as_ref().filter(|p| p.id == src.page).map(|p| p.title.clone()).unwrap_or_default();
        let save_key = keymap::take(ui, Place::Source) == Some(Does::Save);
        ui.heading(&title);
        let (mut back, mut save, mut discard) = (false, save_key, false);
        let mut back_id = None;
        ui.horizontal(|ui| {
            let b = ui.button(tr("Show blocks"));
            back = b.clicked();
            back_id = Some(b.id);
            save |= ui.add_enabled(src.dirty() && !read_only, egui::Button::new(tr("Save"))).clicked();
            discard = ui.add_enabled(src.dirty(), egui::Button::new(tr("Discard changes"))).clicked();
        });
        ui.label(tr("Markdown source"));
        if fixed_workspace {
            ui.label(tr("The workspace is read-only."));
        }
        if src.cut {
            ui.label(tr(PAGE_CUT));
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            forget_older_text(ui.ctx(), src.load);
            let font = egui::FontId::monospace(m.mono_size);
            let rows = (ui.available_height() / ui.fonts_mut(|f| f.row_height(&font))).max(1.0) as usize;
            let mut fixed = src.text.as_str();
            let buffer: &mut dyn egui::TextBuffer = if read_only { &mut fixed } else { &mut src.text };
            let edit = egui::TextEdit::multiline(buffer).id(editor_id()).font(font).desired_width(f32::INFINITY).desired_rows(rows);
            let resp = ui.add(edit);
            let name = format!("{}: {title}", tr("Markdown source"));
            ui.ctx().accesskit_node_builder(resp.id, |n| {
                n.set_label(name);
                if read_only {
                    n.set_read_only();
                }
            });
            // Escape leaves the text for the way back, so the keyboard is never trapped.
            if resp.lost_focus()
                && ui.input(|i| i.key_pressed(Key::Escape))
                && let Some(id) = back_id
            {
                ui.memory_mut(|m| m.request_focus(id));
            }
        });
        self.source = Some(src);
        if back {
            let _ = self.run_command(UI_SOURCE_MODE, &json!({ "on": false }));
        } else if discard {
            let _ = self.run_command(UI_SOURCE_MODE, &json!({ "discard": true }));
        } else if save {
            let _ = self.save_source();
        }
    }
}
