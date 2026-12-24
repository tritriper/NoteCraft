//! `page.get`, `block.insert`, `block.setText`, `block.turnInto`, `block.delete`, `block.indent`,
//! `block.outdent`, `block.setChecked`, `select.set` and `text.insert`, `text.delete`,
//! `text.splitBlock` (commands.md §3 and §4, US-L1-03 and US-L1-04, ADR 0018 and 0019).
//!
//! A page is read as the file says it (ADR 0011); a command changes the blocks it names and the
//! file keeps every other block's bytes. Block ids are session ids: they live in the session's
//! block table by page version and are never written.

use notecraft_md::frontmatter;
use notecraft_md::{
    BlockKind, Changed, Document, ListItem, ListKind, MAX_LIST_DEPTH, Marks, Origin, Slot, TextBlock, TextError, TextKind, block_holds,
    reference_definitions, render_text, rewrite_list, runs_in, same_reading, set_link_in, toggle_mark_in,
};
use notecraft_model::Id;
use notecraft_store::digest;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::ops::Range;

use super::page::{invalid, keyed_text, read_source, read_text, required_id, rev_of, unreadable};
use super::section::{HEADING_MAX, find, sections};
use super::tree::FILE_MAX;
use crate::address::refused_scheme;
use crate::blocks::{Armed, PAUSE_MS, STEP_CHARS, Selection, Typing, cluster_end, cluster_start, word_end, word_start};
use crate::ctx::Ctx;
use crate::emoji;
use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::linkpath;
use crate::pages::{Adopted, IdRef, Page, Tree, scan};
use crate::registry::{CommandSpec, Handler};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;

/// Markdown of one block, in bytes (commands.md §1.0: any string).
const MARKDOWN_MAX: usize = 1 << 20;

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
    Field { name: "language", kind: Kind::String { max_len: 64 }, required: false, description: "code language (a later story)" },
    Field { name: "kind", kind: Kind::String { max_len: 64 }, required: false, description: "callout kind (a later story)" },
    Field { name: "icon", kind: Kind::String { max_len: 32 }, required: false, description: "callout icon (a later story)" },
    Field { name: "caption", kind: Kind::String { max_len: 1000 }, required: false, description: "image caption (a later story)" },
];
static INSERT_FIELDS: [Field; 7] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field {
        name: "type",
        kind: Kind::String { max_len: 32 },
        required: true,
        description: "paragraph, heading, bulleted, numbered or todo (other types come in later stories)",
    },
    Field { name: "after", kind: Kind::Id, required: false, description: "the block to insert after; absent: at the end" },
    Field { name: "parent", kind: Kind::Id, required: false, description: "the list item to nest a new list item under" },
    Field { name: "markdown", kind: Kind::Text { max_bytes: MARKDOWN_MAX }, required: false, description: "the inline Markdown text" },
    Field { name: "props", kind: Kind::Object(&PROPS_FIELDS), required: false, description: "level for a heading, checked for a to-do" },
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
    Field { name: "type", kind: Kind::String { max_len: 32 }, required: true, description: "paragraph, heading, bulleted, numbered or todo" },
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
static SELECT_FIELDS: [Field; 4] = [
    Field { name: "page", kind: Kind::Id, required: true, description: "the page" },
    Field { name: "block", kind: Kind::Id, required: true, description: "the block" },
    Field { name: "from", kind: Kind::Integer { min: 0, max: 1 << 40 }, required: true, description: "start, in characters" },
    Field { name: "to", kind: Kind::Integer { min: 0, max: 1 << 40 }, required: true, description: "end, in characters (equal to from: a caret)" },
];
static INSERT_TEXT_FIELDS: [Field; 1] =
    [Field { name: "text", kind: Kind::Text { max_bytes: MARKDOWN_MAX }, required: true, description: "the text, without line breaks" }];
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

// ---- reading a page ----

/// What a block of the page holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Content {
    Text(TextBlock),
    /// One item of a list (US-L1-04): each item is a block, nested by its depth.
    Item(ListItem),
    /// Kept as written; the text without its final line ending.
    Raw(String),
}

/// One block of the page as the commands see it.
#[derive(Debug, Clone)]
struct Node {
    id: Id,
    /// The document block it was read from, while it can still be written from there.
    /// For a new list item, the list it was made in.
    from: Option<usize>,
    /// For a list item as it was read: (document block, item of its list).
    origin: Origin,
    content: Content,
}

impl Node {
    fn item(&self) -> Option<&ListItem> {
        match &self.content {
            Content::Item(i) => Some(i),
            _ => None,
        }
    }

    fn depth(&self) -> u8 {
        self.item().map_or(0, |i| i.depth)
    }

    fn text(&self) -> Option<&str> {
        match &self.content {
            Content::Text(t) => Some(&t.text),
            Content::Item(i) => Some(&i.text),
            Content::Raw(_) => None,
        }
    }

    fn set_text(&mut self, text: String) {
        match &mut self.content {
            Content::Text(t) => t.text = text,
            Content::Item(i) => i.text = text,
            Content::Raw(_) => {}
        }
    }

    /// The block becomes a text block of `kind` holding `text`.
    fn make_text(&mut self, kind: TextKind, text: String) {
        if !matches!(self.content, Content::Text(_)) {
            (self.from, self.origin) = (None, None);
        }
        self.content = Content::Text(TextBlock { kind, text });
    }

    /// The block becomes a list item of `kind`; an item keeps its depth.
    fn make_item(&mut self, kind: ListKind, text: String) {
        let depth = self.depth();
        if !matches!(self.content, Content::Item(_)) {
            (self.from, self.origin) = (None, None);
        }
        self.content = Content::Item(ListItem { depth, kind, text });
    }
}

/// The blocks of a document after its front matter: every item of a list the model holds is a
/// block of its own; each with the document block it stands in.
fn contents(doc: &Document) -> Vec<(usize, Content)> {
    let off = usize::from(doc.kind(0) == Some(BlockKind::FrontMatter));
    let mut out = Vec::new();
    for pos in off..doc.len() {
        if let Some(items) = doc.list_items(pos) {
            out.extend(items.into_iter().map(|i| (pos, Content::Item(i))));
        } else if let Some(text) = doc.text_block(pos) {
            out.push((pos, Content::Text(text)));
        } else {
            let raw = doc.block_text(pos).unwrap_or("").trim_end_matches(['\r', '\n']);
            out.push((pos, Content::Raw(raw.to_string())));
        }
    }
    out
}

