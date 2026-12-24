//! The block editor (US-L1-03, SPEC §5.1.4): each block of the open page is its own widget. Keys
//! and clicks only ever run commands (`select.set`, `text.*`, `block.*`); the caret drawn is the
//! session's selection, read back after every command (rule 14).

use egui::accesskit::{Role, Toggled};
use egui::text::CCursor;
use egui::{
    Event, EventFilter, FontFamily, FontId, Galley, Id, ImeEvent, Key, Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};
use notecraft_engine::{Actor, cluster_end, cluster_start};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;

use crate::app::{Body, NotecraftApp, tr};
use crate::conflicts::Conflicted;

/// What a block of the open page is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockType {
    Paragraph,
    Heading(u8),
    Bulleted,
    Numbered,
    /// Ticked or not.
    Todo(bool),
    /// Kept as it is written; shown as source and never changed.
    Raw,
}

#[derive(Debug, Clone)]
pub(crate) struct Block {
    pub id: String,
    pub kind: BlockType,
    pub text: String,
    /// How many list items the block is nested under.
    pub depth: usize,
    /// The number shown before a numbered item.
    pub number: u64,
}

impl Block {
    fn is_item(&self) -> bool {
        matches!(self.kind, BlockType::Bulleted | BlockType::Numbered | BlockType::Todo(_))
    }

    /// The blocks of a `page.get` result in `blocks` format. An unknown type is shown raw.
    pub(crate) fn list(page: &Value) -> Vec<Block> {
        let text = |b: &Value, key: &str| b.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        let mut depths: HashMap<String, usize> = HashMap::new();
        // The last number given at each depth of the current list.
        let mut numbers: Vec<u64> = Vec::new();
        let mut out = Vec::new();
        for b in page.get("blocks").and_then(Value::as_array).into_iter().flatten() {
            let kind = match b.get("type").and_then(Value::as_str) {
                Some("paragraph") => BlockType::Paragraph,
                Some("heading") => BlockType::Heading(b.get("level").and_then(Value::as_u64).map_or(1, |l| l.clamp(1, 3) as u8)),
                Some("bulleted") => BlockType::Bulleted,
                Some("numbered") => BlockType::Numbered,
                Some("todo") => BlockType::Todo(b.get("checked").and_then(Value::as_bool).unwrap_or(false)),
                _ => BlockType::Raw,
            };
            let id = text(b, "block");
            let depth = b.get("parent").and_then(Value::as_str).and_then(|p| depths.get(p)).map_or(0, |d| d + 1);
            depths.insert(id.clone(), depth);
            let mut block = Block { id, kind, text: text(b, "markdown"), depth, number: 0 };
            if block.is_item() {
                numbers.resize(depth + 1, 0);
                if let Some(n) = numbers.get_mut(depth) {
                    *n = if kind == BlockType::Numbered { *n + 1 } else { 0 };
                    block.number = *n;
                }
            } else {
                numbers.clear();
            }
            out.push(block);
        }
        out
    }
}

/// What the window remembers between frames about editing. The caret itself is the session's.
#[derive(Debug, Default)]
pub(crate) struct EditorState {
    /// The block (by position) that has keyboard focus. The position after the last block is the
    /// empty line where a new paragraph starts.
    focused: Option<usize>,
    /// The session caret as of the last frame, so a command run elsewhere moves the focus.
    seen: Option<(usize, usize, usize)>,
    /// Width the block text was last wrapped at (for up and down).
    wrap: f32,
    /// The (block, caret) shown at the end of the row it closes. At a soft wrap one offset is both
    /// that end and the start of the next row (egui's `prefer_next_row`); anywhere else, and
    /// whenever this does not match the session's caret, the caret is on the next row.
    row_end: Option<(usize, usize)>,
    /// Escape left the text and the focus is still on the page itself.
    left: bool,
}

/// Where a block is drawn.
struct Placed {
    rect: Rect,
    origin: Pos2,
    galley: Arc<Galley>,
}

/// What a block shows besides its text.
struct Shown {
    /// The selection to draw, in the block with the caret.
    selection: Option<(CCursor, CCursor)>,
    focused: bool,
    /// The caret moved since the last frame: scroll to it.
    moved: bool,
}

/// A cursor that, at a soft wrap, is at the start of the next row.
fn next_row(at: usize) -> CCursor {
    let mut cursor = CCursor::new(at);
    cursor.prefer_next_row = true;
    cursor
}

/// The id of block `n` of `page`.
pub(crate) fn block_widget(page: &str, n: usize) -> Id {
    Id::unique(("nc-block", page, n))
}

