//! The block editor (US-L1-03, SPEC §5.1.4): each block of the open page is its own widget. Keys
//! and clicks only ever run commands (`select.set`, `text.*`, `block.*`); the caret drawn is the
//! session's selection, read back after every command (rule 14).
//!
//! A block shows its text without the Markdown signs (SPEC §5.1.5). The commands and the session's
//! selection count in the text **with** its signs; what is drawn, clicked and moved over counts in
//! the text **as shown** ([`NotecraftApp::view`]). `caret` and `select` are the first, `seen_caret`
//! and `select_seen` the second; the anchor and the rows of a wrapped text are kept in the second.

use craft_theme::{Contrast, Rgba, ensure_contrast, text_contrast_min};
use egui::accesskit::{Role, Toggled};
use egui::emath::TSTransform;
use egui::text::{CCursor, LayoutJob, TextFormat, TextWrapping};
use egui::text_selection::CCursorRange;
use egui::{
    Color32, Event, EventFilter, FontFamily, FontId, Galley, Id, ImeEvent, Key, Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo,
    pos2, vec2,
};
use notecraft_engine::{Actor, LinkTarget, Selection, cluster_end, cluster_start};
use notecraft_md::{Definitions, Marks, Shown, excerpt, in_code, link_at_in, shown};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::app::{Body, NotecraftApp, tr};
use crate::attachments::OpenAsk;
use crate::clipboard::Picked;
use crate::conflicts::Conflicted;
use crate::links::{Ask, LinkAct, Menu, PageList, Picker, Span, spans};
use crate::reorder::{Drag, Row, kind_word};
use crate::slash::Slash;
use crate::structure::{BlockMenu, header, hidden_blocks, kind_name, language_name};
use crate::tables::{Cells, cell_width, follow_cells, is_table};

/// What a block of the open page is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockType {
    Paragraph,
    Heading(u8),
    Bulleted,
    Numbered,
    /// Ticked or not.
    Todo(bool),
    Quote,
    /// Its kind is the block's `info`.
    Callout,
    /// Its language is the block's `info`.
    Code,
    Divider,
    /// Its title is the block's text.
    Toggle,
    /// Its cells are the block's `table`; its text is the caret's cell.
    Table,
    /// Its alternative text is the block's text, its caption the `info`.
    Image,
    /// A file of the workspace, its name the block's text.
    File,
    /// Kept as it is written; shown as source and never changed.
    Raw,
}

#[derive(Debug, Clone)]
pub(crate) struct Block {
    pub id: String,
    pub kind: BlockType,
    pub text: String,
    /// How many blocks the block is nested under.
    pub depth: usize,
    /// The number shown before a numbered item.
    pub number: u64,
    /// The language of code, the kind of a callout.
    pub info: String,
    /// The emoji of a callout.
    pub icon: Option<String>,
    /// The file of an image or a file, from the workspace folder.
    pub path: Option<String>,
    /// The quotes and callouts it stands in, itself included: (depth, whether a callout).
    pub frames: Vec<(usize, bool)>,
    /// The cells of a table.
    pub table: Option<Arc<Cells>>,
}

impl Block {
    /// A table cell's text, to be laid out as a block's is.
    pub(crate) fn cell(table: &str, text: &str) -> Block {
        let (id, text, info) = (table.to_owned(), text.to_owned(), String::new());
        Block { id, kind: BlockType::Table, text, depth: 0, number: 0, info, icon: None, path: None, frames: Vec::new(), table: None }
    }

    pub(crate) fn is_item(&self) -> bool {
        matches!(self.kind, BlockType::Bulleted | BlockType::Numbered | BlockType::Todo(_))
    }

    /// The blocks of a `page.get` result in `blocks` format. An unknown type is shown raw.
    pub(crate) fn list(page: &Value) -> Vec<Block> {
        let text = |b: &Value, key: &str| b.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        let mut depths: HashMap<String, usize> = HashMap::new();
        // The last number given at each depth of the current list.
        let mut numbers: Vec<u64> = Vec::new();
        let mut frames: Vec<(usize, bool)> = Vec::new();
        let mut out = Vec::new();
        for b in page.get("blocks").and_then(Value::as_array).into_iter().flatten() {
            let kind = match b.get("type").and_then(Value::as_str) {
                Some("paragraph") => BlockType::Paragraph,
                Some("heading") => BlockType::Heading(b.get("level").and_then(Value::as_u64).map_or(1, |l| l.clamp(1, 3) as u8)),
                Some("bulleted") => BlockType::Bulleted,
                Some("numbered") => BlockType::Numbered,
                Some("todo") => BlockType::Todo(b.get("checked").and_then(Value::as_bool).unwrap_or(false)),
                Some("quote") => BlockType::Quote,
                Some("callout") => BlockType::Callout,
                Some("code") => BlockType::Code,
                Some("divider") => BlockType::Divider,
                Some("toggle") => BlockType::Toggle,
                Some("table") => BlockType::Table,
                Some("image") => BlockType::Image,
                Some("file") => BlockType::File,
                _ => BlockType::Raw,
            };
            let id = text(b, "block");
            let depth = b.get("parent").and_then(Value::as_str).and_then(|p| depths.get(p)).map_or(0, |d| d + 1);
            depths.insert(id.clone(), depth);
            frames.retain(|f| f.0 < depth);
            if matches!(kind, BlockType::Quote | BlockType::Callout) {
                frames.push((depth, kind == BlockType::Callout));
            }
            let info = match kind {
                BlockType::Code => text(b, "language"),
                BlockType::Image => text(b, "caption"),
                _ => text(b, "kind"),
            };
            let path = b.get("attachment").and_then(Value::as_str).map(str::to_owned);
            let words = match kind {
                BlockType::Image => text(b, "alt"),
                BlockType::File => text(b, "name"),
                _ => text(b, "markdown"),
            };
            let icon = b.get("icon").and_then(Value::as_str).map(str::to_owned);
            let table = (kind == BlockType::Table).then(|| Arc::new(Cells::read(b)));
            let mut block = Block { id, kind, text: words, depth, number: 0, info, icon, path, frames: frames.clone(), table };
            if block.is_item() {
                numbers.resize(depth + 1, 0);
                if let Some(n) = numbers.get_mut(depth) {
                    *n = if kind == BlockType::Numbered { *n + 1 } else { 0 };
                    block.number = *n;
                }
            } else {
                // A block under an item leaves the numbers of the items above it.
                numbers.truncate(depth);
            }
            out.push(block);
        }
        out
    }
}

/// Marks chosen on the empty line of a page, and what must not have changed for them to hold.
#[derive(Debug)]
pub(crate) struct Pending {
    page: String,
    caret: Option<Selection>,
    blocks: usize,
    marks: Vec<&'static str>,
}

/// What the window remembers between frames about editing. The caret itself is the session's.
#[derive(Debug, Default)]
pub(crate) struct EditorState {
    /// The block (by position) that has keyboard focus. The position after the last block is the
    /// empty line where a new paragraph starts.
    pub(crate) focused: Option<usize>,
    /// The session caret as of the last frame, so a command run elsewhere moves the focus.
    pub(crate) seen: Option<(usize, usize, usize)>,
    /// The table cell that caret was in.
    pub(crate) seen_cell: Option<(usize, usize)>,
    /// Width the block text was last wrapped at (for up and down).
    wrap: f32,
    /// The (block, caret) shown at the end of the row it closes. At a soft wrap one offset is both
    /// that end and the start of the next row (egui's `prefer_next_row`); anywhere else, and
    /// whenever this does not match the session's caret, the caret is on the next row.
    pub(crate) row_end: Option<(usize, usize)>,
    /// Escape left the text and the focus is still on the page itself.
    pub(crate) left: bool,
    /// The selection made with keys or the pointer: (block, the end that stays, the end that
    /// moves). Counts only while it covers the session's selection.
    anchor: Option<(usize, usize, usize)>,
    /// The open link field.
    link: Option<LinkField>,
    /// The block to give the focus back to.
    pub(crate) refocus: Option<usize>,
    /// The menu of a link.
    pub(crate) menu: Option<Menu>,
    /// The page picker.
    pub(crate) picker: Option<Picker>,
    /// How the texts drawn are styled.
    styles: RefCell<Styles>,
    pub(crate) colours: RefCell<crate::highlight::Cache>,
    /// The question before an address opens.
    pub(crate) ask: Option<Ask>,
    /// The question before a file that may be a program opens.
    pub(crate) open_ask: Option<OpenAsk>,
    /// Marks chosen on the empty line, where there is no caret to arm them at yet.
    pub(crate) pending: Option<Pending>,
    /// The toggles that are closed: a view state, not saved.
    pub(crate) collapsed: HashSet<String>,
    /// Which blocks of the page are inside a closed toggle.
    pub(crate) hidden: Vec<bool>,
    /// The menu of a callout or code block.
    pub(crate) block_menu: Option<BlockMenu>,
    /// The block being dragged by its handle.
    pub(crate) drag: Option<Drag>,
    /// The slash insertion menu.
    pub(crate) slash: Option<Slash>,
    /// Several blocks chosen as a whole.
    pub(crate) picked: Option<Picked>,
    /// The end of what is chosen moved: scroll to it.
    pub(crate) picked_moved: bool,
}

impl EditorState {
    /// The links of a block's text of the open page.
    pub(crate) fn links_of(&self, text: &str) -> Arc<[Span]> {
        self.styles.borrow_mut().links(text)
    }

    /// Whether the link field is open for the block `id`.
    pub(crate) fn link_of(&self, id: &str) -> bool {
        self.link.as_ref().is_some_and(|f| f.block.as_deref() == Some(id))
    }

    /// Closes what is open under a block.
    pub(crate) fn close_panels(&mut self) {
        (self.link, self.menu, self.picker, self.ask) = (None, None, None, None);
        (self.block_menu, self.slash, self.open_ask) = (None, None, None);
    }
}

/// The shown form and the links of each block text, read once rather than at every frame. A text
/// stays while it is asked for: what was not since the page was last read is forgotten, so it holds
/// no more than two readings of the page do.
#[derive(Debug, Default)]
struct Styles {
    /// The reference definitions of the open page, read once for each reading of the page.
    defs: Definitions,
    /// The size each table cell's text is drawn at, for the sizes of fonts and pixels it holds for.
    sizes: HashMap<String, (egui::Vec2, bool)>,
    sized_for: [u32; 3],
    /// The height of each block, by what it comes from.
    heights: HashMap<u64, (f32, bool)>,
    /// For each text, its shown form and whether it was asked for in this frame.
    shown: HashMap<String, (Arc<Shown>, bool)>,
    /// The same for its links.
    spans: HashMap<String, (Arc<[Span]>, bool)>,
}

impl Styles {
    /// The links of a block's text; none in a text too long to be read.
    fn links(&mut self, text: &str) -> Arc<[Span]> {
        if let Some((found, used)) = self.spans.get_mut(text) {
            *used = true;
            return Arc::clone(found);
        }
        let view = self.of(text);
        let found: Arc<[Span]> = if view.is_source() { Arc::from([]) } else { spans(text, &self.defs.of_text(text), &view).into() };
        self.spans.insert(text.to_owned(), (Arc::clone(&found), true));
        found
    }

    fn height(&mut self, key: u64) -> Option<f32> {
        let (height, used) = self.heights.get_mut(&key)?;
        *used = true;
        Some(*height)
    }

    /// The page is read again: forgets what was not asked for since the last time.
    fn next_reading(&mut self) {
        self.heights.retain(|_, (_, used)| std::mem::take(used));
        self.shown.retain(|_, (_, used)| std::mem::take(used));
        self.sizes.retain(|_, (_, used)| std::mem::take(used));
        self.spans.retain(|_, (_, used)| std::mem::take(used));
    }

    /// The size of a cell's text, when it is known.
    fn size(&mut self, text: &str) -> Option<egui::Vec2> {
        let (size, used) = self.sizes.get_mut(text)?;
        *used = true;
        Some(*size)
    }