/// The same block without indentation (SPEC "Delete blocks"), indented code as fenced code, in
/// the line endings it has. `None` when it is not indented, or when no form without the
/// indentation says what the source says: there is then no other form to give it.
fn normal_form(kind: BlockKind, source: &str) -> Option<String> {
    let eol = if source.contains("\r\n") {
        "\r\n"
    } else if source.contains('\r') && !source.contains('\n') {
        "\r"
    } else {
        "\n"
    };
    let unix = source.replace("\r\n", "\n").replace('\r', "\n");
    let source = unix.trim_end_matches('\n');
    let lines = || source.split('\n');
    let columns = indentation(source).1;
    if columns == 0 {
        return None;
    }
    let join = |lines: Vec<String>| lines.join("\n");
    let mut forms: Vec<String> = Vec::with_capacity(2);
    if kind == BlockKind::Code && columns >= 4 {
        let text = join(lines().map(|l| dedent(l, 4)).collect());
        // A fence longer than any run of backticks in the code.
        let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat(longest.max(2) + 1);
        forms.push(format!("{fence}\n{text}\n{fence}"));
    } else if matches!(kind, BlockKind::Paragraph | BlockKind::Heading) {
        // No line of a paragraph keeps any; one that would then start something else is escaped.
        let plain = join(lines().map(|l| l.trim_start_matches([' ', '\t']).to_string()).collect());
        let escaped = Document::parse(source).text_block(0).and_then(|b| {
            let text = join(b.text.split('\n').map(|l| l.trim_start_matches([' ', '\t']).to_string()).collect());
            render_text(b.kind, &text).ok()
        });
        forms.push(plain);
        forms.extend(escaped.map(|(written, _)| written));
    } else {
        // As a viewer takes a container's indentation off (what follows it stays as it is), else
        // with what is left of each line's own written as spaces.
        forms.push(join(lines().map(|l| dedent(l, columns)).collect()));
        forms.push(join(
            lines()
                .map(|l| {
                    let (bytes, width) = indentation(l);
                    format!("{}{}", " ".repeat(width.saturating_sub(columns)), l.get(bytes..).unwrap_or(""))
                })
                .collect(),
        ));
    }
    forms.into_iter().find(|f| same_reading(source, f)).map(|f| f.replace('\n', eol))
}

/// The leading spaces and tabs of `line`: how many bytes, and how many columns (a tab goes to the
/// next multiple of 4).
fn indentation(line: &str) -> (usize, usize) {
    line.chars().take_while(|c| matches!(c, ' ' | '\t')).fold((0, 0), |(bytes, at), c| (bytes + 1, if c == '\t' { at + 4 - at % 4 } else { at + 1 }))
}

/// `line` without up to `columns` columns of leading spaces and tabs; a tab that goes past them
/// leaves the columns past them as spaces.
fn dedent(line: &str, columns: usize) -> String {
    let mut column = 0;
    for (at, c) in line.char_indices() {
        if column >= columns || !matches!(c, ' ' | '\t') {
            return format!("{}{}", " ".repeat(column.saturating_sub(columns)), line.get(at..).unwrap_or(""));
        }
        column += if c == '\t' { 4 - column % 4 } else { 1 };
    }
    " ".repeat(column.saturating_sub(columns))
}

/// Blocks as they are compared after a change, each with the place of its (first) block. Line
/// endings do not count. Link reference definitions that became neighbours read as one block and
/// mean what they did, so a run of them counts as one, however they are indented.
fn compared(blocks: impl Iterator<Item = Content>) -> Vec<(usize, Content)> {
    let definitions = |raw: &str| raw.starts_with('[') && !raw.starts_with("[^");
    let unix = |s: &mut String| {
        if s.contains('\r') {
            *s = s.replace("\r\n", "\n").replace('\r', "\n");
        }
    };
    let mut out: Vec<(usize, Content)> = Vec::new();
    for (at, mut block) in blocks.enumerate() {
        match &mut block {
            Content::Text(t) => unix(&mut t.text),
            Content::Item(i) => unix(&mut i.text),
            Content::Raw(raw) => {
                unix(raw);
                // Four columns in, it is code that starts with a bracket.
                if indentation(raw).1 < 4 && definitions(raw.trim_start()) {
                    *raw = raw.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
                    if let Some((_, Content::Raw(before))) = out.last_mut()
                        && definitions(before)
                    {
                        before.push('\n');
                        before.push_str(raw);
                        continue;
                    }
                }
            }
        }
        out.push((at, block));
    }
    out
}

/// How many blocks after a deletion may be rewritten to keep them what they were.
const NEXT_BLOCKS: usize = 4;

/// Gives every item a depth at most one under the item before it, keeping who is under whom: an
/// item whose parent is gone, or is no longer a list item, moves out.
fn normalize(nodes: &mut [Node]) {
    // The depths, as they were, of the open ancestors.
    let mut above: Vec<u8> = Vec::new();
    for node in nodes {
        match &mut node.content {
            Content::Item(item) => {
                while above.last().is_some_and(|d| *d >= item.depth) {
                    above.pop();
                }
                let old = item.depth;
                item.depth = u8::try_from(above.len()).unwrap_or(MAX_LIST_DEPTH);
                above.push(old);
            }
            _ => above.clear(),
        }
    }
}

/// Consecutive items written as one list of the document.
struct Chunk {
    /// The first and last lists as read that it takes items from.
    origin: Option<usize>,
    last: Option<usize>,
    numbered: bool,
    items: Vec<(ListItem, Origin)>,
}

enum Piece {
    Slot(Slot),
    List(Chunk),
}

/// A page's file read for block commands: the text, the parsed document and its blocks.
pub(super) struct Open {
    pub page: Page,
    pub text: String,
    doc: Document,
    nodes: Vec<Node>,
    /// Whether the page had a list item when it was read.
    had_items: bool,
    /// Where the command took blocks away: the place of the first block after the gap, which may
    /// have to change its form.
    removed_at: Option<usize>,
    /// The blocks as read that are written without their indentation (see [`normal_form`]), with
    /// that source.
    plain: HashMap<usize, String>,
}

