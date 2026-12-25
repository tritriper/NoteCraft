//! The slash insertion menu (US-L1-07, SPEC §5.1.6): `/` at the start of an empty block or after a
//! space lists the block types under the caret; what is typed after it filters them by name and
//! alias. The focus stays in the block. A choice turns the empty block into the type, or inserts
//! the block after this one, and takes the typed `/…` out, all in one undo step.
//!
//! The menu lasts while the caret is at the end of what was typed since it opened: typing and
//! Backspace keep it, any other move or change closes it and leaves the text. So a choice takes out
//! the `/` and the query, and nothing that was there before.

use egui::accesskit::{Live, Role};
use egui::text::CCursor;
use egui::{Galley, Id, Key, Modifiers, Pos2, Stroke, StrokeKind, Ui, vec2};
use notecraft_engine::{Actor, fold};
use notecraft_md::Side;
use serde_json::{Value, json};

use crate::app::{NotecraftApp, tr};
use crate::attachments::Pick;
use crate::editor::{BlockType, block_widget};

/// What an entry makes.
#[derive(Debug, Clone, Copy)]
enum Make {
    /// A block of this `block.insert` type, with its level when it is a heading.
    Block(&'static str, Option<u8>),
    /// A link to a page, chosen in the page picker.
    PageLink,
    /// An image or a file, chosen in the system's dialog.
    File(Pick),
}

struct Entry {
    name: &'static str,
    /// Other words it is found by, separated by commas.
    aliases: &'static str,
    make: Make,
}

const fn entry(name: &'static str, aliases: &'static str, make: Make) -> Entry {
    Entry { name, aliases, make }
}

/// Every entry, in the order shown: a new block type adds a line here.
const ENTRIES: [Entry; 16] = [
    entry("Text", "paragraph, plain", Make::Block("paragraph", None)),
    entry("Heading 1", "h1, title", Make::Block("heading", Some(1))),
    entry("Heading 2", "h2, title, subtitle", Make::Block("heading", Some(2))),
    entry("Heading 3", "h3, title, subtitle", Make::Block("heading", Some(3))),
    entry("Bulleted list", "bullet, unordered, ul", Make::Block("bulleted", None)),
    entry("Numbered list", "ordered, ol, number", Make::Block("numbered", None)),
    entry("To-do", "todo, task, check, checkbox", Make::Block("todo", None)),
    entry("Quote", "blockquote, citation", Make::Block("quote", None)),
    entry("Callout", "note, tip, warning, important, caution", Make::Block("callout", None)),
    entry("Code", "snippet, source", Make::Block("code", None)),
    entry("Divider", "separator, line, rule, hr", Make::Block("divider", None)),
    entry("Toggle", "collapsible, fold, details", Make::Block("toggle", None)),
    entry("Table", "grid, cells, columns", Make::Block("table", None)),
    entry("Image…", "picture, photo", Make::File(Pick::Image)),
    entry("File…", "attachment, pdf, document", Make::File(Pick::File)),
    entry("Link to page", "mention, page link", Make::PageLink),
];

/// How well an entry answers `query` (folded): 0 its name starts with it, 1 an alias or a later
/// word does, 2 it is inside one of them; none when it is not there at all.
fn rank(e: &Entry, query: &str) -> Option<u8> {
    let name = fold(tr(e.name));
    if name.starts_with(query) {
        return Some(0);
    }
    let aliases = fold(tr(e.aliases));
    let said = || std::iter::once(name.as_str()).chain(aliases.split(',').map(str::trim));
    if said().any(|s| s.starts_with(query) || s.split_whitespace().any(|w| w.starts_with(query))) {
        return Some(1);
    }
    said().any(|s| s.contains(query)).then_some(2)
}

/// The entries `query` finds, the best first, in the order of the table among equals.
fn matching(query: &str) -> Vec<&'static Entry> {
    let query = fold(query.trim());
    let mut found: Vec<(u8, &Entry)> = ENTRIES.iter().filter_map(|e| Some((rank(e, &query)?, e))).collect();
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|f| f.1).collect()
}