    fn of(&mut self, text: &str) -> Arc<Shown> {
        if let Some((found, used)) = self.shown.get_mut(text) {
            *used = true;
            return Arc::clone(found);
        }
        let found = Arc::new(shown(text, &self.defs.of_text(text)));
        self.shown.insert(text.to_owned(), (Arc::clone(&found), true));
        found
    }
}

/// The link field (SPEC §5.1.5), for the selection of a block.
#[derive(Debug)]
struct LinkField {
    /// Its block; none: the empty line where a new paragraph starts.
    block: Option<String>,
    from: usize,
    to: usize,
    /// The link's address as the field was opened.
    was: String,
    /// The address, or the title of a page to look for.
    pages: PageList,
    /// It has not been given the focus yet.
    new: bool,
}

pub(crate) fn link_field_id() -> Id {
    Id::unique("nc-link-field")
}

/// A control of a block: a to-do's box, a toggle's triangle, the button over a callout or code.
#[derive(Debug, Clone, Copy)]
enum Control {
    Tick,
    Switch,
    Menu,
    /// The handle beside a block.
    Handle,
}

/// What the pointer did in a block.
pub(crate) enum Pointer {
    /// A click, `shift` extending the selection; no cursor: the block's end.
    Click(Option<CCursor>, bool),
    Word(usize),
    All,
    /// A drag: from the press to the pointer.
    Drag(CCursor, CCursor),
}

/// The word around character `at`, or the run of what is there instead. It goes by clusters, so
/// a letter keeps its accents.
fn word_at(chars: &[char], at: usize) -> (usize, usize) {
    // Each cluster: where it starts, and what kind its first character is.
    let mut clusters: Vec<(usize, u8)> = Vec::new();
    let mut i = 0;
    while let Some(c) = chars.get(i) {
        let kind = if c.is_alphanumeric() || *c == '_' {
            0
        } else if c.is_whitespace() {
            1
        } else {
            2
        };
        clusters.push((i, kind));
        i = cluster_end(chars, i).max(i + 1);
    }
    let mut here = clusters.partition_point(|c| c.0 <= at).saturating_sub(1);
    let kind_at = |i: usize| clusters.get(i).map(|c| c.1);
    // Just after a word is in it.
    if (at >= chars.len() || kind_at(here) != Some(0))
        && here.checked_sub(1).and_then(kind_at) == Some(0)
        && clusters.get(here).is_some_and(|c| c.0 == at)
    {
        here -= 1;
    }
    let Some(kind) = kind_at(here) else { return (0, 0) };
    let first = clusters.iter().take(here).rposition(|c| c.1 != kind).map_or(0, |i| i + 1);
    let from = clusters.get(first).map_or(0, |c| c.0);
    let to = clusters.iter().skip(here).find(|c| c.1 != kind).map_or(chars.len(), |c| c.0);
    (from, to)
}

/// A page of more blocks than this is drawn only where it is in sight.
const DRAWN_WHOLE: usize = 200;
/// How many blocks out of sight are measured in one frame. The height of the others is a guess until a
/// later frame, whatever it is drawn for, measures them.
const MEASURED_AT_ONCE: usize = 400;

/// One frame of the page: what its blocks are drawn with, and what was done to them.
pub(crate) struct Frame {
    pub(crate) page: String,
    /// The block that must be given the focus, and the one Tab comes to.
    pub(crate) focus: Option<usize>,
    pub(crate) roving: Option<usize>,
    pub(crate) editable: bool,
    /// The caret in the text with its signs, and as shown.
    pub(crate) caret: Option<(usize, usize, usize)>,
    seen: Option<(usize, usize, usize)>,
    pub(crate) wrap: f32,
    pub(crate) gutter: f32,
    pub(crate) rows: Vec<Row>,
    /// The block whose handle was clicked.
    pub(crate) handled: Option<usize>,
    pub(crate) pointed: Option<(usize, Pointer)>,
    used: Option<(usize, Control)>,
    acts: Vec<LinkAct>,
}

/// Where a block is drawn.
pub(crate) struct Placed {
    pub(crate) rect: Rect,
    pub(crate) origin: Pos2,
    pub(crate) galley: Arc<Galley>,
}

/// What a block shows besides its text.
pub(crate) struct Look {
    /// The selection to draw, in the block with the caret.
    pub(crate) selection: Option<(CCursor, CCursor)>,
    pub(crate) focused: bool,
    /// The caret moved since the last frame: scroll to it.
    pub(crate) moved: bool,
}

