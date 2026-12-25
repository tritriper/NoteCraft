//! Page links in the window (US-L1-09, SPEC §5.1.10): what each link of the open page points at,
//! a click that follows it, the menu of a link, the page picker and "Linked from". What a link
//! points at and who links here are the engine's (`Session::link_targets`, `link.backlinks`);
//! every change is a command.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use egui::accesskit::Role;
use egui::text::CCursor;
use egui::{Galley, Id, Key, Modifiers, OpenUrl, Pos2, Rect, Sense, Stroke, Ui, WidgetInfo, pos2, vec2};
use notecraft_engine::{Actor, Address, IndexStatus, LinkTarget, address};
use notecraft_md::{Shown, Side, autolinks_in, in_code, inline_links, runs_in};
use serde_json::{Value, json};

use crate::app::{Body, NotecraftApp, View, tr};
use crate::commands::{UI_OPEN_PAGE, UI_TRASH};
use crate::editor::{BlockType, has_view};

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
    pub(crate) fn target(&self, dest: &str) -> Option<&LinkTarget> {
        self.targets.get(dest)
    }
}

/// A link of a block's text: its words and where it goes.
#[derive(Debug, Clone)]
pub(crate) struct Span {
    /// Its words, in characters of the text with its signs.
    words: Range<usize>,
    /// The same, in characters of the text as it is shown.
    pub(crate) seen: Range<usize>,
    /// The whole link, in characters of the text with its signs.
    pub(crate) whole: Range<usize>,
    /// The words as they are shown.
    said: String,
    pub(crate) dest: String,
}

/// The links of a block's text, in order, read in one pass however many there are.
pub(crate) fn spans(text: &str, defs: &str, shown: &Shown) -> Vec<Span> {
    if !text.contains([']', '<']) {
        return Vec::new();
    }
    let mut links: Vec<(Range<usize>, String, bool)> = inline_links(text, defs).into_iter().map(|(whole, link)| (whole, link.dest, false)).collect();
    links.extend(autolinks_in(text, defs).into_iter().map(|(whole, dest)| (whole, dest, true)));
    links.sort_by_key(|(whole, ..)| whole.start);
    let runs = runs_in(text, defs);
    let mut words = runs.iter().filter(|r| r.link && !r.markup).peekable();
    // Byte positions are turned into character positions going forward only.
    let (mut byte, mut chars) = (0, 0);
    let mut chars_to = |to: usize| {
        chars += text.get(byte..to).map_or(0, |s| s.chars().count());
        byte = byte.max(to);
        chars
    };
    let mut out = Vec::with_capacity(links.len());
    for (whole, dest, auto) in links {
        while words.next_if(|r| r.range.start < whole.start).is_some() {}
        let mut found: Option<Range<usize>> = None;
        while let Some(run) = words.next_if(|r| r.range.end <= whole.end) {
            found = Some(found.map_or(run.range.clone(), |f| f.start..run.range.end));
        }
        let Some(mut found) = found else { continue };
        if auto {
            // The words of an autolink are what stands between its brackets.
            found = whole.start + 1..whole.end.saturating_sub(1).max(whole.start + 1);
        }
        let start = chars_to(whole.start);
        let from = chars_to(found.start);
        let to = chars_to(found.end);
        let end = chars_to(whole.end);
        let seen = shown.to_shown(from)..shown.end_to_shown(to);
        let said = shown.text().chars().skip(seen.start).take(seen.len()).collect();
        out.push(Span { words: from..to, seen, whole: start..end, said, dest });
    }
    out
}