/// The open menu.
#[derive(Debug)]
pub(crate) struct Slash {
    block: String,
    /// Where the `/` stands, or where the caret was when a command opened the menu, in shown
    /// characters.
    at: usize,
    /// 1 when a `/` was typed, 0 when a command opened the menu.
    slash: usize,
    /// What was typed after it: the query.
    typed: String,
    /// The block's text with it, as shown: any other text closes the menu.
    text: String,
    /// The entry marked, and the query it was marked for.
    selected: usize,
    query: String,
    /// The paragraph it is open in was made for it, on the empty line under the page.
    made: bool,
    /// Scroll the marked entry into sight.
    scroll: bool,
    /// Where it was drawn last, so that a press on it does not close it.
    drawn: Option<egui::Rect>,
}

impl Slash {
    /// The block it is open in, by id.
    pub(crate) fn block(&self) -> &String {
        &self.block
    }
}

impl NotecraftApp {
    /// The open menu's block (by position) and query, while the caret is at the end of it and the
    /// text is as it was typed.
    fn slash_query(&self) -> Option<(usize, String)> {
        let menu = self.editor.slash.as_ref()?;
        let (n, from, to) = self.seen_caret()?;
        let end = menu.at + menu.slash + menu.typed.chars().count();
        if (from, to) != (end, end) || self.block_id(n).as_deref() != Some(menu.block.as_str()) || self.view_at(n)?.text() != menu.text {
            return None;
        }
        (!menu.typed.starts_with(char::is_whitespace)).then(|| (n, menu.typed.clone()))
    }

    /// Takes into the query what the last key did to the text: `typed` put at its end, or with
    /// Backspace (`None`) its last characters taken off. Whether that is what happened.
    fn slash_follows(&mut self, typed: Option<&str>) -> bool {
        let Some(menu) = self.editor.slash.as_ref() else { return false };
        let Some((n, from, _)) = self.seen_caret().filter(|c| c.1 == c.2) else { return false };
        let Some(view) = self.view_at(n).filter(|_| self.block_id(n).as_deref() == Some(menu.block.as_str())) else { return false };
        let now = view.text().to_owned();
        let start = menu.at + menu.slash;
        let end = start + menu.typed.chars().count();
        let (kept, added) = match typed {
            Some(t) => (end, t),
            None if from >= start && from < end => (from, ""),
            None => return false,
        };
        let expected: String = menu.text.chars().take(kept).chain(added.chars()).chain(menu.text.chars().skip(end)).collect();
        if now != expected || from != kept + added.chars().count() {
            return false;
        }
        let query: String = now.chars().skip(start).take(from - start).collect();
        if let Some(menu) = self.editor.slash.as_mut() {
            (menu.typed, menu.text) = (query, now);
        }
        true
    }

    /// After a key: Backspace shortens the query, and whatever else left it closes the menu.
    pub(crate) fn slash_settle(&mut self, backspace: bool) {
        if self.editor.slash.is_some() && self.slash_query().is_none() && !(backspace && self.slash_follows(None)) {
            self.editor.slash = None;
        }
    }

    /// Whether a menu can open in block `n` for a `/` or a command at shown character `at`, which takes
    /// `len` characters: not in code, nor in the address or words of a link.
    fn slash_fits(&self, n: usize, at: usize, len: usize) -> bool {
        let Some((_, blocks)) = self.blocks() else { return false };
        let Some(block) = blocks.get(n) else { return false };
        if matches!(block.kind, BlockType::Code | BlockType::Raw | BlockType::Divider | BlockType::Table) {
            return false;
        }
        let view = self.view(block);
        let (from, to) = if len == 0 { (view.typing(at), view.typing(at)) } else { (view.start_of(at), view.to_source(at + len, Side::Before)) };
        !self.holds_no_menu(&block.text, from, to)
    }

    fn show_slash(&mut self, n: usize, at: usize, slash: usize) {
        let Some((block, view)) = self.block_id(n).zip(self.view_at(n)) else { return };
        let text = view.text().to_owned();
        self.editor.close_panels();
        let (typed, query) = (String::new(), String::new());
        self.editor.slash = Some(Slash { block, at, slash, typed, text, selected: 0, query, made: false, scroll: true, drawn: None });
    }

