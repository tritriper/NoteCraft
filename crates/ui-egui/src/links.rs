//! Page links in the window (US-L1-09, SPEC §5.1.10): what each link of the open page points at,
//! a click that follows it, the menu of a link, the page picker and "Linked from". What a link
//! points at and who links here are the engine's (`Session::link_targets`, `link.backlinks`);
//! every change is a command.

use std::collections::HashMap;
use std::ops::Range;

use egui::accesskit::Role;
use egui::text::CCursor;
use egui::{Galley, Id, Key, Modifiers, Pos2, Rect, Sense, Stroke, Ui, WidgetInfo, pos2, vec2};
use notecraft_engine::{Actor, IndexStatus, LinkTarget};
use notecraft_md::{in_code, inline_links, reference_definitions, runs_in};
use serde_json::{Value, json};

use crate::app::{Body, NotecraftApp, tr};
use crate::commands::{UI_OPEN_PAGE, UI_TRASH};
use crate::editor::BlockType;

/// The most pages a list under the text offers.
const PICKER_ROWS: usize = 8;

/// What the window knows of the links of and to the open page, read again when it may have changed.
#[derive(Debug, Default)]
pub(crate) struct LinkView {
    page: String,
    /// Files may have changed: read everything again.
    pub(crate) stale: bool,
    /// The open page's text was read again.
    pub(crate) text_changed: bool,
    /// The reference definitions of the page: what makes `[words][label]` a link.
    defs: String,
    targets: HashMap<String, LinkTarget>,
    backlinks: Vec<Backlink>,
    /// Why the backlinks cannot be listed.
    failed: Option<String>,
}

#[derive(Debug, Clone)]
struct Backlink {
    page: String,
    title: String,
    snippet: String,
}

impl LinkView {
    pub(crate) fn defs(&self) -> &str {
        &self.defs
    }

    pub(crate) fn target(&self, dest: &str) -> Option<&LinkTarget> {
        self.targets.get(dest)
    }
}

/// A link of a block's text: its words, as characters of the text, and where it goes.
#[derive(Debug, Clone)]
pub(crate) struct Span {
    words: Range<usize>,
    /// The whole link, in characters.
    whole: Range<usize>,
    pub(crate) dest: String,
}

fn chars_to(text: &str, byte: usize) -> usize {
    text.get(..byte).map_or_else(|| text.chars().count(), |s| s.chars().count())
}

fn spans(text: &str, defs: &str) -> Vec<Span> {
    if !text.contains(']') {
        return Vec::new();
    }
    let runs = runs_in(text, defs);
    inline_links(text, defs)
        .into_iter()
        .filter_map(|(whole, link)| {
            let mut words = runs.iter().filter(|r| r.link && !r.markup && r.range.start >= whole.start && r.range.end <= whole.end);
            let first = words.next()?.range.clone();
            let end = words.next_back().map_or(first.end, |r| r.range.end);
            Some(Span {
                words: chars_to(text, first.start)..chars_to(text, end),
                whole: chars_to(text, whole.start)..chars_to(text, whole.end),
                dest: link.dest,
            })
        })
        .collect()
}

impl Span {
    /// Whether character `at` is one of its words.
    pub(crate) fn holds(&self, at: usize) -> bool {
        self.words.contains(&at)
    }
}

/// Where characters `range` of a laid-out text are drawn, one rectangle per row.
fn rects(galley: &Galley, range: &Range<usize>) -> Vec<Rect> {
    let mut out = Vec::new();
    let mut at = 0;
    for row in &galley.rows {
        let mut found: Option<Rect> = None;
        for glyph in &row.glyphs {
            if range.contains(&at) {
                let rect = glyph.logical_rect().translate(row.pos.to_vec2());
                found = Some(found.map_or(rect, |f| f.union(rect)));
            }
            at += 1;
        }
        at += usize::from(row.ends_with_newline);
        out.extend(found);
    }
    out
}

/// What the person did with the links, applied once the page is drawn.
#[derive(Debug)]
pub(crate) enum LinkAct {
    Follow(usize, Span),
    Menu(usize, Span),
    /// A click that extends the selection.
    Extend(usize, CCursor),
    OpenPage(String),
}

