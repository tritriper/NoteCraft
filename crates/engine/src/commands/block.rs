//! `page.get`, `block.insert`, `block.setText`, `block.turnInto`, `block.delete`, `block.indent`,
//! `block.outdent`, `block.move`, `block.setChecked`, `select.set` and `text.insert`, `text.delete`,
//! `text.splitBlock` (commands.md §3 and §4, US-L1-03 and US-L1-04, ADR 0018 and 0019).
//!
//! A page is read as the file says it (ADR 0011); a command changes the blocks it names and the
//! file keeps every other block's bytes. Block ids are session ids: they live in the session's
//! block table by page version and are never written.

use notecraft_md::frontmatter;
use notecraft_md::links::text_links;
use notecraft_md::{
    CalloutKind, Changed, Code, Document, ListKind, Marks, Shown, Table, TextBlock, TextError, TextKind, Typed, Wrap, block_holds, close_signs,
    cuts_a_pair, erase, join, reference_definitions, runs_in, set_link_in, shown, split, toggle_mark_in, type_text, write_media,
};
use notecraft_model::Id;
use notecraft_store::digest;
use serde_json::{Map, Value, json};

use super::page::{PAGE_FILE_MAX, invalid, keyed_text, read_source, read_text, required_id, rev_of, unreadable};
use super::page_blocks::{At, Content, DEPTH_MAX, Node, Open, contents, normalize, opening_emoji};
use super::section::{HEADING_MAX, find, sections};
use super::tree::{FILE_MAX, LINKS_MAX};
use crate::address::refused_scheme;
use crate::blocks::{Armed, PAUSE_MS, STEP_CHARS, Selection, Typing, cluster_end, cluster_start, word_end, word_start};
use crate::conflicts;
use crate::ctx::Ctx;
use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::linkpath;
use crate::pages::{Adopted, Page, Tree, scan};
use crate::registry::{CommandSpec, Handler};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;
use notecraft_model::emoji;

/// Markdown of one block, in bytes (commands.md §1.0: any string).
pub(super) const MARKDOWN_MAX: usize = 1 << 20;

static PAGE_GET_FIELDS: [Field; 4] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field {
        name: "format",
        kind: Kind::Enum(&["markdown", "blocks", "outline", "source"]),
        required: false,
        description: "markdown (default: the body), blocks, outline (headings only) or source (the whole file, as markdown)",
    },
    Field {
        name: "section",
        kind: Kind::String { max_len: HEADING_MAX },
        required: false,
        description: "only the section under the heading with this text",
    },
    Field {
        name: "headingIndex",
        kind: Kind::Integer { min: 0, max: 1 << 40 },
        required: false,
        description: "only the section under this heading, counted from 0",
    },
];
static PROPS_FIELDS: [Field; 6] = [
    Field { name: "level", kind: Kind::Integer { min: 1, max: 6 }, required: false, description: "heading level, 1 to 3" },
    Field { name: "checked", kind: Kind::Bool, required: false, description: "to-do state" },
    Field { name: "language", kind: Kind::String { max_len: 64 }, required: false, description: "code language; empty for none" },
    Field {
        name: "kind",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "callout kind: note, tip, important, warning or caution",
    },
    Field { name: "icon", kind: Kind::String { max_len: 32 }, required: false, description: "callout emoji; empty for none" },
    Field { name: "caption", kind: Kind::String { max_len: 1000 }, required: false, description: "image caption (a later story)" },
];
static INSERT_FIELDS: [Field; 7] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field {
        name: "type",
        kind: Kind::String { max_len: 32 },
        required: true,
        description: "paragraph, heading, bulleted, numbered, todo, quote, callout, code, divider, toggle or table",
    },
    Field { name: "after", kind: Kind::Id, required: false, description: "the block to insert after; absent: at the end" },
    Field { name: "parent", kind: Kind::Id, required: false, description: "the list item, quote, callout or toggle to put the block under" },
    Field {
        name: "markdown",
        kind: Kind::Text { max_bytes: MARKDOWN_MAX },
        required: false,
        description: "the inline Markdown text; the code for a code block, the title for a toggle",
    },
    Field {
        name: "props",
        kind: Kind::Object(&PROPS_FIELDS),
        required: false,
        description: "level (heading), checked (to-do), language (code), kind and icon (callout)",
    },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static SET_TEXT_FIELDS: [Field; 4] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "block", kind: Kind::Id, required: true, description: "the block" },
    Field { name: "markdown", kind: Kind::Text { max_bytes: MARKDOWN_MAX }, required: true, description: "the inline Markdown text" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static TURN_FIELDS: [Field; 5] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "block", kind: Kind::Id, required: true, description: "the block" },
    Field {
        name: "type",
        kind: Kind::String { max_len: 32 },
        required: true,
        description: "paragraph, heading, bulleted, numbered, todo, quote, callout, code or toggle",
    },
    Field { name: "level", kind: Kind::Integer { min: 1, max: 6 }, required: false, description: "heading level, 1 to 3" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static BLOCK_FIELDS: [Field; 3] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "block", kind: Kind::Id, required: true, description: "the block" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static MOVE_FIELDS: [Field; 6] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "block", kind: Kind::Id, required: true, description: "the block to move, with what is under it" },
    Field {
        name: "after",
        kind: Kind::IdOrNull,
        required: false,
        description: "the block it follows, at that block's level; null: first on the page, or first under parent",
    },
    Field {
        name: "parent",
        kind: Kind::Id,
        required: false,
        description: "the list item, quote, callout or toggle to put it under (last, unless after says where)",
    },
    Field { name: "delta", kind: Kind::Integer { min: -1, max: 1 }, required: false, description: "one place up (-1) or down (1)" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static SET_PROPS_FIELDS: [Field; 4] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "block", kind: Kind::Id, required: true, description: "the block" },
    Field { name: "props", kind: Kind::Object(&PROPS_FIELDS), required: true, description: "the properties to change" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static CHECK_FIELDS: [Field; 4] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "block", kind: Kind::Id, required: true, description: "the to-do" },
    Field { name: "checked", kind: Kind::Bool, required: true, description: "ticked or not" },
    Field {
        name: "expectedRev",
        kind: Kind::String { max_len: 64 },
        required: false,
        description: "refuse when the page changed since this revision",
    },
];
static SELECT_FIELDS: [Field; 6] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "block", kind: Kind::Id, required: true, description: "the block" },
    Field { name: "from", kind: Kind::Integer { min: 0, max: 1 << 40 }, required: true, description: "start, in characters" },
    Field { name: "to", kind: Kind::Integer { min: 0, max: 1 << 40 }, required: true, description: "end, in characters (equal to from: a caret)" },
    Field { name: "row", kind: Kind::Integer { min: 0, max: 1 << 40 }, required: false, description: "in a table, the row (0: the header)" },
    Field { name: "column", kind: Kind::Integer { min: 0, max: 1 << 40 }, required: false, description: "in a table, the column" },
];
static INSERT_TEXT_FIELDS: [Field; 2] = [
    Field { name: "text", kind: Kind::Text { max_bytes: MARKDOWN_MAX }, required: true, description: "the text, without line breaks" },
    Field {
        name: "typed",
        kind: Kind::Bool,
        required: false,
        description: "typed in the editor: shown as typed, at the edge of a format as the editor shows it, closing signs apply their format",
    },
];
static DELETE_TEXT_FIELDS: [Field; 2] = [
    Field { name: "direction", kind: Kind::Enum(&["backward", "forward"]), required: true, description: "backspace or delete" },
    Field { name: "unit", kind: Kind::Enum(&["char", "word"]), required: false, description: "a character (default) or a word" },
];

/// A link destination, in bytes.
const URL_MAX: usize = 8192;

static TOGGLE_MARK_FIELDS: [Field; 1] =
    [Field { name: "mark", kind: Kind::Enum(&["bold", "italic", "strike", "code"]), required: true, description: "the mark" }];
static SET_LINK_FIELDS: [Field; 2] = [
    Field { name: "url", kind: Kind::StringOrNull { max_len: URL_MAX }, required: false, description: "where the link goes; null removes the link" },
    Field { name: "page", kind: Kind::Id, required: false, description: "a page to link to, instead of a url" },
];

fn enabled(s: &Session) -> Option<&'static str> {
    if s.has_files() { None } else { Some("no_workspace") }
}

fn caret_enabled(s: &Session) -> Option<&'static str> {
    if !s.has_files() {
        Some("no_workspace")
    } else if s.selection().is_none() {
        Some("no_caret")
    } else {
        None
    }
}

fn no_caret(id: &str) -> CmdError {
    CmdError::disabled(id, "no_caret")
}

pub(super) fn text_error(e: TextError, field: &str) -> CmdError {
    let message = match e {
        TextError::LineBreak => "a heading or a title is one line",
        TextError::BlankLine => "a blank line would split this block in two; make a new block instead",
        TextError::ReservedForm => "this text has the form the file keeps for an image, an attachment or an embedded view; it is not text",
        TextError::LineTooLong => "a line of a block is at most 1 MiB",
        TextError::Unrepresentable => "this text cannot be written as a block: it would read back as something else",
    };
    invalid(field, message).with_detail("reason", e.reason())
}

/// The live (or, to read, any) page `id` of the tree.
fn locate(tree: &Tree, id: Id, write: bool) -> Result<Page, CmdError> {
    let page = if write { tree.live(id, Some("page"))? } else { tree.one(id, Some("page"))? };
    Ok(page.clone())
}

/// The ids of the `count` blocks of this version of a file: the same each time it is read.
/// `listed`: the caller only names them in a listing, as its `listed`th page.
fn block_ids_of(ctx: &Ctx<'_>, path: &str, bytes: &[u8], count: usize, listed: Option<usize>) -> Result<Vec<Id>, CmdError> {
    let dg = digest(bytes);
    let known = ctx.session().block_ids().borrow().get(path, &dg).filter(|v| v.len() == count).cloned();
    let ids = match &known {
        Some(ids) => ids.clone(),
        None => (0..count).map(|_| ctx.new_id()).collect::<Result<Vec<_>, _>>()?,
    };
    let mut table = ctx.session().block_ids().borrow_mut();
    match listed {
        Some(answer) => table.put_listed(path, &dg, ids.clone(), answer),
        None if known.is_some() => table.promote(path, &dg),
        None => table.put(path, &dg, ids.clone()),
    }
    Ok(ids)
}

/// The block of the page file at `path` that holds each of `offsets` (bytes of its body), with the
/// id `page.get` gives it; `None` where the file cannot be read as blocks (conflicted, not UTF-8).
/// `listed`: the page's place in the answer that names them. Also gives how many ids the page has.
pub(super) fn blocks_at(ctx: &Ctx<'_>, path: &str, offsets: &[usize], listed: usize) -> Result<(Vec<Option<String>>, usize), CmdError> {
    let none = || (offsets.iter().map(|_| None).collect(), 0);
    let Some(bytes) = ctx.peek(path, FILE_MAX + 1)? else { return Ok(none()) };
    if bytes.len() > FILE_MAX || crate::conflicts::marked(&bytes) {
        return Ok(none());
    }
    let Ok(text) = std::str::from_utf8(&bytes) else { return Ok(none()) };
    let head = text.len() - frontmatter::split_front_matter(text).1.len();
    let doc = Document::parse(text);
    let blocks = contents(&doc);
    let ids = block_ids_of(ctx, path, &bytes, blocks.len(), Some(listed))?;
    let links = Links::of(text, &doc, &blocks);
    let found = offsets.iter().map(|at| {
        let at = head + at;
        let pos = doc.blocks().partition_point(|b| b.span.start <= at).checked_sub(1)?;
        ids.get(links.block_at(pos, at)?).map(Id::to_string)
    });
    Ok((found.collect(), ids.len()))
}