/// A key or text the focused block takes.
enum Input {
    Text(String),
    Key(Key, Modifiers),
    /// The shortcut of heading 1 to 3.
    Heading(u8),
    /// Something the editor does not do yet, and what to tell the person.
    NotYet(&'static str),
}

/// The heading a key press asks for (SPEC §5.1.4): `Cmd+Alt+1…3` on macOS, `Ctrl+Shift+1…3`
/// elsewhere, by the place of the digit key whatever the layout types there.
fn heading_chord(digit: Key, mods: Modifiers, mac: bool) -> Option<u8> {
    let held = if mac { mods.alt && !mods.shift && !mods.ctrl } else { mods.shift && !mods.alt };
    let level = match digit {
        Key::Num1 => 1,
        Key::Num2 => 2,
        Key::Num3 => 3,
        _ => return None,
    };
    (mods.command && held).then_some(level)
}

/// `tab`: the focused block is in the text where Tab stays: a list item, which it nests, or a
/// paragraph.
fn takes_key(key: Key, mods: Modifiers, tab: bool) -> bool {
    match key {
        Key::Tab => tab && !mods.command && !mods.ctrl && !mods.alt,
        Key::Enter | Key::Backspace | Key::Delete | Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown => true,
        // Space would also count as a click on the block; its text arrives as text.
        Key::Home | Key::End | Key::Escape | Key::Space => true,
        _ => false,
    }
}

/// Removes from the frame's events those the editor handles, in order.
fn take_input(ui: &Ui, tab: bool) -> Vec<Input> {
    let mut out = Vec::new();
    let mac = ui.ctx().os().is_mac();
    ui.input_mut(|i| {
        i.events.retain(|e| match e {
            Event::Copy | Event::Cut => {
                out.push(Input::NotYet("Copying and cutting blocks is not available yet."));
                false
            }
            Event::Paste(t) if t.trim_end_matches(['\r', '\n']).contains(['\r', '\n']) => {
                out.push(Input::NotYet("Pasting several lines is not available yet."));
                false
            }
            Event::Paste(t) => {
                out.push(Input::Text(t.trim_end_matches(['\r', '\n']).to_owned()));
                false
            }
            Event::Text(t) | Event::Ime(ImeEvent::Commit(t)) => {
                out.push(Input::Text(t.clone()));
                false
            }
            Event::Key { key, physical_key, pressed: true, modifiers, .. } => {
                if let Some(level) = heading_chord(physical_key.unwrap_or(*key), *modifiers, mac) {
                    out.push(Input::Heading(level));
                } else if takes_key(*key, *modifiers, tab) {
                    out.push(Input::Key(*key, *modifiers));
                } else {
                    return true;
                }
                false
            }
            _ => true,
        });
    });
    out
}

/// Where a block's own column starts, from the left of the page.
fn indent(app: &NotecraftApp, block: Option<&Block>) -> f32 {
    block.map_or(0.0, |b| b.depth as f32 * app.metrics.indent)
}

/// The width of the column that holds a list item's mark; none for other blocks.
fn mark_width(app: &NotecraftApp, block: Option<&Block>) -> f32 {
    let m = app.metrics;
    match block {
        Some(b) if b.kind == BlockType::Numbered => {
            let digits = b.number.checked_ilog10().unwrap_or(0) + 1;
            m.indent.max((digits as f32 + 1.0) * m.body_size * 0.6) + m.gap
        }
        Some(b) if b.is_item() => m.indent + m.gap,
        _ => 0.0,
    }
}

/// From the left of the page to where the block's text starts, padding apart.
fn lead(app: &NotecraftApp, block: Option<&Block>) -> f32 {
    indent(app, block) + mark_width(app, block)
}

/// How a block is drawn: its font, and the text laid out at a width.
fn layout(app: &NotecraftApp, ui: &Ui, block: Option<&Block>, wrap: f32) -> Arc<Galley> {
    let m = app.metrics;
    let font = match block.map(|b| b.kind) {
        Some(BlockType::Heading(1)) => FontId::proportional(m.h1_size),
        Some(BlockType::Heading(2)) => FontId::proportional(m.h2_size),
        Some(BlockType::Heading(_)) => FontId::proportional(m.h3_size),
        Some(BlockType::Raw) => FontId::new(m.mono_size, FontFamily::Monospace),
        _ => FontId::proportional(m.body_size),
    };
    let token =
        if block.is_some_and(|b| b.kind == BlockType::Raw) { craft_theme::ColorToken::TextMuted } else { craft_theme::ColorToken::TextNormal };
    let colour = app.colour(token, ui.visuals().text_color());
    ui.painter().layout(block.map_or_else(String::new, |b| b.text.clone()), font, colour, (wrap - lead(app, block)).max(1.0))
}

impl NotecraftApp {
    /// The open page's id and blocks, when its text can be shown.
    fn blocks(&self) -> Option<(&str, &[Block])> {
        let page = self.page.as_ref()?;
        match &page.body {
            Body::Blocks(b) => Some((page.id.as_str(), b.as_slice())),
            Body::Missing(_) | Body::Conflicted(_) => None,
        }
    }

