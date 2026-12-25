//! Images and files in the window (US-L1-06, SPEC §5.1.8): their blocks, and what puts one in a
//! page: a pasted image, a dropped file, a file chosen in the system's dialog. Every one of them
//! goes in with `attachment.add`.

use std::path::{Path, PathBuf};

use egui::accesskit::Role;
use egui::{ColorImage, FontId, Key, Modifiers, Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use notecraft_engine::{Actor, CmdError, CmdResult, ErrorCode};
use serde_json::{Value, json};

use crate::app::{NotecraftApp, tr};
use crate::b64;
use crate::editor::{Block, BlockType, Frame, Pointer, block_widget, indent};
use crate::pictures::Shot;
use crate::reorder::Row;

/// What the system's file dialog is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Image,
    File,
    /// The folder of a workspace to open.
    OpenFolder,
    /// A folder to make a workspace in.
    NewFolder,
    /// A folder to put the sample workspace in.
    SampleFolder,
}

/// Opens a file with the program the system has for it; an error says why it cannot.
pub type Opener = Box<dyn FnMut(&Path) -> Result<(), String>>;

/// Where what is chosen goes.
enum Target {
    /// The page, and the block it goes after.
    Page(String, Option<String>),
    Folder(Pick),
}

/// What the desktop does for the window with files. Without it (the web, a test) nothing is offered.
#[derive(Default)]
pub(crate) struct FileHelp {
    /// Whether a dialog can be shown.
    pub(crate) dialogs: bool,
    pub(crate) opener: Option<Opener>,
    /// The dialog asked for and not shown yet.
    asked: Option<Pick>,
    /// What the answer is for.
    target: Option<Target>,
}

/// The question before a file that may be a program opens.
#[derive(Debug)]
pub(crate) struct OpenAsk {
    pub(crate) block: String,
    path: String,
    new: bool,
}

/// Files that hold a document or a medium, which the system opens without running them.
const PLAIN: [&str; 36] = [
    "avif", "bmp", "csv", "doc", "docx", "epub", "flac", "gif", "heic", "ics", "jpeg", "jpg", "json", "key", "m4a", "md", "mov", "mp3", "mp4",
    "numbers", "odp", "ods", "odt", "ogg", "pages", "pdf", "png", "ppt", "pptx", "rtf", "tif", "tiff", "txt", "wav", "webm", "webp",
];

/// The height a loading image takes until its size is known, and that of a panel, in rows.
const PANEL_ROWS: f32 = 3.0;

/// A size in words: `12 KB`, `3.4 MB`.
fn size_said(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["bytes", "KB", "MB", "GB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1000.0 && unit + 1 < UNITS.len() {
        size /= 1000.0;
        unit += 1;
    }
    let name = tr(UNITS.get(unit).copied().unwrap_or("bytes"));
    if unit == 0 || size >= 10.0 { format!("{size:.0} {name}") } else { format!("{size:.1} {name}") }
}

impl NotecraftApp {
    /// Lets the window open files with the system's programs, and show its file dialogs when
    /// `dialogs`; see [`take_pick`](Self::take_pick).
    pub fn set_file_help(&mut self, dialogs: bool, opener: Opener) {
        self.file_help.dialogs = dialogs;
        self.file_help.opener = Some(opener);
    }

    /// The file dialog the window asks for since the last call; its answer goes to
    /// [`picked`](Self::picked).
    pub fn take_pick(&mut self) -> Option<Pick> {
        self.file_help.asked.take()
    }

    /// The answer of the file dialog: the files chosen, none when it was closed, or why there was
    /// no dialog.
    pub fn picked(&mut self, answer: Result<Vec<PathBuf>, String>) {
        let Some(target) = self.file_help.target.take() else { return };
        let paths = match answer {
            Ok(paths) => paths,
            Err(why) => {
                self.status = format!("{}: {why}", tr("The file dialog could not be shown"));
                return;
            }
        };
        let (page, after) = match target {
            Target::Page(page, after) => (page, after),
            Target::Folder(pick) => {
                if let Some(folder) = paths.first() {
                    self.folder_picked(pick, folder);
                }
                return;
            }
        };
        if self.page.as_ref().map(|p| &p.id) != Some(&page) {
            self.status = tr("Another page was opened: nothing was added.").to_owned();
            return;
        }
        let files = paths.iter().map(|p| json!({ "path": p.to_string_lossy() })).collect();
        self.add_files(after, files);
    }