/// Which block each link of a page is in.
struct Links<'a> {
    doc: &'a Document,
    nodes: &'a [Node],
    /// Where the links of the file begin, in order.
    at: Vec<usize>,
    definitions: String,
}

impl<'a> Links<'a> {
    fn of(text: &str, doc: &'a Document, nodes: &'a [Node]) -> Self {
        let nested = nodes.iter().any(|n| n.depth > 0 && !n.content.is_item());
        // Only blocks in blocks need the links to be counted.
        let links = if nested { text_links(text, LINKS_MAX).unwrap_or_default() } else { Vec::new() };
        let mut at: Vec<usize> = links.into_iter().map(|l| l.at).collect();
        at.sort_unstable();
        let definitions = if nested { reference_definitions(frontmatter::split_front_matter(text).1) } else { String::new() };
        Links { doc, nodes, at, definitions }
    }

    /// The place in `nodes` of the block that holds the link at byte `at` of the file, which is in
    /// block `pos` of the document. In a container the links before it are counted; where the
    /// count does not come out right, it is the container.
    fn block_at(&self, pos: usize, at: usize) -> Option<usize> {
        let span = self.doc.blocks().get(pos)?.span.clone();
        let starts = self.doc.item_starts(pos);
        let item = starts.as_ref().map(|s| s.partition_point(|s| span.start + s <= at).saturating_sub(1));
        let head = |n: &Node| n.at.filter(|a| a.scope.is_none()).map(|a| (a.pos, a.item));
        let first = self.nodes.iter().position(|n| head(n) == Some((pos, item)))?;
        let count = 1 + self.nodes.iter().skip(first + 1).take_while(|n| head(n).is_none()).count();
        if count == 1 {
            return Some(first);
        }
        // The bytes of this block or item.
        let begin = item.and_then(|i| starts.as_ref()?.get(i)).map_or(span.start, |s| span.start + s);
        let end = item.and_then(|i| starts.as_ref()?.get(i + 1)).map_or(span.end, |s| span.start + s);
        let place = |b: usize| self.at.partition_point(|l| *l < b);
        let mut owners = Vec::new();
        for (n, node) in self.nodes.iter().enumerate().skip(first).take(count) {
            let source;
            let words = match &node.content {
                Content::Raw(source) => source.as_str(),
                Content::Code(_) => "",
                Content::Media(media) => {
                    source = write_media(media).unwrap_or_default();
                    source.as_str()
                }
                Content::Table(table) => {
                    source = table.source();
                    source.as_str()
                }
                _ => node.text().unwrap_or(""),
            };
            if words.contains('[') {
                let held = text_links(&format!("{words}\n\n{}", self.definitions), LINKS_MAX).unwrap_or_default();
                owners.extend(held.iter().filter(|l| l.at < words.len()).map(|_| n));
            }
        }
        if owners.len() != place(end) - place(begin) {
            return Some(first);
        }
        owners.get(place(at) - place(begin)).copied().or(Some(first))
    }
}

fn open_page(ctx: &Ctx<'_>, page: Page, write: bool) -> Result<Open, CmdError> {
    let (text, bytes) = read_text(ctx, &page)?;
    open_text(ctx, page, write, text, &bytes)
}

fn open_text(ctx: &Ctx<'_>, page: Page, write: bool, text: String, bytes: &[u8]) -> Result<Open, CmdError> {
    if write && matches!(page.adopted, Some(Adopted::Unreadable(_))) {
        return Err(unreadable(&page));
    }
    let doc = Document::parse(&text);
    let mut nodes = contents(&doc);
    let ids = block_ids_of(ctx, &page.path, bytes, nodes.len(), None)?;
    for (node, id) in nodes.iter_mut().zip(ids) {
        node.id = id;
    }
    Ok(Open::new(page, text, doc, nodes))
}

pub(super) fn open_param(ctx: &Ctx<'_>, p: &Map<String, Value>, write: bool) -> Result<Open, CmdError> {
    let r = required_id(p, "page")?;
    let tree = scan(ctx)?;
    let id = tree.resolve(&r, "page")?;
    let open = open_page(ctx, locate(&tree, id, write)?, write)?;
    if let Some(want) = p.get("expectedRev").and_then(Value::as_str) {
        let current = rev_of(open.text.as_bytes());
        if want != current {
            return Err(CmdError::new(ErrorCode::Conflict, format!("{} changed since revision {want}", open.page.path))
                .with_detail("currentRev", current)
                .with_detail("path", open.page.path.as_str()));
        }
    }
    Ok(open)
}

/// The file text for the body's new text; an adopted file gets its front matter with its first
/// write (ADR 0015).
pub(super) fn final_text(ctx: &Ctx<'_>, open: &Open, body: String) -> Result<String, CmdError> {
    if body == open.text || open.page.adopted.is_none() {
        return Ok(body);
    }
    keyed_text(ctx, &open.page, &body, "id", Some(&open.page.id.to_string()))
}

fn ids(open: &Open) -> Vec<Id> {
    open.nodes.iter().map(|n| n.id).collect()
}

/// Stages the page file and remembers the ids of its new version; returns the new `rev`. `field`
/// names the parameter to blame when the blocks cannot be written.
pub(super) fn stage(ctx: &mut Ctx<'_>, open: &mut Open, field: &str) -> Result<String, CmdError> {
    normalize(&mut open.nodes);
    // Each turn writes one more of the few blocks next to a deletion plainly, so this ends soon.
    // The first refusal is the one said: it names what the person sees.
    let body = if open.moved.is_empty() {
        match open.render(field) {
            Ok(body) => body,
            Err(refused) => loop {
                if !open.write_next_plain() {
                    return Err(refused);
                }
                if let Ok(body) = open.render(field) {
                    break body;
                }
            },
        }
    } else {
        if open.needs_placeholder() {
            let message =
                "this cannot be done here: a paragraph would be taken for the text of the quote or callout that has none; nothing was changed";
            return Err(invalid(field, message).with_detail("reason", "unrepresentable"));
        }
        open.render_moved(field)?
    };
    let text = final_text(ctx, open, body)?;
    if text != open.text {
        ctx.write(&open.page.path, text.as_bytes());
    }
    let kept = open.lasting_ids(&text);
    ctx.session().block_ids().borrow_mut().put(&open.page.path, &digest(text.as_bytes()), kept);
    Ok(rev_of(text.as_bytes()))
}

fn normal(text: &str) -> String {
    text.replace("\r\n", "\n")
}

fn count(s: &str) -> usize {
    s.chars().count()
}

/// The caret goes to `from..to` of the block; in a table it stays in the cell it is in.
fn set_selection(ctx: &Ctx<'_>, page: Id, block: Id, from: usize, to: usize) {
    let mut state = ctx.session().edit_state().borrow_mut();
    let cell = state.selection.filter(|s| s.page == page && s.block == block).and_then(|s| s.cell);
    state.selection = Some(Selection { page, block, from, to, cell });
}

// ---- page.get ----

/// What follows the closing fence of the front matter that opens `text`; all of it when none
/// closes.
fn after_fence(text: &str) -> &str {
    let mut at = 0;
    for (n, line) in text.split_inclusive('\n').enumerate() {
        at += line.len();
        if n > 0 && matches!(line.trim_end(), "---" | "...") {
            return text.get(at..).unwrap_or(text);
        }
    }
    text
}

/// Of a page over 10 MiB, its first whole lines up to that size: what `page.get` shows of it.
/// `None` for any other page.
fn first_part(ctx: &Ctx<'_>, page: &Page) -> Result<Option<String>, CmdError> {
    let Some(mut bytes) = ctx.peek(&page.path, PAGE_FILE_MAX + 1)?.filter(|b| b.len() > PAGE_FILE_MAX) else { return Ok(None) };
    bytes.truncate(PAGE_FILE_MAX);
    if let Some(end) = bytes.iter().rposition(|b| *b == b'\n') {
        bytes.truncate(end + 1);
    }
    // A single long line can be cut inside a character.
    if let Err(e) = std::str::from_utf8(&bytes)
        && e.error_len().is_none()
    {
        bytes.truncate(e.valid_up_to());
    }
    String::from_utf8(bytes).map(Some).map_err(|_| {
        CmdError::new(ErrorCode::Corrupt, format!("{} is not UTF-8 text", page.path))
            .with_detail("path", page.path.as_str())
            .with_detail("reason", "utf8")
    })
}

/// The most of one side or copy of a conflict that an error carries, in bytes.
const SIDE_MAX: usize = 1 << 20;

/// `text`, or, when it is too long for an error, what starts at character `at` (where the conflict
/// is), and whether it was cut.
fn clip(text: &str, at: usize) -> (&str, bool) {
    if text.len() <= SIDE_MAX {
        return (text, false);
    }
    let from = text.char_indices().nth(at).map_or(0, |(i, _)| i);
    let rest = text.get(from..).unwrap_or("");
    let mut end = rest.len().min(SIDE_MAX);
    while !rest.is_char_boundary(end) {
        end -= 1;
    }
    (rest.get(..end).unwrap_or(""), true)
}

/// The characters of the lines that two texts share before they first differ.
fn shared(a: &str, b: &str) -> usize {
    a.split_inclusive('\n').zip(b.split_inclusive('\n')).take_while(|(x, y)| x == y).map(|(x, _)| x.chars().count()).sum()
}

/// The refusal of a page with markers, with both sides for the caller to read: `conflictAt` is the
/// character of each, as given, where it first differs from the other, `lengths` their sizes when
/// one was cut.
fn with_sides(ctx: &Ctx<'_>, page: &Page, e: CmdError) -> CmdError {
    if e.details.get("reason") != Some(&json!("conflicted")) {
        return e;
    }
    let Ok((text, _)) = read_source(ctx, page) else { return e };
    let (ours, theirs) = frontmatter::conflict_sides(&text);
    let at = ours.chars().zip(theirs.chars()).take_while(|(a, b)| a == b).count();
    let ((a, cut_a), (b, cut_b)) = (clip(&ours, at), clip(&theirs, at));
    // A cut side starts at its conflict.
    let start = |cut: bool| if cut { 0 } else { at };
    let mut e = e.with_detail("ours", a).with_detail("theirs", b).with_detail("conflictAt", json!({ "ours": start(cut_a), "theirs": start(cut_b) }));
    if cut_a || cut_b {
        e = e.with_detail("truncated", true).with_detail("lengths", json!({ "ours": ours.chars().count(), "theirs": theirs.chars().count() }));
    }
    e
}

/// The refusal of a duplicated id, with the text of the first two copies.
fn with_copies(ctx: &Ctx<'_>, tree: &Tree, id: Id, e: CmdError) -> CmdError {
    if e.details.get("reason") != Some(&json!("duplicate_id")) {
        return e;
    }
    let texts: Vec<(&str, String)> =
        tree.find(id).iter().take(2).filter_map(|p| read_source(ctx, p).ok().map(|(text, _)| (p.path.as_str(), text))).collect();
    let at = match texts.as_slice() {
        [(_, a), (_, b)] => shared(a, b),
        _ => 0,
    };
    let copies: Vec<Value> = texts
        .iter()
        .map(|(path, text)| {
            let (part, cut) = clip(text, at);
            let mut copy = json!({ "path": path, "markdown": part, "conflictAt": if cut { 0 } else { at } });
            if cut && let Some(o) = copy.as_object_mut() {
                o.insert("truncated".to_string(), json!(true));
                o.insert("length".to_string(), json!(text.chars().count()));
            }
            copy
        })
        .collect();
    e.with_detail("copies", Value::Array(copies))
}

fn type_name(kind: ListKind) -> &'static str {
    match kind {
        ListKind::Bulleted => "bulleted",
        ListKind::Numbered => "numbered",
        ListKind::Todo(_) => "todo",
        ListKind::Block => "raw",
    }
}