    /// Whether the window can edit page text: a writable workspace and the text commands.
    pub(crate) fn can_edit(&self) -> bool {
        self.workspace.as_ref().is_some_and(|w| !w.read_only)
            && [
                "page.get",
                "select.set",
                "text.insert",
                "text.delete",
                "text.splitBlock",
                "block.insert",
                "block.turnInto",
                "block.indent",
                "block.outdent",
                "block.setChecked",
            ]
            .iter()
            .all(|id| self.registry.get(id).is_some())
    }

    /// Whether an empty line follows the last block, to start a paragraph on.
    fn new_line(&self) -> bool {
        self.can_edit() && self.blocks().is_some_and(|(_, b)| b.last().is_none_or(|l| l.kind == BlockType::Raw))
    }

    fn editable_at(&self, n: usize) -> bool {
        let Some((_, blocks)) = self.blocks() else { return false };
        match blocks.get(n) {
            Some(b) => b.kind != BlockType::Raw,
            None => n == blocks.len() && self.new_line(),
        }
    }

    /// The session's selection as (position, from, to), when it lies in a block of the open page.
    fn caret(&self) -> Option<(usize, usize, usize)> {
        let (page, blocks) = self.blocks()?;
        let sel = self.session.selection()?;
        if sel.page.to_string() != page {
            return None;
        }
        let block = sel.block.to_string();
        let n = blocks.iter().position(|b| b.id == block)?;
        let len = blocks.get(n)?.text.chars().count();
        Some((n, sel.from.min(len), sel.to.min(len)))
    }

    /// The caret as (block position, from, to, block text), to find it again once the file has
    /// been read anew.
    pub(crate) fn kept_caret(&self) -> Option<(usize, usize, usize, String)> {
        let (n, from, to) = self.caret()?;
        Some((n, from, to, self.blocks()?.1.get(n)?.text.clone()))
    }

    /// Puts the caret back: in the nearest block with the same text, else at the same position.
    pub(crate) fn restore_caret(&mut self, (n, from, to, text): &(usize, usize, usize, String)) {
        let Some((_, blocks)) = self.blocks() else { return };
        let same = blocks.iter().enumerate().filter(|(_, b)| b.text == *text).min_by_key(|(i, _)| i.abs_diff(*n)).map(|(i, _)| i);
        let Some(at) = same.or_else(|| blocks.len().checked_sub(1).map(|last| last.min(*n))) else { return };
        let len = blocks.get(at).map_or(0, |b| b.text.chars().count());
        if self.editable_at(at) {
            self.select(at, (*from).min(len), (*to).min(len));
        }
    }

    /// The block to give focus when the editor is entered: the caret's, else the first editable.
    pub(crate) fn entry_block(&self) -> Option<usize> {
        let (_, blocks) = self.blocks()?;
        if !self.can_edit() {
            return None;
        }
        self.caret().map(|c| c.0).or_else(|| (0..=blocks.len()).find(|n| self.editable_at(*n)))
    }

    /// The widget that stands for the page in the focus ring: the caret's block, if there is one.
    pub(crate) fn caret_widget(&self) -> Option<Id> {
        let (page, _) = self.blocks()?;
        let n = self.caret().filter(|_| self.can_edit())?.0;
        Some(block_widget(page, n))
    }

    pub(crate) fn is_block_widget(&self, id: Id) -> bool {
        self.blocks().is_some_and(|(page, blocks)| (0..=blocks.len()).any(|n| block_widget(page, n) == id))
    }

    fn select(&mut self, n: usize, from: usize, to: usize) -> bool {
        let Some((page, blocks)) = self.blocks() else { return false };
        let Some(block) = blocks.get(n) else { return false };
        let params = json!({ "page": page, "block": block.id, "from": from, "to": to });
        self.run_command("select.set", &params).is_ok()
    }

    fn select_end(&mut self, n: usize) -> bool {
        let len = self.blocks().and_then(|(_, b)| b.get(n)).map_or(0, |b| b.text.chars().count());
        self.editable_at(n) && self.select(n, len, len)
    }

    /// Makes block `n` the focused one and, when the caret is elsewhere, puts it at its end.
    fn enter_block(&mut self, n: usize) {
        self.editor.focused = Some(n);
        if self.caret().is_none_or(|c| c.0 != n) {
            self.select_end(n);
        }
    }