    /// Asks for a file to add after block `n`, or at the end of the page.
    pub(crate) fn ask_for_file(&mut self, pick: Pick, n: Option<usize>) -> bool {
        if !self.file_help.dialogs || !self.can_edit() {
            return false;
        }
        let Some(page) = self.page.as_ref().map(|p| p.id.clone()) else { return false };
        self.file_help.target = Some(Target::Page(page, n.and_then(|n| self.block_id(n))));
        self.file_help.asked = Some(pick);
        true
    }

    /// Asks for the folder of a workspace.
    pub(crate) fn ask_for_folder(&mut self, pick: Pick) -> CmdResult {
        if !self.file_help.dialogs {
            self.status =
                tr("Choosing a folder from the window is not available yet. Use `notecraft run workspace.open` or `workspace.create`.").to_owned();
            return Err(CmdError::new(ErrorCode::Unsupported, self.status.clone()).with_detail("reason", "not_available_yet"));
        }
        self.file_help.target = Some(Target::Folder(pick));
        self.file_help.asked = Some(pick);
        Ok(json!({ "open": true }))
    }

    /// Adds files (`path`, or `data` and `name`) one after the other, the first after the block
    /// `after`, else at the end of the page; the last one takes the focus.
    fn add_files(&mut self, after: Option<String>, files: Vec<Value>) {
        let Some(page) = self.page.as_ref().map(|p| p.id.clone()) else { return };
        // An empty paragraph gives its place to the first file.
        let empty = after.clone().filter(|id| {
            self.blocks().is_some_and(|(_, b)| {
                let at = b.iter().position(|x| x.id == *id);
                let next = at.and_then(|at| b.get(at + 1)).map_or(0, |x| x.depth);
                at.and_then(|at| b.get(at)).is_some_and(|x| x.kind == BlockType::Paragraph && x.text.is_empty() && next <= x.depth)
            })
        });
        let (mut last, mut said) = (after, Vec::new());
        let count = files.len();
        for (i, mut file) in files.into_iter().enumerate() {
            if let Some(o) = file.as_object_mut() {
                o.insert("page".to_owned(), json!(page));
                if let Some(id) = &last {
                    o.insert("after".to_owned(), json!(id));
                }
            }
            let done = match empty.as_ref().filter(|_| i == 0) {
                Some(id) => {
                    let commands = [("attachment.add".to_owned(), file), ("block.delete".to_owned(), json!({ "page": page, "block": id }))];
                    let done = self.session.batch(&commands, &Actor::app()).map(|mut r| if r.is_empty() { Value::Null } else { r.swap_remove(0) });
                    self.reload_page();
                    self.refresh_source();
                    done
                }
                None => self.run_command("attachment.add", &file),
            };
            match done {
                Ok(r) => {
                    last = r.get("block").and_then(Value::as_str).map(str::to_owned);
                    let notices = r.get("notices").and_then(Value::as_array).into_iter().flatten();
                    said.extend(notices.filter_map(|n| n.get("message").and_then(Value::as_str)).map(str::to_owned));
                }
                Err(e) => {
                    said.push(e.message);
                    break;
                }
            }
        }
        let n = last.and_then(|id| self.blocks().and_then(|(_, b)| b.iter().position(|x| x.id == id)));
        if let Some(n) = n.filter(|n| self.textless(*n)) {
            self.select_end(n);
            self.editor.focused = Some(n);
            self.editor.refocus = Some(n);
        }
        self.status = if !said.is_empty() {
            said.join(" ")
        } else if count == 1 {
            tr("Added to the page.").to_owned()
        } else {
            format!("{count} {}", tr("files added to the page."))
        };
    }

    /// The image pasted from the clipboard goes after block `n`.
    pub(crate) fn paste_image(&mut self, n: usize, image: &ColorImage) {
        let (w, h) = (image.width() as u32, image.height() as u32);
        let samples: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
        let mut png = Vec::new();
        if craft_png::write_8bit(&mut png, w, h, craft_png::Layout::Rgba, &samples).is_err() {
            self.status = tr("The image of the clipboard cannot be read.").to_owned();
            return;
        }
        let file = json!({ "data": b64::encode(&png), "name": format!("{}.png", tr("Pasted image")), "kind": "image" });
        self.add_files(self.block_id(n), vec![file]);
    }

