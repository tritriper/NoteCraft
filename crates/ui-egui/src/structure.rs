//! What US-L1-05 adds to the block editor: toggles that close (a view state, never written), the
//! header of callouts and code blocks with its menu (kind and icon, language), and leaving a code
//! block. Every change of a page goes through a command.

use egui::{Id, Key, Modifiers, Ui};
use serde_json::{Value, json};
use std::collections::HashSet;

use crate::app::{NotecraftApp, tr};
use crate::editor::{Block, BlockType, MARKS};
use crate::tables::ACTIONS;

/// The callout kinds as `block.setProps` names them, with what the window calls them.
pub(crate) const CALLOUT_KINDS: [(&str, &str); 5] =
    [("note", "Note"), ("tip", "Tip"), ("important", "Important"), ("warning", "Warning"), ("caution", "Caution")];

/// The languages offered (SPEC §5.1.4): the info string written and the name shown.
pub(crate) const LANGUAGES: [(&str, &str); 15] = [
    ("", "Plain text"),
    ("rust", "Rust"),
    ("python", "Python"),
    ("javascript", "JavaScript"),
    ("typescript", "TypeScript"),
    ("json", "JSON"),
    ("yaml", "YAML"),
    ("toml", "TOML"),
    ("markdown", "Markdown"),
    ("shell", "Shell"),
    ("html", "HTML"),
    ("css", "CSS"),
    ("sql", "SQL"),
    ("c", "C"),
    ("cpp", "C++"),
];

/// The open menu of a block.
#[derive(Debug)]
pub(crate) struct BlockMenu {
    /// Its block.
    pub block: String,
    /// The emoji field of a callout, or the caption field of an image.
    pub icon: String,
    /// It has not been given the focus yet.
    pub new: bool,
}

pub(crate) fn icon_field_id() -> Id {
    Id::unique("nc-callout-icon")
}

/// The name of a callout kind as shown.
pub(crate) fn kind_name(kind: &str) -> &'static str {
    tr(CALLOUT_KINDS.iter().find(|k| k.0 == kind).map_or("Note", |k| k.1))
}

/// The name of a language as shown; an unknown one as it is written.
pub(crate) fn language_name(language: &str) -> String {
    let known = LANGUAGES.iter().find(|l| l.0.eq_ignore_ascii_case(language));
    known.map_or_else(|| language.to_owned(), |l| tr(l.1).to_owned())
}

/// The text of the button over a callout or a code block; none for other blocks.
pub(crate) fn header(block: &Block) -> Option<String> {
    match block.kind {
        // Its emoji is in its text.
        BlockType::Callout => Some(kind_name(&block.info).to_owned()),
        BlockType::Code => Some(format!("{}: {}", tr("Language"), language_name(&block.info))),
        BlockType::Table => Some(tr("Table").to_owned()),
        _ => None,
    }
}

/// Which blocks are inside a closed toggle.
pub(crate) fn hidden_blocks(blocks: &[Block], collapsed: &HashSet<String>) -> Vec<bool> {
    let mut closed: Option<usize> = None;
    blocks
        .iter()
        .map(|b| {
            if closed.is_some_and(|d| b.depth > d) {
                return true;
            }
            closed = (b.kind == BlockType::Toggle && collapsed.contains(&b.id)).then_some(b.depth);
            false
        })
        .collect()
}

impl NotecraftApp {
    /// Whether block `n` is inside a closed toggle.
    pub(crate) fn hidden(&self, n: usize) -> bool {
        self.editor.hidden.get(n) == Some(&true)
    }

    fn refresh_hidden(&mut self) {
        let hidden = self.blocks().map(|(_, b)| hidden_blocks(b, &self.editor.collapsed)).unwrap_or_default();
        self.editor.hidden = hidden;
    }

    /// Whether the toggle `id` is closed.
    pub(crate) fn is_closed(&self, id: &str) -> bool {
        self.editor.collapsed.contains(id)
    }

    /// Opens the toggles around block `n`, so that the caret in it can be seen.
    pub(crate) fn reveal(&mut self, n: usize) {
        if !self.hidden(n) {
            return;
        }
        let Some((_, blocks)) = self.blocks() else { return };
        let mut depth = blocks.get(n).map_or(0, |b| b.depth);
        let mut open = Vec::new();
        for b in blocks.iter().take(n).rev() {
            if b.depth < depth {
                depth = b.depth;
                open.push(b.id.clone());
            }
        }
        for id in open {
            self.editor.collapsed.remove(&id);
        }
        self.refresh_hidden();
    }