/// The blocks of a page as `page.get` gives them; a block under another names its parent.
fn blocks_json(open: &Open) -> Vec<Value> {
    // The blocks that may hold the current one.
    let mut above: Vec<(u8, Id)> = Vec::new();
    open.nodes
        .iter()
        .map(|n| {
            let id = n.id.to_string();
            while above.last().is_some_and(|a| a.0 >= n.depth) {
                above.pop();
            }
            let mut out = match &n.content {
                Content::Text(TextBlock { kind: TextKind::Paragraph, text }) => json!({ "block": id, "type": "paragraph", "markdown": text }),
                Content::Text(TextBlock { kind: TextKind::Heading(level), text }) => {
                    json!({ "block": id, "type": "heading", "level": level, "markdown": text })
                }
                Content::Raw(text) => json!({ "block": id, "type": "raw", "markdown": text }),
                Content::Item { kind, text } => {
                    let mut out = json!({ "block": id, "type": type_name(*kind), "markdown": text });
                    if let (ListKind::Todo(checked), Some(o)) = (kind, out.as_object_mut()) {
                        o.insert("checked".to_string(), json!(checked));
                    }
                    out
                }
                Content::Box { wrap: Wrap::Quote, text } => json!({ "block": id, "type": "quote", "markdown": text }),
                Content::Box { wrap: Wrap::Callout { kind }, text } => {
                    let mut out = json!({ "block": id, "type": "callout", "kind": kind.name(), "markdown": text });
                    if let (Some((icon, _)), Some(o)) = (opening_emoji(text), out.as_object_mut()) {
                        o.insert("icon".to_string(), json!(icon));
                    }
                    out
                }
                Content::Box { wrap: Wrap::Toggle { .. }, text } => json!({ "block": id, "type": "toggle", "markdown": text }),
                Content::Code(code) => json!({ "block": id, "type": "code", "language": code.language, "markdown": code.code }),
                Content::Divider => json!({ "block": id, "type": "divider" }),
                Content::Media(media) => {
                    let path = linkpath::parse(&media.dest).and_then(|d| linkpath::join(linkpath::folder_of(&open.page.path), &d.path));
                    let markdown = write_media(media).unwrap_or_default();
                    let mut out =
                        json!({ "block": id, "type": if media.image { "image" } else { "file" }, "markdown": markdown, "attachment": path });
                    if let Some(o) = out.as_object_mut() {
                        o.insert(if media.image { "alt" } else { "name" }.to_string(), json!(media.text));
                        if media.image {
                            o.insert("caption".to_string(), json!(media.caption));
                        }
                    }
                    out
                }
                Content::Table(table) => {
                    let rows: Vec<Vec<String>> = (0..table.rows()).map(|r| (0..table.columns()).filter_map(|c| table.cell(r, c)).collect()).collect();
                    let align: Vec<&str> = (0..table.columns()).map(|c| table.align(c).name()).collect();
                    json!({ "block": id, "type": "table", "markdown": table.source().replace("\r\n", "\n"), "align": align, "rows": rows })
                }
            };
            if let (Some(parent), Some(o)) = (above.last(), out.as_object_mut()) {
                o.insert("parent".to_string(), json!(parent.1.to_string()));
            }
            if matches!(n.content, Content::Item { .. } | Content::Box { .. }) {
                above.push((n.depth, n.id));
            }
            out
        })
        .collect()
}

fn page_get(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let r = required_id(p, "page")?;
    let tree = scan(ctx)?;
    let id = tree.resolve(&r, "page")?;
    let page = locate(&tree, id, false).map_err(|e| with_copies(ctx, &tree, id, e))?;
    let parent = page.parent.and_then(|i| tree.pages.get(i)).map(|q| q.id.to_string());
    let mut out = json!({
        "page": page.id.to_string(),
        "title": page.meta.title,
        "parent": parent,
        "order": page.meta.order,
        "icon": page.meta.icon.as_deref().map(|i| emoji::as_icon(i).unwrap_or_else(|| i.to_string())),
        "created": page.meta.created,
        "trashed": tree.is_hidden(&page),
        "path": page.path,
    });
    let format = p.get("format").and_then(Value::as_str);
    let wanted = p.contains_key("section") || p.contains_key("headingIndex");
    if wanted && matches!(format, Some("outline" | "source")) {
        return Err(invalid("format", "the outline and the source are of the whole page; ask for them without a section"));
    }
    let large = first_part(ctx, &page)?;
    let Some(o) = out.as_object_mut() else { return Err(CmdError::internal()) };
    if large.is_some() {
        let message = "This page is over 10 MiB: it opens read-only and shows only its first 10 MiB";
        o.insert("readOnly".to_string(), json!(true));
        o.insert("truncated".to_string(), json!(true));
        o.insert("notices".to_string(), json!([{ "code": "page_too_large", "message": message, "path": page.path }]));
    }
    if format == Some("source") {
        // The file as it is, conflicted or unreadable included: nothing is parsed.
        let (text, bytes) = match large {
            Some(text) => (text.clone(), text.into_bytes()),
            None => read_source(ctx, &page)?,
        };
        o.insert("rev".to_string(), json!(rev_of(&bytes)));
        o.insert("markdown".to_string(), json!(text));
        return Ok(out);
    }
    // Markers may lie past the part that is read.
    if large.is_some() && ctx.session().files().is_some_and(|f| f.marked(&page.path).unwrap_or(false)) {
        return Err(conflicts::has_markers(&page.path));
    }
    let conflicted = page.clone();
    let open = match large {
        Some(text) => open_text(ctx, page, false, text.clone(), text.as_bytes())?,
        None => open_page(ctx, page, false).map_err(|e| with_sides(ctx, &conflicted, e))?,
    };
    o.insert("rev".to_string(), json!(rev_of(open.text.as_bytes())));
    let mut part = None;
    if wanted {
        let list = sections(&open.text);
        let i = find(&list, p, "section")?;
        if let Some(s) = list.get(i) {
            o.insert("heading".to_string(), json!(s.heading.text));
            o.insert("level".to_string(), json!(s.heading.level));
            o.insert("headingIndex".to_string(), json!(i));
            part = Some(s.range());
        }
    }
    match format {
        Some("outline") => {
            let list: Vec<Value> = sections(&open.text)
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let size = open.text.get(s.range()).map_or(0, |t| t.chars().count());
                    json!({ "level": s.heading.level, "text": s.heading.text, "headingIndex": i, "size": size })
                })
                .collect();
            o.insert("headings".to_string(), Value::Array(list));
        }
        Some("blocks") => {
            let within = part.as_ref().map(|r| open.inside(r));
            let inside = |i: usize| within.as_ref().is_none_or(|w| w.get(i) == Some(&true));
            let list: Vec<Value> = blocks_json(&open).into_iter().enumerate().filter(|(i, _)| inside(*i)).map(|(_, b)| b).collect();
            o.insert("blocks".to_string(), Value::Array(list));
        }
        _ => {
            let markdown = match part {
                Some(r) => open.text.get(r).unwrap_or(""),
                // A front matter over the limit is not read, and is no part of the body either.
                None if open.page.unreadable() == Some("oversized") => after_fence(&open.text),
                None => frontmatter::split_front_matter(&open.text).1,
            };
            o.insert("markdown".to_string(), json!(markdown));
        }
    }
    Ok(out)
}

// ---- block.* ----

fn unsupported_type(ty: &str) -> CmdError {
    if ["image", "file"].contains(&ty) {
        let message = format!("a {ty} block is made with attachment.add, which copies the file");
        return invalid("type", &message).with_detail("reason", "unsupported").with_detail("type", ty);
    }
    let known = ["embed", "view"];
    if known.contains(&ty) {
        invalid("type", &format!("the {ty} block type comes in a later story")).with_detail("reason", "unsupported").with_detail("type", ty)
    } else {
        invalid("type", &format!("unknown block type {ty:?}")).with_detail("reason", "unknown_type")
    }
}

fn level_of(level: Option<u64>, field: &str) -> Result<u8, CmdError> {
    match level {
        Some(l @ 1..=3) => Ok(l as u8),
        Some(_) => Err(invalid(field, "a heading level is 1, 2 or 3")),
        None => Err(invalid(field, "a heading needs a level, 1 to 3")),
    }
}

/// A block type a command can make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Type {
    Text(TextKind),
    Item(ListKind),
    Quote,
    Callout,
    Code,
    Divider,
    Toggle,
    Table,
}

/// The size of a new table: a header row and one under it, two columns.
const NEW_TABLE: (usize, usize) = (2, 2);

impl Type {
    /// An empty block of this type.
    fn content(self, text: String) -> Content {
        let boxed = |wrap, text| Content::Box { wrap, text };
        match self {
            Type::Text(kind) => Content::Text(TextBlock { kind, text }),
            Type::Item(kind) => Content::Item { kind, text },
            Type::Quote => boxed(Wrap::Quote, text),
            Type::Callout => boxed(Wrap::Callout { kind: CalloutKind::Note }, text),
            Type::Toggle => boxed(Wrap::Toggle { title: text.clone() }, text),
            Type::Code => Content::Code(Code { language: String::new(), code: text }),
            Type::Divider => Content::Divider,
            Type::Table => Content::Table(Table::new(NEW_TABLE.1, NEW_TABLE.0)),
        }
    }
}

fn kind_param(ty: &str, level: Option<u64>, field: &str) -> Result<Type, CmdError> {
    let kind = match ty {
        "heading" => return Ok(Type::Text(TextKind::Heading(level_of(level, field)?))),
        "paragraph" => Type::Text(TextKind::Paragraph),
        "bulleted" => Type::Item(ListKind::Bulleted),
        "numbered" => Type::Item(ListKind::Numbered),
        "todo" => Type::Item(ListKind::Todo(false)),
        "quote" => Type::Quote,
        "callout" => Type::Callout,
        "code" => Type::Code,
        "divider" => Type::Divider,
        "toggle" => Type::Toggle,
        "table" => Type::Table,
        other => return Err(unsupported_type(other)),
    };
    if level.is_some() {
        return Err(invalid(field, "only a heading has a level"));
    }
    Ok(kind)
}

/// The properties a block of this content has.
fn prop_names(content: &Content) -> &'static [&'static str] {
    match content {
        Content::Text(TextBlock { kind: TextKind::Heading(_), .. }) => &["level"],
        Content::Item { kind: ListKind::Todo(_), .. } => &["checked"],
        Content::Code(_) => &["language"],
        Content::Box { wrap: Wrap::Callout { .. }, .. } => &["kind", "icon"],
        Content::Media(media) if media.image => &["caption"],
        _ => &[],
    }
}

fn check_names(content: &Content, props: Option<&Map<String, Value>>) -> Result<(), CmdError> {
    let known = prop_names(content);
    match props.and_then(|o| o.keys().find(|k| !known.contains(&k.as_str()))) {
        Some(k) => Err(invalid(&format!("props.{k}"), "this property does not apply to this block type").with_detail("reason", "unsupported")),
        None => Ok(()),
    }
}