impl Open {
    fn node(&self, i: usize) -> Option<&Node> {
        self.nodes.get(i)
    }

    fn find(&self, p: &Map<String, Value>, field: &str) -> Result<usize, CmdError> {
        let gone = |what: String| CmdError::new(ErrorCode::NotFound, what).with_detail("field", field);
        match required_id(p, field)? {
            IdRef::Full(id) => self.nodes.iter().position(|x| x.id == id).ok_or_else(|| gone(format!("no block {id} on this page (block ids last for one session and one version of the page; a change made outside, or a very old version, gives new ids: read the page again with page.get)"))),
            IdRef::Short(s) => {
                let found: Vec<usize> = self.nodes.iter().enumerate().filter(|(_, n)| n.id.ends_with_short(&s)).map(|(i, _)| i).collect();
                match found.as_slice() {
                    [one] => Ok(*one),
                    [] => Err(gone(format!("no block ending in {s} on this page"))),
                    _ => Err(invalid(field, "several blocks end like that; give more of the id")),
                }
            }
        }
    }

    /// Whether block `i`, as it was read, starts inside `range` of the file; an item counts with
    /// its list.
    pub fn starts_in(&self, i: usize, range: &Range<usize>) -> bool {
        self.node(i).and_then(|n| self.doc.blocks().get(n.from?)).is_some_and(|b| range.contains(&b.span.start))
    }

    /// How many blocks of the page as read start inside `range` of the file.
    pub fn count_in(&self, range: &Range<usize>) -> usize {
        (0..self.nodes.len()).filter(|i| self.starts_in(*i, range)).count()
    }

    /// The position after block `i` and everything nested under it.
    fn subtree_end(&self, i: usize) -> usize {
        let Some(depth) = self.node(i).and_then(Node::item).map(|n| n.depth) else { return i + 1 };
        let under = self.nodes.iter().skip(i + 1).take_while(|n| n.item().is_some_and(|x| x.depth > depth)).count();
        i + 1 + under
    }

    /// Whether the item at `i` has an earlier item of the same list at the same depth.
    fn has_previous_sibling(&self, i: usize) -> bool {
        let depth = self.node(i).map_or(0, Node::depth);
        self.nodes
            .iter()
            .take(i)
            .rev()
            .map(Node::item)
            .take_while(|n| n.is_some_and(|x| x.depth >= depth))
            .any(|n| n.is_some_and(|x| x.depth == depth))
    }

    /// The file body with the blocks as they are now. Unchanged blocks keep their bytes; a
    /// changed list is written over its own source.
    fn render(&self, field: &str) -> Result<String, CmdError> {
        let mut doc = self.plain_doc();
        let original: HashMap<usize, Vec<ListItem>> = (0..doc.len()).filter_map(|p| Some((p, doc.list_items(p)?))).collect();
        let mut pieces: Vec<Piece> = Vec::with_capacity(self.nodes.len() + 1);
        if doc.kind(0) == Some(BlockKind::FrontMatter) {
            pieces.push(Piece::Slot(Slot::Keep(0)));
        }
        for node in &self.nodes {
            match &node.content {
                Content::Raw(_) => pieces.extend(node.from.map(|p| Piece::Slot(Slot::Keep(p)))),
                Content::Text(block) => {
                    let slot = match node.from.filter(|p| doc.text_block(*p).as_ref() == Some(block)) {
                        Some(p) => Slot::Keep(p),
                        None => {
                            let (source, _) = render_text(block.kind, &block.text).map_err(|e| text_error(e, field))?;
                            let kind = match block.kind {
                                TextKind::Paragraph => BlockKind::Paragraph,
                                TextKind::Heading(_) => BlockKind::Heading,
                            };
                            Slot::Write { from: node.from, kind, source }
                        }
                    };
                    pieces.push(Piece::Slot(slot));
                }
                Content::Item(item) => {
                    let numbered = item.kind == ListKind::Numbered;
                    match pieces.last_mut() {
                        Some(Piece::List(c))
                            if item.depth > 0 || (c.numbered == numbered && (node.from.is_none() || c.origin.is_none() || node.from == c.origin)) =>
                        {
                            c.origin = c.origin.or(node.from);
                            c.last = node.from.or(c.last);
                            c.items.push((item.clone(), node.origin));
                        }
                        _ => {
                            pieces.push(Piece::List(Chunk { origin: node.from, last: node.from, numbered, items: vec![(item.clone(), node.origin)] }))
                        }
                    }
                }
            }
        }
        // Whether the chunk is one list as read, so its bytes stay.
        let unchanged = |c: &Chunk| {
            let Some((p, items)) = c.origin.and_then(|p| Some((p, original.get(&p)?))) else { return false };
            items.len() == c.items.len() && c.items.iter().zip(items).enumerate().all(|(i, (x, was))| x.0 == *was && x.1 == Some((p, i)))
        };
        // Lists that a change brought together and that would read as one (same marker) are
        // written as one, so numbers run on. Lists that were neighbours as read stay apart.
        let join = |a: &Chunk, b: &Chunk| {
            let apart_as_read = a.last.zip(b.origin).is_some_and(|(p, q)| p + 1 == q);
            let symbol = |p: Option<usize>| p.and_then(|p| self.doc.list_symbol(p));
            let alike = symbol(a.last).zip(symbol(b.origin)).is_none_or(|(x, y)| x == y);
            a.numbered == b.numbered && alike && !apart_as_read
        };
        let mut merged: Vec<Piece> = Vec::with_capacity(pieces.len());
        for piece in pieces {
            match (merged.last_mut(), piece) {
                (Some(Piece::List(a)), Piece::List(b)) if join(a, &b) => {
                    a.items.extend(b.items);
                    a.origin = a.origin.or(b.origin);
                    a.last = b.last.or(a.last);
                }
                (_, piece) => merged.push(piece),
            }
        }
        let mut slots = Vec::with_capacity(merged.len());
        for piece in merged {
            slots.push(match piece {
                Piece::Slot(s) => s,
                Piece::List(c) => match c.origin.filter(|_| unchanged(&c)) {
                    Some(p) => Slot::Keep(p),
                    None => {
                        let source = self.list_source(&doc, &c).map_err(|e| text_error(e, field))?;
                        Slot::Write { from: c.origin, kind: BlockKind::List, source }
                    }
                },
            });
        }
        if !doc.arrange(slots) {
            return Err(text_error(TextError::Unrepresentable, field));
        }
        let body = doc.write();
        // Around lists, and where a block went away, what stands next to a block can change what
        // it is: read the result back.
        let lists = self.had_items || self.nodes.iter().any(|n| n.item().is_some());
        if (lists || self.removed_at.is_some()) && body != self.text {
            let read = compared(contents(&Document::parse(&body)).into_iter().map(|(_, c)| c));
            let want = compared(self.nodes.iter().map(|n| n.content.clone()));
            if !read.iter().map(|(_, c)| c).eq(want.iter().map(|(_, c)| c)) {
                let same = read.iter().zip(&want).take_while(|(a, b)| a.1 == b.1).count();
                let at = want.get(same).map_or(self.nodes.len(), |w| w.0);
                return Err(invalid(field, &self.in_the_way(at)).with_detail("reason", "unrepresentable"));
            }
        }
        Ok(body)
    }