    /// After `typed` went into the text: opens the menu on a `/` that starts an empty block or
    /// follows a space, and closes it on a space that leaves nothing to find.
    pub(crate) fn slash_typed(&mut self, typed: &str) {
        let Some((n, at, _)) = self.seen_caret().filter(|c| c.1 == c.2) else { return };
        if typed.ends_with('/')
            && let Some(at) = at.checked_sub(1)
            && let Some(view) = self.view_at(n)
        {
            let text = view.text();
            let opens = text.chars().nth(at) == Some('/')
                && match at.checked_sub(1) {
                    Some(p) => text.chars().nth(p).is_some_and(char::is_whitespace),
                    None => text == "/",
                };
            if opens && self.slash_fits(n, at, 1) {
                self.show_slash(n, at, 1);
                return;
            }
        }
        if self.editor.slash.is_none() {
            return;
        }
        let stays = self.slash_follows(Some(typed))
            && self.slash_query().is_some_and(|(_, q)| !typed.contains(char::is_whitespace) || !matching(&q).is_empty());
        if !stays {
            self.editor.slash = None;
        }
    }

    /// `ui.slashMenu`: the menu at the caret, with nothing written.
    pub(crate) fn open_slash_menu(&mut self) -> bool {
        if !self.can_edit() {
            return false;
        }
        // On the line under the page the paragraph is made first, as typing `/` there does.
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        let made = self.editor.focused == Some(count) && self.new_line();
        if made && !self.start_paragraph() {
            return false;
        }
        let Some((n, _, to)) = self.seen_caret() else { return false };
        if self.hidden(n) || !self.slash_fits(n, to, 0) || !self.select_seen(n, to, to) {
            return false;
        }
        self.show_slash(n, to, 0);
        if let Some(menu) = self.editor.slash.as_mut() {
            menu.made = made;
        }
        self.editor.focused = Some(n);
        self.editor.refocus = Some(n);
        true
    }

    /// Up, Down, Enter and Escape while the menu is open; `true` when the key was the menu's.
    pub(crate) fn slash_key(&mut self, key: Key, mods: Modifiers) -> bool {
        if self.editor.slash.is_none() || !mods.is_none() {
            return false;
        }
        let Some((_, query)) = self.slash_query() else {
            self.editor.slash = None;
            return false;
        };
        if key == Key::Escape {
            // Given up with nothing typed, it leaves the page as it was.
            let made = self.editor.slash.take().is_some_and(|m| m.made && m.text.is_empty());
            if made && let Some((n, ..)) = self.caret() {
                self.block_command("block.delete", n, json!({}));
                self.editor.focused = Some(self.blocks().map_or(0, |(_, b)| b.len()));
            }
            return true;
        }
        let found = matching(&query);
        let count = found.len();
        let Some(menu) = self.editor.slash.as_mut().filter(|_| count > 0) else { return false };
        if menu.query != query {
            (menu.selected, menu.query) = (0, query);
        }
        let step = match key {
            Key::ArrowDown => 1,
            Key::ArrowUp => count - 1,
            Key::Enter => {
                if let Some(e) = found.get(menu.selected) {
                    self.choose_entry(e);
                }
                return true;
            }
            _ => return false,
        };
        menu.selected = (menu.selected + step) % count;
        menu.scroll = true;
        true
    }

    /// Takes the typed `/…` out, the source characters `typed`, and asks for the file.
    fn choose_file(&mut self, pick: Pick, n: usize, typed: &(usize, usize), written: bool) {
        if written && self.select(n, typed.0, typed.1) {
            let _ = self.run_command("text.delete", &json!({ "direction": "backward" }));
        }
        if !self.ask_for_file(pick, Some(n)) {
            self.status = tr("Files cannot be chosen from here: drop one on the page instead.").to_owned();
        }
    }