/// Sets the properties of `props`, all of them known to the block.
fn apply_props(content: &mut Content, props: &Map<String, Value>) -> Result<(), CmdError> {
    let text = |name: &str| props.get(name).and_then(Value::as_str);
    match content {
        Content::Text(TextBlock { kind, .. }) => {
            if let Some(level) = props.get("level").and_then(Value::as_u64) {
                *kind = TextKind::Heading(level_of(Some(level), "props.level")?);
            }
        }
        Content::Item { kind: ListKind::Todo(state), .. } => {
            if let Some(checked) = props.get("checked").and_then(Value::as_bool) {
                *state = checked;
            }
        }
        Content::Code(code) => {
            if let Some(language) = text("language") {
                let language = language.trim();
                if language.contains(|c: char| c.is_control() || c == '`') {
                    return Err(invalid("props.language", "a language has no backticks or line breaks"));
                }
                code.language = language.to_string();
            }
        }
        Content::Box { wrap: Wrap::Callout { kind }, text: held } => {
            if let Some(name) = text("kind") {
                *kind =
                    CalloutKind::from_name(name).ok_or_else(|| invalid("props.kind", "a callout is a note, tip, important, warning or caution"))?;
            }
            if let Some(wanted) = text("icon") {
                let rest = opening_emoji(held).map_or(held.as_str(), |found| found.1);
                *held = if wanted.is_empty() {
                    rest.trim_start_matches('\n').to_string()
                } else {
                    let icon = emoji::as_icon(wanted).ok_or_else(|| invalid("props.icon", "an icon is one emoji"))?;
                    format!("{icon} {rest}")
                };
            }
        }
        Content::Media(media) if media.image => {
            if let Some(caption) = text("caption") {
                if caption.contains(char::is_control) {
                    return Err(invalid("props.caption", "a caption is one line"));
                }
                media.caption = caption.trim().to_string();
            }
        }
        _ => {}
    }
    Ok(())
}

/// The deepest a block of `content` can be put.
pub(super) fn depth_limit(content: &Content) -> u8 {
    if matches!(content, Content::Box { .. }) { DEPTH_MAX - 2 } else { DEPTH_MAX - 1 }
}

pub(super) fn too_deep(field: &str) -> CmdError {
    invalid(field, "blocks cannot nest deeper than 32 levels").with_detail("reason", "too_deep")
}

fn insert(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let ty = p.get("type").and_then(Value::as_str).unwrap_or("");
    let props = p.get("props").and_then(Value::as_object);
    let level = props.and_then(|o| o.get("level")).and_then(Value::as_u64);
    let kind = kind_param(ty, level.filter(|_| ty == "heading"), "props.level")?;
    let text = normal(p.get("markdown").and_then(Value::as_str).unwrap_or(""));
    if kind == Type::Divider && !text.is_empty() {
        return Err(invalid("markdown", "a divider has no text"));
    }
    if kind == Type::Table && !text.is_empty() {
        return Err(invalid("markdown", "a new table is empty; its cells are filled with table.setCell"));
    }
    let mut content = kind.content(text);
    check_names(&content, props)?;
    if let Some(props) = props {
        apply_props(&mut content, props)?;
    }
    let mut open = open_param(ctx, p, true)?;
    let (id, rev) = insert_content(ctx, p, &mut open, content, "markdown")?;
    Ok(json!({ "block": id.to_string(), "rev": rev }))
}

/// Puts a new block where `after` and `parent` of `p` say, else at the end of the page: its id and
/// the page's new revision.
pub(super) fn insert_content(
    ctx: &mut Ctx<'_>,
    p: &Map<String, Value>,
    open: &mut Open,
    content: Content,
    field: &str,
) -> Result<(Id, String), CmdError> {
    let parent = match p.get("parent") {
        Some(_) => {
            let at = open.find(p, "parent")?;
            let (holds, depth) = open.node(at).map_or((false, 0), |n| (n.content.holds(&content), n.depth.saturating_add(1)));
            if !holds {
                return Err(invalid("parent", "this block holds no children of that type"));
            }
            if depth > depth_limit(&content) {
                return Err(too_deep("parent"));
            }
            Some((at, depth))
        }
        None => None,
    };
    let (at, depth) = match (p.get("after"), parent) {
        (Some(_), parent) => {
            let mut after = open.find(p, "after")?;
            if let Some((at, child)) = parent
                && !(after > at && after < open.subtree_end(at) && open.node(after).is_some_and(|n| n.depth == child))
            {
                return Err(invalid("after", "this block is not a child of the parent given"));
            }
            // A block that is not a list item ends the list: it goes after the whole item, so the
            // items that follow stay nested.
            while parent.is_none()
                && !content.is_item()
                && open.node(after).is_some_and(|n| n.content.is_item())
                && let Some(up) = open.parent(after).filter(|u| open.node(*u).is_some_and(|n| n.content.is_item()))
            {
                after = up;
            }
            (open.subtree_end(after), open.node(after).map_or(0, |n| n.depth))
        }
        (None, Some((at, depth))) => (open.subtree_end(at), depth),
        (None, None) => (open.nodes.len(), 0),
    };
    let id = ctx.new_id()?;
    let mut node = Node::new(id, depth, content);
    // A new item follows the list it is put in.
    if let Content::Item { kind, .. } = &node.content {
        let numbered = *kind == ListKind::Numbered;
        let near = at.checked_sub(1).and_then(|i| open.node(i));
        node.at = near
            .filter(|n| match &n.content {
                Content::Item { kind, .. } => n.depth > 0 || (*kind == ListKind::Numbered) == numbered,
                _ => false,
            })
            .and_then(|n| n.at)
            .map(|a| At { item: None, ..a });
    }
    open.nodes.insert(at.min(open.nodes.len()), node);
    let rev = stage(ctx, open, field)?;
    Ok((id, rev))
}

fn no_text() -> CmdError {
    invalid("block", "this block has no text (it is kept as it is)").with_detail("reason", "no_text")
}

fn set_text(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    let text = normal(p.get("markdown").and_then(Value::as_str).unwrap_or(""));
    let node = open.nodes.get_mut(i).filter(|n| n.text().is_some()).ok_or_else(no_text)?;
    node.set_text(text);
    Ok(json!({ "rev": stage(ctx, &mut open, "markdown")? }))
}