    /// The document with the blocks that are written plainly in that form.
    fn plain_doc(&self) -> Document {
        let mut doc = self.doc.clone();
        for (p, source) in &self.plain {
            doc.replace_block(*p, source);
        }
        doc
    }

    /// After a deletion that changes how a later block reads: writes the next block after the gap
    /// that is still indented in its normal form. Only the blocks next to the gap are tried;
    /// `false` when none of them is left to try.
    fn write_next_plain(&mut self) -> bool {
        let Some(at) = self.removed_at else { return false };
        // A list that goes on around the gap is not the next block.
        let before = at.checked_sub(1).and_then(|i| self.node(i)).and_then(|n| n.from);
        let mut next: Vec<usize> = Vec::new();
        for p in self.nodes.iter().skip(at).filter_map(|n| n.from) {
            if Some(p) != before && !next.contains(&p) {
                next.push(p);
                if next.len() == NEXT_BLOCKS {
                    break;
                }
            }
        }
        // One that has no other form is passed over: the rest of a list whose first item went away.
        let form = |p: usize| self.doc.kind(p).zip(self.doc.block_text(p)).and_then(|(kind, s)| normal_form(kind, s));
        let Some((p, source)) = next.into_iter().filter(|p| !self.plain.contains_key(p)).find_map(|p| Some((p, form(p)?))) else {
            return false;
        };
        self.plain.insert(p, source);
        let doc = self.plain_doc();
        for node in self.nodes.iter_mut().filter(|n| n.from == Some(p)) {
            match &mut node.content {
                Content::Raw(raw) => *raw = doc.block_text(p).unwrap_or("").trim_end_matches(['\r', '\n']).to_string(),
                Content::Text(text) => {
                    if let Some(read) = doc.text_block(p) {
                        *text = read;
                    }
                }
                Content::Item(_) => {}
            }
        }
        true
    }

    fn list_source(&self, doc: &Document, chunk: &Chunk) -> Result<String, TextError> {
        // The lists as read that the items come from, and each item's place in them.
        let mut lists: Vec<usize> = Vec::new();
        let mut items = chunk.items.clone();
        for (_, origin) in &mut items {
            if let Some((pos, _)) = origin {
                let n = lists.iter().position(|p| p == pos).unwrap_or_else(|| {
                    lists.push(*pos);
                    lists.len() - 1
                });
                *pos = n;
            }
        }
        // A list made of new items only still follows the list it was made in.
        lists.extend(chunk.origin.filter(|_| lists.is_empty()));
        let sources: Vec<&str> = lists.iter().filter_map(|p| doc.block_text(*p)).collect();
        rewrite_list(&sources, &items)
    }

    /// Why the blocks cannot be written, naming the block kept as written near block `at`.
    fn in_the_way(&self, at: usize) -> String {
        let near = (at.saturating_sub(1)..=at + 1).filter_map(|i| self.node(i)).find_map(|n| match &n.content {
            Content::Raw(text) => Some((self.doc.kind(n.from?)?, text)),
            _ => None,
        });
        let what = match near {
            Some((BlockKind::Code, t)) if !t.starts_with("```") && !t.starts_with("~~~") => "the indented code",
            Some((BlockKind::Code, _)) => "the code block",
            Some(_) => "the block kept as written",
            None => "the text",
        };
        format!("this cannot be done here: {what} next to it would then be read differently; nothing was changed. Move or delete that block first")
    }
}

fn text_error(e: TextError, field: &str) -> CmdError {
    let message = match e {
        TextError::LineBreak => "a heading is one line",
        TextError::BlankLine => "a blank line would split this block in two; make a new block instead",
        TextError::ReservedForm => "this text has the form the file keeps for an image, an attachment or an embedded view; it is not text",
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
    let found = offsets.iter().map(|at| {
        let at = head + at;
        let pos = doc.blocks().partition_point(|b| b.span.start <= at).checked_sub(1)?;
        let first = blocks.partition_point(|(p, _)| *p < pos);
        let within = match doc.item_starts(pos) {
            Some(starts) => {
                let from = doc.blocks().get(pos)?.span.start;
                starts.partition_point(|s| from + s <= at).saturating_sub(1)
            }
            None => 0,
        };
        let at = first + within;
        blocks.get(at).filter(|(p, _)| *p == pos).and_then(|_| ids.get(at)).map(Id::to_string)
    });
    Ok((found.collect(), ids.len()))
}

fn open_page(ctx: &Ctx<'_>, page: Page, write: bool) -> Result<Open, CmdError> {
    let (text, bytes) = read_text(ctx, &page)?;
    if write && matches!(page.adopted, Some(Adopted::Unreadable(_))) {
        return Err(unreadable(&page));
    }
    let doc = Document::parse(&text);
    let blocks = contents(&doc);
    let ids = block_ids_of(ctx, &page.path, &bytes, blocks.len(), None)?;
    // The place of each item in its list.
    let mut list = (usize::MAX, 0);
    let nodes: Vec<Node> = blocks
        .into_iter()
        .zip(ids)
        .map(|((pos, content), id)| {
            list = if list.0 == pos { (pos, list.1 + 1) } else { (pos, 0) };
            let origin = matches!(content, Content::Item(_)).then_some(list);
            Node { id, from: Some(pos), origin, content }
        })
        .collect();
    let had_items = nodes.iter().any(|n| n.item().is_some());
    Ok(Open { page, text, doc, nodes, had_items, removed_at: None, plain: HashMap::new() })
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
fn stage(ctx: &mut Ctx<'_>, open: &mut Open, field: &str) -> Result<String, CmdError> {
    normalize(&mut open.nodes);
    // Each turn writes one more of the few blocks next to a deletion plainly, so this ends soon.
    // The first refusal is the one said: it names what the person sees.
    let body = match open.render(field) {
        Ok(body) => body,
        Err(refused) => loop {
            if !open.write_next_plain() {
                return Err(refused);
            }
            if let Ok(body) = open.render(field) {
                break body;
            }
        },
    };
    let text = final_text(ctx, open, body)?;
    if text != open.text {
        ctx.write(&open.page.path, text.as_bytes());
    }
    ctx.session().block_ids().borrow_mut().put(&open.page.path, &digest(text.as_bytes()), ids(open));
    Ok(rev_of(text.as_bytes()))
}

fn normal(text: &str) -> String {
    text.replace("\r\n", "\n")
}

fn count(s: &str) -> usize {
    s.chars().count()
}

fn set_selection(ctx: &Ctx<'_>, page: Id, block: Id, from: usize, to: usize) {
    ctx.session().edit_state().borrow_mut().selection = Some(Selection { page, block, from, to });
}

// ---- page.get ----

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
    }
}