/// The menu of one link.
#[derive(Debug)]
pub(crate) struct Menu {
    block: String,
    /// A character inside the link.
    at: usize,
    dest: String,
    new: bool,
}

/// What a page picked in the picker is for.
#[derive(Debug, Clone, Copy)]
enum Purpose {
    /// The `len` characters from `at` opened the picker: a mention takes their place.
    Mention { at: usize, len: usize },
    /// The link around character `at` goes to the page instead.
    Repoint { at: usize },
}

/// The page picker under a block (SPEC §5.1.5).
#[derive(Debug)]
pub(crate) struct Picker {
    block: String,
    purpose: Purpose,
    list: PageList,
    new: bool,
}

/// A text and the pages it finds.
#[derive(Debug, Default)]
pub(crate) struct PageList {
    pub(crate) query: String,
    selected: usize,
    found: Option<(String, Vec<(String, String)>)>,
}

impl PageList {
    /// A list that starts with `query` typed.
    pub(crate) fn new(query: String) -> PageList {
        PageList { query, ..PageList::default() }
    }

    /// The id of the page marked, when the text finds one.
    pub(crate) fn marked(&self) -> Option<String> {
        self.found.as_ref().and_then(|f| f.1.get(self.selected)).map(|f| f.0.clone())
    }
}

pub(crate) fn picker_id() -> Id {
    Id::unique("nc-page-picker")
}

impl NotecraftApp {
    /// Reads what the open page's links point at and who links to it, when either may differ.
    pub(crate) fn sync_links(&mut self) {
        // Asking while the index is being built would hold the frame until it is.
        if self.session.index_status() == IndexStatus::Building {
            return;
        }
        let Some(page) = self.page.as_ref() else { return };
        let turned = self.links.page != page.id;
        if !(turned || self.links.stale || self.links.text_changed) {
            return;
        }
        let id = page.id.clone();
        let (mut defs, mut texts) = (String::new(), Vec::new());
        if let Body::Blocks(blocks) = &page.body {
            for b in blocks {
                if b.kind == BlockType::Raw {
                    defs.push_str(&b.text);
                    defs.push_str("\n\n");
                } else {
                    texts.push(b.text.as_str());
                }
            }
        }
        let defs = reference_definitions(&defs);
        let mut dests: Vec<String> = texts.iter().flat_map(|t| spans(t, &defs)).map(|s| s.dest).collect();
        dests.sort();
        dests.dedup();
        // Only a link to a Markdown file can name a page.
        dests.retain(|d| d.to_ascii_lowercase().contains(".md"));
        let known = !turned && !self.links.stale && dests.iter().all(|d| self.links.targets.contains_key(d));
        self.links.text_changed = false;
        self.links.defs = defs;
        if !known {
            let asked: Vec<&str> = dests.iter().map(String::as_str).collect();
            // A failure leaves the links drawn as they are written: none is called broken.
            let found = if asked.is_empty() { Vec::new() } else { self.session.link_targets(&id, &asked).unwrap_or_default() };
            self.links.targets = dests.iter().cloned().zip(found).collect();
        }
        // Typing in a page does not change who links to it.
        if turned || self.links.stale {
            self.links.page.clone_from(&id);
            self.links.stale = false;
            self.links.backlinks.clear();
            self.links.failed = None;
            match self.session.run("link.backlinks", &json!({ "page": id }), &Actor::app()) {
                Ok(v) => {
                    let text = |b: &Value, key: &str| b.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
                    self.links.backlinks = v
                        .get("backlinks")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .map(|b| Backlink { page: text(b, "page"), title: text(b, "title"), snippet: text(b, "snippet") })
                        .collect();
                }
                Err(e) => self.links.failed = Some(e.message),
            }
        }
    }

    /// The links of `text`, a block of the open page.
    pub(crate) fn spans_of(&self, text: &str) -> Vec<Span> {
        spans(text, self.links.defs())
    }