    /// Appends an empty paragraph (the empty line becomes a block) and puts the caret in it.
    fn start_paragraph(&mut self) -> bool {
        let Some((page, _)) = self.blocks() else { return false };
        let params = json!({ "page": page, "type": "paragraph" });
        let Ok(made) = self.run_command("block.insert", &params) else { return false };
        let id = made.get("block").and_then(Value::as_str);
        let Some(n) = self.blocks().and_then(|(_, b)| b.iter().position(|x| Some(x.id.as_str()) == id)) else { return false };
        self.editor.focused = Some(n);
        self.select(n, 0, 0)
    }

    /// Before the blocks are drawn: follow a caret that moved, take the keys of the focused block,
    /// and return the block that must be given focus.
    pub(crate) fn editor_input(&mut self, ui: &mut Ui, page_region: Id) -> Option<usize> {
        if self.preview || self.palette.is_some() || !self.can_edit() {
            return None;
        }
        let (page, count) = self.blocks().map(|(p, b)| (p.to_owned(), b.len()))?;
        let Some(now) = ui.memory(|m| m.focused()) else {
            self.editor.focused = None;
            return None;
        };
        let before = self.editor.focused;
        // The mark of an Escape lasts as long as the focus stays on the page itself.
        self.editor.left &= now == page_region;
        if now == page_region {
            self.editor.focused = None;
            // From the page itself, Enter goes into the text.
            let enter = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            let n = self.entry_block().filter(|_| enter)?;
            self.enter_block(n);
            self.editor.left = false;
            ui.ctx().request_repaint();
            return Some(n);
        }
        let known = before.filter(|n| block_widget(&page, *n) == now);
        let Some(mut n) = known.or_else(|| (0..=count).find(|n| block_widget(&page, *n) == now)) else {
            self.editor.focused = None;
            return None;
        };
        let mut moved = false;
        if known.is_none() {
            // Focus arrived here (Tab, a screen reader): the caret follows it.
            self.enter_block(n);
        } else if let Some(caret) = self.caret()
            && Some(caret) != self.editor.seen
            && caret.0 != n
        {
            // A command run elsewhere (undo, the palette, the control channel) moved the caret.
            n = caret.0;
            self.editor.focused = Some(n);
            moved = true;
        }
        // Only a block that already had the focus takes Tab: a Tab that brought the focus here
        // must not also indent.
        let tab = known.is_some() && self.tab_stays(n);
        for input in take_input(ui, tab) {
            if !self.edit_key(ui, input) {
                ui.memory_mut(|m| m.request_focus(page_region));
                self.editor.focused = None;
                self.editor.left = true;
                ui.ctx().request_repaint();
                return None;
            }
            moved = true;
        }
        if moved {
            ui.ctx().request_repaint();
        }
        // Ask for focus only to move it: asking every frame would take Shift+Tab back.
        self.editor.focused.filter(|n| block_widget(&page, *n) != now)
    }

    /// One key or text in the focused block. `false` leaves the editor.
    fn edit_key(&mut self, ui: &Ui, input: Input) -> bool {
        let Some(n) = self.editor.focused else { return true };
        // Only a move of the caret chooses a row; what edits the text puts it on the next one.
        if !matches!(input, Input::Key(Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End, _)) {
            self.editor.row_end = None;
        }
        let not_yet = match input {
            Input::NotYet(why) => Some(why),
            Input::Key(Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End, mods) if mods.shift => {
                Some("Selecting with Shift and the arrows is not available yet.")
            }
            Input::Key(Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown, mods) if mods.command || mods.ctrl || mods.alt => {
                Some("Moving by word or paragraph with the arrows is not available yet.")
            }
            Input::Key(Key::Enter, mods) if mods.shift => Some("A line break inside a block is not available yet."),
            _ => None,
        };
        if let Some(why) = not_yet {
            self.status = tr(why).to_owned();
            return true;
        }
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        let virtual_line = n >= count;
        // The caret of this block; a session without one (a reload, an undo) gets it back first.
        if !virtual_line && self.caret().is_none_or(|c| c.0 != n) && !self.select_end(n) {
            return !matches!(input, Input::Key(Key::Escape, _));
        }
        match input {
            Input::Text(text) => {
                if !text.is_empty() && (!virtual_line || self.start_paragraph()) {
                    let _ = self.run_command("text.insert", &json!({ "text": text }));
                }
            }
            Input::Key(Key::Escape, _) => return false,
            Input::Key(Key::Enter, mods) => {
                if mods.command && !mods.alt {
                    self.toggle_todo(n);
                } else if mods.is_none() {
                    if virtual_line {
                        self.start_paragraph();
                    } else {
                        let _ = self.run_command("text.splitBlock", &json!({}));
                    }
                }
            }
            Input::Key(key @ (Key::Backspace | Key::Delete), mods) => {
                if virtual_line {
                    if key == Key::Backspace {
                        self.step_to(n, false);
                    }
                } else {
                    let direction = if key == Key::Backspace { "backward" } else { "forward" };
                    let unit = if mods.command || mods.alt { "word" } else { "char" };
                    let _ = self.run_command("text.delete", &json!({ "direction": direction, "unit": unit }));
                }
            }
            Input::Key(Key::Tab, mods) => {
                if self.blocks().and_then(|(_, b)| b.get(n)).is_some_and(Block::is_item) {
                    self.nest(n, !mods.shift);
                } else {
                    // Paragraphs nest only under blocks a later version adds (SPEC §5.1.4).
                    let why = if mods.shift { "Already at the top level." } else { "Nothing to indent under." };
                    self.status = tr(why).to_owned();
                }
            }
            Input::Heading(level) => self.turn_into_heading(n, level),
            Input::Key(Key::Space, _) | Input::NotYet(_) => {}
            Input::Key(key, mods) => self.move_caret(ui, n, key, mods),
        }
        // The caret says where the focus is now, unless the focus is on the empty line.
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        if let Some((at, ..)) = self.caret()
            && self.editor.focused.is_some_and(|f| f < count)
        {
            self.editor.focused = Some(at);
        }
        true
    }