/// The blocks of a page as `page.get` gives them; a nested list item names its parent.
fn blocks_json(open: &Open) -> Vec<Value> {
    // The ids of the items above the current one, one per depth.
    let mut above: Vec<Id> = Vec::new();
    open.nodes
        .iter()
        .map(|n| {
            let id = n.id.to_string();
            let depth = usize::from(n.depth());
            above.truncate(if n.item().is_some() { depth } else { 0 });
            match &n.content {
                Content::Text(TextBlock { kind: TextKind::Paragraph, text }) => json!({ "block": id, "type": "paragraph", "markdown": text }),
                Content::Text(TextBlock { kind: TextKind::Heading(level), text }) => {
                    json!({ "block": id, "type": "heading", "level": level, "markdown": text })
                }
                Content::Raw(text) => json!({ "block": id, "type": "raw", "markdown": text }),
                Content::Item(item) => {
                    let mut out = json!({ "block": id, "type": type_name(item.kind), "markdown": item.text });
                    if let Some(o) = out.as_object_mut() {
                        if let ListKind::Todo(checked) = item.kind {
                            o.insert("checked".to_string(), json!(checked));
                        }
                        if let Some(parent) = above.last() {
                            o.insert("parent".to_string(), json!(parent.to_string()));
                        }
                    }
                    above.push(n.id);
                    out
                }
            }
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
    let Some(o) = out.as_object_mut() else { return Err(CmdError::internal()) };
    if format == Some("source") {
        // The file as it is, conflicted or unreadable included: nothing is parsed.
        let (text, bytes) = read_source(ctx, &page)?;
        o.insert("rev".to_string(), json!(rev_of(&bytes)));
        o.insert("markdown".to_string(), json!(text));
        return Ok(out);
    }
    let conflicted = page.clone();
    let open = open_page(ctx, page, false).map_err(|e| with_sides(ctx, &conflicted, e))?;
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
            let inside = |i: usize| part.as_ref().is_none_or(|r| open.starts_in(i, r));
            let list: Vec<Value> = blocks_json(&open).into_iter().enumerate().filter(|(i, _)| inside(*i)).map(|(_, b)| b).collect();
            o.insert("blocks".to_string(), Value::Array(list));
        }
        _ => {
            let markdown = match part {
                Some(r) => open.text.get(r).unwrap_or(""),
                None => frontmatter::split_front_matter(&open.text).1,
            };
            o.insert("markdown".to_string(), json!(markdown));
        }
    }
    Ok(out)
}

// ---- block.* ----