    /// The widgets of the links of block `n`, over their words.
    pub(crate) fn link_widgets(&self, ui: &mut Ui, n: usize, block: Id, text: &str, place: (&Galley, Pos2, Rect), acts: &mut Vec<LinkAct>) {
        use craft_theme::ColorToken as C;
        let (galley, origin, row) = place;
        for (k, span) in self.spans_of(text).into_iter().enumerate() {
            let (why, broken) = match self.links.target(&span.dest) {
                Some(LinkTarget::Page { trashed: false, title, .. }) => (format!("{}: {title}", tr("Opens the page")), false),
                Some(LinkTarget::Page { trashed: true, .. }) => (tr("In trash").to_owned(), false),
                Some(LinkTarget::Broken) => (tr("Linked page not found").to_owned(), true),
                _ => continue,
            };
            let words: String = text.chars().skip(span.words.start).take(span.words.len()).collect();
            for (i, rect) in rects(galley, &span.words).into_iter().enumerate() {
                let rect = rect.translate(origin.to_vec2());
                let resp = ui.interact(rect, block.with(("link", k, i)), Sense::CLICK);
                if i == 0 {
                    resp.widget_info(|| WidgetInfo::labeled(Role::Link, true, &words));
                    ui.ctx().accesskit_node_builder(resp.id, |node| {
                        node.set_role(Role::Link);
                        node.set_description(why.clone());
                    });
                    if broken {
                        // A warning mark at the end of the row: colour and strike are not all.
                        let side = self.metrics.body_size * 0.8;
                        let c = pos2(row.max.x - side, rect.center().y);
                        let colour = self.colour(C::TextNormal, ui.visuals().text_color());
                        let points = vec![c + vec2(0.0, -side / 2.0), c + vec2(side / 2.0, side / 2.0), c + vec2(-side / 2.0, side / 2.0)];
                        ui.painter().add(egui::Shape::closed_line(points, Stroke::new(self.metrics.stroke_thin, colour)));
                        ui.painter()
                            .line_segment([c + vec2(0.0, -side / 6.0), c + vec2(0.0, side / 5.0)], Stroke::new(self.metrics.stroke_thin, colour));
                        ui.painter().circle_filled(c + vec2(0.0, side / 3.0), self.metrics.stroke_thin, colour);
                    }
                }
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(&why);
                if resp.secondary_clicked() {
                    acts.push(LinkAct::Menu(n, span.clone()));
                } else if resp.clicked() {
                    let shift = ui.input(|i| i.modifiers.shift);
                    match resp.interact_pointer_pos().filter(|_| shift) {
                        Some(p) => acts.push(LinkAct::Extend(n, galley.cursor_from_pos(p - origin))),
                        None => acts.push(LinkAct::Follow(n, span.clone())),
                    }
                }
            }
        }
    }

    pub(crate) fn follow(&mut self, n: usize, span: &Span) {
        match self.links.target(&span.dest).cloned() {
            Some(LinkTarget::Page { id, trashed: false, .. }) => {
                let _ = self.run_command(UI_OPEN_PAGE, &json!({ "page": id }));
            }
            Some(LinkTarget::Page { trashed: true, .. }) => {
                let _ = self.run_command(UI_TRASH, &json!({}));
            }
            Some(LinkTarget::Broken) => self.open_menu(n, span),
            _ => {}
        }
    }

    pub(crate) fn open_menu(&mut self, n: usize, span: &Span) {
        let Some(block) = self.block_id(n) else { return };
        self.editor.close_panels();
        self.editor.menu = Some(Menu { block, at: span.words.start, dest: span.dest.clone(), new: true });
    }

    /// `ui.linkMenu`: the menu of the link at the caret.
    pub(crate) fn link_menu_at_caret(&mut self) -> bool {
        let Some((n, from, _)) = self.caret() else { return false };
        let Some(text) = self.block_text(n) else { return false };
        let Some(span) = self.spans_of(&text).into_iter().find(|s| s.whole.start <= from && from <= s.whole.end) else { return false };
        self.open_menu(n, &span);
        true
    }

    /// Whether the focus went back into the text or the page: a panel under a block is given up.
    fn focus_left(&self, ui: &Ui) -> bool {
        ui.memory(|m| m.focused()).is_some_and(|f| f == crate::shell::page_id() || self.is_block_widget(f))
    }