    /// Runs `command` on block `n`, with `extra` parameters; the status line says a refusal.
    fn block_command(&mut self, command: &str, n: usize, mut extra: Value) {
        let Some((page, block)) = self.blocks().and_then(|(p, b)| Some((p.to_owned(), b.get(n)?.id.clone()))) else { return };
        if let Some(o) = extra.as_object_mut() {
            o.insert("page".to_owned(), json!(page));
            o.insert("block".to_owned(), json!(block));
        }
        let _ = self.run_command(command, &extra);
    }

    /// Whether Tab stays in block `n`: a list item, a paragraph or the empty line where one starts.
    fn tab_stays(&self, n: usize) -> bool {
        self.blocks().is_some_and(|(_, b)| b.get(n).is_none_or(|b| b.is_item() || b.kind == BlockType::Paragraph))
    }

    fn nest(&mut self, n: usize, deeper: bool) {
        self.block_command(if deeper { "block.indent" } else { "block.outdent" }, n, json!({}));
    }

    /// Ticks or unticks block `n`, when it is a to-do.
    fn toggle_todo(&mut self, n: usize) {
        if let Some(BlockType::Todo(checked)) = self.blocks().and_then(|(_, b)| b.get(n)).map(|b| b.kind) {
            self.block_command("block.setChecked", n, json!({ "checked": !checked }));
        }
    }

    fn turn_into_heading(&mut self, n: usize, level: u8) {
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        if n >= count && !self.start_paragraph() {
            return;
        }
        let Some((page, block)) = self.blocks().and_then(|(p, b)| Some((p.to_owned(), b.get(self.editor.focused?)?.id.clone()))) else { return };
        let _ = self.run_command("block.turnInto", &json!({ "page": page, "block": block, "type": "heading", "level": level }));
    }

    /// The nearest editable block before (`forward` false) or after `n`.
    fn neighbour(&self, n: usize, forward: bool) -> Option<usize> {
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        if forward { (n + 1..=count).find(|i| self.editable_at(*i)) } else { (0..n).rev().find(|i| self.editable_at(*i)) }
    }

    /// Moves into the neighbouring block, the caret at the end nearest to `n`.
    fn step_to(&mut self, n: usize, forward: bool) {
        let Some(to) = self.neighbour(n, forward) else { return };
        self.editor.focused = Some(to);
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        if to < count {
            if forward {
                self.select(to, 0, 0);
            } else {
                self.select_end(to);
            }
        }
    }

    /// The session's caret in block `n` as egui places it: on which row at a soft wrap.
    fn cursor(&self, n: usize, at: usize) -> CCursor {
        let mut cursor = CCursor::new(at);
        cursor.prefer_next_row = self.editor.row_end != Some((n, at));
        cursor
    }

    /// Puts the caret in block `n` where `cursor` is, keeping the row it is on.
    fn place(&mut self, n: usize, cursor: CCursor) {
        let at = cursor.index.0;
        self.editor.row_end = (!cursor.prefer_next_row).then_some((n, at));
        self.select(n, at, at);
    }

