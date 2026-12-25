//! Copying and pasting blocks, and choosing several of them (US-L1-23, SPEC §5.1.4). The blocks go
//! through `block.copy` and `block.paste`; the system's clipboard is the window's.

use egui::{Color32, Event, EventFilter, Id, Key, Modifiers, Rect, Stroke, StrokeKind, Ui, pos2};
use notecraft_engine::Actor;
use notecraft_md::{BlockKind, Document, HTML_MARK, Marks, Piece, from_html, read_media, to_html, write};
use serde_json::{Value, json};

use crate::app::{NotecraftApp, tr};
use crate::editor::{Block, BlockType};
use crate::reorder::Row;

/// The clipboard of the system beyond plain text, which egui does not give.
pub trait RichClipboard {
    fn html(&mut self) -> Option<String>;
    fn text(&mut self) -> Option<String>;
    /// Puts `html` there, with `text` for the programs that take no HTML. Whether it did.
    fn put(&mut self, html: &str, text: &str) -> bool;
}

/// HTML over this many bytes is left for the plain text beside it.
const HTML_MAX: usize = 4 << 20;

/// Blocks chosen as a whole: all from one to the other, by id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picked {
    anchor: String,
    head: String,
}

/// The place after block `i` and what it holds.
fn subtree_end(blocks: &[Block], i: usize) -> usize {
    let depth = blocks.get(i).map_or(0, |b| b.depth);
    i + 1 + blocks.iter().skip(i + 1).take_while(|b| b.depth > depth).count()
}

/// Whether `markdown` is the text of one paragraph, to go in at a caret.
fn is_inline(markdown: &str) -> bool {
    let read = Document::parse_fragment(markdown);
    read.len() == 1 && read.kind(0) == Some(BlockKind::Paragraph) && read_media(markdown).is_none()
}

impl NotecraftApp {
    /// Gives the window the system's clipboard, for HTML.
    pub fn set_clipboard(&mut self, clipboard: Box<dyn RichClipboard>) {
        self.clipboard = Some(clipboard);
    }

    /// Puts Markdown on the clipboard, with its HTML where the system takes one.
    pub(crate) fn put_on_clipboard(&mut self, ctx: &egui::Context, markdown: String) {
        let done = self.clipboard.as_mut().is_some_and(|c| c.put(&to_html(&markdown), &markdown));
        if !done {
            ctx.copy_text(markdown);
        }
    }

    /// The Markdown of the clipboard's HTML; none when there is none, or it is the app's own copy,
    /// whose text says more.
    fn html_as_markdown(&mut self) -> Option<String> {
        let html = self.clipboard.as_mut()?.html().filter(|h| h.len() <= HTML_MAX && !h.contains(HTML_MARK))?;
        let markdown =
            from_html(&html, &|a| matches!(notecraft_engine::address(a), notecraft_engine::Address::Never | notecraft_engine::Address::Invalid));
        (!markdown.trim().is_empty()).then_some(markdown)
    }

    /// The text of the clipboard without its format.
    pub(crate) fn paste_plain(&mut self, n: usize) {
        match self.clipboard.as_mut().and_then(|c| c.text()).filter(|t| !t.is_empty()) {
            Some(text) => self.paste(n, &text, true),
            None => self.status = tr("There is no text to paste.").to_owned(),
        }
    }