    /// The menu of a link, under its block.
    pub(crate) fn link_menu(&mut self, ui: &mut Ui, n: usize) {
        let here = self.block_id(n);
        let Some(mut menu) = self.editor.menu.take_if(|m| Some(&m.block) == here.as_ref()) else { return };
        if !menu.new && self.focus_left(ui) {
            return;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.editor.refocus = Some(n);
            ui.ctx().request_repaint();
            return;
        }
        let target = self.links.target(&menu.dest).cloned();
        let editable = self.can_edit();
        let (mut open, mut repoint, mut remove) = (false, false, false);
        if target == Some(LinkTarget::Broken) {
            ui.label(tr("Linked page not found"));
        }
        ui.horizontal_wrapped(|ui| {
            let mut first = menu.new;
            let mut button = |ui: &mut Ui, label: &str| {
                let resp = ui.button(tr(label));
                if first {
                    resp.request_focus();
                    resp.scroll_to_me(None);
                    first = false;
                }
                resp.clicked()
            };
            match &target {
                Some(LinkTarget::Page { trashed: false, .. }) => open = button(ui, "Open page"),
                Some(LinkTarget::Page { trashed: true, .. }) => open = button(ui, "Open trash"),
                _ => {}
            }
            if editable {
                repoint = button(ui, "Link to another page…");
                remove = button(ui, "Remove link");
            }
        });
        if menu.new {
            menu.new = false;
            ui.ctx().request_repaint();
        }
        let span = Span { words: menu.at..menu.at, whole: menu.at..menu.at, dest: menu.dest.clone() };
        if open {
            self.follow(n, &span);
        } else if repoint {
            self.editor.picker = Some(Picker { block: menu.block, purpose: Purpose::Repoint { at: menu.at }, list: PageList::default(), new: true });
            ui.ctx().request_repaint();
        } else if remove {
            if self.select(n, menu.at, menu.at) {
                let _ = self.run_command("text.setLink", &json!({ "url": null }));
            }
            self.editor.refocus = Some(n);
            ui.ctx().request_repaint();
        } else {
            self.editor.menu = Some(menu);
        }
    }

    /// Opens the picker when what was just typed asks for it: `@` at the start of a word, or `[[`
    /// (SPEC §5.1.5).
    pub(crate) fn picker_trigger(&mut self, typed: &str) {
        let Some((n, from, to)) = self.caret().filter(|c| c.1 == c.2) else { return };
        let Some(text) = self.block_text(n) else { return };
        let before: Vec<char> = text.chars().take(from).collect();
        let mut back = before.iter().rev();
        let len = match (typed.chars().last(), back.next(), back.next()) {
            (Some('@'), Some('@'), b) if b.is_none_or(|c| c.is_whitespace() || *c == '(') => 1,
            (Some('['), Some('['), Some('[')) => 2,
            _ => return,
        };
        if in_code(&text, to - len, to) || self.registry.get("text.setLink").is_none() {
            return;
        }
        let Some(block) = self.block_id(n) else { return };
        self.editor.close_panels();
        self.editor.picker = Some(Picker { block, purpose: Purpose::Mention { at: from - len, len }, list: PageList::default(), new: true });
    }

    /// The pages `list` finds, as buttons; arrows move and `enter` takes the one marked. Gives the
    /// id of the page taken.
    pub(crate) fn page_list(&mut self, ui: &mut Ui, list: &mut PageList, keys: (bool, bool), enter: bool) -> Option<String> {
        if list.found.as_ref().is_none_or(|(q, _)| *q != list.query) {
            let mut found = self.find_pages(&list.query);
            found.truncate(PICKER_ROWS);
            list.found = Some((list.query.clone(), found));
            list.selected = 0;
        }
        let found = list.found.as_ref().map(|f| f.1.clone()).unwrap_or_default();
        let count = found.len().max(1);
        let (down, up) = keys;
        list.selected = (list.selected + usize::from(down) + if up { count - 1 } else { 0 }) % count;
        let mut taken = if enter { found.get(list.selected).map(|f| f.0.clone()) } else { None };
        if found.is_empty() {
            let said = ui.label(tr("No page found"));
            ui.ctx().accesskit_node_builder(said.id, |n| n.set_live(egui::accesskit::Live::Polite));
        }
        for (i, (id, title)) in found.iter().enumerate() {
            let marked = i == list.selected;
            let text = if marked { egui::RichText::new(title).strong() } else { egui::RichText::new(title) };
            if ui.add(egui::Button::new(text).selected(marked)).clicked() {
                taken = Some(id.clone());
            }
        }
        taken
    }