fn unsupported_type(ty: &str) -> CmdError {
    let known = ["quote", "callout", "code", "divider", "toggle", "image", "file", "table", "embed", "view"];
    if known.contains(&ty) {
        invalid(
            "type",
            &format!("the {ty} block type comes in a later story; only paragraph, heading, bulleted, numbered and todo are available now"),
        )
        .with_detail("reason", "unsupported")
        .with_detail("type", ty)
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
}

fn kind_param(ty: &str, level: Option<u64>, field: &str) -> Result<Type, CmdError> {
    let kind = match ty {
        "heading" => return Ok(Type::Text(TextKind::Heading(level_of(level, field)?))),
        "paragraph" => Type::Text(TextKind::Paragraph),
        "bulleted" => Type::Item(ListKind::Bulleted),
        "numbered" => Type::Item(ListKind::Numbered),
        "todo" => Type::Item(ListKind::Todo(false)),
        other => return Err(unsupported_type(other)),
    };
    if level.is_some() {
        return Err(invalid(field, "only a heading has a level"));
    }
    Ok(kind)
}

fn insert(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let ty = p.get("type").and_then(Value::as_str).unwrap_or("");
    let props = p.get("props").and_then(Value::as_object);
    let known = match ty {
        "heading" => "level",
        "todo" => "checked",
        _ => "",
    };
    if let Some(k) = props.and_then(|o| o.keys().find(|k| *k != known)) {
        return Err(invalid(&format!("props.{k}"), "this property does not apply to this block type").with_detail("reason", "unsupported"));
    }
    let mut kind = kind_param(ty, props.and_then(|o| o.get("level")).and_then(Value::as_u64), "props.level")?;
    if let Type::Item(ListKind::Todo(checked)) = &mut kind {
        *checked = props.and_then(|o| o.get("checked")).and_then(Value::as_bool).unwrap_or(false);
    }
    if p.contains_key("parent") && !matches!(kind, Type::Item(_)) {
        return Err(invalid("parent", "only list items nest under a block for now").with_detail("reason", "unsupported"));
    }
    let mut open = open_param(ctx, p, true)?;
    let parent = match p.get("parent") {
        Some(_) => {
            let at = open.find(p, "parent")?;
            let depth = open.node(at).and_then(Node::item).map(|i| i.depth).ok_or_else(|| invalid("parent", "this block holds no children"))?;
            if depth + 1 >= MAX_LIST_DEPTH {
                return Err(invalid("parent", "blocks cannot nest deeper than 32 levels").with_detail("reason", "too_deep"));
            }
            Some((at, depth + 1))
        }
        None => None,
    };
    let (at, depth) = match (p.get("after"), parent) {
        (Some(_), parent) => {
            let after = open.find(p, "after")?;
            let depth = open.node(after).map_or(0, Node::depth);
            if let Some((at, child)) = parent
                && !(after > at && after < open.subtree_end(at) && depth == child)
            {
                return Err(invalid("after", "this block is not a child of the parent given"));
            }
            // A block that is not a list item ends the list: it goes after the whole item,
            // so the items that follow stay nested.
            let top = match kind {
                Type::Text(_) => (0..=after).rev().find(|i| open.node(*i).is_some_and(|n| n.depth() == 0)).unwrap_or(after),
                Type::Item(_) => after,
            };
            (open.subtree_end(top), depth)
        }
        (None, Some((at, depth))) => (open.subtree_end(at), depth),
        (None, None) => (open.nodes.len(), 0),
    };
    let text = normal(p.get("markdown").and_then(Value::as_str).unwrap_or(""));
    let content = match kind {
        Type::Text(kind) => Content::Text(TextBlock { kind, text }),
        Type::Item(kind) => Content::Item(ListItem { depth, kind, text }),
    };
    let id = ctx.new_id()?;
    // A new item follows the list it is put in.
    let from = match &content {
        Content::Item(new) => {
            let near = at.checked_sub(1).and_then(|i| open.node(i));
            near.filter(|n| n.item().is_some_and(|x| x.depth > 0 || (x.kind == ListKind::Numbered) == (new.kind == ListKind::Numbered)))
                .and_then(|n| n.from)
        }
        _ => None,
    };
    open.nodes.insert(at.min(open.nodes.len()), Node { id, from, origin: None, content });
    let rev = stage(ctx, &mut open, "markdown")?;
    Ok(json!({ "block": id.to_string(), "rev": rev }))
}

fn set_text(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    let text = normal(p.get("markdown").and_then(Value::as_str).unwrap_or(""));
    let node = open
        .nodes
        .get_mut(i)
        .filter(|n| n.text().is_some())
        .ok_or_else(|| invalid("block", "this block has no text (it is kept as it is)").with_detail("reason", "no_text"))?;
    node.set_text(text);
    Ok(json!({ "rev": stage(ctx, &mut open, "markdown")? }))
}

fn turn_into(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let ty = p.get("type").and_then(Value::as_str).unwrap_or("");
    let kind = kind_param(ty, p.get("level").and_then(Value::as_u64), "level")?;
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    let incompatible = || invalid("block", "this block cannot be turned into text (it is kept as it is)").with_detail("reason", "incompatible");
    let node = open.nodes.get_mut(i).ok_or_else(incompatible)?;
    let text = node.text().ok_or_else(incompatible)?.to_string();
    match kind {
        Type::Text(kind) => node.make_text(kind, text),
        Type::Item(kind) => {
            // A to-do stays ticked.
            let keep = node.item().map(|i| i.kind).filter(|k| matches!((k, kind), (ListKind::Todo(_), ListKind::Todo(_))));
            node.make_item(keep.unwrap_or(kind), text);
        }
    }
    Ok(json!({ "rev": stage(ctx, &mut open, "block")? }))
}

fn delete(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    let end = open.subtree_end(i).min(open.nodes.len());
    open.nodes.drain(i..end);
    open.removed_at = Some(i);
    Ok(json!({ "rev": stage(ctx, &mut open, "block")? }))
}

/// Moves the item at `i` and what is under it one level in (`deeper`) or out.
fn shift(open: &mut Open, i: usize, deeper: bool) {
    let end = open.subtree_end(i);
    for node in open.nodes.iter_mut().take(end).skip(i) {
        if let Content::Item(item) = &mut node.content {
            item.depth = if deeper { item.depth.saturating_add(1) } else { item.depth.saturating_sub(1) };
        }
    }
}

fn indent(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let no = |reason: &str| CmdError::disabled("block.indent", reason);
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    if open.node(i).and_then(Node::item).is_none() {
        return Err(no("only_list_items_nest_for_now"));
    }
    if !open.has_previous_sibling(i) {
        return Err(no("no_previous_sibling"));
    }
    let deepest = open.nodes.iter().take(open.subtree_end(i)).skip(i).map(Node::depth).max().unwrap_or(0);
    if deepest + 1 >= MAX_LIST_DEPTH {
        return Err(no("too_deep"));
    }
    shift(&mut open, i, true);
    Ok(json!({ "rev": stage(ctx, &mut open, "block")? }))
}

fn outdent(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    if open.node(i).map_or(0, Node::depth) == 0 {
        return Err(CmdError::disabled("block.outdent", "already_at_top_level"));
    }
    shift(&mut open, i, false);
    Ok(json!({ "rev": stage(ctx, &mut open, "block")? }))
}

fn set_checked(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let checked = p.get("checked").and_then(Value::as_bool).ok_or_else(|| invalid("checked", "required"))?;
    let mut open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    match open.nodes.get_mut(i).map(|n| &mut n.content) {
        Some(Content::Item(ListItem { kind: ListKind::Todo(state), .. })) => *state = checked,
        _ => return Err(invalid("block", "this block is not a to-do").with_detail("reason", "not_a_todo")),
    }
    Ok(json!({ "rev": stage(ctx, &mut open, "block")? }))
}

// ---- selection ----

fn offset(p: &Map<String, Value>, name: &str) -> Result<usize, CmdError> {
    let n = p.get(name).and_then(Value::as_u64).ok_or_else(|| invalid(name, "required"))?;
    usize::try_from(n).map_err(|_| invalid(name, "too large"))
}

fn select_set(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let (from, to) = (offset(p, "from")?, offset(p, "to")?);
    let open = open_param(ctx, p, false)?;
    let i = open.find(p, "block")?;
    let text =
        open.node(i).and_then(Node::text).ok_or_else(|| invalid("block", "this block has no text to select in").with_detail("reason", "no_text"))?;
    let len = count(text);
    if from > to {
        return Err(invalid("from", "from is after to"));
    }
    if to > len {
        return Err(invalid("to", &format!("the block has {len} characters")).with_detail("length", len as u64));
    }
    let Some(block) = open.node(i).map(|n| n.id) else { return Err(invalid("block", "no such block")) };
    let sel = Selection { page: open.page.id, block, from, to };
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
    let node = open.node(i).ok_or_else(|| no_caret(command))?;
    let chars: Vec<char> = node.text().ok_or_else(|| no_caret(command))?.chars().collect();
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
        _ => return None,
    })
}