    /// Arrows, Home and End.
    fn move_caret(&mut self, ui: &Ui, n: usize, key: Key, mods: Modifiers) {
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        if n >= count {
            if matches!(key, Key::ArrowUp | Key::ArrowLeft) {
                self.step_to(n, false);
            }
            return;
        }
        let Some((_, from, to)) = self.caret() else { return };
        let Some(block) = self.blocks().and_then(|(_, b)| b.get(n)).cloned() else { return };
        let chars: Vec<char> = block.text.chars().collect();
        let galley = layout(self, ui, Some(&block), self.editor.wrap);
        let here = self.cursor(n, to);
        let line = galley.pos_from_cursor(here);
        let whole = mods.command;
        let at = match key {
            Key::ArrowLeft if from < to => next_row(from),
            Key::ArrowRight if from < to => next_row(to),
            Key::ArrowLeft if to == 0 => return self.step_to(n, false),
            Key::ArrowRight if to >= chars.len() => return self.step_to(n, true),
            Key::ArrowLeft => next_row(cluster_start(&chars, to)),
            Key::ArrowRight => next_row(cluster_end(&chars, to)),
            Key::Home if whole => galley.begin(),
            Key::End if whole => galley.end(),
            Key::Home => galley.cursor_begin_of_row(&here),
            Key::End => galley.cursor_end_of_row(&here),
            Key::ArrowUp | Key::ArrowDown => {
                let down = key == Key::ArrowDown;
                let edge = galley.pos_from_cursor(if down { galley.end() } else { galley.begin() });
                let outer_row = if down { line.min.y >= edge.min.y - 0.5 } else { line.min.y <= edge.min.y + 0.5 };
                if !outer_row {
                    let y = if down { line.max.y + line.height() / 2.0 } else { line.min.y - line.height() / 2.0 };
                    galley.cursor_from_pos(vec2(line.min.x, y))
                } else if let Some(other) = self.neighbour(n, down) {
                    return self.enter_at_column(ui, other, line.min.x + lead(self, Some(&block)), down);
                } else if down {
                    galley.end()
                } else {
                    galley.begin()
                }
            }
            _ => return,
        };
        self.place(n, at);
    }

    /// The caret goes to block `n`'s first (`down`) or last row, under the column `x` of the page.
    fn enter_at_column(&mut self, ui: &Ui, n: usize, x: f32, down: bool) {
        self.editor.focused = Some(n);
        let Some(block) = self.blocks().and_then(|(_, b)| b.get(n)).cloned() else { return };
        let galley = layout(self, ui, Some(&block), self.editor.wrap);
        let row = galley.pos_from_cursor(if down { galley.begin() } else { galley.end() });
        let at = galley.cursor_from_pos(vec2(x - lead(self, Some(&block)), row.center().y));
        self.place(n, at);
    }

    /// The open page's blocks, one widget each. `focus` is the block that must have focus.
    pub(crate) fn blocks_ui(&mut self, ui: &mut Ui, focus: Option<usize>) {
        let Some((page, blocks)) = self.blocks().map(|(p, b)| (p.to_owned(), b.to_vec())) else { return };
        let m = self.metrics;
        let editable = self.can_edit();
        let caret = self.caret();
        let roving = focus.or(self.editor.focused).or_else(|| self.entry_block());
        let extra = usize::from(self.new_line());
        let wrap = (ui.available_width() - 2.0 * m.gap).max(1.0);
        self.editor.wrap = wrap;
        let mut clicked: Option<(usize, Option<CCursor>)> = None;
        let mut ticked: Option<usize> = None;
        for n in 0..blocks.len() + extra {
            let block = blocks.get(n);
            let raw = block.is_some_and(|b| b.kind == BlockType::Raw);
            let galley = layout(self, ui, block, wrap);
            let height = galley.size().y.max(m.row_height - m.gap) + m.gap;
            let (_, row) = ui.allocate_space(vec2(ui.available_width(), height));
            let rect = Rect::from_min_max(pos2((row.min.x + indent(self, block)).min(row.max.x), row.min.y), row.max);
            let id = block_widget(&page, n);
            let mut sense = if editable && !raw { Sense::CLICK } else { Sense::hover() };
            // After Escape, Tab goes on past the text instead of straight back into it.
            if roving == Some(n) && !self.editor.left {
                sense |= Sense::FOCUSABLE;
            }
            let resp = ui.interact(rect, id, sense);
            let origin = rect.min + vec2(m.gap + mark_width(self, block), m.gap / 2.0);
            self.describe_block(ui, &resp, block, editable && !raw);
            if focus == Some(n) {
                ui.memory_mut(|mem| mem.request_focus(id));
            }
            let focused = ui.memory(|mem| mem.has_focus(id));
            if focused {
                // Arrows and Escape are the editor's, and Tab in the text of a list item or a
                // paragraph; Escape and F6 leave from there.
                let tab = editable && self.tab_stays(n);
                let filter = EventFilter { tab, horizontal_arrows: true, vertical_arrows: true, escape: true };
                ui.memory_mut(|mem| mem.set_focus_lock_filter(id, filter));
            }
            if resp.clicked() {
                let at = block.and(resp.interact_pointer_pos()).map(|p| galley.cursor_from_pos(p - origin));
                clicked = Some((n, at));
            }
            let selection = caret.filter(|c| c.0 == n && focused).map(|c| (next_row(c.1), self.cursor(n, c.2)));
            let moved = caret != self.editor.seen;
            self.paint_block(ui, Placed { rect, origin, galley }, block, Shown { selection, focused, moved });
            if let Some(b) = block
                && b.is_item()
                && self.mark(ui, id, rect, b, editable)
            {
                ticked = Some(n);
            }
        }
        self.editor.seen = caret;
        if let Some(n) = ticked {
            self.editor.focused = Some(n);
            if self.caret().is_none_or(|c| c.0 != n) {
                self.select_end(n);
            }
            self.toggle_todo(n);
            ui.memory_mut(|mem| mem.request_focus(block_widget(&page, n)));
            ui.ctx().request_repaint();
        } else if let Some((n, at)) = clicked {
            self.editor.focused = Some(n);
            match at {
                Some(at) => self.place(n, at),
                None => {
                    self.editor.row_end = None;
                    self.select_end(n);
                }
            }
            ui.memory_mut(|mem| mem.request_focus(block_widget(&page, n)));
            ui.ctx().request_repaint();
        }
    }