    /// The page picker under its block: Enter or a click takes a page, Escape closes it and leaves
    /// what was typed; the focus goes back to the text.
    pub(crate) fn picker_ui(&mut self, ui: &mut Ui, n: usize) {
        let here = self.block_id(n);
        let Some(mut picker) = self.editor.picker.take_if(|p| Some(&p.block) == here.as_ref()) else { return };
        if !picker.new && self.focus_left(ui) {
            return;
        }
        // egui drops the focus on Escape before the widgets are drawn.
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.editor.refocus = Some(n);
            ui.ctx().request_repaint();
            return;
        }
        let id = picker_id();
        let had = ui.memory(|m| m.has_focus(id));
        let keys = ui.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::ArrowDown), i.consume_key(Modifiers::NONE, Key::ArrowUp)));
        let enter = had && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        let label = ui.label(tr("Link to page"));
        let resp = ui.add(egui::TextEdit::singleline(&mut picker.list.query).id(id).desired_width(f32::INFINITY)).labelled_by(label.id);
        if picker.new {
            resp.request_focus();
            resp.scroll_to_me(None);
            picker.new = false;
            ui.ctx().request_repaint();
        }
        let Some(page) = self.page_list(ui, &mut picker.list, keys, enter) else {
            self.editor.picker = Some(picker);
            return;
        };
        match picker.purpose {
            Purpose::Mention { at, len } => self.mention(n, at, len, &page),
            Purpose::Repoint { at } => {
                if self.select(n, at, at) {
                    let _ = self.run_command("text.setLink", &json!({ "page": page }));
                }
            }
        }
        self.editor.refocus = Some(n);
        ui.ctx().request_repaint();
    }

    /// Puts a mention of `page` where the `len` characters from `at` opened the picker, as one
    /// undo step.
    fn mention(&mut self, n: usize, at: usize, len: usize, page: &str) {
        let Some((open, block)) = self.page.as_ref().map(|p| p.id.clone()).zip(self.block_id(n)) else { return };
        // The link goes in before what was typed, which is then taken out: taking it out first
        // could leave a space at the end of the block, which the file would keep as a reference.
        let mut commands = vec![
            ("select.set".to_owned(), json!({ "page": open, "block": block, "from": at, "to": at })),
            ("text.setLink".to_owned(), json!({ "page": page })),
        ];
        commands.extend((0..len).map(|_| ("text.delete".to_owned(), json!({ "direction": "forward", "unit": "char" }))));
        match self.session.batch(&commands, &Actor::app()) {
            Ok(_) => self.status.clear(),
            Err(e) => self.status = e.message,
        }
        self.reload_page();
        self.refresh_source();
    }

    /// "Linked from", at the bottom of the page (SPEC §5.1.10).
    pub(crate) fn backlinks_ui(&mut self, ui: &mut Ui, acts: &mut Vec<LinkAct>) {
        if self.links.backlinks.is_empty() && self.links.failed.is_none() {
            return;
        }
        ui.add_space(self.metrics.gap * 2.0);
        ui.separator();
        ui.label(egui::RichText::new(tr("Linked from")).strong());
        if let Some(why) = &self.links.failed {
            ui.label(why);
        }
        for (i, b) in self.links.backlinks.iter().enumerate() {
            ui.push_id(("nc-backlink", i), |ui| {
                let title = if b.title.is_empty() { tr("Untitled") } else { b.title.as_str() };
                if ui.button(title).clicked() {
                    acts.push(LinkAct::OpenPage(b.page.clone()));
                }
                ui.add(egui::Label::new(egui::RichText::new(&b.snippet).small()).truncate());
            });
        }
    }

    pub(crate) fn block_id(&self, n: usize) -> Option<String> {
        self.blocks().and_then(|(_, b)| b.get(n)).map(|b| b.id.clone())
    }

    pub(crate) fn block_text(&self, n: usize) -> Option<String> {
        self.blocks().and_then(|(_, b)| b.get(n)).map(|b| b.text.clone())
    }
}