/// Where the words of each of `spans` are drawn, one rectangle per row, in one pass over the text.
fn rects(galley: &Galley, spans: &[Span]) -> Vec<Vec<Rect>> {
    let mut out: Vec<Vec<Rect>> = vec![Vec::new(); spans.len()];
    let (mut at, mut next) = (0, 0);
    for row in &galley.rows {
        let mut found: Option<(usize, Rect)> = None;
        for glyph in &row.glyphs {
            while spans.get(next).is_some_and(|s| s.seen.end <= at) {
                next += 1;
            }
            if spans.get(next).is_some_and(|s| s.seen.contains(&at)) {
                let rect = glyph.logical_rect().translate(row.pos.to_vec2());
                found = match found {
                    Some((k, r)) if k == next => Some((k, r.union(rect))),
                    other => {
                        if let Some((k, r)) = other
                            && let Some(list) = out.get_mut(k)
                        {
                            list.push(r);
                        }
                        Some((next, rect))
                    }
                };
            }
            at += 1;
        }
        at += usize::from(row.ends_with_newline);
        if let Some((k, r)) = found
            && let Some(list) = out.get_mut(k)
        {
            list.push(r);
        }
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

const INVALID: &str = "This address cannot be opened: it is not a well-formed address.";

/// What is said of a link that more than one file claims.
const AMBIGUOUS: &str = "Several files claim this page: resolve the conflict, or link to another page.";

/// Where following a link leads.
#[derive(Debug, Clone)]
enum Aim {
    Page {
        id: String,
        title: String,
    },
    Trashed,
    Broken,
    /// Two files claim it.
    Ambiguous,
    /// A file of the workspace that is not a page.
    File,
    /// An address that opens on a click.
    Web(String),
    /// An address of another scheme: asked first.
    Ask(String),
    Never,
    /// An address that does not parse.
    Invalid,
}

/// `text` with the characters that would hide or reorder what it says written as their numbers.
fn visible(text: &str) -> String {
    let hides = |c: char| c.is_control() || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}');
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if hides(c) {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

/// The question asked before an address of another scheme opens.
#[derive(Debug)]
pub(crate) struct Ask {
    pub(crate) block: String,
    url: String,
    /// The block's text when it was asked.
    text: String,
    new: bool,
}

/// Why a link does not lead to a page to read.
#[derive(Debug, Clone, Copy)]
enum Gone {
    Broken,
    Trashed,
}

/// The menu of one link.
#[derive(Debug)]
pub(crate) struct Menu {
    pub(crate) block: String,
    /// A character inside the link.
    at: usize,
    dest: String,
    /// The block's text when the menu opened: the character means nothing in another.
    text: String,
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
    pub(crate) block: String,
    purpose: Purpose,
    /// The block's text when the picker opened: its offsets mean nothing in another.
    text: String,
    list: PageList,
    new: bool,
}

/// A text and the pages it finds.
#[derive(Debug, Default)]
pub(crate) struct PageList {
    pub(crate) query: String,
    selected: usize,
    /// Nothing is marked until the arrows choose: Enter means something else.
    optional: bool,
    chosen: bool,
    /// The arrows chose the entry marked: it is read, and not the field.
    arrows: bool,
    found: Option<(String, Vec<(String, String)>)>,
}

impl PageList {
    /// A list that starts with `query` typed.
    pub(crate) fn new(query: String) -> PageList {
        PageList { query, ..PageList::default() }
    }

    /// Whether a page is taken only once the arrows marked one.
    pub(crate) fn set_optional(&mut self, optional: bool) {
        self.optional = optional;
    }

    /// The id of the page marked, when the text finds one.
    pub(crate) fn marked(&self) -> Option<String> {
        if self.optional && !self.chosen {
            return None;
        }
        self.found.as_ref().and_then(|f| f.1.get(self.selected)).map(|f| f.0.clone())
    }
}

pub(crate) fn picker_id() -> Id {
    Id::unique("nc-page-picker")
}

impl NotecraftApp {
    /// Where the link to `dest` leads; none: nothing to follow (a heading, a path that names
    /// nothing), or not yet known.
    fn aim(&self, dest: &str) -> Option<Aim> {
        match address(dest) {
            Address::Open(url) => Some(Aim::Web(url)),
            Address::Ask(url) => Some(Aim::Ask(url)),
            Address::Never => Some(Aim::Never),
            Address::Invalid => Some(Aim::Invalid),
            Address::Local => match self.links.target(dest)? {
                LinkTarget::Page { trashed: true, .. } => Some(Aim::Trashed),
                LinkTarget::Page { id, title, .. } => Some(Aim::Page { id: id.clone(), title: title.clone() }),
                LinkTarget::Broken => Some(Aim::Broken),
                LinkTarget::Ambiguous => Some(Aim::Ambiguous),
                LinkTarget::File => Some(Aim::File),
                LinkTarget::Other => None,
            },
        }
    }

    /// Reads what the open page's links point at and who links to it, when either may differ.
    pub(crate) fn sync_links(&mut self) {
        let Some(page) = self.page.as_ref() else { return };
        let turned = self.links.page != page.id;
        let building = self.session.index_status() == IndexStatus::Building;
        // Nothing read of another page, or before the files changed, is shown for this one.
        if turned || (building && self.links.stale) {
            self.links.targets.clear();
            self.links.backlinks.clear();
            self.links.failed = None;
        }
        // Asking while the index is being built would hold the frame until it is.
        if building {
            return;
        }
        if !(turned || self.links.stale || self.links.text_changed) {
            return;
        }
        let id = page.id.clone();
        let mut dests: Vec<String> = Vec::new();
        if let Body::Blocks(blocks) | Body::Cut(blocks) = &page.body {
            for b in blocks.iter().filter(|b| !matches!(b.kind, BlockType::Raw | BlockType::Code)) {
                dests.extend(self.spans_of(&b.text).iter().map(|s| s.dest.clone()));
            }
        }
        dests.sort();
        dests.dedup();
        // An address is judged on its own; only a path can name a page or a file.
        dests.retain(|d| address(d) == Address::Local);
        self.links.text_changed = false;
        if turned || self.links.stale {
            self.links.targets.clear();
        }
        let asked: Vec<&str> = dests.iter().map(String::as_str).filter(|d| !self.links.targets.contains_key(*d)).collect();
        if !asked.is_empty() {
            // A failure leaves the links drawn as they are written: none is called broken.
            let found = self.session.link_targets(&id, &asked).unwrap_or_default();
            let new: Vec<(String, LinkTarget)> = asked.iter().map(|d| (*d).to_owned()).zip(found).collect();
            self.links.targets.extend(new);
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
    pub(crate) fn spans_of(&self, text: &str) -> Arc<[Span]> {
        self.editor.links_of(text)
    }

    /// The widgets of the links of block `n`, over their words.
    pub(crate) fn link_widgets(&self, ui: &mut Ui, n: usize, block: Id, text: &str, place: (&Galley, Pos2, Rect), acts: &mut Vec<LinkAct>) {
        let (galley, origin, row) = place;
        let spans = self.spans_of(text);
        // Without a caret (a read-only workspace) the links themselves take the keyboard's focus.
        let sense = if self.can_edit() { Sense::CLICK } else { Sense::CLICK | Sense::FOCUSABLE };
        for (k, (span, rects)) in spans.iter().zip(rects(galley, &spans)).enumerate() {
            let (why, state) = match self.aim(&span.dest) {
                Some(Aim::Page { title, .. }) => (format!("{}: {title}", tr("Opens the page")), None),
                Some(Aim::Trashed) => (tr("In trash").to_owned(), Some(Gone::Trashed)),
                Some(Aim::Broken) => (tr("Linked page not found").to_owned(), Some(Gone::Broken)),
                Some(Aim::Ambiguous) => (tr(AMBIGUOUS).to_owned(), Some(Gone::Broken)),
                Some(Aim::File) => (tr("A file of the workspace").to_owned(), None),
                Some(Aim::Web(url)) => (format!("{}: {}", tr("Opens the address"), visible(&url)), None),
                Some(Aim::Ask(url)) => (format!("{}: {}", tr("Asks before opening"), visible(&url)), None),
                Some(Aim::Never) => (tr("This address is never opened.").to_owned(), None),
                Some(Aim::Invalid) => (tr(INVALID).to_owned(), None),
                None => continue,
            };
            for (i, rect) in rects.into_iter().enumerate() {
                let rect = rect.translate(origin.to_vec2());
                let resp = ui.interact(rect, block.with(("link", k, i)), if i == 0 { sense } else { Sense::CLICK });
                if i == 0 {
                    resp.widget_info(|| WidgetInfo::labeled(Role::Link, true, &span.said));
                    ui.ctx().accesskit_node_builder(resp.id, |node| {
                        node.set_role(Role::Link);
                        node.set_description(why.clone());
                    });
                    if let Some(state) = state {
                        self.gone_mark(ui, block.with(("gone", k)), pos2(row.max.x, rect.center().y), state);
                    }
                }
                if resp.has_focus() {
                    let line = self.colour(craft_theme::ColorToken::LineFocus, ui.visuals().selection.stroke.color);
                    ui.painter().rect_stroke(rect, self.metrics.radius, Stroke::new(self.metrics.focus_width, line), egui::StrokeKind::Outside);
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

    /// The width kept free at the end of a block's rows for [`gone_mark`](Self::gone_mark).
    pub(crate) fn gone_width(&self, text: &str) -> f32 {
        let m = self.metrics;
        let mark = |span: &Span| match self.links.target(&span.dest) {
            Some(LinkTarget::Page { trashed: true, .. }) => m.body_size * 1.6 + tr("In trash").chars().count() as f32 * m.caption_size * 0.6 + m.gap,
            Some(LinkTarget::Broken | LinkTarget::Ambiguous) => m.body_size * 1.6 + m.gap,
            _ => 0.0,
        };
        self.spans_of(text).iter().map(mark).fold(0.0, f32::max)
    }

    /// The mark at the end of the row of a link that leads nowhere or into the trash, so that colour
    /// and line are not all that says it: a warning sign, or the words "In trash".
    fn gone_mark(&self, ui: &mut Ui, id: Id, end: Pos2, state: Gone) {
        use craft_theme::ColorToken as C;
        let m = self.metrics;
        let colour = self.colour(C::TextNormal, ui.visuals().text_color());
        let side = m.body_size * 0.8;
        match state {
            Gone::Broken => {
                let c = end - vec2(side, 0.0);
                let stroke = Stroke::new(m.stroke_thin, colour);
                let points = vec![c + vec2(0.0, -side / 2.0), c + vec2(side / 2.0, side / 2.0), c + vec2(-side / 2.0, side / 2.0)];
                ui.painter().add(egui::Shape::closed_line(points, stroke));
                ui.painter().line_segment([c + vec2(0.0, -side / 6.0), c + vec2(0.0, side / 5.0)], stroke);
                ui.painter().circle_filled(c + vec2(0.0, side / 3.0), m.stroke_thin, colour);
            }
            Gone::Trashed => {
                let font = egui::FontId::proportional(m.caption_size);
                let drawn = ui.painter().text(end - vec2(side * 2.0, 0.0), egui::Align2::RIGHT_CENTER, tr("In trash"), font, colour);
                let resp = ui.interact(drawn, id, Sense::hover());
                resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, tr("In trash")));
            }
        }
    }

    pub(crate) fn follow(&mut self, ctx: &egui::Context, n: usize, span: &Span) {
        match self.aim(&span.dest) {
            Some(Aim::Page { id, .. }) => {
                let _ = self.run_command(UI_OPEN_PAGE, &json!({ "page": id }));
            }
            Some(Aim::Trashed) => {
                let _ = self.run_command(UI_TRASH, &json!({}));
            }
            Some(Aim::Broken | Aim::Ambiguous) => self.open_menu(n, span),
            Some(Aim::File) => self.status = tr("Opening a file from a link is not available yet.").to_owned(),
            Some(Aim::Web(url)) => self.hand_over(ctx, url),
            Some(Aim::Ask(url)) => {
                let Some((block, text)) = self.block_id(n).zip(self.block_text(n)) else { return };
                self.editor.close_panels();
                self.editor.ask = Some(Ask { block, url, text, new: true });
                ctx.request_repaint();
            }
            Some(Aim::Never) => self.status = tr("This address is never opened.").to_owned(),
            Some(Aim::Invalid) => self.status = tr(INVALID).to_owned(),
            None => {}
        }
    }

    /// Asks the system to open `url`, an address the engine parsed. Whether anything opens cannot
    /// be known, so what was asked for is said.
    fn hand_over(&mut self, ctx: &egui::Context, url: String) {
        let said = tr("Asked the system to open this address; if nothing opens, copy it from the link menu");
        self.status = format!("{said}: {}", visible(&url));
        ctx.open_url(OpenUrl::new_tab(url));
    }

    /// The question before an address of another scheme opens, under its block: the whole address,
    /// Cancel first.
    pub(crate) fn ask_ui(&mut self, ui: &mut Ui, n: usize) {
        let here = self.block_id(n);
        let Some(mut ask) = self.editor.ask.take_if(|a| Some(&a.block) == here.as_ref()) else { return };
        if (!ask.new && self.focus_left(ui)) || self.block_text(n).as_deref() != Some(ask.text.as_str()) {
            return;
        }
        let escape = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let said = ui.label(tr("Open this address?"));
        ui.ctx().accesskit_node_builder(said.id, |n| n.set_live(egui::accesskit::Live::Polite));
        ui.add(egui::Label::new(visible(&ask.url)).wrap());
        let (mut open, mut cancel) = (false, escape);
        ui.horizontal_wrapped(|ui| {
            let resp = ui.button(tr("Cancel"));
            if ask.new {
                resp.request_focus();
                resp.scroll_to_me(None);
            }
            cancel |= resp.clicked();
            open = ui.button(tr("Open address")).clicked();
        });
        if ask.new {
            ask.new = false;
            ui.ctx().request_repaint();
        }
        if open {
            self.hand_over(ui.ctx(), ask.url.clone());
        }
        if open || cancel {
            self.editor.refocus = Some(n);
            ui.ctx().request_repaint();
        } else {
            self.editor.ask = Some(ask);
        }
    }

    pub(crate) fn open_menu(&mut self, n: usize, span: &Span) {
        let Some((block, text)) = self.block_id(n).zip(self.block_text(n)) else { return };
        self.editor.close_panels();
        self.editor.menu = Some(Menu { block, at: span.words.start, dest: span.dest.clone(), text, new: true });
    }

    /// Whether the page's blocks are on screen: a menu under one of them can be seen.
    pub(crate) fn page_in_sight(&self) -> bool {
        self.page.is_some() && self.source.is_none() && self.view == View::Page && self.layout.editor.is_some()
    }

    /// `ui.linkMenu`: the menu of the link at the caret.
    pub(crate) fn link_menu_at_caret(&mut self) -> bool {
        let Some((n, from, _)) = self.caret() else { return false };
        // What code or a block shown as source holds is shown as it is written.
        if self.blocks().and_then(|(_, b)| b.get(n)).is_some_and(|b| !has_view(b)) {
            return false;
        }
        let Some(text) = self.block_text(n) else { return false };
        let Some(span) = self.spans_of(&text).iter().find(|s| s.whole.start <= from && from <= s.whole.end).cloned() else { return false };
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
        if (!menu.new && self.focus_left(ui)) || self.block_text(n).as_deref() != Some(menu.text.as_str()) {
            return;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.editor.refocus = Some(n);
            ui.ctx().request_repaint();
            return;
        }
        let aim = self.aim(&menu.dest);
        let editable = self.can_edit();
        let (mut open, mut edit, mut copy, mut repoint, mut remove) = (false, false, false, false, false);
        match aim {
            Some(Aim::Broken) => drop(ui.label(tr("Linked page not found"))),
            Some(Aim::Ambiguous) => drop(ui.label(tr(AMBIGUOUS))),
            Some(Aim::Never) => drop(ui.label(tr("This address is never opened."))),
            Some(Aim::Invalid) => drop(ui.label(tr(INVALID))),
            _ => {}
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
            match &aim {
                Some(Aim::Page { .. }) => open = button(ui, "Open page"),
                Some(Aim::Trashed) => open = button(ui, "Open trash"),
                Some(Aim::Web(_) | Aim::Ask(_)) => open = button(ui, "Open address"),
                _ => {}
            }
            if editable {
                edit = button(ui, "Edit link");
            }
            copy = button(ui, "Copy address");
            if editable {
                repoint = button(ui, "Link to another page…");
                remove = button(ui, "Remove link");
            }
        });
        if menu.new {
            menu.new = false;
            ui.ctx().request_repaint();
        }
        let span = Span { words: menu.at..menu.at, seen: 0..0, whole: menu.at..menu.at, said: String::new(), dest: menu.dest.clone() };
        if open {
            self.follow(ui.ctx(), n, &span);
        } else if edit {
            if self.select(n, menu.at, menu.at) {
                self.open_link_field();
                ui.ctx().request_repaint();
            }
        } else if copy {
            ui.ctx().copy_text(menu.dest);
            self.status = tr("Address copied.").to_owned();
            self.editor.refocus = Some(n);
            ui.ctx().request_repaint();
        } else if repoint {
            let purpose = Purpose::Repoint { at: menu.at };
            self.editor.picker = Some(Picker { block: menu.block, purpose, text: menu.text, list: PageList::default(), new: true });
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
        let Some((n, from, to)) = self.seen_caret().filter(|c| c.1 == c.2) else { return };
        let Some((view, text)) = self.view_at(n).zip(self.block_text(n)) else { return };
        let before: Vec<char> = view.text().chars().take(from).collect();
        let mut back = before.iter().rev();
        let len = match (typed.chars().last(), back.next(), back.next()) {
            (Some('@'), Some('@'), b) if b.is_none_or(|c| c.is_whitespace() || *c == '(') => 1,
            (Some('['), Some('['), Some('[')) => 2,
            _ => return,
        };
        let at = from - len;
        if self.holds_no_menu(&text, view.start_of(at), view.to_source(to, Side::Before)) {
            return;
        }
        self.open_mention_picker(n, at, len, text);
    }

    /// Whether the source characters `[from, to)` of `text`, typed to open a menu, stand in code or
    /// in a link. A link is judged on the text without them: they may have broken it.
    pub(crate) fn holds_no_menu(&self, text: &str, from: usize, to: usize) -> bool {
        let without: String = text.chars().take(from).chain(text.chars().skip(to)).collect();
        self.spans_of(&without).iter().any(|s| s.whole.start < from && from < s.whole.end) || in_code(text, from, to)
    }

    /// The page picker whose page takes the place of the `len` shown characters from `at` of block
    /// `n`.
    pub(crate) fn open_mention_picker(&mut self, n: usize, at: usize, len: usize, text: String) {
        if self.registry.get("text.setLink").is_none() {
            return;
        }
        let Some(block) = self.block_id(n) else { return };
        self.editor.close_panels();
        self.editor.picker = Some(Picker { block, purpose: Purpose::Mention { at, len }, text, list: PageList::default(), new: true });
    }

    /// The pages `list` finds, as buttons; arrows move and `enter` takes the one marked. Gives the
    /// id of the page taken. `field` is where the person types.
    pub(crate) fn page_list(&mut self, ui: &mut Ui, list: &mut PageList, keys: (bool, bool), enter: bool, field: Id) -> Option<String> {
        if list.found.as_ref().is_none_or(|(q, _)| *q != list.query) {
            let mut found = self.find_pages(&list.query);
            found.truncate(PICKER_ROWS);
            list.found = Some((list.query.clone(), found));
            list.selected = 0;
            list.chosen = false;
            list.arrows = false;
        }
        let found = list.found.as_ref().map(|f| f.1.clone()).unwrap_or_default();
        let count = found.len().max(1);
        let (down, up) = keys;
        list.arrows |= down || up;
        let read = list.arrows.then_some(field);
        if list.optional && !list.chosen && (down || up) {
            list.chosen = true;
            list.selected = if down { 0 } else { count - 1 };
        } else {
            list.selected = (list.selected + usize::from(down) + if up { count - 1 } else { 0 }) % count;
        }
        let none = list.optional && !list.chosen;
        let mut taken = if enter && !none { found.get(list.selected).map(|f| f.0.clone()) } else { None };
        if found.is_empty() {
            let said = ui.label(tr("No page found"));
            ui.ctx().accesskit_node_builder(said.id, |n| n.set_live(egui::accesskit::Live::Polite));
        }
        ui.scope(|ui| {
            crate::spoken::list(ui, tr("Pages found"));
            for (i, (id, title)) in found.iter().enumerate() {
                let marked = !none && i == list.selected;
                let text = if marked { egui::RichText::new(title).strong() } else { egui::RichText::new(title) };
                let entry = ui.add(egui::Button::new(text).selected(marked));
                crate::spoken::option(ui.ctx(), entry.id, marked, read);
                if entry.clicked() {
                    taken = Some(id.clone());
                }
            }
        });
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
        let Some(page) = self.page_list(ui, &mut picker.list, keys, enter, id) else {
            self.editor.picker = Some(picker);
            return;
        };
        match picker.purpose {
            _ if self.block_text(n).as_deref() != Some(picker.text.as_str()) => {
                self.status = tr("The text changed while the page was chosen: nothing was linked.").to_owned();
            }
            Purpose::Mention { at, len } => self.mention(n, at, len, &picker.text, &page),
            Purpose::Repoint { at } => {
                if self.select(n, at, at) {
                    let _ = self.run_command("text.setLink", &json!({ "page": page }));
                }
            }
        }
        self.editor.refocus = Some(n);
        ui.ctx().request_repaint();
    }

    /// Puts a mention of `page` where the `len` shown characters from `at` of `was` opened the picker,
    /// as one undo step. Those characters and nothing else are replaced, or nothing is.
    fn mention(&mut self, n: usize, at: usize, len: usize, was: &str, page: &str) {
        let Some((open, block)) = self.page.as_ref().map(|p| p.id.clone()).zip(self.block_id(n)) else { return };
        let Some(view) = self.view_at(n) else { return };
        let (from, to) = (view.start_of(at), view.to_source(at + len, Side::Before));
        // The link goes in before what was typed, which is then taken out: taking it out first
        // could leave a space at the end of the block, which the file would keep as a reference.
        let mut commands = vec![
            ("select.set".to_owned(), json!({ "page": open, "block": block, "from": from, "to": from })),
            ("text.setLink".to_owned(), json!({ "page": page })),
        ];
        commands.extend((0..len).map(|_| ("text.delete".to_owned(), json!({ "direction": "forward", "unit": "char" }))));
        let done = self.session.batch(&commands, &Actor::app());
        self.reload_page();
        match done {
            Ok(_) => {
                self.status.clear();
                if !self.block_text(n).is_some_and(|now| self.only_a_link_replaced(was, &now, from, to)) {
                    // Taken back, not undone: redo must not bring back what was refused.
                    let taken = self.session.take_back(&Actor::app());
                    self.reload_page();
                    self.status = match taken {
                        Ok(()) => tr("A mention cannot be written here: the text was left as it was.").to_owned(),
                        Err(e) => e.message,
                    };
                }
            }
            Err(e) => self.status = e.message,
        }
        self.refresh_source();
    }

    /// Whether `now` is `was` with one link in place of its characters `[from, to)`.
    fn only_a_link_replaced(&self, was: &str, now: &str, from: usize, to: usize) -> bool {
        let before: String = was.chars().take(from).collect();
        let after: String = was.chars().skip(to).collect();
        let Some(middle) = now.strip_prefix(&before).and_then(|rest| rest.strip_suffix(&after)) else { return false };
        matches!(self.spans_of(middle).as_ref(), [link] if link.whole == (0..middle.chars().count()))
    }

    /// "Linked from", at the bottom of the page (SPEC §5.1.10).
    pub(crate) fn backlinks_ui(&mut self, ui: &mut Ui, acts: &mut Vec<LinkAct>) {
        let building = self.session.index_status() == IndexStatus::Building;
        if !building && self.links.backlinks.is_empty() && self.links.failed.is_none() {
            return;
        }
        ui.add_space(self.metrics.gap * 2.0);
        ui.separator();
        ui.label(egui::RichText::new(tr("Linked from")).strong());
        if building {
            let said = ui.label(tr("The pages are being indexed: links are not checked yet."));
            ui.ctx().accesskit_node_builder(said.id, |n| n.set_live(egui::accesskit::Live::Polite));
        }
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