    /// Makes what `e` stands for in place of the typed `/…`.
    fn choose_entry(&mut self, e: &Entry) {
        let Some((n, query)) = self.slash_query() else { return };
        let Some(menu) = self.editor.slash.take() else { return };
        let end = menu.at + menu.slash + query.chars().count();
        let Some((view, source)) = self.view_at(n).zip(self.block_text(n)) else { return };
        let text = view.text();
        // What is about to be taken out is the `/` and the query, and nothing else.
        let out: String = text.chars().skip(menu.at).take(end - menu.at).collect();
        if out != format!("{}{query}", "/".repeat(menu.slash)) {
            return;
        }
        let (ty, level) = match e.make {
            Make::Block(ty, level) => (ty, level),
            Make::PageLink => return self.open_mention_picker(n, menu.at, end - menu.at, source),
            Make::File(pick) => return self.choose_file(pick, n, &view.selection(menu.at, end), end > menu.at),
        };
        let Some((page, child, holder)) = self.blocks().and_then(|(p, b)| {
            let block = b.get(n)?;
            // The item a nested list item is under.
            let above = b.get(..n)?.iter().rev().find(|x| x.depth < block.depth);
            let holder = above.filter(|x| block.is_item() && x.is_item()).map(|x| x.id.clone());
            Some((p.to_owned(), b.get(n + 1).is_some_and(|c| c.depth > block.depth), holder))
        }) else {
            return;
        };
        // Nothing but what opened the menu, and nothing under it: the block itself is changed. A
        // nested item stays one, or a box in its place: anything else would move what follows it.
        let stays = matches!(ty, "bulleted" | "numbered" | "todo" | "quote" | "callout" | "toggle");
        let empty = menu.at == 0 && end >= text.chars().count() && !child && (holder.is_none() || stays);
        let at_block = |extra: Value| {
            let mut params = json!({ "page": page, "block": menu.block });
            if let (Some(o), Value::Object(more)) = (params.as_object_mut(), extra) {
                o.extend(more);
            }
            params
        };
        let mut insert = json!({ "page": page, "type": ty, "after": menu.block });
        if let (Some(o), Some(level)) = (insert.as_object_mut(), level) {
            o.insert("props".to_owned(), json!({ "level": level }));
        }
        // Beside a nested item, under the same item; a list item holds no heading, which goes after
        // the list.
        if let (Some(o), Some(holder)) = (insert.as_object_mut(), holder.filter(|_| ty != "heading")) {
            o.insert("parent".to_owned(), json!(holder));
        }
        let mut commands: Vec<(&str, Value)> = Vec::new();
        if empty && matches!(ty, "divider" | "table") {
            // Neither is made from a text: it takes the empty block's place.
            commands.push(("block.insert", insert));
            commands.push(("block.delete", at_block(json!({}))));
        } else {
            if end > menu.at {
                let (from, to) = view.selection(menu.at, end);
                commands.push(("select.set", at_block(json!({ "from": from, "to": to }))));
                commands.push(("text.delete", json!({ "direction": "backward" })));
            }
            if empty {
                let mut turn = at_block(json!({ "type": ty }));
                if let (Some(o), Some(level)) = (turn.as_object_mut(), level) {
                    o.insert("level".to_owned(), json!(level));
                }
                commands.push(("block.turnInto", turn));
            } else {
                commands.push(("block.insert", insert));
            }
        }
        let commands: Vec<(String, Value)> = commands.into_iter().map(|(c, p)| (c.to_owned(), p)).collect();
        let done = self.session.batch(&commands, &Actor::app());
        self.reload_page();
        self.refresh_source();
        let results = match done {
            Ok(results) => results,
            Err(e) => {
                self.status = e.message;
                return;
            }
        };
        self.status.clear();
        let made = results.iter().find_map(|r| r.get("block").and_then(Value::as_str)).unwrap_or(&menu.block);
        let Some((mut to, count, kind)) = self.blocks().and_then(|(_, b)| {
            let to = b.iter().position(|x| x.id == made)?;
            Some((to, b.len(), b.get(to)?.kind))
        }) else {
            return;
        };
        // A divider holds no caret, nor does a block kept as written: the next place to type, else a
        // new paragraph.
        if kind == BlockType::Divider {
            let Some(next) = (to + 1..=count).find(|i| self.editable_at(*i)) else {
                self.start_paragraph();
                self.editor.refocus = self.editor.focused;
                return;
            };
            to = next;
        }
        self.editor.focused = Some(to);
        self.editor.refocus = Some(to);
        if to < count {
            self.select_seen(to, 0, 0);
        }
    }