    /// Files dropped on the window go into the open page, after the block they were dropped on.
    pub(crate) fn drop_files(&mut self, ui: &Ui, rows: &[Row]) {
        let dropped = ui.input_mut(|i| std::mem::take(&mut i.raw.dropped_files));
        if dropped.is_empty() || self.preview {
            return;
        }
        let at = ui.input(|i| i.pointer.latest_pos());
        // Between two blocks: the one above.
        let row = at.and_then(|p| rows.iter().rev().find(|r| r.top <= p.y)).or(if at.is_none() { rows.last() } else { rows.first() });
        let after = row.and_then(|r| self.block_id(r.n));
        let files = dropped
            .iter()
            // In a browser a dropped file has a name and no path.
            .filter(|f| f.path().is_absolute())
            .map(|f| json!({ "path": f.path().to_string_lossy() }))
            .collect::<Vec<_>>();
        if files.is_empty() {
            self.status = tr("Dropping files is not available here yet.").to_owned();
        } else {
            self.add_files(after, files);
        }
        ui.ctx().request_repaint();
    }

    /// Opens the file of block `n` with the system; one that may be a program is asked about first.
    pub(crate) fn open_attachment(&mut self, n: usize) {
        let Some((block, path)) = self.blocks().and_then(|(_, b)| b.get(n)).and_then(|b| Some((b.id.clone(), b.path.clone()?))) else { return };
        let plain = path.rsplit_once('.').is_some_and(|(_, e)| PLAIN.iter().any(|p| e.eq_ignore_ascii_case(p)));
        if plain {
            self.open_with_system(&path);
        } else {
            self.editor.close_panels();
            self.editor.open_ask = Some(OpenAsk { block, path, new: true });
        }
    }

    fn open_with_system(&mut self, path: &str) {
        let Some(root) = self.session.workspace_dir().and_then(|d| d.canonicalize().ok()) else { return };
        let Some(opener) = self.file_help.opener.as_mut() else {
            self.status = tr("Files cannot be opened from here.").to_owned();
            return;
        };
        self.status = match root.join(path).canonicalize() {
            // A link that leads out of the workspace is not followed.
            Ok(real) if real.starts_with(&root) && real.is_file() => match opener(&real) {
                Ok(()) => tr("Opened with the program of the system.").to_owned(),
                Err(why) => format!("{}: {why}", tr("The file could not be opened")),
            },
            _ => format!("{}: {path}", tr("File not found")),
        };
    }

    /// The question before a file that may be a program, under its block.
    pub(crate) fn open_ask_ui(&mut self, ui: &mut Ui, n: usize) {
        let here = self.block_id(n);
        let Some(mut ask) = self.editor.open_ask.take_if(|a| Some(&a.block) == here.as_ref()) else { return };
        if !ask.new && ui.memory(|m| m.focused()).is_some_and(|f| f == crate::shell::page_id() || self.is_block_widget(f)) {
            return;
        }
        let mut cancel = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let said = ui.label(tr("This file may be a program. Open it anyway?"));
        ui.ctx().accesskit_node_builder(said.id, |n| n.set_live(egui::accesskit::Live::Polite));
        let mut open = false;
        ui.horizontal_wrapped(|ui| {
            let resp = ui.button(tr("Cancel"));
            if ask.new {
                resp.request_focus();
                resp.scroll_to_me(None);
            }
            cancel |= resp.clicked();
            open = ui.button(tr("Open file")).clicked();
        });
        if open {
            self.open_with_system(&ask.path);
        }
        if open || cancel {
            self.editor.refocus = Some(n);
            ui.ctx().request_repaint();
        } else {
            ask.new = false;
            self.editor.open_ask = Some(ask);
        }
    }