fn text_insert(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let typed = normal(p.get("text").and_then(Value::as_str).unwrap_or(""));
    if typed.contains(['\n', '\r']) {
        return Err(invalid("text", "typed text has no line break; Enter is text.splitBlock").with_detail("reason", "line_break"));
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
    let new_chars = spliced(&c.chars, c.from, c.to, &ins);
    let new_text = collect(&new_chars);
    let caret_at = c.from + ins.len();
    // A Markdown shortcut: a block mark at the start of a paragraph, then a space.
    let paragraph = matches!(c.content, Content::Text(TextBlock { kind: TextKind::Paragraph, .. }));
    let mark = if paragraph && typed == " " && c.from == c.to { shortcut(c.chars.get(..c.from).unwrap_or(&[])) } else { None };
    c.node()?.set_text(new_text);
    let convert = |node: &mut Node, kind: Type| {
        let rest = collect(new_chars.get(caret_at..).unwrap_or(&[]));
        match kind {
            Type::Text(kind) => node.make_text(kind, rest),
            Type::Item(kind) => node.make_item(kind, rest),
        }
    };
    // A mark whose block cannot be written here stays the text that was typed.
    let mark = mark.filter(|(kind, _)| {
        let typed = c.open.nodes.clone();
        if let Some(node) = c.open.nodes.get_mut(c.i) {
            convert(node, *kind);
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
        convert(c.node()?, kind);
        set_selection(ctx, page, c.block, 0, 0);
        ctx.set_typing(Typing { merge, page, block: c.block, chars: chars_in_step, caret: 0, typed_to: caret_at, converted: true });
        return Ok(json!({ "rev": stage(ctx, &mut c.open, "text")?, "converted": name }));
    }
    let mut caret_at = caret_at;
    // The marks still to carry: white space takes none (but code), so they wait for the word.
    let mut kept = Vec::new();
    let mut lost = false;
    if let Some(armed) = &armed {
        let defs = definitions(&c);
        let (mut text, mut from, mut to) = (c.node()?.text().unwrap_or_default().to_string(), c.from, caret_at);
        for (name, on) in &armed.marks {
            let Some(mark) = mark_named(name) else { continue };
            if from >= to || has_mark(&text, &defs, from, to, mark) == *on {
                continue;
            }
            match toggle_mark_in(&text, &defs, from, to, mark) {
                Ok(Some(changed)) if block_holds(text_kind(&c.content), &changed.text, &defs) => {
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
    if let Some(armed) = armed.filter(|_| !kept.is_empty()) {
        ctx.session().edit_state().borrow_mut().armed = Some(Armed { at: caret_at, rev: rev.clone(), marks: kept, ..armed });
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

fn unchanged(ctx: &mut Ctx<'_>, c: &mut Caret) -> CmdResult {
    let rev = stage(ctx, &mut c.open, "text")?;
    Ok(json!({ "rev": rev, "changed": false }))
}

/// `text` as it joins a block: a heading is one line.
fn join_text(into: &Content, text: &str) -> String {
    if matches!(into, Content::Text(TextBlock { kind: TextKind::Heading(_), .. })) { text.replace('\n', " ") } else { text.to_string() }
}

fn text_delete(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let backward = p.get("direction").and_then(Value::as_str) == Some("backward");
    let by_word = p.get("unit").and_then(Value::as_str) == Some("word");
    let mut c = caret(ctx, "text.delete")?;
    let page = c.open.page.id;
    let len = c.chars.len();
    let own = collect(&c.chars);
    let range = if c.from != c.to {
        Some((c.from, c.to))
    } else if backward && c.from > 0 {
        Some((if by_word { word_start(&c.chars, c.from) } else { cluster_start(&c.chars, c.from) }, c.from))
    } else if !backward && c.from < len {
        Some((c.from, if by_word { word_end(&c.chars, c.from) } else { cluster_end(&c.chars, c.from) }))
    } else {
        None
    };
    if let Some((a, b)) = range {
        let new_text = collect(&spliced(&c.chars, a, b, &[]));
        c.node()?.set_text(new_text);
        set_selection(ctx, page, c.block, a, a);
        return Ok(json!({ "rev": stage(ctx, &mut c.open, "text")? }));
    }
    if backward {
        // At the start of the block: a heading or list item becomes a paragraph.
        if !matches!(c.content, Content::Text(TextBlock { kind: TextKind::Paragraph, .. })) {
            c.node()?.make_text(TextKind::Paragraph, own);
            set_selection(ctx, page, c.block, 0, 0);
            return Ok(json!({ "rev": stage(ctx, &mut c.open, "text")? }));
        }
        let Some(prev_i) = c.i.checked_sub(1) else { return unchanged(ctx, &mut c) };
        let Some(prev) = c.open.nodes.get_mut(prev_i) else { return unchanged(ctx, &mut c) };
        let Some(prev_text) = prev.text().map(str::to_string) else { return unchanged(ctx, &mut c) };
        if prev_text.is_empty() {
            c.open.nodes.remove(prev_i);
            c.open.removed_at = Some(prev_i);
            return Ok(json!({ "rev": stage(ctx, &mut c.open, "text")? }));
        }
        let merged = format!("{prev_text}{}", join_text(&prev.content, &own));
        let prev_block = prev.id;
        prev.set_text(merged);
        c.open.nodes.remove(c.i);
        c.open.removed_at = Some(c.i);
        let at = count(&prev_text);
        set_selection(ctx, page, prev_block, at, at);
        return Ok(json!({ "rev": stage(ctx, &mut c.open, "text")? }));
    }
    // At the end of the block: the next text block joins this one.
    let next_i = c.i + 1;
    let Some(next) = c.open.node(next_i).and_then(Node::text) else { return unchanged(ctx, &mut c) };
    let merged = format!("{own}{}", join_text(&c.content, next));
    c.node()?.set_text(merged);
    c.open.nodes.remove(next_i);
    c.open.removed_at = Some(next_i);
    set_selection(ctx, page, c.block, len, len);
    Ok(json!({ "rev": stage(ctx, &mut c.open, "text")? }))
}

fn split_block(ctx: &mut Ctx<'_>, _p: &Map<String, Value>) -> CmdResult {
    let mut c = caret(ctx, "text.splitBlock")?;
    let page = c.open.page.id;
    let left = collect(c.chars.get(..c.from).unwrap_or(&[]));
    let right = collect(c.chars.get(c.to..).unwrap_or(&[]));
    let item = match &c.content {
        Content::Item(i) => Some(i.clone()),
        _ => None,
    };
    // Enter in an empty item: one level out; at the top level the list ends with a paragraph.
    if let Some(empty) = item.as_ref().filter(|i| i.text.is_empty()) {
        if empty.depth > 0 {
            shift(&mut c.open, c.i, false);
        } else {
            c.node()?.make_text(TextKind::Paragraph, String::new());
        }
        set_selection(ctx, page, c.block, 0, 0);
        let rev = stage(ctx, &mut c.open, "text")?;
        return Ok(json!({ "block": c.block.to_string(), "rev": rev }));
    }
    let id = ctx.new_id()?;
    let from = item.as_ref().and_then(|_| c.open.node(c.i)?.from);
    let (at, content) = match item {
        Some(item) => {
            let fresh = |depth, text| {
                let kind = if matches!(item.kind, ListKind::Todo(_)) { ListKind::Todo(false) } else { item.kind };
                Content::Item(ListItem { depth, kind, text })
            };
            if c.from == 0 && c.to == 0 {
                // At the start: an empty item goes before; the item and its caret stay.
                (c.i, fresh(item.depth, String::new()))
            } else {
                // With children, the new item is the first of them, so they stay together.
                let parent = c.open.subtree_end(c.i) > c.i + 1 && item.depth + 1 < MAX_LIST_DEPTH;
                c.node()?.set_text(left);
                set_selection(ctx, page, id, 0, 0);
                (c.i + 1, fresh(item.depth + u8::from(parent), right))
            }
        }
        None => {
            c.node()?.set_text(left);
            set_selection(ctx, page, id, 0, 0);
            (c.i + 1, Content::Text(TextBlock { kind: TextKind::Paragraph, text: right }))
        }
    };
    c.open.nodes.insert(at, Node { id, from, origin: None, content });
    let rev = stage(ctx, &mut c.open, "text")?;
    Ok(json!({ "block": id.to_string(), "rev": rev }))
}

// ---- inline marks and links (US-L1-14) ----

fn not_held() -> CmdError {
    invalid("block", "Markdown cannot hold this here; nothing was changed").with_detail("reason", "unrepresentable")
}

/// Writes an inline change of the caret's block; `None`: there was nothing to change.
fn apply_inline(ctx: &mut Ctx<'_>, mut c: Caret, defs: &str, change: Option<Changed>) -> CmdResult {
    let Some(change) = change else { return unchanged(ctx, &mut c) };
    let page = c.open.page.id;
    if change.text == collect(&c.chars) {
        return unchanged(ctx, &mut c);
    }
    // The block writer must not turn a link or an image of the text into literal text.
    if !block_holds(text_kind(&c.content), &change.text, defs) {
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
        let typed = collect(&spliced(&c.chars, c.from, c.from, &['x']));
        marks.push((name, !has_mark(&typed, &definitions(c), c.from, c.from + 1, mark)));
    } else {
        marks.retain(|(n, _)| *n != name);
    }
    if !marks.is_empty() {
        state.armed = Some(Armed { page, block: c.block, at: c.from, rev: rev.clone(), actor: ctx.actor().clone(), marks });
    }
    json!({ "rev": rev, "armed": armed })
}

fn text_toggle_mark(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let name = p.get("mark").and_then(Value::as_str).unwrap_or("");
    let (Some(name), Some(mark)) = (["bold", "italic", "strike", "code"].into_iter().find(|n| *n == name), mark_named(name)) else {
        return Err(invalid("mark", "bold, italic, strike or code"));
    };
    let c = caret(ctx, "text.toggleMark")?;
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

pub(crate) fn specs() -> [CommandSpec; 14] {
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
        spec("block.turnInto", "Turn block into", "Block › Turn into", Some("Mod+/"), &TURN_FIELDS, true, enabled, turn_into),
        spec("block.delete", "Delete block", "Block › Delete", None, &BLOCK_FIELDS, true, enabled, delete),
        spec("block.indent", "Indent block", "Block › Indent", Some("Tab"), &BLOCK_FIELDS, true, enabled, indent),
        spec("block.outdent", "Outdent block", "Block › Outdent", Some("Shift+Tab"), &BLOCK_FIELDS, true, enabled, outdent),
        spec("block.setChecked", "Tick to-do", "Block › Tick to-do", Some("Mod+Enter"), &CHECK_FIELDS, true, enabled, set_checked),
        spec("select.set", "Set selection", "Edit › Select", None, &SELECT_FIELDS, false, enabled, select_set),
        spec("text.insert", "Insert text", "Edit › Insert text", None, &INSERT_TEXT_FIELDS, true, caret_enabled, text_insert),
        spec("text.delete", "Delete text", "Edit › Delete text", None, &DELETE_TEXT_FIELDS, true, caret_enabled, text_delete),
        spec("text.splitBlock", "Split block", "Edit › Split block", Some("Enter"), &[], true, caret_enabled, split_block),
        spec("text.toggleMark", "Toggle mark", "Format › Mark", None, &TOGGLE_MARK_FIELDS, true, caret_enabled, text_toggle_mark),
        spec("text.setLink", "Set link", "Format › Link", Some("Mod+K"), &SET_LINK_FIELDS, true, caret_enabled, text_set_link),
    ]
}