    /// Pastes at the caret of block `n`, or on the empty line under the page: a paragraph's text goes
    /// in at the caret, anything else as blocks. `plain`: as it is, not as Markdown.
    pub(crate) fn paste(&mut self, n: usize, text: &str, plain: bool) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let kind = self.blocks().and_then(|(_, b)| b.get(n)).map(|b| b.kind);
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        let virtual_line = n >= count;
        match kind {
            // Code takes the text as it is, line breaks too; a cell is one line.
            Some(BlockType::Code) => {
                self.type_in(false, &text, false);
                return;
            }
            Some(BlockType::Table) => {
                self.type_in(false, &text.trim().replace('\n', " "), false);
                return;
            }
            _ => {}
        }
        let html = if plain { None } else { self.html_as_markdown() };
        let from_html = html.is_some();
        let given = html.unwrap_or(text);
        let line = given.trim_end_matches('\n');
        if line.trim().is_empty() {
            return;
        }
        let empty = virtual_line || self.view_at(n).is_some_and(|v| v.is_empty());
        let whole = self.textless(n);
        // One line typed into a text stays in it, whatever it would be alone.
        if !whole && !line.contains('\n') && (plain || is_inline(line) || !(empty || from_html)) {
            let literal = || write(&[Piece { text: line.to_owned(), marks: Marks::NONE, link: None }]);
            let words = if plain { literal().unwrap_or_else(|_| line.to_owned()) } else { line.to_owned() };
            self.type_in(virtual_line, &words, false);
            return;
        }
        let mut commands: Vec<(String, Value)> = Vec::new();
        let caret = self.seen_caret().filter(|c| c.0 == n && !virtual_line && !whole);
        let len = self.view_at(n).map_or(0, |v| v.len());
        let mut gone = false;
        if let Some((_, from, to)) = caret {
            let paragraph = kind == Some(BlockType::Paragraph);
            if from < to {
                commands.push(("text.delete".to_owned(), json!({ "direction": "backward" })));
            }
            let (before, after) = (from > 0, to < len);
            if after && (before || paragraph) {
                commands.push(("text.splitBlock".to_owned(), json!({})));
            }
            // Nothing is left of the paragraph before what is pasted.
            gone = paragraph && !before;
        }
        self.paste_blocks(if virtual_line { None } else { Some(n) }, commands, line, plain, gone);
    }

    /// Runs `before`, then pastes blocks after block `n` (else at the end of the page) and, when
    /// `gone`, deletes block `n`: one undo step.
    fn paste_blocks(&mut self, n: Option<usize>, before: Vec<(String, Value)>, given: &str, plain: bool, gone: bool) {
        let Some(page) = self.page.as_ref().map(|p| p.id.clone()) else { return };
        let after = n.and_then(|n| self.block_id(n));
        let mut params = json!({ "page": page });
        if let Some(o) = params.as_object_mut() {
            o.insert(if plain { "text" } else { "markdown" }.to_owned(), json!(given));
            if let Some(id) = &after {
                o.insert("after".to_owned(), json!(id));
            }
        }
        let mut commands = before;
        commands.push(("block.paste".to_owned(), params));
        if let Some(id) = after.filter(|_| gone) {
            commands.push(("block.delete".to_owned(), json!({ "page": page, "block": id })));
        }
        let done = self.session.batch(&commands, &Actor::app());
        self.reload_page();
        self.refresh_source();
        self.sync_cells();
        self.editor.picked = None;
        match done {
            Ok(results) => {
                self.status.clear();
                let last = results.iter().find_map(|r| r.get("blocks").and_then(Value::as_array)).and_then(|b| b.last()).and_then(Value::as_str);
                if let Some(n) = last.and_then(|id| self.blocks().and_then(|(_, b)| b.iter().position(|x| x.id == id))) {
                    self.select_end(n);
                    self.editor.focused = Some(n);
                    self.editor.refocus = Some(n);
                }
            }
            Err(e) => self.status = e.message,
        }
    }

    // ---- several blocks ----

    /// The blocks chosen, those they hold included: the first, and the one after the last.
    pub(crate) fn picked_range(&self) -> Option<(usize, usize)> {
        let picked = self.editor.picked.as_ref()?;
        let (_, blocks) = self.blocks()?;
        let at = |id: &str| blocks.iter().position(|b| b.id == id);
        let (a, b) = (at(&picked.anchor)?, at(&picked.head)?);
        let (first, last) = (a.min(b), a.max(b));
        Some((first, (first..=last).map(|i| subtree_end(blocks, i)).max()?))
    }

    /// The chosen blocks that no other chosen one holds, by id.
    fn picked_tops(&self) -> Vec<(usize, String)> {
        let Some(((first, end), (_, blocks))) = self.picked_range().zip(self.blocks()) else { return Vec::new() };
        let mut out = Vec::new();
        let mut at = first;
        while at < end {
            let Some(b) = blocks.get(at) else { break };
            out.push((at, b.id.clone()));
            at = subtree_end(blocks, at);
        }
        out
    }

    /// Chooses the blocks from the one chosen first, else the caret's, to block `n`.
    pub(crate) fn pick_to(&mut self, n: usize) -> bool {
        let anchor = self.editor.picked.as_ref().map(|p| p.anchor.clone()).or_else(|| self.caret().and_then(|c| self.block_id(c.0)));
        let Some((anchor, head)) = anchor.zip(self.block_id(n)) else { return false };
        self.editor.close_panels();
        self.editor.picked = Some(Picked { anchor, head });
        self.say_picked();
        true
    }

    fn say_picked(&mut self) {
        let count = self.picked_tops().len();
        let said = match count {
            0 => return,
            1 => tr("1 block selected").to_owned(),
            _ => format!("{count} {}", tr("blocks selected")),
        };
        // The one the arrows came to: the focus stays on the page.
        let head = self.editor.picked.as_ref().map(|p| p.head.clone());
        let at = head.and_then(|h| self.blocks()?.1.iter().position(|b| b.id == h));
        self.status = match at.and_then(|n| self.block_said(n)) {
            Some(block) => format!("{said}. {block}"),
            None => said,
        };
    }

    /// The keys of the page itself, out of any text (after Escape): the arrows choose blocks, and
    /// what is chosen is moved, copied, cut and deleted. `Some`: the block to go into.
    pub(crate) fn picked_keys(&mut self, ui: &mut Ui, page_region: Id) -> Option<usize> {
        let chosen = self.picked_range().is_some();
        if !chosen {
            self.editor.picked = None;
        }
        let filter = EventFilter { vertical_arrows: true, escape: chosen, ..EventFilter::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(page_region, filter));
        let events = ui.input_mut(|i| {
            let ours = |e: &Event| match e {
                Event::Key { key: Key::ArrowUp | Key::ArrowDown, pressed: true, modifiers, .. } => !modifiers.alt,
                Event::Key { key: Key::Escape | Key::Delete | Key::Backspace, pressed: true, .. } | Event::Copy | Event::Cut | Event::Paste(_) => {
                    chosen
                }
                _ => false,
            };
            let taken: Vec<Event> = i.events.iter().filter(|e| ours(e)).cloned().collect();
            i.events.retain(|e| !ours(e));
            taken
        });
        for event in events {
            match event {
                Event::Key { key: Key::Escape, .. } => {
                    self.editor.picked = None;
                    self.status = tr("No block selected").to_owned();
                }
                Event::Key { key: key @ (Key::ArrowUp | Key::ArrowDown), modifiers, .. } => {
                    let down = key == Key::ArrowDown;
                    if let Some(way) = self.move_chord(craft_keymap::egui::platform(ui.ctx()), key, modifiers) {
                        self.move_picked(way > 0);
                    } else if !modifiers.command {
                        self.pick_next(down, modifiers.shift);
                    }
                }
                Event::Key { .. } => return self.delete_picked(),
                Event::Copy => self.copy_picked(ui.ctx()),
                Event::Cut => {
                    self.copy_picked(ui.ctx());
                    return self.delete_picked();
                }
                Event::Paste(text) => {
                    let last = self.picked_tops().last().map(|t| t.0);
                    let given = self.html_as_markdown().unwrap_or(text);
                    if !given.trim().is_empty() {
                        self.paste_blocks(last, Vec::new(), given.trim_end_matches(['\r', '\n']), false, false);
                    }
                    return self.editor.refocus.take();
                }
                _ => {}
            }
            ui.ctx().request_repaint();
        }
        None
    }

    /// The arrows: the caret's block first, then the next one; with Shift the others stay chosen.
    fn pick_next(&mut self, down: bool, extend: bool) {
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        let head = self.editor.picked.as_ref().and_then(|p| self.blocks()?.1.iter().position(|b| b.id == p.head));
        let to = match head {
            None => self.caret().map(|c| c.0).filter(|n| !self.hidden(*n)).or_else(|| (0..count).find(|n| !self.hidden(*n))),
            Some(at) if down => (at + 1..count).find(|n| !self.hidden(*n)).or(Some(at)),
            Some(at) => (0..at).rev().find(|n| !self.hidden(*n)).or(Some(at)),
        };
        let Some(id) = to.and_then(|n| self.block_id(n)) else { return };
        let anchor = self.editor.picked.take().map(|p| p.anchor).filter(|_| extend).unwrap_or_else(|| id.clone());
        self.editor.picked = Some(Picked { anchor, head: id });
        self.editor.picked_moved = true;
        self.say_picked();
    }

    fn copy_picked(&mut self, ctx: &egui::Context) {
        let ids: Vec<String> = self.picked_tops().into_iter().map(|t| t.1).collect();
        self.copy_blocks(ctx, &ids);
    }

    /// Copies whole blocks; whether it could.
    pub(crate) fn copy_blocks(&mut self, ctx: &egui::Context, ids: &[String]) -> bool {
        let Some(page) = self.page.as_ref().map(|p| p.id.clone()) else { return false };
        let Ok(r) = self.run_command("block.copy", &json!({ "page": page, "blocks": ids })) else { return false };
        let Some(markdown) = r.get("markdown").and_then(Value::as_str) else { return false };
        self.put_on_clipboard(ctx, markdown.to_owned());
        self.status = match ids.len() {
            1 => tr("Block copied").to_owned(),
            n => format!("{n} {}", tr("blocks copied")),
        };
        true
    }

    /// Deletes what is chosen, as one undo step: the text to go on in.
    fn delete_picked(&mut self) -> Option<usize> {
        let page = self.page.as_ref()?.id.clone();
        let tops = self.picked_tops();
        let first = tops.first()?.0;
        let commands: Vec<(String, Value)> = tops.iter().map(|(_, id)| ("block.delete".to_owned(), json!({ "page": page, "block": id }))).collect();
        let done = self.session.batch(&commands, &Actor::app());
        self.reload_page();
        self.refresh_source();
        if let Err(e) = done {
            self.status = e.message;
            return None;
        }
        self.editor.picked = None;
        self.status = match tops.len() {
            1 => tr("Block deleted").to_owned(),
            n => format!("{n} {}", tr("blocks deleted")),
        };
        self.go_to_text(first, true);
        self.editor.focused
    }

    /// Moves what is chosen one place among its siblings: the neighbour goes to its other side.
    fn move_picked(&mut self, down: bool) {
        let tops = self.picked_tops();
        let Some((page, blocks)) = self.blocks().map(|(p, b)| (p.to_owned(), b.to_vec())) else { return };
        let (Some((first, _)), Some((last, last_id))) = (tops.first(), tops.last()) else { return };
        let depth = blocks.get(*first).map_or(0, |b| b.depth);
        let parent = blocks.get(..*first).and_then(|b| b.iter().rev().find(|b| b.depth < depth)).map(|b| b.id.clone());
        if tops.iter().any(|t| blocks.get(t.0).is_none_or(|b| b.depth != depth)) {
            self.status = tr("Blocks of different levels cannot be moved together.").to_owned();
            return;
        }
        let before = |at: usize| {
            (0..at).rev().take_while(|i| blocks.get(*i).is_some_and(|b| b.depth >= depth)).find(|i| blocks.get(*i).is_some_and(|b| b.depth == depth))
        };
        let previous = before(*first);
        let next = Some(subtree_end(&blocks, *last)).filter(|i| blocks.get(*i).is_some_and(|b| b.depth == depth));
        let id = |i: Option<usize>| i.and_then(|i| blocks.get(i)).map(|b| b.id.clone());
        let (moved, after) = if down { (id(next), id(previous)) } else { (id(previous), Some(last_id.clone())) };
        let Some(moved) = moved else {
            let edge = if down { "The blocks are already last at their level." } else { "The blocks are already first at their level." };
            self.status = tr(edge).to_owned();
            return;
        };
        let mut params = json!({ "page": page, "block": moved, "after": after });
        if let (None, Some(parent), Some(o)) = (&after, parent, params.as_object_mut()) {
            o.insert("parent".to_owned(), json!(parent));
        }
        if self.run_command("block.move", &params).is_ok() {
            self.status = tr(if down { "Blocks moved down" } else { "Blocks moved up" }).to_owned();
            self.editor.picked_moved = true;
        }
    }

    /// Paints what is chosen over the page.
    pub(crate) fn paint_picked(&mut self, ui: &Ui, rows: &[Row]) {
        use craft_theme::ColorToken as C;
        let Some((first, end)) = self.picked_range() else { return };
        let mut covered: Option<Rect> = None;
        for row in rows.iter().filter(|r| (first..end).contains(&r.n)) {
            let rect = Rect::from_min_max(pos2(row.left + self.metrics.indent, row.top), pos2(row.right, row.bottom));
            covered = Some(covered.map_or(rect, |c| c.union(rect)));
        }
        let Some(rect) = covered else { return };
        let line = self.colour(C::LineFocus, ui.visuals().selection.stroke.color);
        ui.painter().rect_filled(rect, self.metrics.radius, line.gamma_multiply(0.12));
        ui.painter().rect_stroke(rect, self.metrics.radius, Stroke::new(self.metrics.focus_width, line), StrokeKind::Inside);
        debug_assert_ne!(line, Color32::TRANSPARENT);
        if std::mem::take(&mut self.editor.picked_moved) {
            // The end that moved comes into sight.
            let head = self.editor.picked.as_ref().and_then(|p| self.blocks()?.1.iter().position(|b| b.id == p.head));
            if let Some(row) = head.and_then(|n| rows.iter().find(|r| r.n == n)) {
                ui.scroll_to_rect(Rect::from_min_max(pos2(row.left, row.top), pos2(row.right, row.bottom)), None);
            }
        }
    }

    /// Whether `mods` with a click choose blocks up to the one clicked.
    pub(crate) fn picks(&self, n: usize, mods: Modifiers) -> bool {
        mods.shift && (self.editor.picked.is_some() || self.caret().is_some_and(|c| c.0 != n))
    }
}