/// The text of a code block as inline Markdown that shows the same characters: marks are escaped,
/// lines end in hard breaks, and each run of blank lines starts another paragraph.
pub(super) fn literal_markdown(code: &str) -> Vec<String> {
    let mut groups: Vec<Vec<String>> = vec![Vec::new()];
    for line in code.split('\n') {
        if line.trim().is_empty() {
            if groups.last().is_some_and(|g| !g.is_empty()) {
                groups.push(Vec::new());
            }
            continue;
        }
        let lead = line.len() - line.trim_start_matches([' ', '\t']).len();
        // What would start a block is escaped by the writer of the block itself.
        let bullet = line.get(lead..).is_some_and(|r| r == "*" || r.starts_with("* "));
        let mut out = String::with_capacity(line.len());
        for (at, c) in line.char_indices() {
            match c {
                '<' => out.push_str("&lt;"),
                '*' if bullet && at == lead => out.push(c),
                '\\' | '`' | '*' | '_' | '[' | ']' | '&' | '~' => {
                    out.push('\\');
                    out.push(c);
                }
                c => out.push(c),
            }
        }
        if let Some(group) = groups.last_mut() {
            group.push(out);
        }
    }
    let mut out: Vec<String> = groups.into_iter().filter(|g| !g.is_empty()).map(|g| g.join("\\\n")).collect();
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn one_line(text: &str) -> String {
    text.replace("\\\n", " ").replace('\n', " ")
}

/// Turns block `i` into `kind`, keeping its text. The blocks it cannot hold move out after it.
fn convert(ctx: &Ctx<'_>, open: &mut Open, i: usize, kind: Type) -> Result<(), CmdError> {
    let incompatible = || invalid("block", "this block cannot be turned into that type (it is kept as it is)").with_detail("reason", "incompatible");
    let node = open.node(i).ok_or_else(incompatible)?;
    let text = node.text().ok_or_else(incompatible)?.to_string();
    let (was, depth) = (node.content.clone(), node.depth);
    if matches!(kind, Type::Divider | Type::Table) {
        return Err(incompatible());
    }
    // Code, and the same kind of container, stay as they are.
    if matches!((&was, kind), (Content::Code(_), Type::Code) | (Content::Box { wrap: Wrap::Quote, .. }, Type::Quote))
        || matches!((&was, kind), (Content::Box { wrap: Wrap::Callout { .. }, .. }, Type::Callout))
        || matches!((&was, kind), (Content::Box { wrap: Wrap::Toggle { .. }, .. }, Type::Toggle))
    {
        return Ok(());
    }
    let mut groups = match &was {
        Content::Code(code) => literal_markdown(&code.code),
        _ => vec![text],
    };
    if matches!(kind, Type::Toggle) || matches!((&was, kind), (Content::Code(_), Type::Text(TextKind::Heading(_)))) {
        groups = vec![one_line(&groups.join(" "))];
    }
    let mut groups = groups.into_iter();
    let first = groups.next().unwrap_or_default();
    let mut content = kind.content(first);
    // A to-do stays ticked.
    if let (Content::Item { kind: old @ ListKind::Todo(_), .. }, Content::Item { kind: new @ ListKind::Todo(_), .. }) = (&was, &mut content) {
        *new = *old;
    }
    // An item that stops being one leaves its list.
    let depth = if was.is_item() && !matches!(content, Content::Item { .. } | Content::Box { .. }) { open.list_base(i) } else { depth };
    let under = if content.holds(&Content::paragraph(String::new())) { depth.saturating_add(1) } else { depth };
    let more: Vec<Node> = groups.map(|t| Ok(Node::new(ctx.new_id()?, under, Content::paragraph(t)))).collect::<Result<_, CmdError>>()?;
    let end = if under == depth { open.subtree_end(i) } else { i + 1 };
    if let Some(node) = open.nodes.get_mut(i) {
        node.make(content);
        node.depth = depth;
    }
    let end = end.min(open.nodes.len());
    open.nodes.splice(end..end, more);
    Ok(())
}

fn turn_into(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let ty = p.get("type").and_then(Value::as_str).unwrap_or("");
    let kind = kind_param(ty, p.get("level").and_then(Value::as_u64), "level")?;
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    convert(ctx, &mut open, i, kind)?;
    Ok(json!({ "rev": stage(ctx, &mut open, "block")? }))
}

fn set_props(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let props = p.get("props").and_then(Value::as_object).ok_or_else(|| invalid("props", "required"))?;
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    let node = open.nodes.get_mut(i).ok_or_else(CmdError::internal)?;
    check_names(&node.content, Some(props))?;
    let was = node.text().map(str::to_string);
    apply_props(&mut node.content, props)?;
    let (page, block, is) = (open.page.id, node.id, node.text().map(str::to_string));
    let rev = stage(ctx, &mut open, "props")?;
    // A callout's emoji is written before its text: a caret in the text stays where it is in it.
    if let (Some(was), Some(is)) = (was, is)
        && was != is
    {
        let kept = was.chars().rev().zip(is.chars().rev()).take_while(|(a, b)| a == b).count();
        let (old, new) = (was.chars().count() - kept, is.chars().count() - kept);
        if let Some(s) = ctx.session().edit_state().borrow_mut().selection.as_mut().filter(|s| s.page == page && s.block == block) {
            for at in [&mut s.from, &mut s.to] {
                *at = if *at >= old { *at - old + new } else { (*at).min(new) };
            }
        }
    }
    Ok(json!({ "rev": rev }))
}

fn delete(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    let end = open.subtree_end(i).min(open.nodes.len());
    open.nodes.drain(i..end);
    open.removed_at = Some(i);
    Ok(json!({ "rev": stage(ctx, &mut open, "block")? }))
}

/// Moves the block at `i` and what is under it one level in.
fn deepen(open: &mut Open, i: usize) {
    let end = open.subtree_end(i);
    for node in open.nodes.iter_mut().take(end).skip(i) {
        node.depth = node.depth.saturating_add(1);
    }
}

/// Moves the block at `i` and what is under it out of the block they are under. An item under an
/// item stays where it is (the items after it become its own); any other block goes after the
/// whole of its parent.
fn lift(open: &mut Open, i: usize) {
    let Some(p) = open.parent(i) else { return };
    let (end, parent_end) = (open.subtree_end(i), open.subtree_end(p));
    let by = match (open.node(i), open.node(p)) {
        (Some(n), Some(up)) => n.depth.saturating_sub(up.depth),
        _ => return,
    };
    let items = open.node(i).is_some_and(|n| n.content.is_item()) && open.node(p).is_some_and(|n| n.content.is_item());
    for node in open.nodes.iter_mut().take(end).skip(i) {
        node.depth = node.depth.saturating_sub(by);
    }
    if !items && let Some(range) = open.nodes.get_mut(i..parent_end) {
        range.rotate_left(end - i);
    }
}

fn indent(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let no = |reason: &str| CmdError::disabled("block.indent", reason);
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    let content = open.node(i).map(|n| n.content.clone()).ok_or_else(CmdError::internal)?;
    if !content.is_item() && !content.is_paragraph() {
        return Err(no("only_list_items_and_paragraphs_nest"));
    }
    let previous = open.previous_sibling(i).and_then(|p| open.node(p)).ok_or_else(|| no("no_previous_sibling"))?;
    if !previous.content.holds(&content) {
        return Err(no("previous_block_holds_no_children"));
    }
    // Every block under this one goes one deeper too.
    let too_deep = open.nodes.iter().take(open.subtree_end(i)).skip(i).any(|n| n.depth >= depth_limit(&n.content));
    if too_deep {
        return Err(no("too_deep"));
    }
    deepen(&mut open, i);
    Ok(json!({ "rev": stage(ctx, &mut open, "block")? }))
}

fn outdent(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    if open.parent(i).is_none() {
        return Err(CmdError::disabled("block.outdent", "already_at_top_level"));
    }
    lift(&mut open, i);
    Ok(json!({ "rev": stage(ctx, &mut open, "block")? }))
}

/// Where `block.move` puts a block.
enum Place {
    Delta(bool),
    /// `after`: none for first; `parent`: what it goes under.
    Named {
        after: bool,
        first: bool,
    },
}

fn move_place(p: &Map<String, Value>) -> Result<Place, CmdError> {
    let delta = p.get("delta").and_then(Value::as_i64);
    let named = p.contains_key("after") || p.contains_key("parent");
    match delta {
        Some(_) if named => Err(invalid("delta", "give delta, or after and parent, not both")),
        Some(0) => Err(invalid("delta", "delta is -1 (up) or 1 (down)")),
        Some(d) => Ok(Place::Delta(d > 0)),
        None if named => Ok(Place::Named { after: p.get("after").is_some_and(|v| !v.is_null()), first: p.get("after").is_some_and(Value::is_null) }),
        None => Err(invalid("after", "say where the block goes: after, parent or delta")),
    }
}

fn move_block(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let place = move_place(p)?;
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    let end = open.subtree_end(i).min(open.nodes.len());
    let (depth, content) = open.node(i).map(|n| (n.depth, n.content.clone())).ok_or_else(CmdError::internal)?;
    let at_depth = |open: &Open, at: usize| open.node(at).map_or(0, |n| n.depth);
    // The position, among the blocks as they are, it goes before, and its new depth.
    let (at, new_depth) = match place {
        Place::Delta(down) => {
            let edge = |which: &str| invalid("delta", &format!("this block is already the {which} at its level")).with_detail("reason", "atEdge");
            let at = if down {
                Some(end).filter(|e| *e < open.nodes.len() && at_depth(&open, *e) == depth).map(|e| open.subtree_end(e))
            } else {
                open.previous_sibling(i)
            };
            (at.ok_or_else(|| edge(if down { "last" } else { "first" }))?, depth)
        }
        Place::Named { after, first } => {
            let parent = p.get("parent").map(|_| open.find(p, "parent")).transpose()?;
            let after = if after { Some(open.find(p, "after")?) } else { None };
            for (field, target) in [("parent", parent), ("after", after)] {
                if target.is_some_and(|t| (i..end).contains(&t)) {
                    let message = "a block cannot be moved into itself or into what it holds";
                    return Err(invalid(field, message).with_detail("reason", "intoItself"));
                }
            }
            let (at, new_depth) = match (after, parent) {
                (Some(after), Some(parent)) if open.parent(after) != Some(parent) => {
                    return Err(invalid("after", "this block is not a child of the parent given"));
                }
                (Some(after), _) => (open.subtree_end(after), at_depth(&open, after)),
                (None, Some(parent)) => {
                    let at = if first { parent + 1 } else { open.subtree_end(parent) };
                    (at, at_depth(&open, parent).saturating_add(1))
                }
                (None, None) => (0, 0),
            };
            let holder = parent.or_else(|| after.and_then(|a| open.parent(a)));
            if holder.and_then(|h| open.node(h)).is_some_and(|h| !h.content.holds(&content)) {
                let field = if parent.is_some() { "parent" } else { "after" };
                return Err(invalid(field, "a block there cannot be of this type").with_detail("reason", "notHeld"));
            }
            (at, new_depth)
        }
    };
    // Where it already is: nothing to write, and no step to undo.
    if new_depth == depth && (at == i || at == end) {
        return Ok(json!({ "rev": rev_of(open.text.as_bytes()) }));
    }
    let too_low = open.nodes.iter().take(end).skip(i).any(|n| n.depth.saturating_sub(depth).saturating_add(new_depth) > depth_limit(&n.content));
    if too_low {
        return Err(invalid("parent", "blocks cannot nest deeper than 32 levels").with_detail("reason", "tooDeep"));
    }
    open.closed_to_paragraphs = open.without_room();
    let moved: Vec<Node> = open
        .nodes
        .drain(i..end)
        .map(|mut n| {
            n.depth = n.depth.saturating_sub(depth).saturating_add(new_depth);
            n
        })
        .collect();
    open.moved = moved.iter().map(|n| n.id).collect();
    let at = if at >= end { at - moved.len() } else { at };
    open.nodes.splice(at.min(open.nodes.len())..at.min(open.nodes.len()), moved);
    Ok(json!({ "rev": stage(ctx, &mut open, "block")? }))
}

fn set_checked(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let checked = p.get("checked").and_then(Value::as_bool).ok_or_else(|| invalid("checked", "required"))?;
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    match open.nodes.get_mut(i).map(|n| &mut n.content) {
        Some(Content::Item { kind: ListKind::Todo(state), .. }) => *state = checked,
        _ => return Err(invalid("block", "this block is not a to-do").with_detail("reason", "not_a_todo")),
    }
    Ok(json!({ "rev": stage(ctx, &mut open, "block")? }))
}

// ---- selection ----

pub(super) fn offset(p: &Map<String, Value>, name: &str) -> Result<usize, CmdError> {
    let n = p.get(name).and_then(Value::as_u64).ok_or_else(|| invalid(name, "required"))?;
    usize::try_from(n).map_err(|_| invalid(name, "too large"))
}

fn select_set(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let (from, to) = (offset(p, "from")?, offset(p, "to")?);
    let open = open_param(ctx, p, false)?;
    let i = open.find(p, "block")?;
    let mut node = open.node(i).cloned().ok_or_else(CmdError::internal)?;
    let given = p.contains_key("row") || p.contains_key("column");
    if let Content::Table(table) = &node.content {
        if !(p.contains_key("row") && p.contains_key("column")) {
            return Err(invalid("row", "in a table, give the row and the column of a cell").with_detail("reason", "noCell"));
        }
        let (row, column) = (offset(p, "row")?, offset(p, "column")?);
        if table.cell(row, column).is_none() {
            let field = if row < table.rows() { "column" } else { "row" };
            return Err(invalid(field, "the table has no such cell").with_detail("reason", "outOfRange"));
        }
        node.cell = Some((row, column));
    } else if given {
        return Err(invalid("row", "only a table has rows and columns").with_detail("reason", "notATable"));
    }
    // A block without text is chosen as a whole, by a caret at 0: the text commands find no caret
    // there, and `block.*` commands act on it by its id.
    let len = node.words().map_or(0, |text| count(&text));
    if from > to {
        return Err(invalid("from", "from is after to"));
    }
    if to > len {
        return Err(invalid("to", &format!("the block has {len} characters")).with_detail("length", len as u64));
    }
    let sel = Selection { page: open.page.id, block: node.id, from, to, cell: node.cell };
    let mut state = ctx.session().edit_state().borrow_mut();
    if state.selection != Some(sel) {
        state.coalesce = None;
        state.armed = None;
    }
    state.selection = Some(sel);
    Ok(json!({}))
}

/// The block under the selection, with its text as characters and the selection clamped to it.
struct Caret {
    open: Open,
    i: usize,
    block: Id,
    content: Content,
    chars: Vec<char>,
    from: usize,
    to: usize,
}

impl Caret {
    fn node(&mut self) -> Result<&mut Node, CmdError> {
        self.open.nodes.get_mut(self.i).ok_or_else(CmdError::internal)
    }
}

fn caret(ctx: &Ctx<'_>, command: &str) -> Result<Caret, CmdError> {
    let sel = ctx.session().selection().ok_or_else(|| no_caret(command))?;
    let tree = scan(ctx)?;
    let page = tree.live(sel.page, None).map_err(|_| no_caret(command))?.clone();
    let open = open_page(ctx, page, true)?;
    let i = open.nodes.iter().position(|x| x.id == sel.block).ok_or_else(|| no_caret(command))?;
    let mut open = open;
    let node = open.nodes.get_mut(i).ok_or_else(|| no_caret(command))?;
    node.cell = sel.cell;
    let chars: Vec<char> = node.words().ok_or_else(|| no_caret(command))?.chars().collect();
    let content = node.content.clone();
    let (from, to) = (sel.from.min(chars.len()), sel.to.min(chars.len()));
    Ok(Caret { open, i, block: sel.block, content, chars, from, to })
}

fn collect(chars: &[char]) -> String {
    chars.iter().collect()
}

/// `chars` with `[from, to)` replaced by `with`.
fn spliced(chars: &[char], from: usize, to: usize, with: &[char]) -> Vec<char> {
    let mut out: Vec<char> = chars.get(..from).unwrap_or(&[]).to_vec();
    out.extend_from_slice(with);
    out.extend_from_slice(chars.get(to..).unwrap_or(&[]));
    out
}

// ---- text.* ----

/// The caret's text as the editor shows it: code has no signs to hide.
fn view(c: &Caret, defs: &str) -> Shown {
    let text = collect(&c.chars);
    if matches!(c.content, Content::Code(_)) { Shown::as_written(&text) } else { shown(&text, defs) }
}

/// `text` without its characters `[a, b)`, the signs of its formats kept paired: the new text
/// and the caret. `None`: there is nothing shown there to remove.
fn without(c: &Caret, defs: &str, a: usize, b: usize) -> Option<(String, usize)> {
    let cut = || (collect(&spliced(&c.chars, a, b, &[])), a);
    if matches!(c.content, Content::Code(_)) {
        return Some(cut());
    }
    let text = collect(&c.chars);
    let seen = shown(&text, defs);
    if seen.to_shown(a) == seen.end_to_shown(b) {
        // Only signs: they go where the text still looks the same without them.
        let after = shown(&cut().0, defs);
        return (after.text() == seen.text() && after.runs() == seen.runs()).then(cut);
    }
    Some(erase(&text, defs, a, b).map_or_else(cut, |done| (done.text, done.to)))
}

/// Puts `second` after `first` in a block: each shows what it showed.
fn joined(into: &Content, first: &str, second: &str, defs: &str) -> String {
    if matches!(into, Content::Code(_)) { format!("{first}{second}") } else { join(first, second, defs) }
}

/// Where a caret between the two parts of `text` goes, the first showing as `first` does.
fn seam(into: &Content, text: &str, first: &str, defs: &str) -> usize {
    if matches!(into, Content::Code(_)) { count(first) } else { shown(text, defs).typing(shown(first, defs).len()) }
}

/// The block a Markdown shortcut typed at the start of a paragraph makes, and its name.
fn shortcut(before: &[char]) -> Option<(Type, &'static str)> {
    let s = collect(before);
    Some(match s.as_str() {
        "#" => (Type::Text(TextKind::Heading(1)), "heading"),
        "##" => (Type::Text(TextKind::Heading(2)), "heading"),
        "###" => (Type::Text(TextKind::Heading(3)), "heading"),
        "-" | "*" => (Type::Item(ListKind::Bulleted), "bulleted"),
        "1." => (Type::Item(ListKind::Numbered), "numbered"),
        "[]" | "[ ]" => (Type::Item(ListKind::Todo(false)), "todo"),
        ">" => (Type::Quote, "quote"),
        _ => return None,
    })
}

fn text_insert(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let typed = normal(p.get("text").and_then(Value::as_str).unwrap_or(""));
    if typed.contains(['\n', '\r']) {
        // In code a line break is text.
        let code = caret(ctx, "text.insert").is_ok_and(|c| matches!(c.content, Content::Code(_)));
        if !code {
            return Err(invalid("text", "typed text has no line break; Enter is text.splitBlock").with_detail("reason", "line_break"));
        }
    }
    let mut c = caret(ctx, "text.insert")?;
    if typed.is_empty() && c.from == c.to {
        // Nothing typed, nothing selected: no write, no step, and the typing state stays.
        return Ok(json!({ "rev": rev_of(c.open.text.as_bytes()), "changed": false }));
    }
    // Marks armed at this caret, by this client, in this version of the page; used once.
    let armed = ctx.session().edit_state().borrow_mut().armed.take().filter(|a| {
        c.from == c.to
            && a.page == c.open.page.id
            && a.block == c.block
            && a.at == c.from
            && a.actor == *ctx.actor()
            && a.rev == rev_of(c.open.text.as_bytes())
    });
    let ins: Vec<char> = typed.chars().collect();
    let page = c.open.page.id;
    let defs = definitions(&c);
    // Keys of the editor, outside code: what is shown is what was typed (SPEC §5.1.5).
    let keyed = p.get("typed").and_then(Value::as_bool) == Some(true) && !matches!(c.content, Content::Code(_));
    // One undo step with the previous typing?
    let (record, now) = (ctx.session().edit_state().borrow().coalesce, ctx.session().clock_ms());
    let word_break = ins.first().is_some_and(|ch| ch.is_whitespace());
    let merge = c.from == c.to
        && record.is_some_and(|r| {
            r.page == page
                && r.block == c.block
                && r.caret == c.from
                && now.saturating_sub(r.at_ms) <= PAUSE_MS
                && r.undo_len == ctx.session().undo_len()
                && !(r.chars >= STEP_CHARS && word_break)
        });
    let chars_in_step = record.filter(|_| merge).map_or(0, |r| r.chars) + ins.len();
    let chosen: Vec<(Marks, bool)> = armed.iter().flat_map(|a| &a.marks).filter_map(|(name, on)| Some((mark_named(name)?, *on))).collect();
    let done = keyed
        .then(|| type_text(&collect(&c.chars), &defs, c.from, c.to, &typed, &chosen))
        .flatten()
        .filter(|done| fits(&c.content, &done.text, &defs));
    let (new_text, caret_at) = match &done {
        Some(done) => (done.text.clone(), done.to),
        None => {
            // Over a selection that holds one sign of a pair, what is shown is removed first.
            let cut = (c.from < c.to && !matches!(c.content, Content::Code(_)) && cuts_a_pair(&collect(&c.chars), &defs, c.from, c.to))
                .then(|| erase(&collect(&c.chars), &defs, c.from, c.to))
                .flatten();
            let (mut chars, at, to) = match cut {
                Some(done) => (done.text.chars().collect(), done.to, done.to),
                None => (c.chars.clone(), c.from, c.to),
            };
            chars = spliced(&chars, at, to, &ins);
            (collect(&chars), at + ins.len())
        }
    };
    let new_chars: Vec<char> = new_text.chars().collect();
    // A Markdown shortcut: a block mark at the start of a paragraph, then a space.
    let mark = if c.content.is_paragraph() && typed == " " && c.from == c.to { shortcut(c.chars.get(..c.from).unwrap_or(&[])) } else { None };
    c.node()?.set_text(new_text);
    let rest = collect(new_chars.get(caret_at..).unwrap_or(&[]));
    // A mark whose block cannot be written here stays the text that was typed.
    let mark = mark.filter(|(kind, _)| {
        let holder = c.open.parent(c.i).and_then(|p| c.open.node(p));
        if holder.is_some_and(|h| !h.content.holds(&kind.content(String::new()))) {
            return false;
        }
        let typed = c.open.nodes.clone();
        if let Some(node) = c.open.nodes.get_mut(c.i) {
            node.make(kind.content(rest.clone()));
        }
        normalize(&mut c.open.nodes);
        let written = c.open.render("text").is_ok();
        c.open.nodes = typed;
        written
    });
    if let Some((kind, name)) = mark {
        // The typed characters first, as a state of their own that undo comes back to.
        let body = c.open.render("text")?;
        let mid = final_text(ctx, &c.open, body)?;
        ctx.set_mid(&c.open.page.path, mid.as_bytes());
        ctx.session().block_ids().borrow_mut().put(&c.open.page.path, &digest(mid.as_bytes()), ids(&c.open));
        c.node()?.make(kind.content(rest));
        set_selection(ctx, page, c.block, 0, 0);
        ctx.set_typing(Typing { merge, page, block: c.block, chars: chars_in_step, caret: 0, typed_to: caret_at, converted: true });
        return Ok(json!({ "rev": stage(ctx, &mut c.open, "text")?, "converted": name }));
    }
    // The signs just closed apply their format: a step of its own, after the typed characters.
    let closed = done.as_ref().filter(|_| c.from == c.to && typed.ends_with(['*', '~', '`', ')'])).and_then(|_| {
        let address = |url: &str| destination(url).ok();
        close_signs(&c.open.node(c.i)?.words()?, &defs, caret_at, &address).filter(|done| fits(&c.content, &done.text, &defs))
    });
    if let Some(closed) = closed {
        let body = c.open.render("text")?;
        let mid = final_text(ctx, &c.open, body)?;
        ctx.set_mid(&c.open.page.path, mid.as_bytes());
        ctx.session().block_ids().borrow_mut().put(&c.open.page.path, &digest(mid.as_bytes()), ids(&c.open));
        let name = closed_name(&closed);
        c.node()?.set_text(closed.text);
        set_selection(ctx, page, c.block, closed.to, closed.to);
        ctx.set_typing(Typing { merge, page, block: c.block, chars: chars_in_step, caret: 0, typed_to: caret_at, converted: true });
        let rev = stage(ctx, &mut c.open, "text")?;
        let marks: Vec<(&'static str, bool)> = closed.waiting.iter().filter_map(|(m, on)| Some((name_of(*m)?, *on))).collect();
        if !marks.is_empty() {
            let armed = Armed { page, block: c.block, at: closed.to, rev: rev.clone(), actor: ctx.actor().clone(), marks };
            ctx.session().edit_state().borrow_mut().armed = Some(armed);
        }
        return Ok(json!({ "rev": rev, "converted": name }));
    }
    let mut caret_at = caret_at;
    // The marks still to carry: white space takes none (but code), so they wait for the word.
    let mut kept = Vec::new();
    let mut lost = false;
    if let Some(done) = &done {
        kept = done.waiting.iter().filter_map(|(m, on)| Some((name_of(*m)?, *on))).collect();
        let blank = typed.chars().all(char::is_whitespace);
        lost = !blank && chosen.iter().any(|(m, on)| done.from < done.to && has_mark(&done.text, &defs, done.from, done.to, *m) != *on);
    } else if let Some(armed) = &armed {
        let (mut text, mut from, mut to) = (c.node()?.words().unwrap_or_default(), c.from, caret_at);
        for (name, on) in &armed.marks {
            let Some(mark) = mark_named(name) else { continue };
            if from >= to || has_mark(&text, &defs, from, to, mark) == *on {
                continue;
            }
            match toggle_mark_in(&text, &defs, from, to, mark) {
                Ok(Some(changed)) if fits(&c.content, &changed.text, &defs) => {
                    (text, from, to) = (changed.text, changed.from, changed.to);
                }
                Ok(None) => kept.push((*name, *on)),
                _ => lost = true,
            }
        }
        c.node()?.set_text(text);
        caret_at = to;
    }
    set_selection(ctx, page, c.block, caret_at, caret_at);
    ctx.set_typing(Typing { merge, page, block: c.block, chars: chars_in_step, caret: caret_at, typed_to: caret_at, converted: false });
    let rev = stage(ctx, &mut c.open, "text")?;
    if !kept.is_empty() {
        let actor = ctx.actor().clone();
        ctx.session().edit_state().borrow_mut().armed = Some(Armed { page, block: c.block, at: caret_at, rev: rev.clone(), actor, marks: kept });
    }
    let mut out = json!({ "rev": rev });
    if lost && let Some(o) = out.as_object_mut() {
        let message = "Markdown cannot hold a mark here: the text was written without it";
        o.insert("notices".to_string(), json!([{ "code": "mark_not_applied", "message": message }]));
    }
    Ok(out)
}

/// The mark `text.toggleMark` calls `name`.
fn mark_named(name: &str) -> Option<Marks> {
    Some(match name {
        "bold" => Marks::BOLD,
        "italic" => Marks::ITALIC,
        "strike" => Marks::STRIKE,
        "code" => Marks::CODE,
        _ => return None,
    })
}

/// The name of a single mark.
fn name_of(mark: Marks) -> Option<&'static str> {
    ["bold", "italic", "strike", "code"].into_iter().find(|n| mark_named(n) == Some(mark))
}

/// What the format applied by closing signs is called in the result.
fn closed_name(done: &Typed) -> &'static str {
    let marks = shown(&done.text, "");
    let at = marks.to_shown(done.from);
    let run = marks.runs().iter().find(|r| r.range.contains(&at));
    match run {
        Some(r) if r.link => "link",
        Some(r) => [Marks::CODE, Marks::STRIKE, Marks::BOLD, Marks::ITALIC].into_iter().find(|m| r.marks.has(*m)).and_then(name_of).unwrap_or("link"),
        None => "link",
    }
}