    /// The menu under the caret of block `n`, whose text is drawn as `galley` at `origin`.
    pub(crate) fn slash_ui(&mut self, ui: &mut Ui, n: usize, galley: &Galley, origin: Pos2) {
        if self.editor.slash.as_ref().is_none_or(|m| self.block_id(n).as_deref() != Some(m.block.as_str())) {
            return;
        }
        let Some((_, query)) = self.slash_query() else {
            self.editor.slash = None;
            return;
        };
        let Some(page) = self.blocks().map(|(p, _)| p.to_owned()) else { return };
        let block = block_widget(&page, n);
        let Some(mut menu) = self.editor.slash.take() else { return };
        // The focus left the block, other than for a press on the menu (a mouse resting on it is not one). A capture of the window has
        // a focus of its own and must not close it.
        let held = ui.input(|i| i.pointer.interact_pos().filter(|_| i.pointer.any_down() || i.pointer.any_released()));
        let pressed = held.is_some_and(|p| menu.drawn.is_some_and(|r| r.contains(p)));
        // A press on its scroll bar or its edge is no choice: the text keeps the focus.
        if pressed && !self.preview && !ui.memory(|m| m.has_focus(block)) {
            self.editor.refocus = Some(n);
            ui.ctx().request_repaint();
        }
        if !self.preview && !pressed && self.editor.refocus.is_none() && !ui.memory(|m| m.has_focus(block)) {
            return;
        }
        if menu.query != query {
            (menu.selected, menu.scroll) = (0, true);
            menu.query = query.clone();
        }
        let found = matching(&query);
        let m = self.metrics;
        let caret = galley.pos_from_cursor(CCursor::new(menu.at + menu.slash + query.chars().count())).translate(origin.to_vec2());
        // Under the line being typed, or over it when there is more room there; never on it.
        let screen = ui.ctx().content_rect();
        let frame = egui::Frame::popup(ui.style());
        let edges = frame.total_margin().sum().y + m.gap;
        let (below, over) = (screen.bottom() - caret.bottom() - edges, caret.top() - screen.top() - edges);
        let wanted = m.control_height * 12.0;
        let above = below < wanted && over > below;
        let height = wanted.min(if above { over } else { below }).max(m.control_height);
        let (pivot, at) = if above {
            (egui::Align2::LEFT_BOTTOM, caret.left_top() - vec2(0.0, m.gap))
        } else {
            (egui::Align2::LEFT_TOP, caret.left_bottom() + vec2(0.0, m.gap))
        };
        let line = self.colour(craft_theme::ColorToken::LineFocus, ui.visuals().selection.stroke.color);
        let mut taken = None;
        let mut active = None;
        let area = egui::Area::new(Id::unique("nc-slash")).order(egui::Order::Foreground).pivot(pivot).fixed_pos(at).fade_in(false);
        let shown = area.show(ui.ctx(), |ui| {
            frame.show(ui, |ui| {
                ui.set_width(m.indent * 8.0);
                // A bar that stays, so that more entries than are shown can be seen to be there.
                ui.spacing_mut().scroll = egui::style::ScrollStyle { foreground_color: true, ..egui::style::ScrollStyle::solid() };
                egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).show(ui, |ui| {
                    let list = ui.unique_id();
                    ui.ctx().accesskit_node_builder(list, |node| {
                        node.set_role(Role::ListBox);
                        node.set_label(tr("Insert a block"));
                    });
                    if found.is_empty() {
                        let said = ui.label(tr("No matching block"));
                        ui.ctx().accesskit_node_builder(said.id, |node| node.set_live(Live::Polite));
                    }
                    for (i, e) in found.iter().enumerate() {
                        let marked = i == menu.selected;
                        let resp = ui.add(egui::Button::new(tr(e.name)).selected(marked).min_size(vec2(ui.available_width(), 0.0)));
                        ui.ctx().accesskit_node_builder(resp.id, |node| {
                            node.set_role(Role::ListBoxOption);
                            node.set_selected(marked);
                            if marked {
                                node.set_live(Live::Polite);
                            }
                        });
                        if marked {
                            active = Some(resp.id);
                            // An outline, so that colour is not all that marks it.
                            ui.painter().rect_stroke(resp.rect, m.radius, Stroke::new(m.stroke_thin, line), StrokeKind::Inside);
                            if menu.scroll {
                                resp.scroll_to_me(None);
                                menu.scroll = false;
                            }
                        }
                        if resp.clicked() {
                            taken = Some(*e);
                        }
                    }
                });
            });
        });
        menu.drawn = Some(shown.response.rect);
        if let Some(active) = active {
            ui.ctx().accesskit_node_builder(block, |node| node.set_active_descendant(active.accesskit_id()));
        }
        self.editor.slash = Some(menu);
        if let Some(e) = taken {
            self.choose_entry(e);
            ui.ctx().request_repaint();
        }
    }
}