    /// Opens (`Some(true)`), closes or switches the toggle at block `n`; whether it is open now. A
    /// caret inside a toggle that closes moves to the end of its title.
    pub(crate) fn set_open(&mut self, n: usize, open: Option<bool>) -> Option<bool> {
        let id = self.blocks().and_then(|(_, b)| b.get(n)).filter(|b| b.kind == BlockType::Toggle).map(|b| b.id.clone())?;
        let open = open.unwrap_or_else(|| self.is_closed(&id));
        if open {
            self.editor.collapsed.remove(&id);
        } else {
            self.editor.collapsed.insert(id);
        }
        self.refresh_hidden();
        if self.caret().is_some_and(|c| self.hidden(c.0)) {
            self.editor.close_panels();
            self.editor.refocus = Some(n);
            self.select_end(n);
        }
        Some(open)
    }

    /// `ui.toggleBlock`: the toggle named, else the one with the caret.
    pub(crate) fn toggle_block(&mut self, block: Option<&str>, open: Option<bool>) -> Option<bool> {
        let n = match block {
            Some(id) => self.blocks().and_then(|(_, b)| b.iter().position(|x| x.id == id || x.id.ends_with(id) && id.len() >= 8)),
            None => self.caret().map(|c| c.0),
        }?;
        self.set_open(n, open)
    }

    /// Opens the menu of block `n`: a block of text or of code.
    pub(crate) fn open_block_menu(&mut self, n: usize) -> bool {
        if !self.can_edit() {
            return false;
        }
        let Some(block) = self.blocks().and_then(|(_, b)| b.get(n)) else { return false };
        // An image has its caption there.
        let icon = if block.kind == BlockType::Image { block.info.clone() } else { block.icon.clone().unwrap_or_default() };
        let menu = BlockMenu { block: block.id.clone(), icon, new: true };
        self.editor.close_panels();
        self.editor.block_menu = Some(menu);
        true
    }

    /// Sets properties of block `n`, keeping the refusal in the status line.
    fn set_props(&mut self, n: usize, props: Value) -> bool {
        let Some((page, block)) = self.blocks().and_then(|(p, b)| Some((p.to_owned(), b.get(n)?.id.clone()))) else { return false };
        self.run_command("block.setProps", &json!({ "page": page, "block": block, "props": props })).is_ok()
    }

    /// The menu of a block, under it: the format of its selection or of the text typed next, and
    /// the kinds and emoji of a callout, or the languages of code. Tab goes through it, Enter
    /// takes, Escape closes; the focus goes back to the text.
    pub(crate) fn block_menu(&mut self, ui: &mut Ui, n: usize) {
        let here = self.blocks().and_then(|(_, b)| b.get(n)).map(|b| (b.id.clone(), b.kind, b.info.clone()));
        let Some((id, kind, info)) = here else { return };
        let Some(mut menu) = self.editor.block_menu.take_if(|m| m.block == id) else { return };
        let in_text = ui.memory(|m| m.focused()).is_some_and(|f| f == crate::shell::page_id() || self.is_block_widget(f));
        // A capture of the window (`ui.screenshot`) has a focus of its own and must not close it.
        if !self.preview && !menu.new && in_text {
            return;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.editor.refocus = Some(n);
            ui.ctx().request_repaint();
            return;
        }
        if kind == BlockType::Table {
            return self.table_menu(ui, n, menu);
        }
        if self.textless(n) {
            return self.whole_menu(ui, n, menu);
        }
        let options: &[(&str, &str)] = match kind {
            BlockType::Callout => &CALLOUT_KINDS,
            BlockType::Code => &LANGUAGES,
            _ => &[],
        };
        let current = info.as_str();
        let marked = options.iter().position(|o| o.0.eq_ignore_ascii_case(current)).unwrap_or(0);
        let mut taken = None;
        ui.horizontal_wrapped(|ui| {
            for (i, (value, name)) in options.iter().enumerate() {
                let resp = ui.add(egui::Button::new(tr(name)).selected(value.eq_ignore_ascii_case(current)));
                if menu.new && i == marked {
                    resp.request_focus();
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    taken = Some(*value);
                }
            }
        });
        let mut icon = None;
        if kind == BlockType::Callout {
            let label = ui.label(tr("Emoji (empty for none)"));
            let had = ui.memory(|m| m.has_focus(icon_field_id()));
            let enter = had && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            ui.add(egui::TextEdit::singleline(&mut menu.icon).id(icon_field_id())).labelled_by(label.id);
            if enter {
                icon = Some(menu.icon.trim().to_owned());
            }
        }
        let pressed = if kind == BlockType::Code { None } else { self.mark_buttons(ui, menu.new && options.is_empty()) };
        if menu.new {
            menu.new = false;
            ui.ctx().request_repaint();
        }
        let done = match (taken, icon) {
            (Some(value), _) if kind == BlockType::Callout => self.set_props(n, json!({ "kind": value })),
            (Some(value), _) => self.set_props(n, json!({ "language": value })),
            (None, Some(icon)) => self.set_props(n, json!({ "icon": icon })),
            (None, None) => false,
        };
        if let Some(mark) = pressed {
            self.press_mark(mark);
        }
        if done || pressed.is_some() {
            self.editor.refocus = Some(n);
            ui.ctx().request_repaint();
        } else {
            self.editor.block_menu = Some(menu);
        }
    }