/// Whether the characters `[from, to)` of `text` that can show `mark` all have it.
fn has_mark(text: &str, defs: &str, from: usize, to: usize, mark: Marks) -> bool {
    let byte = |n: usize| text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
    let (from, to) = (byte(from), byte(to));
    runs_in(text, defs).iter().filter(|r| !r.markup && r.range.start < to && from < r.range.end).all(|r| r.marks.has(mark))
}

/// The kind a block's text is written as.
fn text_kind(content: &Content) -> TextKind {
    match content {
        Content::Text(t) => t.kind,
        _ => TextKind::Paragraph,
    }
}

/// Whether `text` stays the text of its block. In a cell nothing starts another block.
fn fits(content: &Content, text: &str, defs: &str) -> bool {
    matches!(content, Content::Table(_)) || block_holds(text_kind(content), text, defs)
}

/// Nothing to change: nothing is written.
fn unchanged(c: &Caret) -> CmdResult {
    Ok(json!({ "rev": rev_of(c.open.text.as_bytes()), "changed": false }))
}

/// `text` as it joins a block: a heading and a toggle title are one line.
fn join_text(into: &Content, text: &str) -> String {
    let single = matches!(into, Content::Text(TextBlock { kind: TextKind::Heading(_), .. }) | Content::Box { wrap: Wrap::Toggle { .. }, .. });
    if single { one_line(text) } else { text.to_string() }
}