/// A cursor that, at a soft wrap, is at the start of the next row.
pub(crate) fn next_row(at: usize) -> CCursor {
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
    /// The shortcut of a mark, by the name `text.toggleMark` takes.
    Mark(&'static str),
    /// The shortcut of the link field.
    Link,
    SelectAll,
    Copy,
    Cut,
    Paste(String),
    PasteImage(Arc<egui::ColorImage>),
    /// The text of the clipboard as it is (SPEC §12.3).
    PastePlain,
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

/// The editor's shortcuts (SPEC §5.1.5), and `Mod+A`.
fn format_chord(key: Key, mods: Modifiers) -> Option<Input> {
    if !mods.command || mods.alt {
        return None;
    }
    match (key, mods.shift) {
        (Key::B, false) => Some(Input::Mark("bold")),
        (Key::I, false) => Some(Input::Mark("italic")),
        (Key::X, true) => Some(Input::Mark("strike")),
        (Key::E, false) => Some(Input::Mark("code")),
        (Key::K, false) => Some(Input::Link),
        (Key::A, false) => Some(Input::SelectAll),
        (Key::V, true) => Some(Input::PastePlain),
        _ => None,
    }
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
            Event::Copy => {
                out.push(Input::Copy);
                false
            }
            Event::Cut => {
                out.push(Input::Cut);
                false
            }
            Event::Paste(t) => {
                out.push(Input::Paste(t.clone()));
                false
            }
            Event::PasteImage(image) => {
                out.push(Input::PasteImage(Arc::clone(image)));
                false
            }
            Event::Text(t) | Event::Ime(ImeEvent::Commit(t)) => {
                out.push(Input::Text(t.clone()));
                false
            }
            Event::Key { key, physical_key, pressed: true, modifiers, .. } => {
                if let Some(level) = heading_chord(physical_key.unwrap_or(*key), *modifiers, mac) {
                    out.push(Input::Heading(level));
                } else if let Some(input) = format_chord(*key, *modifiers) {
                    out.push(input);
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
pub(crate) fn indent(app: &NotecraftApp, block: Option<&Block>) -> f32 {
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
        Some(b) if b.is_item() || b.kind == BlockType::Toggle => m.indent + m.gap,
        _ => 0.0,
    }
}

/// From the left of the page to where the block's text starts, padding apart.
fn lead(app: &NotecraftApp, block: Option<&Block>) -> f32 {
    indent(app, block) + mark_width(app, block)
}

/// The width a block's text wraps at: what its mark and the mark of a link that leads nowhere leave.
pub(crate) fn text_width(app: &NotecraftApp, block: Option<&Block>, wrap: f32) -> f32 {
    // A cell wraps at its own width, and a table scrolls sideways.
    if block.is_some_and(is_table) {
        return cell_width(app);
    }
    let gone = block.filter(|b| !matches!(b.kind, BlockType::Raw | BlockType::Code)).map_or(0.0, |b| app.gone_width(&b.text));
    (wrap - lead(app, block) - gone).max(1.0)
}

/// The font of a block's text.
fn font_of(app: &NotecraftApp, block: Option<&Block>) -> FontId {
    let m = app.metrics;
    match block.map(|b| b.kind) {
        Some(BlockType::Heading(1)) => FontId::proportional(m.h1_size),
        Some(BlockType::Heading(2)) => FontId::proportional(m.h2_size),
        Some(BlockType::Heading(_)) => FontId::proportional(m.h3_size),
        Some(BlockType::Raw | BlockType::Code) => FontId::new(m.mono_size, FontFamily::Monospace),
        _ => FontId::proportional(m.body_size),
    }
}

/// Whether `text` reads as the name of a web host: no space, and letters after its last dot.
fn looks_like_host(text: &str) -> bool {
    !text.contains(char::is_whitespace)
        && text.rsplit_once('.').is_some_and(|(name, end)| !name.is_empty() && end.len() >= 2 && end.chars().all(char::is_alphabetic))
}

/// The colours of inline text, each with 4.5:1 on every surface it is drawn on.
struct Inks {
    text: Color32,
    muted: Color32,
    link: Color32,
    page: Color32,
    code: Color32,
}

impl NotecraftApp {
    fn inks(&self) -> Inks {
        use craft_theme::ColorToken as C;
        let fallback = Color32::GRAY;
        let page = self.colour(C::SurfacePage, self.background());
        let code = self.colour(C::SurfaceSunken, self.background());
        let rgba = |c: Color32| {
            let [r, g, b, _] = c.to_array();
            Rgba::rgb(r, g, b)
        };
        let readable = |token| {
            let min = text_contrast_min(Contrast::Standard);
            let colour = [page, code].iter().fold(rgba(self.colour(token, fallback)), |c, surface| ensure_contrast(c, rgba(*surface), min));
            let [r, g, b, _] = colour.0;
            Color32::from_rgb(r, g, b)
        };
        Inks { text: readable(C::TextNormal), muted: readable(C::TextMuted), link: readable(C::AccentText), page, code }
    }

    /// Each colour of inline text with the surface it is drawn on, named, for the contrast check.
    pub fn inline_contrasts(&self) -> Vec<(&'static str, Color32, Color32)> {
        let i = self.inks();
        vec![
            ("text on the page", i.text, i.page),
            ("gone link on the page", i.muted, i.page),
            ("link on the page", i.link, i.page),
            ("code", i.text, i.code),
            ("gone link in code", i.muted, i.code),
            ("link in code", i.link, i.code),
        ]
    }
}

/// The text of a block with its marks and links drawn, without the signs that write them. With
/// `bold_only`, all but the bold text is invisible: the fonts have no bold face, so bold text is
/// painted a second time a little to the side.
pub(crate) fn styled(app: &NotecraftApp, block: &Block, view: &Shown, wrap: f32, bold_only: bool) -> LayoutJob {
    let m = app.metrics;
    let font = font_of(app, Some(block));
    let inks = app.inks();
    let mut job = LayoutJob { wrap: TextWrapping { max_width: wrap, ..TextWrapping::default() }, ..LayoutJob::default() };
    let spans = app.spans_of(&block.text);
    // The runs and the links are both in order: one walk through each.
    let mut links = spans.iter().peekable();
    let mut rest = view.text();
    for run in view.runs() {
        let len = rest.char_indices().nth(run.range.len()).map_or(rest.len(), |(at, _)| at);
        let Some((part, after)) = rest.split_at_checked(len) else { break };
        rest = after;
        let code = run.marks.has(Marks::CODE);
        // What the link this run belongs to points at.
        let target = if run.link {
            while links.next_if(|s| s.seen.end <= run.range.start).is_some() {}
            links.peek().filter(|s| s.seen.contains(&run.range.start)).and_then(|s| app.links.target(&s.dest))
        } else {
            None
        };
        let broken = target == Some(&LinkTarget::Broken);
        let gone = broken || matches!(target, Some(LinkTarget::Ambiguous)) || matches!(target, Some(LinkTarget::Page { trashed: true, .. }));
        let colour = if gone {
            inks.muted
        } else if run.link {
            inks.link
        } else {
            inks.text
        };
        let mut format = TextFormat::simple(font.clone(), colour);
        if code {
            format.font_id = FontId::new(if matches!(block.kind, BlockType::Heading(_)) { font.size } else { m.mono_size }, FontFamily::Monospace);
            format.background = inks.code;
        }
        format.italics = run.marks.has(Marks::ITALIC);
        if run.marks.has(Marks::STRIKE) || broken {
            format.strikethrough = Stroke::new(m.stroke_thin, colour);
        }
        if run.link && !broken {
            format.underline = Stroke::new(m.stroke_thin, colour);
        }
        if bold_only {
            if !run.marks.has(Marks::BOLD) {
                format.color = egui::Color32::TRANSPARENT;
            }
            format.background = egui::Color32::TRANSPARENT;
            format.underline = Stroke::NONE;
            format.strikethrough = Stroke::NONE;
        }
        job.append(part, 0.0, format);
    }
    job
}

/// How much of the first line of a block shown as source is in its name, in characters.
const SAID_MAX: usize = 120;

/// The marks, by the names `text.toggleMark` takes, in the order they are told.
pub(crate) const MARKS: [(&str, Marks); 4] = [("bold", Marks::BOLD), ("italic", Marks::ITALIC), ("strike", Marks::STRIKE), ("code", Marks::CODE)];

/// The name of a mark as shown.
fn mark_name(mark: &str) -> &'static str {
    tr(match mark {
        "bold" => "bold",
        "italic" => "italic",
        "strike" => "strikethrough",
        _ => "code",
    })
}

/// Whether the block holds no text to type in: it takes the focus as a whole.
fn is_textless(block: &Block) -> bool {
    matches!(block.kind, BlockType::Raw | BlockType::Divider | BlockType::Image | BlockType::File)
}

/// Whether what a block shows can differ from its text: not in code, nor in a block kept as written.
pub(crate) fn has_view(block: &Block) -> bool {
    !matches!(block.kind, BlockType::Code) && !is_textless(block)
}

/// The size of the text of a table's cell as it is drawn.
pub(crate) fn cell_size(app: &NotecraftApp, ui: &Ui, table: &str, text: &str) -> egui::Vec2 {
    let m = app.metrics;
    let sized_for = [m.body_size, m.mono_size, ui.ctx().pixels_per_point()].map(f32::to_bits);
    let mut styles = app.editor.styles.borrow_mut();
    if styles.sized_for != sized_for {
        styles.sized_for = sized_for;
        styles.sizes.clear();
    }
    if let Some(size) = styles.size(text) {
        return size;
    }
    drop(styles);
    let size = layout(app, ui, Some(&Block::cell(table, text)), cell_width(app)).size();
    // The mark of a link that leads nowhere takes room, and comes and goes without the text.
    if !text.contains(['[', '<']) {
        app.editor.styles.borrow_mut().sizes.insert(text.to_owned(), (size, true));
    }
    size
}

/// How a block is drawn: its font, and the text laid out at a width.
pub(crate) fn layout(app: &NotecraftApp, ui: &Ui, block: Option<&Block>, wrap: f32) -> Arc<Galley> {
    let width = text_width(app, block, wrap);
    let view = block.filter(|b| has_view(b)).map(|b| (b, app.view(b))).filter(|(_, view)| !view.is_empty());
    match view {
        Some((b, view)) => ui.painter().layout_job(styled(app, b, &view, width, false)),
        None => {
            let token = if block.is_some_and(|b| b.kind == BlockType::Raw) {
                craft_theme::ColorToken::TextMuted
            } else {
                craft_theme::ColorToken::TextNormal
            };
            let colour = app.colour(token, ui.visuals().text_color());
            let text = block.filter(|b| !has_view(b)).map_or_else(String::new, |b| b.text.clone());
            ui.painter().layout(text, font_of(app, block), colour, width)
        }
    }
}

impl NotecraftApp {
    /// The open page's id and blocks, when its text can be shown.
    pub(crate) fn blocks(&self) -> Option<(&str, &[Block])> {
        let page = self.page.as_ref()?;
        match &page.body {
            Body::Blocks(b) | Body::Cut(b) => Some((page.id.as_str(), b.as_slice())),
            Body::Missing(_) | Body::Conflicted(_) => None,
        }
    }

    /// The same, to be kept while the page changes.
    fn shared_blocks(&self) -> Option<(String, Arc<Vec<Block>>)> {
        let page = self.page.as_ref()?;
        match &page.body {
            Body::Blocks(b) | Body::Cut(b) => Some((page.id.clone(), Arc::clone(b))),
            Body::Missing(_) | Body::Conflicted(_) => None,
        }
    }

    /// Whether the open page's text can be edited: not when only its first part is shown.
    pub(crate) fn can_edit(&self) -> bool {
        !matches!(self.page.as_ref().map(|p| &p.body), Some(Body::Cut(_))) && self.workspace_editable()
    }

    /// Whether the window can edit page text: a writable workspace and the text commands.
    pub(crate) fn workspace_editable(&self) -> bool {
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
                "block.setProps",
            ]
            .iter()
            .all(|id| self.registry.get(id).is_some())
    }

    /// Whether an empty line follows the last block, to start a paragraph on.
    pub(crate) fn new_line(&self) -> bool {
        let ends = |l: &Block| is_textless(l) || matches!(l.kind, BlockType::Code | BlockType::Table);
        self.can_edit() && self.blocks().is_some_and(|(_, b)| b.last().is_none_or(ends))
    }

    /// Whether block `n` holds no text: it takes the focus as a whole (SPEC §5.1.7).
    pub(crate) fn textless(&self, n: usize) -> bool {
        self.blocks().and_then(|(_, b)| b.get(n)).is_some_and(is_textless)
    }

    /// Whether the arrows stop on block `n`, or on the empty line at `n`.
    fn stops_at(&self, n: usize) -> bool {
        self.editable_at(n) || (self.textless(n) && !self.hidden(n))
    }

    pub(crate) fn editable_at(&self, n: usize) -> bool {
        let Some((_, blocks)) = self.blocks() else { return false };
        match blocks.get(n) {
            Some(b) => !is_textless(b) && !self.hidden(n),
            None => n == blocks.len() && self.new_line(),
        }
    }

    /// The session's selection as (position, from, to), when it lies in a block of the open page.
    pub(crate) fn caret(&self) -> Option<(usize, usize, usize)> {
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

    /// What a block shows of its text, and where its characters stand there.
    pub(crate) fn view(&self, block: &Block) -> Arc<Shown> {
        if has_view(block) { self.editor.styles.borrow_mut().of(&block.text) } else { Arc::new(Shown::as_written(&block.text)) }
    }

    pub(crate) fn view_at(&self, n: usize) -> Option<Arc<Shown>> {
        self.blocks().and_then(|(_, b)| b.get(n)).map(|b| self.view(b))
    }

    /// The caret in the characters shown: (position, from, to).
    pub(crate) fn seen_caret(&self) -> Option<(usize, usize, usize)> {
        let (n, from, to) = self.caret()?;
        let view = self.view_at(n)?;
        let start = view.to_shown(from);
        Some((n, start, if from == to { start } else { view.end_to_shown(to).max(start) }))
    }

    /// Selects the shown characters `[from, to)` of block `n`.
    pub(crate) fn select_seen(&mut self, n: usize, from: usize, to: usize) -> bool {
        let Some((from, to)) = self.view_at(n).map(|v| v.selection(from, to)) else { return false };
        self.select(n, from, to)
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
        let len = blocks.get(at).filter(|b| !is_textless(b)).map_or(0, |b| b.text.chars().count());
        if self.stops_at(at) {
            self.select(at, (*from).min(len), (*to).min(len));
        }
    }

    /// The block to give focus when the editor is entered: the caret's, else the first editable.
    pub(crate) fn entry_block(&self) -> Option<usize> {
        let (_, blocks) = self.blocks()?;
        if !self.can_edit() {
            return None;
        }
        self.caret().map(|c| c.0).filter(|n| !self.hidden(*n)).or_else(|| (0..=blocks.len()).find(|n| self.editable_at(*n)))
    }

    /// The widget that stands for the page in the focus ring: the caret's block, if there is one.
    pub(crate) fn caret_widget(&self) -> Option<Id> {
        let (page, _) = self.blocks()?;
        let n = self.caret().filter(|_| self.can_edit())?.0;
        Some(self.widget(page, n))
    }

    pub(crate) fn is_block_widget(&self, id: Id) -> bool {
        self.widget_block(id).is_some()
    }

    pub(crate) fn select(&mut self, n: usize, from: usize, to: usize) -> bool {
        let Some((page, blocks)) = self.blocks() else { return false };
        let Some(block) = blocks.get(n) else { return false };
        let mut params = json!({ "page": page, "block": block.id, "from": from, "to": to });
        if let Some((cells, o)) = block.table.as_ref().zip(params.as_object_mut()) {
            o.insert("row".to_owned(), json!(cells.at.0));
            o.insert("column".to_owned(), json!(cells.at.1));
        }
        self.run_command("select.set", &params).is_ok()
    }

    /// The caret goes to the end of block `n`; a block without text is chosen whole.
    pub(crate) fn select_end(&mut self, n: usize) -> bool {
        if self.textless(n) {
            return !self.hidden(n) && self.select(n, 0, 0);
        }
        let len = self.view_at(n).map_or(0, |v| v.len());
        self.editable_at(n) && self.select_seen(n, len, len)
    }

    /// Makes block `n` the focused one and, when the caret is elsewhere, puts it at its end.
    fn enter_block(&mut self, n: usize) {
        self.editor.focused = Some(n);
        if self.blocks().is_some_and(|(_, b)| n >= b.len()) {
            self.session.disarm();
        } else {
            self.editor.pending = None;
        }
        if self.caret().is_none_or(|c| c.0 != n) {
            self.select_end(n);
        }
    }

    /// Appends an empty paragraph (the empty line becomes a block) and puts the caret in it.
    pub(crate) fn start_paragraph(&mut self) -> bool {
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
        if self.preview || self.palette.is_some() {
            return None;
        }
        self.reorder_input(ui, page_region);
        if !self.can_edit() {
            return None;
        }
        if let Some(n) = self.editor.refocus.take() {
            self.editor.focused = Some(n);
            ui.ctx().request_repaint();
            return Some(n);
        }
        let page = self.blocks().map(|(p, _)| p.to_owned())?;
        // A command run elsewhere may have put the caret inside a closed toggle.
        if let Some(c) = self.caret().filter(|c| Some(*c) != self.editor.seen) {
            self.reveal(c.0);
        }
        let Some(now) = ui.memory(|m| m.focused()) else {
            self.editor.focused = None;
            return None;
        };
        let before = self.editor.focused;
        // The mark of an Escape lasts as long as the focus stays on the page itself.
        self.editor.left &= now == page_region;
        if now == page_region {
            self.editor.focused = None;
            if let Some(n) = self.picked_keys(ui, page_region) {
                self.editor.left = false;
                ui.ctx().request_repaint();
                return Some(n);
            }
            // From the page itself, Enter goes into the text, or into the first block chosen.
            let enter = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            let chosen = self.picked_range().map(|r| r.0);
            let n = chosen.or_else(|| self.entry_block()).filter(|_| enter)?;
            self.editor.picked = None;
            self.enter_block(n);
            self.editor.left = false;
            ui.ctx().request_repaint();
            return Some(n);
        }
        // The focus went elsewhere: nothing stays chosen.
        self.editor.picked = None;
        let known = before.filter(|n| self.widget(&page, *n) == now);
        let found = self.widget_block(now);
        // The focus was moved to another cell (a screen reader), and the caret was not: it follows.
        let moved_caret = self.caret() != self.editor.seen || self.chosen_cell().map(|c| c.1) != self.editor.seen_cell;
        if known.is_none()
            && !moved_caret
            && let Some((at, Some(cell))) = found
        {
            self.select_cell(at, cell, 0, 0);
        }
        let Some(mut n) = known.or(found.map(|f| f.0)) else {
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
            if let Input::Key(key, mods) = input
                && self.slash_key(key, mods)
            {
                moved = true;
                continue;
            }
            let backspace = matches!(input, Input::Key(Key::Backspace, _));
            if !self.edit_key(ui, input) {
                ui.memory_mut(|m| m.request_focus(page_region));
                self.editor.focused = None;
                self.editor.left = true;
                ui.ctx().request_repaint();
                return None;
            }
            self.slash_settle(backspace);
            moved = true;
        }
        if moved {
            ui.ctx().request_repaint();
        }
        // Ask for focus only to move it: asking every frame would take Shift+Tab back.
        self.editor.focused.filter(|n| self.widget(&page, *n) != now)
    }

    /// One key or text in the focused block. `false` leaves the editor.
    fn edit_key(&mut self, ui: &Ui, input: Input) -> bool {
        let Some(n) = self.editor.focused else { return true };
        // Only a move of the caret chooses a row; what edits the text puts it on the next one.
        if !matches!(input, Input::Key(Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End, _)) {
            self.editor.row_end = None;
        }
        let moving = match input {
            Input::Key(key, mods) => self.move_chord(key, mods),
            _ => None,
        };
        let not_yet = match input {
            Input::Key(Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown, mods)
                if moving.is_none() && (mods.command || mods.ctrl || mods.alt) =>
            {
                Some("Moving by word or paragraph with the arrows is not available yet.")
            }
            Input::Key(Key::Enter, mods) if mods.shift && self.kind_at(n) != Some(BlockType::Code) => {
                Some("A line break inside a block is not available yet.")
            }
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
        if let Some(delta) = moving {
            self.move_by_key(n, delta);
            // The focus follows the block to its new place.
            if let Some((at, ..)) = self.caret() {
                self.editor.focused = Some(at);
            }
            return true;
        }
        if let Input::PasteImage(image) = &input {
            self.paste_image(n, image);
            return true;
        }
        if self.textless(n) {
            return self.whole_key(ui, n, input);
        }
        match input {
            Input::Text(text) => {
                if !text.is_empty()
                    && self.type_in(virtual_line, &text, true)
                    && self.caret().and_then(|c| self.kind_at(c.0)) != Some(BlockType::Code)
                {
                    self.picker_trigger(&text);
                    self.slash_typed(&text);
                }
            }
            Input::Key(Key::Escape, _) => return false,
            Input::Key(Key::Enter, mods) => self.enter_key(n, mods, virtual_line),
            Input::Key(key @ (Key::Backspace | Key::Delete), mods) => {
                if virtual_line {
                    if key == Key::Backspace && !self.opens_what_it_would_change(n, key) {
                        // A divider holds no caret: from the line under it, Backspace takes it away.
                        if n.checked_sub(1).and_then(|p| self.kind_at(p)) == Some(BlockType::Divider) {
                            self.block_command("block.delete", n - 1, json!({}));
                            self.editor.focused = Some(n - 1);
                        } else {
                            self.step_to(n, false);
                        }
                    }
                } else if !self.opens_what_it_would_change(n, key) {
                    let direction = if key == Key::Backspace { "backward" } else { "forward" };
                    let unit = if mods.command || mods.alt { "word" } else { "char" };
                    let _ = self.run_command("text.delete", &json!({ "direction": direction, "unit": unit }));
                }
            }
            Input::Key(Key::Tab, mods) => self.tab_key(n, mods.shift),
            Input::Heading(level) => self.turn_into_heading(n, level),
            Input::Mark(mark) => {
                if virtual_line {
                    self.choose_pending(mark);
                } else {
                    self.press_mark(mark);
                }
                ui.ctx().request_repaint();
            }
            Input::Link => {
                if virtual_line {
                    // The paragraph is made only when there is a link to put in it.
                    self.editor.close_panels();
                    self.editor.link = Some(LinkField { block: None, from: 0, to: 0, was: String::new(), pages: PageList::default(), new: true });
                } else {
                    self.open_link_field();
                }
            }
            Input::SelectAll => {
                if !virtual_line {
                    let len = self.view_at(n).map_or(0, |v| v.len());
                    self.choose(n, 0, len);
                }
            }
            Input::Copy | Input::Cut => {
                let cut = matches!(input, Input::Cut);
                match self.selected_text() {
                    Some(text) => {
                        self.put_on_clipboard(ui.ctx(), text);
                        if cut {
                            let _ = self.run_command("text.delete", &json!({ "direction": "backward" }));
                        }
                    }
                    // Nothing is selected: the block itself.
                    None => self.copy_whole(ui.ctx(), n, cut),
                }
            }
            Input::Paste(text) => {
                // A URL pasted over a selection links it (SPEC §5.1.5).
                let url = ["https://", "http://", "mailto:"].iter().any(|s| text.starts_with(s)) && !text.contains(char::is_whitespace);
                // Inside code a link would split the span: the text is replaced instead.
                let code = self.caret().is_some_and(|(n, from, to)| {
                    self.blocks().and_then(|(_, b)| b.get(n)).is_some_and(|b| b.kind == BlockType::Code || in_code(&b.text, from, to))
                });
                if url && !code && self.selected_text().is_some() {
                    self.format("text.setLink", &json!({ "url": text }));
                } else {
                    self.paste(n, &text, false);
                }
            }
            Input::PastePlain => self.paste_plain(n),
            Input::Key(Key::Space, _) | Input::PasteImage(_) => {}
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

    /// A key on block `n`, which holds no text (SPEC §5.1.7). `false` leaves the editor.
    fn whole_key(&mut self, ui: &Ui, n: usize, input: Input) -> bool {
        match input {
            Input::Key(Key::Escape, _) => return false,
            Input::Key(Key::ArrowUp | Key::ArrowLeft, _) => self.step_to(n, false),
            Input::Key(Key::ArrowDown | Key::ArrowRight, _) => self.step_to(n, true),
            Input::Key(Key::Enter, _) => {
                self.paragraph_after(n);
            }
            Input::Key(key @ (Key::Backspace | Key::Delete), _) => {
                self.delete_whole(n, key == Key::Delete);
            }
            // The space of a key press comes as text too, and Home and End have nowhere to go.
            Input::Key(..) => {}
            Input::Copy => self.copy_whole(ui.ctx(), n, false),
            Input::Cut => self.copy_whole(ui.ctx(), n, true),
            Input::Paste(text) => self.paste(n, &text, false),
            Input::PastePlain => self.paste_plain(n),
            _ => self.status = tr("This block holds no text to type in. Enter adds a paragraph after it.").to_owned(),
        }
        true
    }

    /// Copies block `n` and what it holds; `cut` deletes it then.
    fn copy_whole(&mut self, ctx: &egui::Context, n: usize, cut: bool) {
        let Some(id) = self.block_id(n) else { return };
        if self.copy_blocks(ctx, &[id]) && cut {
            self.delete_whole(n, true);
        }
    }

    /// Adds an empty paragraph after block `n` and puts the caret in it.
    pub(crate) fn paragraph_after(&mut self, n: usize) -> bool {
        let Some((page, block)) = self.blocks().and_then(|(p, b)| Some((p.to_owned(), b.get(n)?.id.clone()))) else { return false };
        let Ok(made) = self.run_command("block.insert", &json!({ "page": page, "type": "paragraph", "after": block })) else { return false };
        let id = made.get("block").and_then(Value::as_str);
        let Some(to) = self.blocks().and_then(|(_, b)| b.iter().position(|x| Some(x.id.as_str()) == id)) else { return false };
        self.editor.focused = Some(to);
        self.select(to, 0, 0)
    }

    /// Deletes block `n` whole. The caret goes to the nearest text, `forward` looking after the
    /// block first, and without any to the empty line, or to the block that is left.
    pub(crate) fn delete_whole(&mut self, n: usize, forward: bool) -> bool {
        if !self.block_command("block.delete", n, json!({})) {
            return false;
        }
        self.go_to_text(n, forward);
        true
    }

    /// The caret goes to the text nearest to the place `n`, `forward` looking from it on first, and
    /// without any to the empty line, or to the block that is left.
    pub(crate) fn go_to_text(&mut self, n: usize, forward: bool) {
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        let after = (n..count).find(|i| self.editable_at(*i));
        let before = (0..n.min(count)).rev().find(|i| self.editable_at(*i));
        let to = if forward { after.or(before) } else { before.or(after) }.or_else(|| self.new_line().then_some(count)).unwrap_or(0);
        self.editor.focused = Some(to);
        if to >= count {
            self.session.disarm();
        } else if to >= n && self.cells(to).is_none() {
            self.select_seen(to, 0, 0);
        } else if !self.enter_table(to, to >= n) {
            self.select_end(to);
        }
    }

    /// The marks chosen on the empty line, while the page and the caret are those they were
    /// chosen with.
    fn pending_marks(&self) -> &[&'static str] {
        let Some((page, blocks)) = self.blocks() else { return &[] };
        let holds = |p: &&Pending| p.page == page && p.blocks == blocks.len() && p.caret == self.session.selection();
        self.editor.pending.as_ref().filter(holds).map_or(&[], |p| p.marks.as_slice())
    }

    fn choose_pending(&mut self, mark: &'static str) {
        let mut marks = self.pending_marks().to_vec();
        match marks.iter().position(|m| *m == mark) {
            Some(at) => drop(marks.remove(at)),
            None => marks.push(mark),
        }
        let caret = self.session.selection();
        self.editor.pending =
            self.blocks().filter(|_| !marks.is_empty()).map(|(page, b)| Pending { page: page.to_owned(), caret, blocks: b.len(), marks });
    }

    /// Puts `text` at the caret, on the empty line making the paragraph first and arming there the
    /// marks chosen on it. `keys`: it was typed, so it shows as it is; what is pasted is Markdown.
    /// Whether it went in.
    pub(crate) fn type_in(&mut self, virtual_line: bool, text: &str, keys: bool) -> bool {
        if virtual_line {
            let marks = self.pending_marks().to_vec();
            self.editor.pending = None;
            if !self.start_paragraph() {
                return false;
            }
            for mark in marks {
                let _ = self.run_command("text.toggleMark", &json!({ "mark": mark }));
            }
        }
        self.run_command("text.insert", &json!({ "text": text, "typed": keys })).is_ok()
    }

    /// The format at the caret, or that all of the selection has: which marks, by the names
    /// `text.toggleMark` takes, and whether it is in a link. Its signs are not shown, so this is how
    /// it is told (SPEC §5.1.5). Marks armed at the caret count.
    pub(crate) fn caret_format(&self) -> (Vec<&'static str>, bool) {
        let none = (Vec::new(), false);
        let Some((n, from, to)) = self.seen_caret() else { return none };
        let Some(block) = self.blocks().and_then(|(_, b)| b.get(n)).filter(|b| has_view(b)) else { return none };
        let view = self.view(block);
        let spans = self.spans_of(&block.text);
        let run = |at: usize| view.runs().iter().find(|r| r.range.contains(&at)).map(|r| r.marks);
        let mut marks: Vec<(&'static str, bool)> = Vec::new();
        let link = if from < to {
            // Space takes no mark, so it has no say.
            let letters: Vec<usize> =
                view.text().chars().enumerate().skip(from).take(to - from).filter(|(_, c)| !c.is_whitespace()).map(|(i, _)| i).collect();
            let over: Vec<Marks> = view
                .runs()
                .iter()
                .filter(|r| letters.get(letters.partition_point(|i| *i < r.range.start)).is_some_and(|i| *i < r.range.end))
                .map(|r| r.marks)
                .collect();
            marks.extend(MARKS.iter().map(|(name, mark)| (*name, !over.is_empty() && over.iter().all(|m| m.has(*mark)))));
            spans.iter().any(|s| s.seen.start <= from && to <= s.seen.end)
        } else {
            let (before, after) = (from.checked_sub(1).and_then(run), run(from));
            // Text typed at the edge of code or of a link is outside it.
            let code = before.zip(after).is_some_and(|(b, a)| b.has(Marks::CODE) && a.has(Marks::CODE));
            let here = before.or(after).unwrap_or(Marks::NONE);
            marks.extend(MARKS.iter().map(|(name, mark)| (*name, if *mark == Marks::CODE { code } else { here.has(*mark) })));
            for (name, on) in self.session.armed_marks(&Actor::app()) {
                if let Some(m) = marks.iter_mut().find(|m| m.0 == name) {
                    m.1 = on;
                }
            }
            spans.iter().any(|s| s.seen.start < from && from < s.seen.end)
        };
        (marks.into_iter().filter(|m| m.1).map(|m| m.0).collect(), link)
    }

    /// [`caret_format`](Self::caret_format) in words; none without a format.
    pub(crate) fn format_said(&self) -> Option<String> {
        let (marks, link) = self.caret_format();
        let words: Vec<&str> = marks.into_iter().map(mark_name).chain(link.then(|| tr("link"))).collect();
        (!words.is_empty()).then(|| format!("{}: {}", tr("Format"), words.join(", ")))
    }

    /// What the status line says of the text at the caret: the marks chosen for the next typed
    /// text, else the format there.
    pub(crate) fn caret_said(&self) -> Option<String> {
        self.next_text_marks().or_else(|| if self.editor.focused.is_some() && self.page_in_sight() { self.format_said() } else { None })
    }

    /// Puts `mark` on the selection, or takes it off; at a caret, arms it for the next typed text,
    /// and the status line says so while it is.
    pub(crate) fn press_mark(&mut self, mark: &'static str) {
        if self.caret().is_some_and(|c| c.1 == c.2) {
            let _ = self.run_command("text.toggleMark", &json!({ "mark": mark }));
        } else {
            self.format("text.toggleMark", &json!({ "mark": mark }));
        }
    }

    /// The marks the next typed text gets or is to be without, in words; none without one.
    fn next_text_marks(&self) -> Option<String> {
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        let marks: Vec<(&str, bool)> = if !self.page_in_sight() {
            Vec::new()
        } else if self.editor.focused == Some(count) {
            self.pending_marks().iter().map(|m| (*m, true)).collect()
        } else if self.caret().is_some() {
            self.session.armed_marks(&Actor::app())
        } else {
            Vec::new()
        };
        let word = |(mark, on): (&str, bool)| {
            let mark = mark_name(mark);
            if on { mark.to_owned() } else { format!("{} {mark}", tr("no")) }
        };
        let words: Vec<String> = marks.into_iter().map(word).collect();
        (!words.is_empty()).then(|| format!("{}: {}", tr("Next typed text"), words.join(", ")))
    }

    /// Backspace or Delete at an edge that would join or remove something inside a closed toggle:
    /// the toggle is opened and nothing else is done, so that nothing changes unseen.
    fn opens_what_it_would_change(&mut self, n: usize, key: Key) -> bool {
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        let at = self.seen_caret().filter(|c| n < count && c.0 == n && c.1 == c.2).map(|c| c.1);
        let len = self.view_at(n).map_or(0, |v| v.len());
        let shut = self.blocks().and_then(|(_, b)| b.get(n)).is_some_and(|b| b.kind == BlockType::Toggle && self.is_closed(&b.id));
        if key == Key::Delete && shut && at == Some(len) {
            self.set_open(n, Some(true));
        } else if let Some(before) = n.checked_sub(1).filter(|p| key == Key::Backspace && (n >= count || at == Some(0)) && self.hidden(*p)) {
            self.reveal(before);
        } else {
            return false;
        }
        self.status = tr("The toggle was opened. Press the key again to join or remove.").to_owned();
        true
    }

    /// Enter in block `n`: splits it (in code, a new line). With `Mod` it ticks a to-do, opens or
    /// closes a toggle, or leaves a code block.
    fn enter_key(&mut self, n: usize, mods: Modifiers, virtual_line: bool) {
        let code = self.kind_at(n) == Some(BlockType::Code);
        if mods.command && !mods.alt {
            match self.kind_at(n) {
                Some(BlockType::Code) => self.leave_code(n),
                Some(BlockType::Toggle) => {
                    self.set_open(n, None);
                }
                _ => self.toggle_todo(n),
            }
        } else if mods.is_none() || (mods.shift_only() && code) {
            if virtual_line {
                self.start_paragraph();
            } else {
                let _ = self.run_command("text.splitBlock", &json!({}));
            }
        }
    }

    /// Tab or Shift+Tab in block `n`.
    fn tab_key(&mut self, n: usize, shift: bool) {
        match self.kind_at(n) {
            Some(BlockType::Table) => self.table_tab(n, shift),
            // In code Tab and Shift+Tab indent the lines; Escape and F6 leave the text.
            Some(BlockType::Code) => {
                let _ = self.run_command(if shift { "text.outdentLines" } else { "text.indentLines" }, &json!({}));
            }
            kind => {
                // A list item keeps what the command said.
                let item = self.blocks().and_then(|(_, b)| b.get(n)).is_some_and(Block::is_item);
                if (kind.is_none() || !self.nest(n, !shift)) && !item {
                    self.status = tr(if shift { "Already at the top level." } else { "Nothing to indent under." }).to_owned();
                }
            }
        }
    }

    /// Runs a formatting command; when it found nothing to change the status line says so.
    fn format(&mut self, command: &str, params: &Value) -> bool {
        // A caret inside a link has the link to act on: nothing is empty then.
        let empty = self
            .caret()
            .filter(|c| c.1 == c.2)
            .is_some_and(|(n, at, _)| !self.block_text(n).is_some_and(|t| self.spans_of(&t).iter().any(|s| s.whole.start < at && at < s.whole.end)));
        let done = self.run_command(command, params);
        if done.as_ref().is_ok_and(|v| v.get("changed") == Some(&Value::Bool(false))) {
            let why = if empty { "Nothing was changed: the selection holds no text to format or link." } else { "Nothing was changed." };
            self.status = tr(why).to_owned();
        }
        done.is_ok()
    }

    /// The selected text as Markdown, which the clipboard holds (SPEC §5.1.4): with the signs of
    /// the formats it is in, so that pasting it gives them back.
    fn selected_text(&self) -> Option<String> {
        let (n, from, to) = self.caret().filter(|c| c.1 < c.2)?;
        let block = self.blocks()?.1.get(n)?;
        if !has_view(block) {
            return Some(block.text.chars().skip(from).take(to - from).collect());
        }
        let defs = self.editor.styles.borrow().defs.of_text(&block.text);
        Some(excerpt(&block.text, &defs, from, to))
    }

    /// The end of the selection that stays, and the one that moves (where the caret is drawn), in
    /// shown characters as `caret` is.
    pub(crate) fn ends(&self, caret: (usize, usize, usize)) -> (usize, usize) {
        let (n, from, to) = caret;
        match self.editor.anchor {
            Some((at, stays, moves)) if at == n && (stays.min(moves), stays.max(moves)) == (from, to) => (stays, moves),
            _ => (from, to),
        }
    }

    /// Selects in block `n` from the shown character `stays` to `moves`.
    fn choose(&mut self, n: usize, stays: usize, moves: usize) {
        self.editor.anchor = Some((n, stays, moves));
        let Some((from, to)) = self.view_at(n).map(|v| v.selection(stays.min(moves), stays.max(moves))) else { return };
        if self.caret() != Some((n, from, to)) {
            self.select(n, from, to);
        }
    }

    /// Moves the free end of the selection to `cursor`, keeping the row it is on.
    fn extend(&mut self, n: usize, stays: usize, cursor: CCursor) {
        let at = cursor.index.0;
        self.editor.row_end = (!cursor.prefer_next_row).then_some((n, at));
        self.choose(n, stays, at);
    }

    pub(crate) fn open_link_field(&mut self) {
        let Some((n, from, to)) = self.caret() else { return };
        let Some(text) = self.blocks().and_then(|(_, b)| b.get(n)).map(|b| b.text.clone()) else { return };
        let defs = self.editor.styles.borrow().defs.of_text(&text);
        let url = link_at_in(&text, &defs, from, to).map_or_else(String::new, |l| l.dest);
        let Some(block) = self.blocks().and_then(|(_, b)| b.get(n)).map(|b| b.id.clone()) else { return };
        let pages = PageList::new(url.clone());
        self.editor.close_panels();
        self.editor.link = Some(LinkField { block: Some(block), from, to, was: url, pages, new: true });
    }

    /// Runs `text.setLink` with `params` for the selection the link field was opened for, on the
    /// empty line making the paragraph first. Whether it ran, and the block to go back to.
    fn link_to(&mut self, n: usize, field: &LinkField, params: &Value) -> (bool, usize) {
        if field.block.is_some() {
            // The selection the field was opened for, whatever ran since.
            return (self.select(n, field.from, field.to) && self.format("text.setLink", params), n);
        }
        if !self.start_paragraph() {
            return (false, n);
        }
        if self.run_command("text.setLink", params).is_ok() {
            return (true, self.editor.focused.unwrap_or(n));
        }
        // Refused: the paragraph made for it goes, and the reason stays in sight.
        let why = self.status.clone();
        let _ = self.run_command("edit.undo", &json!({}));
        self.status = why;
        (false, n)
    }

    /// The link field under its block: Enter links the selection (an empty field removes the
    /// link), Escape closes it, and the focus goes back to the text.
    fn link_field(&mut self, ui: &mut Ui, n: usize) {
        let here = self.blocks().and_then(|(_, b)| b.get(n)).map(|b| b.id.clone());
        let Some(mut field) = self.editor.link.take_if(|f| f.block == here) else { return };
        let id = link_field_id();
        let had = ui.memory(|m| m.has_focus(id));
        let enter = had && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        // egui drops the focus on Escape before the widgets are drawn.
        let escape = !field.new && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let label = ui.label(tr("Link address or page title"));
        let keys = ui.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::ArrowDown), i.consume_key(Modifiers::NONE, Key::ArrowUp)));
        let resp = ui.add(egui::TextEdit::singleline(&mut field.pages.query).id(id).desired_width(f32::INFINITY)).labelled_by(label.id);
        if field.new {
            resp.request_focus();
            resp.scroll_to_me(None);
            field.new = false;
        } else if !escape && !had && !resp.has_focus() && ui.memory(|m| m.focused()).is_some_and(|f| self.is_block_widget(f)) {
            // The focus went back into the text: the field is given up.
            return;
        }
        // A text that is not an address looks for pages by title.
        let typed = field.pages.query.trim();
        let address = ["://", "/", "#"].iter().any(|s| typed.contains(s)) || typed.starts_with("mailto:") || typed.starts_with("www.");
        let search = !typed.is_empty() && !address && field.pages.query != field.was;
        // `harbour.org` is a web address first: a page of that title is chosen with the arrows.
        field.pages.set_optional(looks_like_host(typed));
        let page = if search { self.page_list(ui, &mut field.pages, keys, false) } else { None };
        // Enter takes the page marked, when the text finds one.
        let marked = if search && enter { field.pages.marked() } else { None };
        let mut done = escape;
        let mut back = n;
        if let Some(page) = page.or(marked) {
            (done, back) = self.link_to(n, &field, &json!({ "page": page }));
        } else if enter {
            let url = field.pages.query.trim();
            if url.is_empty() && field.block.is_none() {
                done = true;
            } else {
                let url = if url.is_empty() { Value::Null } else { json!(url) };
                (done, back) = self.link_to(n, &field, &json!({ "url": url }));
            }
        }
        if done {
            self.editor.refocus = Some(back);
            ui.ctx().request_repaint();
        } else {
            self.editor.link = Some(field);
        }
    }

    /// Runs `command` on block `n`, with `extra` parameters; the status line says a refusal.
    pub(crate) fn block_command(&mut self, command: &str, n: usize, mut extra: Value) -> bool {
        let Some((page, block)) = self.blocks().and_then(|(p, b)| Some((p.to_owned(), b.get(n)?.id.clone()))) else { return false };
        if let Some(o) = extra.as_object_mut() {
            o.insert("page".to_owned(), json!(page));
            o.insert("block".to_owned(), json!(block));
        }
        self.run_command(command, &extra).is_ok()
    }

    fn kind_at(&self, n: usize) -> Option<BlockType> {
        self.blocks().and_then(|(_, b)| b.get(n)).map(|b| b.kind)
    }

    /// Whether Tab stays in block `n`: a list item, a paragraph, code or the empty line where a
    /// paragraph starts.
    fn tab_stays(&self, n: usize) -> bool {
        self.blocks()
            .is_some_and(|(_, b)| b.get(n).is_none_or(|b| b.is_item() || matches!(b.kind, BlockType::Paragraph | BlockType::Code | BlockType::Table)))
    }

    fn nest(&mut self, n: usize, deeper: bool) -> bool {
        self.block_command(if deeper { "block.indent" } else { "block.outdent" }, n, json!({}))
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

    /// The nearest block the arrows stop on before (`forward` false) or after `n`.
    pub(crate) fn neighbour(&self, n: usize, forward: bool) -> Option<usize> {
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        if forward { (n + 1..=count).find(|i| self.stops_at(*i)) } else { (0..n).rev().find(|i| self.stops_at(*i)) }
    }

    /// Moves into the neighbouring block, the caret at the end nearest to `n`.
    pub(crate) fn step_to(&mut self, n: usize, forward: bool) {
        let Some(to) = self.neighbour(n, forward) else { return };
        if self.enter_table(to, forward) {
            return;
        }
        self.editor.focused = Some(to);
        let count = self.blocks().map_or(0, |(_, b)| b.len());
        if to >= count {
            self.session.disarm();
        } else {
            self.editor.pending = None;
            if forward && !self.textless(to) {
                self.select_seen(to, 0, 0);
            } else {
                self.select_end(to);
            }
        }
    }

    /// The session's caret in block `n` as egui places it: on which row at a soft wrap.
    pub(crate) fn cursor(&self, n: usize, at: usize) -> CCursor {
        let mut cursor = CCursor::new(at);
        cursor.prefer_next_row = self.editor.row_end != Some((n, at));
        cursor
    }

    /// Puts the caret in block `n` where `cursor` is, keeping the row it is on.
    fn place(&mut self, n: usize, cursor: CCursor) {
        let at = cursor.index.0;
        self.editor.row_end = (!cursor.prefer_next_row).then_some((n, at));
        self.select_seen(n, at, at);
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
        let Some(caret) = self.seen_caret() else { return };
        let (_, from, to) = caret;
        let (stays, head) = self.ends(caret);
        let Some(block) = self.blocks().and_then(|(_, b)| b.get(n)).cloned() else { return };
        let chars: Vec<char> = self.view(&block).text().chars().collect();
        let galley = layout(self, ui, Some(&block), self.editor.wrap);
        let here = self.cursor(n, head);
        let line = galley.pos_from_cursor(here);
        let whole = mods.command;
        // With Shift the selection stays in its block; without it, it is given up.
        let shift = mods.shift;
        let stays = if from == to { head } else { stays };
        let at = match key {
            Key::ArrowLeft if !shift && from < to => next_row(from),
            Key::ArrowRight if !shift && from < to => next_row(to),
            Key::ArrowLeft if head == 0 && !shift => {
                if !self.step_cell(n, false) {
                    self.step_to(n, false);
                }
                return;
            }
            Key::ArrowRight if head >= chars.len() && !shift => {
                if !self.step_cell(n, true) {
                    self.step_to(n, true);
                }
                return;
            }
            Key::ArrowLeft => next_row(cluster_start(&chars, head)),
            Key::ArrowRight => next_row(cluster_end(&chars, head)),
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
                } else if !shift && self.step_row(n, down) {
                    return;
                } else if !shift && let Some(other) = self.neighbour(n, down) {
                    return self.enter_at_column(ui, other, line.min.x + lead(self, Some(&block)), down);
                } else if down {
                    galley.end()
                } else {
                    galley.begin()
                }
            }
            _ => return,
        };
        if shift {
            self.extend(n, stays, at);
        } else {
            self.place(n, at);
        }
    }

    /// The caret goes to block `n`'s first (`down`) or last row, under the column `x` of the page.
    fn enter_at_column(&mut self, ui: &Ui, n: usize, x: f32, down: bool) {
        if self.textless(n) {
            self.select_end(n);
            return;
        }
        if self.enter_table(n, down) {
            return;
        }
        self.editor.focused = Some(n);
        let Some(block) = self.blocks().and_then(|(_, b)| b.get(n)).cloned() else { return };
        let galley = layout(self, ui, Some(&block), self.editor.wrap);
        let row = galley.pos_from_cursor(if down { galley.begin() } else { galley.end() });
        let at = galley.cursor_from_pos(vec2(x - lead(self, Some(&block)), row.center().y));
        self.place(n, at);
    }

    /// A link field whose block is gone is given up.
    fn drop_lost_link_field(&mut self) {
        let lost = self.editor.link.as_ref().is_some_and(|f| match &f.block {
            Some(id) => !self.blocks().is_some_and(|(_, b)| b.iter().any(|b| b.id == *id)),
            None => !self.new_line(),
        });
        if lost {
            self.editor.link = None;
        }
    }

    /// What is open under block `n`.
    pub(crate) fn panels(&mut self, ui: &mut Ui, n: usize) {
        self.open_ask_ui(ui, n);
        self.link_field(ui, n);
        self.link_menu(ui, n);
        self.ask_ui(ui, n);
        self.picker_ui(ui, n);
        self.block_menu(ui, n);
    }

    /// The open page's blocks, one widget each. `focus` is the block that must have focus. On a long
    /// page only the blocks in sight are drawn, and those that hold the focus, the caret or an open
    /// panel; the others take the room they need.
    pub(crate) fn blocks_ui(&mut self, ui: &mut Ui, focus: Option<usize>) {
        if let Some(c) = self.caret().filter(|c| Some(*c) != self.editor.seen) {
            self.reveal(c.0);
        }
        let Some((page, blocks)) = self.shared_blocks() else { return };
        self.editor.colours.get_mut().next_frame();
        self.pictures.next_frame(ui.ctx());
        let m = self.metrics;
        // A column on the left holds the handles.
        let gutter = m.indent;
        let wrap = (ui.available_width() - 2.0 * m.gap - gutter).max(1.0);
        self.editor.wrap = wrap;
        self.drop_lost_link_field();
        let mut f = Frame {
            page,
            focus,
            roving: focus.or(self.editor.focused).or_else(|| self.entry_block()),
            editable: self.can_edit(),
            caret: self.caret(),
            seen: self.seen_caret(),
            wrap,
            gutter,
            rows: Vec::new(),
            handled: None,
            pointed: None,
            used: None,
            acts: Vec::new(),
        };
        let extra = usize::from(self.new_line());
        let long = blocks.len() > DRAWN_WHOLE;
        let sight = ui.clip_rect().expand2(vec2(0.0, ui.clip_rect().height() / 2.0)).y_range();
        let mut to_measure = MEASURED_AT_ONCE;
        for n in 0..blocks.len() + extra {
            if self.hidden(n) {
                continue;
            }
            let block = blocks.get(n);
            if long
                && let Some(b) = block
                && !self.always_drawn(&f, n, b)
            {
                let height = self.known_height(ui, b, wrap, &mut to_measure);
                let top = ui.next_widget_position().y;
                if !sight.intersects(egui::Rangef::new(top, top + height)) {
                    let (_, row) = ui.allocate_space(vec2(ui.available_width(), height));
                    f.rows.push(Row { n, top: row.min.y, bottom: row.max.y, left: row.min.x, right: row.max.x });
                    continue;
                }
            }
            match block.filter(|b| is_table(b)) {
                Some(b) => self.table_row(ui, &mut f, n, b),
                None => match block.filter(|b| matches!(b.kind, BlockType::Image | BlockType::File)) {
                    Some(b) => self.media_row(ui, &mut f, n, b),
                    None => self.block_row(ui, &mut f, n, block),
                },
            }
        }
        self.after_blocks(ui, f);
    }

    /// Whether block `n` is drawn even out of sight.
    fn always_drawn(&self, f: &Frame, n: usize, block: &Block) -> bool {
        let e = &self.editor;
        let open = [e.link.as_ref().and_then(|l| l.block.as_ref()), e.menu.as_ref().map(|m| &m.block), e.picker.as_ref().map(|p| &p.block)];
        let more = [
            e.ask.as_ref().map(|a| &a.block),
            e.open_ask.as_ref().map(|a| &a.block),
            e.block_menu.as_ref().map(|m| &m.block),
            e.slash.as_ref().map(Slash::block),
        ];
        f.focus == Some(n)
            || f.roving == Some(n)
            || f.caret.is_some_and(|c| c.0 == n)
            || open.into_iter().chain(more).flatten().any(|id| *id == block.id)
            || self.is_dragged(&block.id)
    }

    /// The height of a block out of sight: as it was drawn or is measured now; past `to_measure`
    /// blocks in one frame, a guess.
    fn known_height(&self, ui: &Ui, block: &Block, wrap: f32, to_measure: &mut usize) -> f32 {
        let key = self.height_key(ui, block, wrap);
        if let Some(height) = self.editor.styles.borrow_mut().height(key) {
            return height;
        }
        let m = self.metrics;
        if matches!(block.kind, BlockType::Image | BlockType::File) {
            return m.row_height * 4.0;
        }
        if let Some(cells) = &block.table {
            // Measured when it is drawn.
            return m.control_height + cells.rows.len() as f32 * m.row_height;
        }
        if *to_measure == 0 {
            let letters = (wrap / (m.body_size * 0.5)).max(1.0);
            return (block.text.len() as f32 / letters).ceil().max(1.0) * m.row_height;
        }
        *to_measure -= 1;
        let height = self.row_height(Some(block), &layout(self, ui, Some(block), wrap));
        self.editor.styles.borrow_mut().heights.insert(key, (height, true));
        height
    }

    /// Keeps the height block `b` was drawn at, for when it is out of sight.
    pub(crate) fn remember_height(&self, ui: &Ui, b: &Block, wrap: f32, height: f32) {
        let key = self.height_key(ui, b, wrap);
        self.editor.styles.borrow_mut().heights.insert(key, (height, true));
    }

    /// What the height of a block comes from.
    fn height_key(&self, ui: &Ui, block: &Block, wrap: f32) -> u64 {
        let m = self.metrics;
        let mut h = std::hash::DefaultHasher::new();
        (std::mem::discriminant(&block.kind), matches!(block.kind, BlockType::Heading(1)), matches!(block.kind, BlockType::Heading(2))).hash(&mut h);
        match &block.table {
            Some(cells) => cells.rows.hash(&mut h),
            None => (&block.text, &block.path, &block.info).hash(&mut h),
        }
        for size in [text_width(self, Some(block), wrap), m.body_size, m.mono_size, m.row_height, m.gap, ui.ctx().pixels_per_point()] {
            size.to_bits().hash(&mut h);
        }
        h.finish()
    }

    /// The height of a block's row, its text laid out as `galley`.
    fn row_height(&self, block: Option<&Block>, galley: &Galley) -> f32 {
        let m = self.metrics;
        let above = if block.is_some_and(|b| header(b).is_some()) { m.control_height } else { 0.0 };
        galley.size().y.max(m.row_height - m.gap) + m.gap + above
    }

    fn table_row(&mut self, ui: &mut Ui, f: &mut Frame, n: usize, b: &Block) {
        let (top, across) = (ui.next_widget_position().y, ui.max_rect().x_range());
        if self.table_ui(ui, (&f.page, n, b), f.focus, f.roving, f.seen, &mut f.pointed, &mut f.acts) {
            f.used = Some((n, Control::Menu));
        }
        let row = Rect::from_x_y_ranges(across, top..=ui.min_rect().bottom().max(top));
        self.remember_height(ui, b, f.wrap, row.height());
        f.rows.push(Row { n, top: row.min.y, bottom: row.max.y, left: row.min.x, right: row.max.x });
        let focused = ui.memory(|mem| mem.has_focus(self.widget(&f.page, n)));
        if self.drag_handle(ui, block_widget(&f.page, n), b, row, focused) {
            f.handled = Some(n);
        }
        self.panels(ui, n);
    }

    fn block_row(&mut self, ui: &mut Ui, f: &mut Frame, n: usize, block: Option<&Block>) {
        let m = self.metrics;
        let Frame { focus, roving, editable, caret, seen, wrap, gutter, .. } = *f;
        let page = f.page.clone();
        let raw = block.is_some_and(|b| b.kind == BlockType::Raw);
        let divider = block.is_some_and(|b| b.kind == BlockType::Divider);
        let code = block.is_some_and(|b| b.kind == BlockType::Code);
        let title = block.and_then(header);
        let above = if title.is_some() { m.control_height } else { 0.0 };
        let galley = layout(self, ui, block, wrap);
        let height = self.row_height(block, &galley);
        let (_, row) = ui.allocate_space(vec2(ui.available_width(), height));
        let rect = Rect::from_min_max(pos2((row.min.x + gutter + indent(self, block)).min(row.max.x), row.min.y), row.max);
        f.rows.push(Row { n, top: row.min.y, bottom: row.max.y, left: row.min.x, right: row.max.x });
        let id = block_widget(&page, n);
        let writable = editable && !raw && !divider;
        let mut sense = if editable && !writable {
            Sense::CLICK
        } else if writable {
            Sense::CLICK | Sense::DRAG
        } else {
            Sense::hover()
        };
        // After Escape, Tab goes on past the text instead of straight back into it.
        if roving == Some(n) && !self.editor.left {
            sense |= Sense::FOCUSABLE;
        }
        let resp = ui.interact(rect, id, sense);
        let origin = rect.min + vec2(m.gap + mark_width(self, block), m.gap / 2.0 + above);
        self.describe_block(ui, &resp, block, writable);
        self.paint_frames(ui, row.with_min_x(row.min.x + gutter), block);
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
        let cursor_at = |p: Pos2| galley.cursor_from_pos(p - origin);
        let pointer = resp.interact_pointer_pos();
        if block.is_some() && resp.triple_clicked() {
            f.pointed = Some((n, Pointer::All));
        } else if block.is_some() && resp.double_clicked() {
            f.pointed = pointer.map(|p| (n, Pointer::Word(cursor_at(p).index.0)));
        } else if resp.clicked() {
            f.pointed = Some((n, Pointer::Click(block.and(pointer).map(cursor_at), ui.input(|i| i.modifiers.shift))));
        } else if block.is_some() && resp.dragged() {
            let press = ui.input(|i| i.pointer.press_origin());
            f.pointed = press.zip(pointer).map(|(a, b)| (n, Pointer::Drag(cursor_at(a), cursor_at(b))));
        }
        // The selection stays in sight while the link field or the block's menu is open.
        let linking = self.editor.link.as_ref().is_some_and(|f| block.map(|b| &b.id) == f.block.as_ref())
            || self.editor.block_menu.as_ref().is_some_and(|m| block.is_some_and(|b| b.id == m.block));
        let selection = seen.filter(|c| c.0 == n && (focused || linking) && !raw && !divider).map(|c| {
            let (stays, head) = self.ends(c);
            (next_row(stays), self.cursor(n, head))
        });
        if let Some(ends) = selection {
            self.tell_selection(ui, id, block, ends, origin, &galley);
        }
        let bold = block
            .filter(|b| !raw && !code && b.text.contains(['*', '_']))
            .map(|b| ui.painter().layout_job(styled(self, b, &self.view(b), text_width(self, block, wrap), true)));
        let moved = caret != self.editor.seen;
        if moved && focused && (raw || divider) {
            ui.scroll_to_rect(rect, None);
        }
        let text = block.filter(|_| !raw && !code && !divider);
        let drawn = text.map(|_| galley.clone());
        let galley = crate::highlight::coloured(self, ui, block, origin, galley);
        let caret_galley = galley.clone();
        self.paint_block(ui, Placed { rect, origin, galley }, block, Look { selection, focused, moved });
        if let Some(bold) = bold {
            ui.painter().galley(origin + vec2(m.stroke_thin / 2.0, 0.0), bold, egui::Color32::TRANSPARENT);
        }
        if let Some(b) = block
            && (b.is_item() || b.kind == BlockType::Toggle)
            && self.mark(ui, id, rect, b, editable)
        {
            f.used = Some((n, if b.kind == BlockType::Toggle { Control::Switch } else { Control::Tick }));
        }
        if let Some(title) = title
            && self.header_button(ui, id, rect, &title, editable)
        {
            f.used = Some((n, Control::Menu));
        }
        if let Some((b, galley)) = text.zip(drawn) {
            self.link_widgets(ui, n, id, &b.text, (&galley, origin, rect), &mut f.acts);
        }
        if let Some(b) = block
            && self.drag_handle(ui, id, b, row, focused)
        {
            f.handled = Some(n);
        }
        self.panels(ui, n);
        self.slash_ui(ui, n, &caret_galley, origin);
    }

    /// What the pointer and the controls asked for, once the blocks are drawn.
    fn after_blocks(&mut self, ui: &mut Ui, f: Frame) {
        let Frame { page, caret, rows, handled, mut pointed, used, acts, .. } = f;
        self.editor.seen = caret;
        self.editor.seen_cell = self.chosen_cell().map(|c| c.1);
        self.drag_blocks(ui, &rows);
        self.paint_picked(ui, &rows);
        if self.can_edit() {
            self.drop_files(ui, &rows);
        }
        if let Some(n) = handled {
            // Shift and the handle choose the blocks up to it.
            if self.picks(n, ui.input(|i| i.modifiers)) && self.pick_to(n) {
                ui.memory_mut(|mem| mem.request_focus(crate::shell::page_id()));
                ui.ctx().request_repaint();
            } else {
                self.use_control(ui, &page, n, Control::Handle);
            }
        }
        for act in acts {
            match act {
                LinkAct::Follow(n, span) => self.follow(ui.ctx(), n, &span),
                LinkAct::Menu(n, span) => self.open_menu(n, &span),
                LinkAct::Extend(n, at) => pointed = Some((n, Pointer::Click(Some(at), true))),
                LinkAct::OpenPage(_) => {}
            }
            ui.ctx().request_repaint();
        }
        let shift = ui.input(|i| i.modifiers);
        if let Some((n, control)) = used {
            self.use_control(ui, &page, n, control);
        } else if let Some((n, _)) = pointed.as_ref().filter(|(n, w)| matches!(w, Pointer::Click(..)) && self.picks(*n, shift)) {
            if self.pick_to(*n) {
                ui.memory_mut(|mem| mem.request_focus(crate::shell::page_id()));
                ui.ctx().request_repaint();
            }
        } else if let Some((n, what)) = pointed {
            self.point(n, what);
            let widget = self.widget(&page, n);
            ui.memory_mut(|mem| mem.request_focus(widget));
            ui.ctx().request_repaint();
        }
    }

    /// Tells assistive technology the text runs of the block with the caret, the selection and the
    /// format there.
    fn tell_selection(&self, ui: &Ui, id: Id, block: Option<&Block>, (stays, head): (CCursor, CCursor), origin: Pos2, galley: &Galley) {
        let range = CCursorRange::two(stays, head);
        let place = TSTransform::from_translation(origin.to_vec2());
        egui::text_selection::accesskit_text::update_accesskit_for_text_widget(ui.ctx(), id, Some(range), place, galley);
        let add = |said: &str| {
            ui.ctx().accesskit_node_builder(id, |node| {
                let about = node.description().unwrap_or_default().to_owned();
                node.set_description(format!("{about}. {said}"));
            });
        };
        if let Some(said) = self.format_said() {
            add(&said);
        }
        if let Some(b) = block
            && stays != head
        {
            // A paragraph's text selection is not passed on by every platform layer, so it is also
            // said in words.
            let (from, to) = (stays.index.0.min(head.index.0), stays.index.0.max(head.index.0));
            let chosen: String = self.view(b).text().chars().skip(from).take(to - from).collect();
            add(&format!("{}: {chosen}", tr("Selected")));
        }
    }

    /// Puts the caret or the selection of block `n` where the pointer says.
    fn point(&mut self, n: usize, what: Pointer) {
        self.editor.close_panels();
        self.editor.focused = Some(n);
        if self.textless(n) {
            self.select_end(n);
            return;
        }
        let chars: Vec<char> = self.view_at(n).map_or_else(Vec::new, |v| v.text().chars().collect());
        match what {
            Pointer::Click(Some(at), shift) => match self.seen_caret().filter(|c| shift && c.0 == n) {
                Some(c) => {
                    let stays = self.ends(c).0;
                    self.extend(n, stays, at);
                }
                None => self.place(n, at),
            },
            Pointer::Click(None, _) => {
                self.editor.row_end = None;
                self.select_end(n);
            }
            Pointer::Word(at) => {
                let (from, to) = word_at(&chars, at);
                self.choose(n, from, to);
            }
            Pointer::All => self.choose(n, 0, chars.len()),
            Pointer::Drag(from, to) => self.extend(n, from.index.0, to),
        }
    }

    /// A click on a control of block `n`: the caret goes to the block, then the control acts. The
    /// focus goes to the text, which stays on screen.
    fn use_control(&mut self, ui: &mut Ui, page: &str, n: usize, control: Control) {
        if matches!(control, Control::Handle) && !self.can_edit() {
            self.status = tr("Drag the handle to move this block.").to_owned();
            return;
        }
        self.editor.focused = Some(n);
        if self.caret().is_none_or(|c| c.0 != n) {
            self.select_end(n);
        }
        match control {
            Control::Tick => self.toggle_todo(n),
            Control::Switch => {
                self.set_open(n, None);
            }
            // The handle opens the block menu (SPEC §5.1.4).
            Control::Handle => {
                if self.open_block_menu(n) {
                    ui.ctx().request_repaint();
                    return;
                }
                self.status = tr("This block has no options. Drag its handle to move it.").to_owned();
            }
            // The menu takes the focus itself.
            Control::Menu => {
                self.open_block_menu(n);
                ui.ctx().request_repaint();
                return;
            }
        }
        let widget = self.widget(page, n);
        ui.memory_mut(|mem| mem.request_focus(widget));
        ui.ctx().request_repaint();
    }

    /// What the keys do on a block without text.
    pub(crate) fn whole_keys(&self) -> &'static str {
        if cfg!(target_os = "macos") {
            tr("Enter adds a paragraph after it, Delete removes it, Command+Shift+Up or Down moves it.")
        } else {
            tr("Enter adds a paragraph after it, Delete removes it, Control+Shift+Up or Down moves it.")
        }
    }

    /// Role, name, text and whether the block can be edited (rule 21); raw blocks say why not.
    fn describe_block(&self, ui: &Ui, resp: &egui::Response, block: Option<&Block>, editable: bool) {
        let view = block.map(|b| self.view(b));
        let text = view.as_ref().map_or("", |v| v.text());
        let (role, level, name) = match block {
            Some(b) if b.is_item() => {
                let empty = if matches!(b.kind, BlockType::Todo(_)) { tr("Empty to-do") } else { tr("Empty list item") };
                let level = u8::try_from(b.depth + 1).unwrap_or(u8::MAX);
                (Role::ListItem, Some(level), empty)
            }
            Some(b) => match b.kind {
                BlockType::Heading(level) => (Role::Heading, Some(level), tr("Empty heading")),
                BlockType::Raw => (Role::Code, None, kind_word(b.kind)),
                // Drawn on their own (`media_row`).
                BlockType::Image | BlockType::File => (Role::Image, None, kind_word(b.kind)),
                BlockType::Quote => (Role::Blockquote, None, tr("Empty quote")),
                BlockType::Callout => (Role::Note, None, tr("Empty callout")),
                BlockType::Code => (Role::Code, None, tr("Empty code")),
                BlockType::Divider => (Role::Splitter, None, tr("Divider")),
                BlockType::Toggle => (Role::Paragraph, None, tr("Empty toggle")),
                _ => (Role::Paragraph, None, tr("Empty paragraph")),
            },
            None if self.blocks().is_some_and(|(_, b)| b.is_empty()) => {
                (Role::Paragraph, None, tr("Empty page. Write here, or type / to add a heading, a list, an image…"))
            }
            None => (Role::Paragraph, None, tr("New paragraph")),
        };
        let name = if text.is_empty() { name } else { text };
        // A numbered item's name starts with the number shown.
        // A callout's and a code block's start with the header shown.
        let name = match block {
            Some(b) if b.kind == BlockType::Numbered => format!("{}. {name}", b.number),
            Some(b) if b.kind == BlockType::Callout => format!("{}: {name}", kind_name(&b.info)),
            Some(b) if b.kind == BlockType::Code => format!("{}: {}, {name}", tr("Language"), language_name(&b.info)),
            // What it is, and its first line: the whole source is its value.
            Some(b) if b.kind == BlockType::Raw => {
                let line = b.text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
                format!("{}: {}", kind_word(b.kind), line.chars().take(SAID_MAX).collect::<String>())
            }
            _ => name.to_owned(),
        };
        let name = name.as_str();
        resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, name));
        let raw = block.is_some_and(|b| b.kind == BlockType::Raw);
        let why = tr("This block is shown as its source text and cannot be edited yet.");
        // Too long for its signs to be read: they are there, and this says why.
        let long = view.as_ref().is_some_and(|v| v.is_source()).then(|| tr("This block is very long: it is shown with its Markdown signs."));
        let open = block.filter(|b| b.kind == BlockType::Toggle).map(|b| !self.is_closed(&b.id));
        let mac = cfg!(target_os = "macos");
        ui.ctx().accesskit_node_builder(resp.id, |node| {
            node.set_role(role);
            node.set_label(name);
            node.set_value(text);
            if let Some(level) = level {
                node.set_level(usize::from(level));
            }
            if let Some(open) = open {
                node.set_expanded(open);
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
                    Some(BlockType::Toggle) => match (open == Some(true), mac) {
                        (true, true) => tr("Editable text. Toggle, open. Command+Enter closes."),
                        (true, false) => tr("Editable text. Toggle, open. Control+Enter closes."),
                        (false, true) => tr("Editable text. Toggle, closed. Command+Enter opens."),
                        (false, false) => tr("Editable text. Toggle, closed. Control+Enter opens."),
                    },
                    Some(BlockType::Code) if mac => {
                        tr("Editable code. Tab and Shift+Tab indent; Command+Enter leaves the block; Command+Shift+Enter picks the language; Escape leaves the text.")
                    }
                    Some(BlockType::Code) => {
                        tr("Editable code. Tab and Shift+Tab indent; Control+Enter leaves the block; Control+Shift+Enter picks the language; Escape leaves the text.")
                    }
                    Some(BlockType::Callout) if mac => tr("Editable text. Command+Shift+Enter changes the kind and emoji."),
                    Some(BlockType::Callout) => tr("Editable text. Control+Shift+Enter changes the kind and emoji."),
                    _ => tr("Editable text"),
                });
            } else {
                node.set_read_only();
                let divider = block.is_some_and(|b| b.kind == BlockType::Divider);
                let keys = self.whole_keys();
                node.set_description(match (raw, divider, self.can_edit()) {
                    (true, _, true) => format!("{why} {keys}"),
                    (true, _, false) => why.to_owned(),
                    (_, true, true) => keys.to_owned(),
                    _ => tr("Read-only text").to_owned(),
                });
            }
        });
        if let Some(long) = long {
            ui.ctx().accesskit_node_builder(resp.id, |node| {
                let about = node.description().unwrap_or_default().to_owned();
                node.set_description(format!("{about}. {long}"));
            });
            resp.clone().on_hover_text(long);
        }
        if raw {
            resp.clone().on_hover_text(why);
        }
    }

    fn paint_block(&self, ui: &mut Ui, at: Placed, block: Option<&Block>, state: Look) {
        let (rect, origin) = (at.rect, at.origin);
        use craft_theme::ColorToken as C;
        let m = self.metrics;
        let text = self.colour(C::TextNormal, ui.visuals().text_color());
        if block.is_some_and(|b| b.kind == BlockType::Raw || self.view(b).is_source()) {
            ui.painter().rect_filled(rect, m.radius, self.colour(C::SurfacePanel, ui.visuals().panel_fill));
        }
        if block.is_some_and(|b| b.kind == BlockType::Code) {
            ui.painter().rect_filled(rect, m.radius, self.colour(C::SurfaceSunken, ui.visuals().extreme_bg_color));
        }
        if block.is_some_and(|b| b.kind == BlockType::Divider) {
            let line = Stroke::new(m.stroke_thin, self.colour(C::TextMuted, text));
            ui.painter().hline(rect.shrink(m.gap).x_range(), rect.center().y, line);
        }
        let empty = match block {
            Some(b) if self.view(b).is_empty() => match b.kind {
                BlockType::Quote => Some(tr("Empty quote")),
                BlockType::Callout => Some(tr("Empty callout")),
                BlockType::Code => Some(tr("Empty code")),
                BlockType::Toggle => Some(tr("Empty toggle")),
                _ => None,
            },
            _ => None,
        };
        if let Some(hint) = empty {
            let muted = self.colour(C::TextMuted, text);
            let at = pos2(origin.x + m.gap, origin.y);
            ui.painter().text(at, egui::Align2::LEFT_TOP, hint, FontId::proportional(m.body_size), muted);
        }
        if block.is_none() {
            let muted = self.colour(C::TextMuted, text);
            let hint = pos2(origin.x + m.gap, rect.center().y);
            let empty = self.blocks().is_some_and(|(_, b)| b.is_empty());
            let said = if empty { tr("Write here, or type / to add a heading, a list, an image…") } else { tr("New paragraph") };
            ui.painter().text(hint, egui::Align2::LEFT_CENTER, said, FontId::proportional(m.body_size), muted);
        }
        self.paint_text(ui, at, state);
    }

    /// The focus line, the text, the selection and the caret of a block or a cell.
    pub(crate) fn paint_text(&self, ui: &mut Ui, at: Placed, state: Look) {
        let Placed { rect, origin, mut galley } = at;
        let Look { selection, focused, moved } = state;
        use craft_theme::ColorToken as C;
        let m = self.metrics;
        let text = self.colour(C::TextNormal, ui.visuals().text_color());
        if focused {
            let line = self.colour(C::LineFocus, ui.visuals().selection.stroke.color);
            ui.painter().rect_stroke(rect, m.radius, Stroke::new(m.stroke_thin, line), StrokeKind::Inside);
        }
        let caret = selection.map(|(_, to)| galley.pos_from_cursor(to).translate(origin.to_vec2()));
        if let Some((stays, head)) = selection.filter(|(a, b)| a.index != b.index) {
            let mut visuals = ui.visuals().clone();
            visuals.selection.bg_fill = self.colour(C::StateTextSelection, visuals.selection.bg_fill);
            visuals.selection.stroke.color = text;
            egui::text_selection::visuals::paint_text_selection(&mut galley, &visuals, &CCursorRange::two(stays, head), None);
        }
        ui.painter().galley(origin, galley, text);
        if let Some(caret) = caret {
            ui.painter().line_segment([caret.left_top(), caret.left_bottom()], Stroke::new(m.focus_width, text));
            if moved {
                ui.scroll_to_rect(caret, None);
            }
        }
    }

    /// The bars of the quotes and callouts a block stands in, at their own columns.
    pub(crate) fn paint_frames(&self, ui: &Ui, row: Rect, block: Option<&Block>) {
        use craft_theme::ColorToken as C;
        let m = self.metrics;
        let fallback = ui.visuals().text_color();
        for &(depth, callout) in block.map_or(&[][..], |b| &b.frames) {
            let colour = self.colour(if callout { C::AccentText } else { C::TextMuted }, fallback);
            let x = row.min.x + depth as f32 * m.indent + m.stroke_thin;
            let spacing = ui.spacing().item_spacing.y;
            ui.painter().vline(x, row.min.y..=row.max.y + spacing, Stroke::new(m.focus_width, colour));
        }
    }

    /// The button over a callout (its kind) or a code block (its language), which opens its menu.
    /// `true`: clicked.
    pub(crate) fn header_button(&self, ui: &mut Ui, id: Id, rect: Rect, title: &str, editable: bool) -> bool {
        use craft_theme::ColorToken as C;
        let m = self.metrics;
        let colour = self.colour(C::TextNormal, ui.visuals().text_color());
        let galley = ui.painter().layout_no_wrap(title.to_owned(), FontId::proportional(m.caption_size), colour);
        let at = rect.min + vec2(m.gap, m.gap / 2.0);
        let size = vec2(galley.size().x + 2.0 * m.gap, m.control_height - m.gap / 2.0);
        let area = Rect::from_min_size(at, size);
        let sense = if editable { Sense::CLICK } else { Sense::hover() };
        let resp = ui.interact(area, id.with("header"), sense);
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, editable, title));
        let line = if resp.has_focus() || resp.hovered() { C::LineFocus } else { C::LineBorder };
        ui.painter().rect_stroke(area, m.radius, Stroke::new(m.stroke_thin, self.colour(line, colour)), StrokeKind::Inside);
        ui.painter().galley(pos2(at.x + m.gap, area.center().y - galley.size().y / 2.0), galley, colour);
        resp.clicked()
    }

    /// Draws a list item's bullet, number or checkbox, or a toggle's triangle. `true`: the checkbox
    /// or the triangle was clicked.
    fn mark(&self, ui: &mut Ui, id: Id, rect: Rect, block: &Block, editable: bool) -> bool {
        use craft_theme::ColorToken as C;
        let m = self.metrics;
        let text = self.colour(C::TextNormal, ui.visuals().text_color());
        let left = rect.min.x + m.gap;
        // The middle of the first line of text.
        let middle = rect.min.y + m.gap / 2.0 + ui.painter().layout_no_wrap("x".to_owned(), FontId::proportional(m.body_size), text).size().y / 2.0;
        match block.kind {
            BlockType::Toggle => {
                let side = m.body_size.min(m.indent);
                let centre = pos2(left + side / 2.0, middle);
                let square = Rect::from_center_size(centre, vec2(side, side));
                let sense = if editable { Sense::CLICK } else { Sense::hover() };
                let resp = ui.interact(square, id.with("open"), sense);
                let open = !self.is_closed(&block.id);
                let view = self.view(block);
                let title = if view.is_empty() { tr("Empty toggle") } else { view.text() };
                let name = format!("{}: {title}", if open { tr("Close") } else { tr("Open") });
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, editable, &name));
                ui.ctx().accesskit_node_builder(resp.id, |node| node.set_expanded(open));
                if resp.has_focus() {
                    let line = self.colour(C::LineFocus, ui.visuals().selection.stroke.color);
                    ui.painter().rect_stroke(square, m.radius, Stroke::new(m.stroke_thin, line), StrokeKind::Outside);
                }
                // A triangle: pointing down when open, right when closed.
                let r = side * 0.35;
                let points = if open {
                    vec![centre + vec2(-r, -r / 2.0), centre + vec2(r, -r / 2.0), centre + vec2(0.0, r)]
                } else {
                    vec![centre + vec2(-r / 2.0, -r), centre + vec2(r, 0.0), centre + vec2(-r / 2.0, r)]
                };
                ui.painter().add(egui::Shape::convex_polygon(points, text, Stroke::NONE));
                resp.clicked()
            }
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
                let view = self.view(block);
                let name = if view.is_empty() { tr("Empty to-do") } else { view.text() };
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
                let blocks = Block::list(&v);
                self.editor.hidden = hidden_blocks(&blocks, &self.editor.collapsed);
                let mut blocks = blocks;
                follow_cells(&mut blocks, self.chosen_cell());
                // The definitions stand in blocks kept as written.
                let raw: Vec<&str> =
                    blocks.iter().filter(|b| b.kind == BlockType::Raw && b.text.trim_start().starts_with('[')).map(|b| b.text.as_str()).collect();
                let defs = Definitions::of(&raw.join("\n\n"));
                let styles = self.editor.styles.get_mut();
                styles.next_reading();
                if styles.defs != defs {
                    *styles = Styles { defs, ..Styles::default() };
                }
                if v.get("truncated") == Some(&json!(true)) { Body::Cut(Arc::new(blocks)) } else { Body::Blocks(Arc::new(blocks)) }
            }
            Err(e) => match e.details.get("reason").and_then(Value::as_str) {
                Some("duplicate_id") => Body::Conflicted(Conflicted::duplicate(&e.details)),
                Some("conflicted") => {
                    let source = self.session.run("page.get", &json!({ "page": id, "format": "source" }), &Actor::app());
                    let Ok(found) = source else { return Body::Missing(e.message) };
                    if found.get("truncated") == Some(&json!(true)) {
                        return Body::Missing(tr("This page is conflicted and over 10 MiB: resolve it in a text editor.").to_owned());
                    }
                    let field = |key: &str| found.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
                    Body::Conflicted(Conflicted::Markers { path: field("path"), text: field("markdown") })
                }
                _ => Body::Missing(e.message),
            },
        }
    }
}