    /// Role, name, text and whether the block can be edited (rule 21); raw blocks say why not.
    fn describe_block(&self, ui: &Ui, resp: &egui::Response, block: Option<&Block>, editable: bool) {
        let (role, level, name, text) = match block {
            Some(b) if b.is_item() => {
                let empty = if matches!(b.kind, BlockType::Todo(_)) { tr("Empty to-do") } else { tr("Empty list item") };
                let level = u8::try_from(b.depth + 1).unwrap_or(u8::MAX);
                (Role::ListItem, Some(level), empty, b.text.as_str())
            }
            Some(Block { kind: BlockType::Heading(level), text, .. }) => (Role::Heading, Some(*level), tr("Empty heading"), text.as_str()),
            Some(Block { kind: BlockType::Raw, text, .. }) => (Role::Code, None, tr("Raw block"), text.as_str()),
            Some(Block { text, .. }) => (Role::Paragraph, None, tr("Empty paragraph"), text.as_str()),
            None => (Role::Paragraph, None, tr("New paragraph"), ""),
        };
        let name = if text.is_empty() { name } else { text };
        // A numbered item's name starts with the number shown.
        let name = match block {
            Some(b) if b.kind == BlockType::Numbered => format!("{}. {name}", b.number),
            _ => name.to_owned(),
        };
        let name = name.as_str();
        resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, name));
        let raw = block.is_some_and(|b| b.kind == BlockType::Raw);
        let why = tr("This block is shown as its source text and cannot be edited yet.");
        ui.ctx().accesskit_node_builder(resp.id, |node| {
            node.set_role(role);
            node.set_label(name);
            node.set_value(text);
            if let Some(level) = level {
                node.set_level(usize::from(level));
            }
            // Assistive technology layers report every paragraph and heading as not editable,
            // whatever the read-only flag says, so editability is also said in words.
            if let Some(BlockType::Todo(checked)) = block.map(|b| b.kind) {
                node.set_toggled(if checked { Toggled::True } else { Toggled::False });
            }
            if editable {
                node.set_description(match block.map(|b| b.kind) {
                    Some(BlockType::Todo(_)) if cfg!(target_os = "macos") => {
                        tr("Editable text. Command+Enter ticks. Tab and Shift+Tab nest; Escape leaves.")
                    }
                    Some(BlockType::Todo(_)) => tr("Editable text. Control+Enter ticks. Tab and Shift+Tab nest; Escape leaves."),
                    Some(BlockType::Bulleted | BlockType::Numbered) => tr("Editable text. Tab and Shift+Tab nest; Escape leaves."),
                    _ => tr("Editable text"),
                });
            } else {
                node.set_read_only();
                node.set_description(if raw { why } else { tr("Read-only text") });
            }
        });
        if raw {
            resp.clone().on_hover_text(why);
        }
    }

    fn paint_block(&self, ui: &mut Ui, at: Placed, block: Option<&Block>, state: Shown) {
        let Placed { rect, origin, mut galley } = at;
        let Shown { selection, focused, moved } = state;
        use craft_theme::ColorToken as C;
        let m = self.metrics;
        let text = self.colour(C::TextNormal, ui.visuals().text_color());
        if block.is_some_and(|b| b.kind == BlockType::Raw) {
            ui.painter().rect_filled(rect, m.radius, self.colour(C::SurfacePanel, ui.visuals().panel_fill));
        }
        if focused {
            let line = self.colour(C::LineFocus, ui.visuals().selection.stroke.color);
            ui.painter().rect_stroke(rect, m.radius, Stroke::new(m.stroke_thin, line), StrokeKind::Inside);
        }
        let caret = selection.map(|(_, to)| galley.pos_from_cursor(to).translate(origin.to_vec2()));
        if let Some((from, to)) = selection.filter(|(a, b)| a.index < b.index) {
            let range = egui::text_selection::CCursorRange::two(from, to);
            egui::text_selection::visuals::paint_text_selection(&mut galley, ui.visuals(), &range, None);
        }
        if block.is_none() {
            let muted = self.colour(C::TextMuted, text);
            let hint = pos2(origin.x + m.gap, rect.center().y);
            ui.painter().text(hint, egui::Align2::LEFT_CENTER, tr("New paragraph"), FontId::proportional(m.body_size), muted);
        }
        ui.painter().galley(origin, galley, text);
        if let Some(caret) = caret {
            ui.painter().line_segment([caret.left_top(), caret.left_bottom()], Stroke::new(m.focus_width, text));
            if moved {
                ui.scroll_to_rect(caret, None);
            }
        }
    }

    /// Draws a list item's bullet, number or checkbox. `true`: the checkbox was clicked.
    fn mark(&self, ui: &mut Ui, id: Id, rect: Rect, block: &Block, editable: bool) -> bool {
        use craft_theme::ColorToken as C;
        let m = self.metrics;
        let text = self.colour(C::TextNormal, ui.visuals().text_color());
        let left = rect.min.x + m.gap;
        // The middle of the first line of text.
        let middle = rect.min.y + m.gap / 2.0 + ui.painter().layout_no_wrap("x".to_owned(), FontId::proportional(m.body_size), text).size().y / 2.0;
        match block.kind {
            BlockType::Numbered => {
                let end = pos2(left + mark_width(self, Some(block)) - m.gap, middle);
                ui.painter().text(end, egui::Align2::RIGHT_CENTER, format!("{}.", block.number), FontId::proportional(m.body_size), text);
                false
            }
            BlockType::Todo(checked) => {
                let side = m.body_size.min(m.indent);
                let square = Rect::from_center_size(pos2(left + side / 2.0, middle), vec2(side, side));
                let sense = if editable { Sense::CLICK } else { Sense::hover() };
                let resp = ui.interact(square, id.with("tick"), sense);
                let name = if block.text.is_empty() { tr("Empty to-do") } else { block.text.as_str() };
                resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, editable, checked, name));
                ui.painter().rect_stroke(square, m.radius, Stroke::new(m.stroke_thin, text), StrokeKind::Inside);
                if checked {
                    let at = |x: f32, y: f32| pos2(square.min.x + side * x, square.min.y + side * y);
                    let stroke = Stroke::new(m.focus_width, text);
                    ui.painter().line_segment([at(0.2, 0.5), at(0.45, 0.75)], stroke);
                    ui.painter().line_segment([at(0.45, 0.75), at(0.8, 0.25)], stroke);
                }
                resp.clicked()
            }
            _ => {
                ui.painter().circle_filled(pos2(left + m.indent / 2.0, middle), m.body_size / 6.0, text);
                false
            }
        }
    }

    /// The text of the open page as the engine has it now.
    pub(crate) fn load_body(&mut self, id: &str) -> Body {
        if self.registry.get("page.get").is_none() {
            return Body::Missing(tr("The page text cannot be shown yet: reading a page arrives with a later version.").to_owned());
        }
        match self.session.run("page.get", &json!({ "page": id, "format": "blocks" }), &Actor::app()) {
            Ok(v) => {
                // Read again after a change outside: what that cost is said.
                self.say_cleared(&v);
                Body::Blocks(Block::list(&v))
            }
            Err(e) => match e.details.get("reason").and_then(Value::as_str) {
                Some("duplicate_id") => Body::Conflicted(Conflicted::duplicate(&e.details)),
                Some("conflicted") => {
                    let source = self.session.run("page.get", &json!({ "page": id, "format": "source" }), &Actor::app());
                    let Ok(found) = source else { return Body::Missing(e.message) };
                    let field = |key: &str| found.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
                    Body::Conflicted(Conflicted::Markers { path: field("path"), text: field("markdown") })
                }
                _ => Body::Missing(e.message),
            },
        }
    }
}