/// Removes block `i` alone (what is under it moves out) and says so.
fn drop_block(ctx: &mut Ctx<'_>, c: &mut Caret, i: usize) -> CmdResult {
    if i < c.open.nodes.len() {
        c.open.nodes.remove(i);
        c.open.removed_at = Some(i);
    }
    Ok(json!({ "rev": stage(ctx, &mut c.open, "text")? }))
}

fn text_delete(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let backward = p.get("direction").and_then(Value::as_str) == Some("backward");
    let by_word = p.get("unit").and_then(Value::as_str) == Some("word");
    let mut c = caret(ctx, "text.delete")?;
    let page = c.open.page.id;
    let own = collect(&c.chars);
    let defs = definitions(&c);
    // A caret deletes by what is shown: a hidden sign is no character.
    let seen = view(&c, &defs);
    let chars: Vec<char> = seen.text().chars().collect();
    let at = seen.to_shown(c.from);
    let range = if c.from != c.to {
        Some((c.from, c.to))
    } else if backward && at > 0 {
        Some(seen.selection(if by_word { word_start(&chars, at) } else { cluster_start(&chars, at) }, at))
    } else if !backward && at < chars.len() {
        Some(seen.selection(at, if by_word { word_end(&chars, at) } else { cluster_end(&chars, at) }))
    } else {
        None
    };
    if let Some((a, b)) = range {
        let Some((new_text, caret)) = without(&c, &defs, a, b) else { return unchanged(&c) };
        c.node()?.set_text(new_text);
        set_selection(ctx, page, c.block, caret, caret);
        return Ok(json!({ "rev": stage(ctx, &mut c.open, "text")? }));
    }
    // Nothing is joined or removed at the ends of a cell.
    if matches!(c.content, Content::Table(_)) {
        return unchanged(&c);
    }
    if backward {
        // At the start of the block: any other block becomes a paragraph.
        if !c.content.is_paragraph() {
            convert(ctx, &mut c.open, c.i, Type::Text(TextKind::Paragraph))?;
            set_selection(ctx, page, c.block, 0, 0);
            return Ok(json!({ "rev": stage(ctx, &mut c.open, "text")? }));
        }
        let Some(prev_i) = c.i.checked_sub(1) else { return unchanged(&c) };
        let Some(prev) = c.open.node(prev_i) else { return unchanged(&c) };
        if prev.content == Content::Divider {
            set_selection(ctx, page, c.block, 0, 0);
            return drop_block(ctx, &mut c, prev_i);
        }
        // Nor into a table: an empty paragraph after one goes, and the caret to its last cell.
        if let Content::Table(table) = &prev.content
            && own.is_empty()
            && c.open.subtree_end(c.i) == c.i + 1
        {
            let cell = (table.rows() - 1, table.columns().saturating_sub(1));
            let at = table.cell(cell.0, cell.1).map_or(0, |t| count(&t));
            let sel = Selection { page, block: prev.id, from: at, to: at, cell: Some(cell) };
            ctx.session().edit_state().borrow_mut().selection = Some(sel);
            let i = c.i;
            return drop_block(ctx, &mut c, i);
        }
        let Some(prev_text) = prev.text().map(str::to_string) else { return unchanged(&c) };
        let childless = c.open.subtree_end(prev_i) == c.i;
        if prev_text.is_empty() && childless {
            return drop_block(ctx, &mut c, prev_i);
        }
        let at = count(&prev_text);
        let prev_content = prev.content.clone();
        // Text does not become code: the caret goes to the end of the code.
        if matches!(prev.content, Content::Code(_)) {
            let block = prev.id;
            set_selection(ctx, page, block, at, at);
            if own.is_empty() {
                let i = c.i;
                return drop_block(ctx, &mut c, i);
            }
            return unchanged(&c);
        }
        let merged = joined(&prev_content, &prev_text, &join_text(&prev_content, &own), &defs);
        let at = seam(&prev_content, &merged, &prev_text, &defs);
        let prev_block = prev.id;
        if let Some(prev) = c.open.nodes.get_mut(prev_i) {
            prev.set_text(merged);
        }
        set_selection(ctx, page, prev_block, at, at);
        let i = c.i;
        return drop_block(ctx, &mut c, i);
    }
    // At the end of the block: the next text joins this one.
    let next_i = c.i + 1;
    let len = c.from;
    let Some(next) = c.open.node(next_i) else { return unchanged(&c) };
    if next.content == Content::Divider {
        set_selection(ctx, page, c.block, len, len);
        return drop_block(ctx, &mut c, next_i);
    }
    let joins = matches!(next.content, Content::Text(_) | Content::Item { .. });
    let Some(next) = next.text().filter(|t| joins && (t.is_empty() || !matches!(c.content, Content::Code(_)))) else {
        return unchanged(&c);
    };
    let merged = joined(&c.content, &own, &join_text(&c.content, next), &defs);
    let at = seam(&c.content, &merged, &own, &defs);
    c.node()?.set_text(merged);
    set_selection(ctx, page, c.block, at, at);
    drop_block(ctx, &mut c, next_i)
}

/// What Enter at the end of a paragraph typed as a block mark makes: a code block or a divider.
fn enter_shortcut(text: &str) -> Option<(Content, &'static str)> {
    if text == "---" {
        return Some((Content::Divider, "divider"));
    }
    let language = text.strip_prefix("```")?.trim();
    (!language.contains(['`', '\n'])).then(|| (Content::Code(Code { language: language.to_string(), code: String::new() }), "code"))
}

fn split_block(ctx: &mut Ctx<'_>, _p: &Map<String, Value>) -> CmdResult {
    let mut c = caret(ctx, "text.splitBlock")?;
    let page = c.open.page.id;
    let defs = definitions(&c);
    let seen = view(&c, &defs);
    // Where the caret stands in what is shown: a hidden sign is no character.
    let at_start = seen.to_shown(c.from) == 0 && seen.end_to_shown(c.to) == 0;
    let at_end = seen.to_shown(c.from) == seen.len();
    let (left, right) = if matches!(c.content, Content::Code(_)) {
        (collect(c.chars.get(..c.from).unwrap_or(&[])), collect(c.chars.get(c.to..).unwrap_or(&[])))
    } else {
        split(&collect(&c.chars), &defs, c.from, c.to)
    };
    // Enter in code is a line break.
    if matches!(c.content, Content::Code(_)) {
        let at = c.from + 1;
        c.node()?.set_text(format!("{left}\n{right}"));
        set_selection(ctx, page, c.block, at, at);
        let rev = stage(ctx, &mut c.open, "text")?;
        return Ok(json!({ "block": c.block.to_string(), "rev": rev }));
    }
    let depth = c.open.node(c.i).map_or(0, |n| n.depth);
    // Enter in a table: to the cell below, without a change; from the last row, out of it.
    if let Content::Table(table) = &c.content {
        let (row, column) = c.open.node(c.i).and_then(|n| n.cell).ok_or_else(CmdError::internal)?;
        if let Some(below) = table.cell(row + 1, column) {
            let at = count(&below);
            let sel = Selection { page, block: c.block, from: at, to: at, cell: Some((row + 1, column)) };
            let mut state = ctx.session().edit_state().borrow_mut();
            (state.selection, state.coalesce, state.armed) = (Some(sel), None, None);
            return Ok(json!({ "block": c.block.to_string(), "rev": rev_of(c.open.text.as_bytes()), "changed": false }));
        }
        let id = ctx.new_id()?;
        let at = c.open.subtree_end(c.i);
        c.open.nodes.insert(at.min(c.open.nodes.len()), Node::new(id, depth, Content::paragraph(String::new())));
        set_selection(ctx, page, id, 0, 0);
        let rev = stage(ctx, &mut c.open, "text")?;
        return Ok(json!({ "block": id.to_string(), "rev": rev }));
    }
    // Enter in an empty last paragraph of a quote, callout or toggle: it goes after the container.
    let holder = c.open.parent(c.i).filter(|p| c.open.node(*p).is_some_and(|n| matches!(n.content, Content::Box { .. })));
    if let Some(holder) = holder.filter(|_| c.content.is_paragraph() && c.chars.is_empty())
        && c.i + 1 == c.open.subtree_end(holder)
    {
        lift(&mut c.open, c.i);
        set_selection(ctx, page, c.block, 0, 0);
        let rev = stage(ctx, &mut c.open, "text")?;
        return Ok(json!({ "block": c.block.to_string(), "rev": rev }));
    }
    // Enter in an empty item: one level out; at the top of its list it becomes a paragraph.
    if c.content.is_item() && c.chars.is_empty() {
        if c.open.parent(c.i).and_then(|p| c.open.node(p)).is_some_and(|n| n.content.is_item()) {
            lift(&mut c.open, c.i);
        } else {
            c.node()?.make(Content::paragraph(String::new()));
        }
        set_selection(ctx, page, c.block, 0, 0);
        let rev = stage(ctx, &mut c.open, "text")?;
        return Ok(json!({ "block": c.block.to_string(), "rev": rev }));
    }
    let id = ctx.new_id()?;
    // Before the text of a quote, callout or toggle: an empty paragraph goes before it, so that the
    // text does not move past what the block holds.
    if matches!(c.content, Content::Box { .. }) && at_start && !c.chars.is_empty() {
        c.open.nodes.insert(c.i, Node::new(id, depth, Content::paragraph(String::new())));
        let rev = stage(ctx, &mut c.open, "text")?;
        return Ok(json!({ "block": id.to_string(), "rev": rev }));
    }
    if c.content.is_paragraph()
        && at_end
        && let Some((content, name)) = enter_shortcut(&left)
    {
        let divider = content == Content::Divider;
        c.node()?.make(content);
        // The divider holds no caret: a new paragraph after it does.
        let block = if divider {
            let at = c.i + 1;
            c.open.nodes.insert(at.min(c.open.nodes.len()), Node::new(id, depth, Content::paragraph(String::new())));
            id
        } else {
            c.block
        };
        set_selection(ctx, page, block, 0, 0);
        let rev = stage(ctx, &mut c.open, "text")?;
        return Ok(json!({ "block": block.to_string(), "rev": rev, "converted": name }));
    }
    let (at, node) = match &c.content {
        Content::Item { kind, .. } => {
            let kind = if matches!(kind, ListKind::Todo(_)) { ListKind::Todo(false) } else { *kind };
            let from = c.open.node(c.i).and_then(|n| n.at).map(|a| At { item: None, ..a });
            let fresh = |depth, text| {
                let mut node = Node::new(id, depth, Content::Item { kind, text });
                node.at = from;
                node
            };
            if at_start {
                // At the start: an empty item goes before; the item and its caret stay.
                (c.i, fresh(depth, String::new()))
            } else {
                // With children, the new item is the first of them, so they stay together.
                let parent = c.open.subtree_end(c.i) > c.i + 1 && depth + 1 < DEPTH_MAX;
                c.node()?.set_text(left);
                set_selection(ctx, page, id, 0, 0);
                (c.i + 1, fresh(depth.saturating_add(u8::from(parent)), right))
            }
        }
        content => {
            // After a quote, callout or toggle comes a paragraph, past what it holds.
            let at = if matches!(content, Content::Box { .. }) { c.open.subtree_end(c.i) } else { c.i + 1 };
            c.node()?.set_text(left);
            set_selection(ctx, page, id, 0, 0);
            (at, Node::new(id, depth, Content::paragraph(right)))
        }
    };
    c.open.nodes.insert(at.min(c.open.nodes.len()), node);
    let rev = stage(ctx, &mut c.open, "text")?;
    Ok(json!({ "block": id.to_string(), "rev": rev }))
}

// ---- lines of code ----