    /// The menu of a block without text: what can be done with it as a whole.
    fn whole_menu(&mut self, ui: &mut Ui, n: usize, mut menu: BlockMenu) {
        let mut taken = None;
        let kind = self.blocks().and_then(|(_, b)| b.get(n)).map(|b| b.kind);
        ui.horizontal_wrapped(|ui| {
            let own = matches!(kind, Some(BlockType::Image | BlockType::File)).then_some("Open file");
            for (i, name) in ["Move up", "Move down", "Add a paragraph after", "Delete block"].into_iter().chain(own).enumerate() {
                let resp = ui.button(tr(name));
                if menu.new && i == 0 {
                    resp.request_focus();
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    taken = Some(i);
                }
            }
        });
        if kind == Some(BlockType::Image) {
            let label = ui.label(tr("Caption (empty for none)"));
            let had = ui.memory(|m| m.has_focus(icon_field_id()));
            let enter = had && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            ui.add(egui::TextEdit::singleline(&mut menu.icon).id(icon_field_id()).desired_width(f32::INFINITY)).labelled_by(label.id);
            if enter && self.set_props(n, json!({ "caption": menu.icon.trim() })) {
                self.editor.refocus = Some(n);
                ui.ctx().request_repaint();
                return;
            }
        }
        menu.new = false;
        let Some(taken) = taken else {
            self.editor.block_menu = Some(menu);
            return;
        };
        match taken {
            0 => self.move_by_key(n, -1),
            1 => self.move_by_key(n, 1),
            2 => {
                self.paragraph_after(n);
            }
            3 => {
                self.delete_whole(n, true);
            }
            _ => {
                self.editor.refocus = Some(n);
                self.open_attachment(n);
                ui.ctx().request_repaint();
                return;
            }
        }
        // The block chosen moved with the selection; elsewhere the caret says where the focus goes.
        let to = if taken < 2 { self.caret().map(|c| c.0) } else { self.editor.focused };
        self.editor.focused = to.or(Some(n));
        self.editor.refocus = self.editor.focused;
        ui.ctx().request_repaint();
    }

    /// The marks, those of the selection or at the caret pressed; the one clicked is given back.
    fn mark_buttons(&self, ui: &mut Ui, focus: bool) -> Option<&'static str> {
        let on = self.caret_format().0;
        let mut pressed = None;
        ui.horizontal_wrapped(|ui| {
            for (i, ((mark, _), name)) in MARKS.iter().zip(["Bold", "Italic", "Strikethrough", "Code"]).enumerate() {
                let resp = ui.add(egui::Button::new(tr(name)).selected(on.contains(mark)));
                if focus && i == 0 {
                    resp.request_focus();
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    pressed = Some(*mark);
                }
            }
        });
        pressed
    }

    /// The menu of a table: its rows and columns, at the caret's cell.
    fn table_menu(&mut self, ui: &mut Ui, n: usize, mut menu: BlockMenu) {
        let mut taken = None;
        ui.horizontal_wrapped(|ui| {
            for (i, (name, command, after)) in ACTIONS.into_iter().enumerate() {
                let resp = ui.button(tr(name));
                if menu.new && i == 0 {
                    resp.request_focus();
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    taken = Some((command, after));
                }
            }
        });
        let pressed = self.mark_buttons(ui, false);
        if menu.new {
            menu.new = false;
            ui.ctx().request_repaint();
        }
        if let Some(mark) = pressed {
            self.press_mark(mark);
            self.editor.refocus = Some(n);
            ui.ctx().request_repaint();
        } else if taken.is_some_and(|(command, after)| self.table_action(n, command, after)) {
            // A deleted table leaves the focus to what follows it.
            let count = self.blocks().map_or(0, |(_, b)| b.len());
            self.editor.refocus = (n..=count).find(|i| self.editable_at(*i)).or(Some(n));
            ui.ctx().request_repaint();
        } else {
            self.editor.block_menu = Some(menu);
        }
    }

    /// `Mod+Enter` in code: the caret goes to the paragraph after the block, made when there is
    /// none.
    pub(crate) fn leave_code(&mut self, n: usize) {
        let Some((page, blocks)) = self.blocks() else { return };
        let Some(code) = blocks.get(n) else { return };
        let next = blocks.get(n + 1).filter(|b| b.depth == code.depth && b.kind == BlockType::Paragraph);
        let next = next.map(|_| n + 1);
        let params = json!({ "page": page, "type": "paragraph", "after": code.id });
        let to = match next {
            Some(to) => to,
            None => {
                let Ok(made) = self.run_command("block.insert", &params) else { return };
                let id = made.get("block").and_then(Value::as_str);
                let Some(to) = self.blocks().and_then(|(_, b)| b.iter().position(|x| Some(x.id.as_str()) == id)) else { return };
                to
            }
        };
        self.editor.focused = Some(to);
        self.select_seen(to, 0, 0);
    }
}