    /// The row of an image or a file.
    pub(crate) fn media_row(&mut self, ui: &mut Ui, f: &mut Frame, n: usize, b: &Block) {
        use craft_theme::ColorToken as C;
        let m = self.metrics;
        let left = f.gutter + indent(self, Some(b));
        let room = (f.wrap - indent(self, Some(b))).max(m.indent);
        let text_colour = self.colour(C::TextNormal, ui.visuals().text_color());
        let muted = self.colour(C::TextMuted, text_colour);
        let name = if b.text.is_empty() { b.path.as_deref().and_then(|p| p.rsplit('/').next()).unwrap_or("") } else { b.text.as_str() };
        let image = b.kind == BlockType::Image;
        let shot = match &b.path {
            Some(path) if image => Some(self.pictures.shot(ui.ctx(), &self.session, path)),
            _ => None,
        };
        // What a panel says in place of the image, or beside the name of a file.
        let state = if image { None } else { b.path.as_deref().map(|p| self.session.file_state(p)) };
        let path = b.path.clone().unwrap_or_default();
        let missing = || format!("{}: {path}", tr("File not found"));
        let said = match (&shot, state) {
            (Some(Shot::Ready { .. }), _) => None,
            (Some(Shot::Loading), _) => Some(tr("Loading the image…").to_owned()),
            (Some(Shot::Unreadable(why)), _) => Some(format!("{}: {}", tr("This image can't be displayed"), tr(why))),
            (Some(Shot::Missing), _) | (None, Some(Ok(None))) | (None, None) => Some(missing()),
            (None, Some(Ok(Some((size, _))))) => Some(size_said(size)),
            (None, Some(Err(e))) => Some(e.message),
        };
        if matches!(shot, Some(Shot::Missing)) {
            // The file may come with the next pull: it is looked for again.
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(2));
        }
        let lay = |ui: &Ui, text: String, size: f32, colour| ui.painter().layout(text, FontId::proportional(size), colour, room - 2.0 * m.gap);
        let caption = (!b.info.is_empty()).then(|| lay(ui, b.info.clone(), m.caption_size, muted));
        let lines: Vec<_> = match &said {
            Some(said) => [(name.to_owned(), text_colour), (said.clone(), muted)].map(|(t, c)| lay(ui, t, m.body_size, c)).into_iter().collect(),
            None => Vec::new(),
        };
        let shown = match &shot {
            Some(Shot::Ready { size, .. }) => *size * (room / size.x.max(1.0)).min(1.0),
            Some(Shot::Loading) => vec2(room, m.row_height * PANEL_ROWS),
            _ => vec2(room, lines.iter().map(|g| g.size().y).sum::<f32>() + 2.0 * m.gap),
        };
        let height = shown.y.max(m.row_height) + m.gap + caption.as_ref().map_or(0.0, |c| c.size().y + m.gap);
        let (_, row) = ui.allocate_space(vec2(ui.available_width(), height));
        self.remember_height(ui, b, f.wrap, height);
        let rect = Rect::from_min_max(pos2((row.min.x + left).min(row.max.x), row.min.y), row.max);
        f.rows.push(Row { n, top: row.min.y, bottom: row.max.y, left: row.min.x, right: row.max.x });
        let id = block_widget(&f.page, n);
        let mut sense = if f.editable { Sense::CLICK } else { Sense::hover() };
        if f.roving == Some(n) && !self.editor.left {
            sense |= Sense::FOCUSABLE;
        }
        let resp = ui.interact(rect, id, sense);
        let told = match &said {
            Some(said) => format!("{name}. {said}"),
            None if name.is_empty() => tr("Image without a description").to_owned(),
            None => name.to_owned(),
        };
        resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, &told));
        let keys = if f.editable { self.whole_keys() } else { tr("Read-only text") };
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_role(if image { Role::Image } else { Role::Group });
            node.set_label(told.as_str());
            node.set_description(if b.info.is_empty() { keys.to_owned() } else { format!("{}. {keys}", b.info) });
            node.set_read_only();
        });
        self.paint_frames(ui, row.with_min_x(row.min.x + f.gutter), Some(b));
        if f.focus == Some(n) {
            ui.memory_mut(|mem| mem.request_focus(id));
        }
        let focused = ui.memory(|mem| mem.has_focus(id));
        if focused {
            let filter = egui::EventFilter { tab: false, horizontal_arrows: true, vertical_arrows: true, escape: true };
            ui.memory_mut(|mem| mem.set_focus_lock_filter(id, filter));
        }
        if resp.clicked() {
            f.pointed = Some((n, Pointer::Click(None, false)));
        }
        let area = Rect::from_min_size(rect.min + vec2(m.gap, m.gap / 2.0), shown);
        if let Some(Shot::Ready { texture, .. }) = &shot {
            ui.painter().image(texture.id(), area, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
        } else {
            let panel = Rect::from_min_max(rect.min, pos2(rect.max.x, area.max.y.max(rect.min.y + m.row_height)));
            ui.painter().rect_filled(panel, m.radius, self.colour(C::SurfaceSunken, ui.visuals().extreme_bg_color));
            let mut at = area.min + vec2(m.gap, m.gap);
            for line in lines {
                let next = line.size().y;
                ui.painter().galley(at, line, text_colour);
                at.y += next;
            }
        }
        if let Some(caption) = caption {
            ui.painter().galley(pos2(area.min.x, area.max.y + m.gap / 2.0), caption, muted);
        }
        if focused {
            let line = self.colour(C::LineFocus, ui.visuals().selection.stroke.color);
            ui.painter().rect_stroke(rect, m.radius, Stroke::new(m.focus_width, line), StrokeKind::Inside);
            if f.caret != self.editor.seen {
                ui.scroll_to_rect(rect, None);
            }
        }
        if self.drag_handle(ui, id, b, row, focused) {
            f.handled = Some(n);
        }
        self.panels(ui, n);
    }
}