/// The indentation `code` already uses: a tab, else the smallest run of 2 to 8 spaces, else 4
/// spaces. One space is the alignment of a comment, a longer run that of something else.
fn indent_unit(code: &str) -> String {
    let lines = || code.split('\n').filter(|l| !l.trim().is_empty());
    if lines().any(|l| l.starts_with('\t')) {
        return "\t".to_string();
    }
    let spaces = lines().map(|l| l.len() - l.trim_start_matches(' ').len()).filter(|n| (2..=8).contains(n)).min();
    " ".repeat(spaces.unwrap_or(4))
}

/// `code` with the lines of the characters `[from, to]` one level further in (`deeper`) or out, and
/// where those two offsets are then. A selection that ends where a line starts leaves that line.
fn reindented(code: &str, from: usize, to: usize, deeper: bool) -> (String, usize, usize) {
    let unit = indent_unit(code);
    let wide = if unit == "\t" { 4 } else { unit.len() };
    let line_of = |at: usize| code.chars().take(at).filter(|c| *c == '\n').count();
    let first = line_of(from);
    let last = line_of(if to > from { to - 1 } else { to });
    let mut out = String::with_capacity(code.len());
    // Where each line starts, before and after.
    let (mut start, mut now) = (0, 0);
    let (mut new_from, mut new_to) = (from, to);
    for (n, line) in code.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let chosen = (first..=last).contains(&n);
        let (added, taken) = if !chosen {
            (0, 0)
        } else if deeper {
            (if line.is_empty() && first != last { 0 } else { unit.len() }, 0)
        } else if line.starts_with('\t') {
            (0, 1)
        } else {
            (0, (line.len() - line.trim_start_matches(' ').len()).min(wide))
        };
        if added > 0 {
            out.push_str(&unit);
        }
        out.push_str(line.get(taken..).unwrap_or(""));
        let len = line.chars().count();
        for (old, new) in [(from, &mut new_from), (to, &mut new_to)] {
            if (start..=start + len).contains(&old) {
                *new = now + (old - start + added).saturating_sub(taken);
            }
        }
        start += len + 1;
        now += len + added - taken + 1;
    }
    (out, new_from, new_to)
}

fn indent_lines(ctx: &mut Ctx<'_>, command: &str, deeper: bool) -> CmdResult {
    let mut c = caret(ctx, command)?;
    if !matches!(c.content, Content::Code(_)) {
        return Err(CmdError::disabled(command, "not_in_code"));
    }
    let code = collect(&c.chars);
    let (new, from, to) = reindented(&code, c.from, c.to, deeper);
    if new == code {
        return unchanged(&c);
    }
    let page = c.open.page.id;
    c.node()?.set_text(new);
    set_selection(ctx, page, c.block, from, to);
    Ok(json!({ "rev": stage(ctx, &mut c.open, "text")? }))
}

fn text_indent_lines(ctx: &mut Ctx<'_>, _p: &Map<String, Value>) -> CmdResult {
    indent_lines(ctx, "text.indentLines", true)
}

fn text_outdent_lines(ctx: &mut Ctx<'_>, _p: &Map<String, Value>) -> CmdResult {
    indent_lines(ctx, "text.outdentLines", false)
}

// ---- inline marks and links (US-L1-14) ----

fn not_held() -> CmdError {
    invalid("block", "Markdown cannot hold this here; nothing was changed").with_detail("reason", "unrepresentable")
}

/// Writes an inline change of the caret's block; `None`: there was nothing to change.
fn apply_inline(ctx: &mut Ctx<'_>, mut c: Caret, defs: &str, change: Option<Changed>) -> CmdResult {
    let Some(change) = change else { return unchanged(&c) };
    let page = c.open.page.id;
    if change.text == collect(&c.chars) {
        return unchanged(&c);
    }
    // The block writer must not turn a link or an image of the text into literal text.
    if !fits(&c.content, &change.text, defs) {
        return Err(not_held());
    }
    c.node()?.set_text(change.text);
    set_selection(ctx, page, c.block, change.from, change.to);
    Ok(json!({ "rev": stage(ctx, &mut c.open, "block")? }))
}

/// The reference definitions of the caret's page: what makes `[text][label]` a link.
fn definitions(c: &Caret) -> String {
    reference_definitions(frontmatter::split_front_matter(&c.open.text).1)
}

/// Arms `mark` at the caret, or disarms it: nothing is written.
fn arm(ctx: &mut Ctx<'_>, c: &Caret, name: &'static str, mark: Marks) -> Value {
    let (page, rev) = (c.open.page.id, rev_of(c.open.text.as_bytes()));
    let here = |a: &Armed| a.page == page && a.block == c.block && a.at == c.from && a.rev == rev && a.actor == *ctx.actor();
    let mut state = ctx.session().edit_state().borrow_mut();
    let mut marks = state.armed.take().filter(here).map_or_else(Vec::new, |a| a.marks);
    let armed = !marks.iter().any(|(n, _)| *n == name);
    if armed {
        // Whether text typed here would already have the mark: the press then turns it off.
        let defs = definitions(c);
        let seen = view(c, &defs);
        let at = seen.typing(seen.to_shown(c.from));
        let typed = collect(&spliced(&c.chars, at, at, &['x']));
        marks.push((name, !has_mark(&typed, &defs, at, at + 1, mark)));
    } else {
        marks.retain(|(n, _)| *n != name);
    }
    if !marks.is_empty() {
        state.armed = Some(Armed { page, block: c.block, at: c.from, rev: rev.clone(), actor: ctx.actor().clone(), marks });
    }
    json!({ "rev": rev, "armed": armed })
}

fn no_marks_in_code(c: &Caret) -> Result<(), CmdError> {
    if matches!(c.content, Content::Code(_)) {
        return Err(invalid("block", "code is plain text: it has no marks or links").with_detail("reason", "code"));
    }
    Ok(())
}

fn text_toggle_mark(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let name = p.get("mark").and_then(Value::as_str).unwrap_or("");
    let (Some(name), Some(mark)) = (["bold", "italic", "strike", "code"].into_iter().find(|n| *n == name), mark_named(name)) else {
        return Err(invalid("mark", "bold, italic, strike or code"));
    };
    let c = caret(ctx, "text.toggleMark")?;
    no_marks_in_code(&c)?;
    if c.from == c.to {
        return Ok(arm(ctx, &c, name, mark));
    }
    let defs = definitions(&c);
    let change = toggle_mark_in(&collect(&c.chars), &defs, c.from, c.to, mark).map_err(|_| not_held())?;
    apply_inline(ctx, c, &defs, change)
}

/// `url` as it is written as a link destination: white space, angle brackets, backslashes and
/// unbalanced parentheses percent-encoded. The schemes SPEC §5.1.5 refuses to write are refused.
fn destination(url: &str) -> Result<String, CmdError> {
    let url = url.trim();
    if url.is_empty() {
        return Err(invalid("url", "give a url, or null to remove the link"));
    }
    // A `file:` address may be written; it never opens.
    if refused_scheme(url).is_some_and(|s| s != "file") {
        return Err(invalid("url", "links of this scheme are not allowed").with_detail("reason", "scheme"));
    }
    if url.chars().any(char::is_control) {
        return Err(invalid("url", "a url has no control characters or line breaks"));
    }
    let mut depth = Some(0usize);
    for c in url.chars() {
        depth = match c {
            '(' => depth.map(|d| d + 1),
            ')' => depth.and_then(|d| d.checked_sub(1)),
            _ => depth,
        };
    }
    let balanced = depth == Some(0);
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        if c.is_whitespace() || matches!(c, '<' | '>' | '\\') || (!balanced && matches!(c, '(' | ')')) {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

fn text_set_link(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let url = p.get("url");
    let target = match p.get("page").filter(|v| !v.is_null()) {
        Some(_) if url.is_some_and(|u| !u.is_null()) => return Err(invalid("page", "give a url or a page, not both")),
        Some(_) => Some(required_id(p, "page")?),
        None if url.is_none() => return Err(invalid("url", "give a url or a page, or a null url to remove the link")),
        None => None,
    };
    let url = url.and_then(Value::as_str).map(destination).transpose()?;
    let c = caret(ctx, "text.setLink")?;
    no_marks_in_code(&c)?;
    // The destination, and the text to insert where nothing is selected.
    let (dest, label) = match target {
        Some(r) => {
            let tree = scan(ctx)?;
            let id = tree.resolve(&r, "page")?;
            let page = tree.live(id, Some("page"))?;
            let dest = linkpath::write(&linkpath::relative(c.open.page.folder(), &page.path), true);
            let title = page.meta.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| dest.clone());
            (Some(dest), title)
        }
        None => (url.clone(), url.unwrap_or_default()),
    };
    let defs = definitions(&c);
    let change = set_link_in(&collect(&c.chars), &defs, c.from, c.to, dest.as_deref(), &label).map_err(|_| not_held())?;
    apply_inline(ctx, c, &defs, change)
}

pub(crate) fn specs() -> [CommandSpec; 18] {
    let spec = |id, label, location, shortcut, params, mutates, enabled, run| CommandSpec {
        id,
        label,
        location,
        shortcut,
        params: ParamsSchema(params),
        mutates,
        enabled,
        run: Handler::Apply(run),
    };
    [
        spec("page.get", "Get page", "Page › Get", None, &PAGE_GET_FIELDS, false, enabled, page_get),
        spec("block.insert", "Insert block", "Block › Insert", None, &INSERT_FIELDS, true, enabled, insert),
        spec("block.setText", "Set block text", "Block › Set text", None, &SET_TEXT_FIELDS, true, enabled, set_text),
        spec("block.setProps", "Set block properties", "Block › Properties", None, &SET_PROPS_FIELDS, true, enabled, set_props),
        spec("block.turnInto", "Turn block into", "Block › Turn into", Some("Mod+/"), &TURN_FIELDS, true, enabled, turn_into),
        spec("block.delete", "Delete block", "Block › Delete", None, &BLOCK_FIELDS, true, enabled, delete),
        spec("block.move", "Move block", "Block › Move", Some("Mod+Shift+Up, Mod+Shift+Down"), &MOVE_FIELDS, true, enabled, move_block),
        spec("block.indent", "Indent block", "Block › Indent", Some("Tab"), &BLOCK_FIELDS, true, enabled, indent),
        spec("block.outdent", "Outdent block", "Block › Outdent", Some("Shift+Tab"), &BLOCK_FIELDS, true, enabled, outdent),
        spec("block.setChecked", "Tick to-do", "Block › Tick to-do", Some("Mod+Enter"), &CHECK_FIELDS, true, enabled, set_checked),
        spec("select.set", "Set selection", "Edit › Select", None, &SELECT_FIELDS, false, enabled, select_set),
        spec("text.insert", "Insert text", "Edit › Insert text", None, &INSERT_TEXT_FIELDS, true, caret_enabled, text_insert),
        spec("text.delete", "Delete text", "Edit › Delete text", None, &DELETE_TEXT_FIELDS, true, caret_enabled, text_delete),
        spec("text.splitBlock", "Split block", "Edit › Split block", Some("Enter"), &[], true, caret_enabled, split_block),
        spec("text.indentLines", "Indent lines of code", "Edit › Indent lines", Some("Tab"), &[], true, caret_enabled, text_indent_lines),
        spec("text.outdentLines", "Outdent lines of code", "Edit › Outdent lines", Some("Shift+Tab"), &[], true, caret_enabled, text_outdent_lines),
        spec("text.toggleMark", "Toggle mark", "Format › Mark", None, &TOGGLE_MARK_FIELDS, true, caret_enabled, text_toggle_mark),
        spec("text.setLink", "Set link", "Format › Link", Some("Mod+K"), &SET_LINK_FIELDS, true, caret_enabled, text_set_link),
    ]
}
