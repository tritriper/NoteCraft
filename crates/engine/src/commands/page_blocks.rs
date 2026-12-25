//! The blocks of a page as the block commands see them (US-L1-03, 04 and 05): reading a file into
//! a flat list of blocks, each with its depth, and writing it back over its own source.
//!
//! A container (quote, callout, toggle) holds Markdown of its own: it is read as a document of its
//! own and written by the same rules as the page, so unchanged blocks inside it keep their bytes.
//! Containers nest at most [`DEPTH_MAX`] deep; anything deeper stays a raw block, which also bounds
//! the recursion of reading and writing.

use notecraft_md::{
    BlockKind, Code, Document, ListItem, ListKind, MAX_LIST_DEPTH, Media, Origin, Slot, Table, TextBlock, TextError, TextKind, Wrap, read_code,
    read_container, read_media, read_table, render_text, rewrite_list, same_reading, write_code, write_container, write_media, write_table,
};
use notecraft_model::{Id, emoji};
use serde_json::{Map, Value};
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;

use super::block::text_error;
use super::page::{invalid, required_id};
use crate::error::{CmdError, ErrorCode};
use crate::pages::{IdRef, Page};

/// The most levels of blocks under blocks that are read and written (file-format §10).
pub(super) const DEPTH_MAX: u8 = MAX_LIST_DEPTH;

/// What a block of the page holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Content {
    /// A paragraph or heading.
    Text(TextBlock),
    /// One item of a list.
    Item {
        kind: ListKind,
        text: String,
    },
    /// A quote, callout or toggle; `text` is its first paragraph, or the title of a toggle.
    Box {
        wrap: Wrap,
        text: String,
    },
    Code(Code),
    Table(Table),
    Divider,
    /// An image or a file alone in its paragraph.
    Media(Media),
    /// Kept as written; the text without its final line ending.
    Raw(String),
}

impl Content {
    pub(super) fn paragraph(text: String) -> Content {
        Content::Text(TextBlock { kind: TextKind::Paragraph, text })
    }

    pub(super) fn is_paragraph(&self) -> bool {
        matches!(self, Content::Text(TextBlock { kind: TextKind::Paragraph, .. }))
    }

    /// Whether it is written as a paragraph is.
    pub(super) fn reads_as_paragraph(&self) -> bool {
        self.is_paragraph() || matches!(self, Content::Media(_))
    }

    pub(super) fn is_item(&self) -> bool {
        matches!(self, Content::Item { .. })
    }

    /// Whether a block can stand under this one in Markdown.
    pub(super) fn holds(&self, child: &Content) -> bool {
        match self {
            Content::Box { .. } => true,
            Content::Item { .. } => !matches!(child, Content::Text(TextBlock { kind: TextKind::Heading(_), .. })),
            _ => false,
        }
    }
}

/// Where a block was read: the block `pos` of the document of `scope` (the page, or the inside of
/// the container with that key), and for a list its item.
#[derive(Debug, Clone, Copy)]
pub(super) struct At {
    pub scope: Option<usize>,
    pub pos: usize,
    pub item: Option<usize>,
}

/// One block of the page as the commands see it.
#[derive(Debug, Clone)]
pub(super) struct Node {
    pub id: Id,
    /// Names the inside of this block for the blocks read from it.
    pub key: usize,
    /// How many blocks it is nested under.
    pub depth: u8,
    pub content: Content,
    /// Where it was read, while it can still be written from there. For a new list item, the list
    /// it was made in.
    pub at: Option<At>,
    /// Its own source as read (not for list items): what it is written over.
    pub old: Option<String>,
    /// The cell of a table that the text commands act on: its row and column.
    pub cell: Option<(usize, usize)>,
    /// The block as it was read, to tell whether anything in it changed.
    read: Option<Box<Read>>,
}

/// A block as it was read.
#[derive(Debug, Clone)]
struct Read {
    /// Its place among the blocks of the page.
    seq: usize,
    depth: u8,
    content: Content,
    /// How many blocks it was, those under it included.
    size: usize,
}

/// Whether `node` and the blocks under it are just as they were read: its source then stays.
fn unchanged(node: &Node, under: &[Node]) -> bool {
    let Some(read) = &node.read else { return false };
    read.size == under.len() + 1
        && node.content == read.content
        && under.iter().enumerate().all(|(i, n)| {
            n.read.as_ref().is_some_and(|r| {
                r.seq == read.seq + 1 + i && n.content == r.content && n.depth.checked_sub(node.depth) == r.depth.checked_sub(read.depth)
            })
        })
}

impl Node {
    pub(super) fn new(id: Id, depth: u8, content: Content) -> Node {
        Node { id, key: usize::MAX, depth, content, at: None, old: None, cell: None, read: None }
    }

    pub(super) fn text(&self) -> Option<&str> {
        match &self.content {
            Content::Text(t) => Some(&t.text),
            Content::Item { text, .. } | Content::Box { text, .. } => Some(text),
            Content::Code(c) => Some(&c.code),
            Content::Table(_) | Content::Divider | Content::Media(_) | Content::Raw(_) => None,
        }
    }

    /// The text the text commands act on: the block's, or that of the table cell chosen.
    pub(super) fn words(&self) -> Option<String> {
        match &self.content {
            Content::Table(table) => self.cell.and_then(|(r, c)| table.cell(r, c)),
            _ => self.text().map(str::to_string),
        }
    }

    pub(super) fn set_text(&mut self, new: String) {
        match &mut self.content {
            Content::Text(t) => t.text = new,
            Content::Item { text, .. } => *text = new,
            Content::Box { wrap, text } => {
                if let Wrap::Toggle { title } = wrap {
                    title.clone_from(&new);
                }
                *text = new;
            }
            Content::Code(c) => c.code = new,
            Content::Table(table) => {
                if let Some((r, c)) = self.cell {
                    table.set_cell(r, c, &new);
                }
            }
            Content::Divider | Content::Media(_) | Content::Raw(_) => {}
        }
    }

    /// The block becomes `content`. A list item and another block are not written from the same
    /// place.
    pub(super) fn make(&mut self, content: Content) {
        if self.content.is_item() != content.is_item() {
            self.at = None;
            self.old = None;
        }
        // Blocks are never taken for what they were.
        if matches!(content, Content::Box { .. }) && !matches!(self.content, Content::Box { .. }) {
            self.old = None;
        }
        self.content = content;
    }
}

/// The blocks of `doc` from position `from`, appended to `out`. `keys` numbers the containers.
fn read_blocks(doc: &Document, from: usize, scope: Option<usize>, depth: u8, keys: &mut usize, out: &mut Vec<Node>) {
    for pos in from..doc.len() {
        if let Some(items) = doc.list_items(pos) {
            for (n, item) in items.into_iter().enumerate() {
                let at = Some(At { scope, pos, item: Some(n) });
                let under = depth.saturating_add(item.depth);
                if item.kind == ListKind::Block {
                    // One block under an item, with the source that stands for it.
                    let inner = Document::parse_fragment(&item.text);
                    let start = out.len();
                    read_blocks(&inner, 0, None, under, keys, out);
                    if let Some(node) = out.get_mut(start) {
                        node.at = at;
                        node.old = Some(item.text);
                    }
                } else {
                    let content = Content::Item { kind: item.kind, text: item.text };
                    out.push(Node { at, ..Node::new(Id::from_bytes([0; 16]), under, content) });
                }
            }
            continue;
        }
        read_block(doc, pos, scope, depth, keys, out);
    }
}

/// The block `pos` of `doc` (not a list) and what it holds.
fn read_block(doc: &Document, pos: usize, scope: Option<usize>, depth: u8, keys: &mut usize, out: &mut Vec<Node>) {
    let source = doc.block_text(pos).unwrap_or("");
    let at = Some(At { scope, pos, item: None });
    let key = *keys;
    *keys += 1;
    let blank = Node::new(Id::from_bytes([0; 16]), depth, Content::Divider);
    let mut node = Node { key, at, old: Some(source.to_string()), ..blank };
    let raw = || Content::Raw(source.trim_end_matches(['\r', '\n']).to_string());
    if let Some(media) = (doc.kind(pos) == Some(BlockKind::Paragraph)).then(|| read_media(source)).flatten() {
        node.content = Content::Media(media);
    } else if let Some(text) = doc.text_block(pos) {
        node.content = Content::Text(text);
    } else if doc.kind(pos) == Some(BlockKind::Divider) {
        node.content = Content::Divider;
    } else if let Some(table) = (doc.kind(pos) == Some(BlockKind::Table)).then(|| read_table(source)).flatten() {
        node.content = Content::Table(table);
    } else if let Some(code) = (doc.kind(pos) == Some(BlockKind::Code)).then(|| read_code(source)).flatten() {
        node.content = Content::Code(code);
    } else if let Some(c) = matches!(doc.kind(pos), Some(BlockKind::Quote | BlockKind::Callout | BlockKind::Toggle))
        .then(|| read_container(source.trim_end_matches(['\r', '\n'])))
        .flatten()
        .filter(|_| depth < DEPTH_MAX - 1)
    {
        let inner = Document::parse_fragment(&c.inner);
        let title = match &c.wrap {
            Wrap::Toggle { title } => Some(title.clone()),
            _ => None,
        };
        let lead = if title.is_some() { None } else { inner.text_block(0).filter(|t| t.kind == TextKind::Paragraph) };
        let first = usize::from(lead.is_some());
        let text = title.or_else(|| lead.map(|t| t.text)).unwrap_or_default();
        node.content = Content::Box { wrap: c.wrap, text };
        out.push(node);
        read_blocks(&inner, first, Some(key), depth + 1, keys, out);
        return;
    } else {
        node.content = raw();
    }
    out.push(node);
}

/// The blocks of a page after its front matter.
pub(super) fn contents(doc: &Document) -> Vec<Node> {
    let off = usize::from(doc.kind(0) == Some(BlockKind::FrontMatter));
    let mut out = Vec::new();
    read_blocks(doc, off, None, 0, &mut 0, &mut out);
    // From the last block to the first, so that the size of what is under each is known.
    let mut open: Vec<(u8, usize)> = Vec::new();
    for (seq, node) in out.iter_mut().enumerate().rev() {
        let mut size = 1;
        while let Some(&(_, under)) = open.last().filter(|o| o.0 > node.depth) {
            size += under;
            open.pop();
        }
        open.push((node.depth, size));
        node.read = Some(Box::new(Read { seq, depth: node.depth, content: node.content.clone(), size }));
    }
    out
}

/// Consecutive items written as one list of the document, with the blocks under them.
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

/// The position after block `i` and everything nested under it.
pub(super) fn subtree_end(nodes: &[Node], i: usize) -> usize {
    let Some(depth) = nodes.get(i).map(|n| n.depth) else { return i + 1 };
    i + 1 + nodes.iter().skip(i + 1).take_while(|n| n.depth > depth).count()
}

/// The kind of document block `content` is written as.
fn block_kind(content: &Content) -> BlockKind {
    match content {
        Content::Text(TextBlock { kind: TextKind::Paragraph, .. }) | Content::Media(_) => BlockKind::Paragraph,
        Content::Text(_) => BlockKind::Heading,
        Content::Item { .. } => BlockKind::List,
        Content::Box { wrap: Wrap::Quote, .. } => BlockKind::Quote,
        Content::Box { wrap: Wrap::Callout { .. }, .. } => BlockKind::Callout,
        Content::Box { wrap: Wrap::Toggle { .. }, .. } => BlockKind::Toggle,
        Content::Code(_) => BlockKind::Code,
        Content::Table(_) => BlockKind::Table,
        Content::Divider => BlockKind::Divider,
        Content::Raw(text) => Document::parse_fragment(text).kind(0).unwrap_or(BlockKind::Other),
    }
}

/// The emoji that starts `text`, followed by a space, and what follows: a callout's emoji
/// (file-format §4.5).
pub(super) fn opening_emoji(text: &str) -> Option<(&str, &str)> {
    let end = text.find(' ').unwrap_or(text.len());
    let (head, rest) = (text.get(..end)?, text.get(end..)?);
    emoji::is_single_emoji(head).then(|| (head, rest.strip_prefix(' ').unwrap_or(rest)))
}

/// How blocks are written.
struct Writing<'a> {
    /// A blank line around every changed block.
    apart: bool,
    /// The parameter to blame.
    field: &'a str,
}

/// The source of `node` (not a list item) holding `under`, over its own source where that reads as
/// the same.
fn block_source(node: &Node, under: &[Node], how: &Writing) -> Result<(BlockKind, String), CmdError> {
    let field = how.field;
    let old = node.old.as_deref().map(|o| o.trim_end_matches(['\r', '\n']));
    let fail = |e| text_error(e, field);
    // What did not change is not written again.
    if let Some(o) = old.filter(|_| !node.content.is_item() && unchanged(node, under)) {
        return Ok((block_kind(&node.content), o.to_string()));
    }
    Ok(match &node.content {
        Content::Text(block) => {
            let kind = match block.kind {
                TextKind::Paragraph => BlockKind::Paragraph,
                TextKind::Heading(_) => BlockKind::Heading,
            };
            let kept = old.filter(|o| Document::parse_fragment(o).text_block(0).as_ref() == Some(block));
            let source = match kept {
                Some(o) => o.to_string(),
                None => render_text(block.kind, &block.text).map_err(fail)?.0,
            };
            (kind, source)
        }
        Content::Item { .. } => return Err(fail(TextError::Unrepresentable)),
        Content::Table(table) => (BlockKind::Table, write_table(table).map_err(fail)?),
        Content::Media(media) => (BlockKind::Paragraph, write_media(media).map_err(fail)?),
        Content::Divider => {
            (BlockKind::Divider, old.filter(|o| Document::parse_fragment(o).kind(0) == Some(BlockKind::Divider)).unwrap_or("---").to_string())
        }
        Content::Raw(text) => {
            let kind = Document::parse_fragment(text).kind(0).unwrap_or(BlockKind::Other);
            (kind, old.unwrap_or(text).to_string())
        }
        Content::Code(code) => {
            let kept = old.filter(|o| read_code(o).as_ref() == Some(code));
            let source = match kept {
                Some(o) => o.to_string(),
                None => write_code(code, old).map_err(fail)?,
            };
            (BlockKind::Code, source)
        }
        Content::Box { wrap, text } => {
            let kind = block_kind(&node.content);
            let was = old.and_then(read_container);
            let inner_doc = Document::parse_fragment(was.as_ref().map_or("", |c| c.inner.as_str()));
            let mut blocks: Vec<Node> = Vec::with_capacity(under.len() + 1);
            if !matches!(wrap, Wrap::Toggle { .. }) {
                let lead = was.as_ref().filter(|c| !matches!(c.wrap, Wrap::Toggle { .. })).and_then(|_| inner_doc.text_block(0));
                let lead = lead.filter(|t| t.kind == TextKind::Paragraph);
                let empty_lead = lead.as_ref().is_some_and(|t| t.text.is_empty());
                // Without a text of its own, a paragraph under it would be taken for one.
                if !text.is_empty() || empty_lead || under.first().is_some_and(|n| n.content.reads_as_paragraph()) {
                    let mut own = Node::new(node.id, node.depth.saturating_add(1), Content::paragraph(text.clone()));
                    // Only a text of the container as read is where it was read.
                    if lead.is_some() {
                        own.at = Some(At { scope: Some(node.key), pos: 0, item: None });
                        own.old = inner_doc.block_text(0).map(str::to_string);
                    }
                    blocks.push(own);
                }
            }
            blocks.extend_from_slice(under);
            let inner = write_blocks(&inner_doc, &blocks, node.depth.saturating_add(1), Some(node.key), None, how)?;
            let source = write_container(wrap, &inner, old).map_err(fail)?;
            (kind, source)
        }
    })
}

/// `doc` holding `nodes` (the blocks at `base` and under them), read in `scope`. Unchanged blocks
/// keep their bytes; a changed list is written over its own source.
fn write_blocks(
    doc: &Document,
    nodes: &[Node],
    base: u8,
    scope: Option<usize>,
    list_doc: Option<&Document>,
    how: &Writing,
) -> Result<String, CmdError> {
    let field = how.field;
    let mut doc = doc.clone();
    if how.apart {
        doc.keep_apart();
    }
    // Lists are compared and merged as they were before any block was given another form.
    let as_read = list_doc.unwrap_or(&doc).clone();
    let original: HashMap<usize, Vec<ListItem>> = (0..doc.len()).filter_map(|p| Some((p, doc.list_items(p)?))).collect();
    let here = |n: &Node| n.at.filter(|a| a.scope == scope);
    let mut pieces: Vec<Piece> = Vec::with_capacity(nodes.len() + 1);
    if scope.is_none() && doc.kind(0) == Some(BlockKind::FrontMatter) {
        pieces.push(Piece::Slot(Slot::Keep(0)));
    }
    let mut i = 0;
    while let Some(node) = nodes.get(i) {
        let end = subtree_end(nodes, i);
        let under = nodes.get(i + 1..end).unwrap_or(&[]);
        match &node.content {
            Content::Item { kind, text } => {
                let numbered = *kind == ListKind::Numbered;
                let from = here(node).map(|a| a.pos);
                let item = (ListItem { depth: 0, kind: *kind, text: text.clone() }, here(node).and_then(|a| Some((a.pos, a.item?))));
                let mut entries = vec![item];
                list_entries(&mut entries, under, base, scope, how)?;
                match pieces.last_mut() {
                    Some(Piece::List(c)) if c.numbered == numbered && (from.is_none() || c.origin.is_none() || from == c.origin) => {
                        c.origin = c.origin.or(from);
                        c.last = from.or(c.last);
                        c.items.extend(entries);
                    }
                    _ => pieces.push(Piece::List(Chunk { origin: from, last: from, numbered, items: entries })),
                }
            }
            _ => {
                let at = here(node).filter(|a| a.item.is_none()).map(|a| a.pos);
                let (kind, source) = block_source(node, under, how)?;
                let same = at.filter(|p| doc.block_text(*p).is_some_and(|t| t.trim_end_matches(['\r', '\n']) == source));
                pieces.push(Piece::Slot(match same {
                    Some(p) => Slot::Keep(p),
                    None => Slot::Write { from: at, kind, source },
                }));
            }
        }
        i = end;
    }
    // Whether the chunk is one list as read, so its bytes stay.
    let unchanged = |c: &Chunk| {
        let Some((p, items)) = c.origin.and_then(|p| Some((p, original.get(&p)?))) else { return false };
        items.len() == c.items.len() && c.items.iter().zip(items).enumerate().all(|(i, (x, was))| x.0 == *was && x.1 == Some((p, i)))
    };
    // Lists that a change brought together and that would read as one (same marker) are written as
    // one, so numbers run on. Lists that were neighbours as read stay apart.
    let join = |a: &Chunk, b: &Chunk| {
        let apart_as_read = a.last.zip(b.origin).is_some_and(|(p, q)| p + 1 == q);
        let symbol = |p: Option<usize>| p.and_then(|p| as_read.list_symbol(p));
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
                    let source = list_source(&doc, &c).map_err(|e| text_error(e, field))?;
                    Slot::Write { from: c.origin, kind: BlockKind::List, source }
                }
            },
        });
    }
    if !doc.arrange(slots) {
        return Err(text_error(TextError::Unrepresentable, field));
    }
    Ok(doc.write())
}

/// The entries of the blocks under an item (`under`): its items, and each other block as its
/// source.
fn list_entries(entries: &mut Vec<(ListItem, Origin)>, under: &[Node], base: u8, scope: Option<usize>, how: &Writing) -> Result<(), CmdError> {
    let mut i = 0;
    while let Some(node) = under.get(i) {
        let origin = node.at.filter(|a| a.scope == scope).and_then(|a| Some((a.pos, a.item?)));
        let depth = node.depth.saturating_sub(base);
        if let Content::Item { kind, text } = &node.content {
            entries.push((ListItem { depth, kind: *kind, text: text.clone() }, origin));
            i += 1;
        } else {
            let end = subtree_end(under, i);
            let (_, source) = block_source(node, under.get(i + 1..end).unwrap_or(&[]), how)?;
            let text = source.replace("\r\n", "\n");
            entries.push((ListItem { depth, kind: ListKind::Block, text: text.trim_end_matches('\n').to_string() }, origin));
            i = end;
        }
    }
    Ok(())
}

fn list_source(doc: &Document, chunk: &Chunk) -> Result<String, TextError> {
    // The lists as read that the items come from, and each item's place in them.
    let mut lists: Vec<usize> = Vec::new();
    let mut seen: HashMap<usize, usize> = HashMap::new();
    let mut items = chunk.items.clone();
    for (_, origin) in &mut items {
        if let Some((pos, _)) = origin {
            let n = *seen.entry(*pos).or_insert_with(|| {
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

/// Blocks as they are compared after a change, each with its depth and the place of its (first)
/// block. Line endings do not count. Link reference definitions that became neighbours read as one
/// block and mean what they did, so a run of them counts as one, however they are indented.
fn compared<'a>(blocks: impl Iterator<Item = &'a Node>) -> Vec<(usize, u8, Content)> {
    let definitions = |raw: &str| raw.starts_with('[') && !raw.starts_with("[^");
    let unix = |s: &mut String| {
        if s.contains('\r') {
            *s = s.replace("\r\n", "\n").replace('\r', "\n");
        }
    };
    let mut out: Vec<(usize, u8, Content)> = Vec::new();
    for (at, node) in blocks.enumerate() {
        let mut block = node.content.clone();
        match &mut block {
            Content::Text(t) => {
                unix(&mut t.text);
                // A text that is an image or a file alone is read back as that.
                if t.kind == TextKind::Paragraph
                    && let Some(media) = read_media(&t.text)
                {
                    block = Content::Media(media);
                }
            }
            Content::Media(_) => {}
            Content::Item { text, .. } | Content::Box { text, .. } => unix(text),
            Content::Code(c) => unix(&mut c.code),
            // A table counts as what its cells say: its lines may be written with other pipes.
            Content::Table(t) => {
                let cells: Vec<_> = (0..t.rows()).map(|r| (0..t.columns()).map(|c| t.cell(r, c)).collect::<Vec<_>>()).collect();
                let align: Vec<_> = (0..t.columns()).map(|c| t.align(c)).collect();
                block = Content::Raw(format!("table {align:?} {cells:?}"));
            }
            Content::Divider => {}
            Content::Raw(raw) => {
                unix(raw);
                // Four columns in, it is code that starts with a bracket.
                if indentation(raw).1 < 4 && definitions(raw.trim_start()) {
                    *raw = raw.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
                    if let Some((_, depth, Content::Raw(before))) = out.last_mut()
                        && *depth == node.depth
                        && definitions(before)
                    {
                        before.push('\n');
                        before.push_str(raw);
                        continue;
                    }
                }
            }
        }
        out.push((at, node.depth, block));
    }
    out
}

/// How many blocks a move may rewrite in their normal form.
const NORMAL_FORMS: usize = 16;

/// How many blocks after a deletion may be rewritten to keep them what they were.
const NEXT_BLOCKS: usize = 4;

/// Gives every block a depth at most one under a block that holds it, keeping who is under whom: a
/// block whose parent is gone, or can no longer hold it, moves out.
pub(super) fn normalize(nodes: &mut [Node]) {
    // The open ancestors: depth as it was, place in `nodes`, depth now.
    let mut above: Vec<(u8, usize, u8)> = Vec::new();
    for i in 0..nodes.len() {
        let Some(old) = nodes.get(i).map(|n| n.depth) else { break };
        while above.last().is_some_and(|a| a.0 >= old) {
            above.pop();
        }
        while let Some(&(_, p, _)) = above.last() {
            if nodes.get(p).zip(nodes.get(i)).is_some_and(|(p, n)| p.content.holds(&n.content)) {
                break;
            }
            above.pop();
        }
        let depth = above.last().map_or(0, |a| a.2.saturating_add(1));
        if let Some(node) = nodes.get_mut(i) {
            node.depth = depth;
        }
        above.push((old, i, depth));
    }
}

/// A page's file read for block commands: the text, the parsed document and its blocks.
pub(super) struct Open {
    pub page: Page,
    pub text: String,
    pub doc: Document,
    pub nodes: Vec<Node>,
    /// Where the command took blocks away: the place of the first block after the gap, which may
    /// have to change its form.
    pub removed_at: Option<usize>,
    /// The blocks as read that are written without their indentation (see [`normal_form`]), with
    /// that source.
    plain: HashMap<usize, String>,
    /// The blocks `block.move` moves, with what they hold; empty for other commands.
    pub moved: Vec<Id>,
    /// The quotes and callouts that may not get a paragraph as their first block, as they stood
    /// before a move (see [`Open::without_room`]).
    pub closed_to_paragraphs: Vec<Id>,
    /// Where the last writing that was refused first read back differently.
    stuck: Cell<Option<usize>>,
}

impl Open {
    pub(super) fn new(page: Page, text: String, doc: Document, nodes: Vec<Node>) -> Open {
        Open {
            page,
            text,
            doc,
            nodes,
            removed_at: None,
            plain: HashMap::new(),
            moved: Vec::new(),
            closed_to_paragraphs: Vec::new(),
            stuck: Cell::new(None),
        }
    }

    pub(super) fn node(&self, i: usize) -> Option<&Node> {
        self.nodes.get(i)
    }

    pub(super) fn find(&self, p: &Map<String, Value>, field: &str) -> Result<usize, CmdError> {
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

    /// For each block, whether it starts inside `range` of the file as it was read; a block under
    /// another (or in a list) counts with the top block it stands in.
    pub fn inside(&self, range: &Range<usize>) -> Vec<bool> {
        // One pass: the top block of a block is the last one seen.
        let mut top = false;
        self.nodes
            .iter()
            .map(|n| {
                if let Some(a) = n.at.filter(|a| a.scope.is_none()) {
                    top = self.doc.blocks().get(a.pos).is_some_and(|b| range.contains(&b.span.start));
                }
                n.at.is_some() && top
            })
            .collect()
    }

    /// How many blocks of the page as read start inside `range` of the file.
    pub fn count_in(&self, range: &Range<usize>) -> usize {
        self.inside(range).into_iter().filter(|i| *i).count()
    }

    pub(super) fn subtree_end(&self, i: usize) -> usize {
        subtree_end(&self.nodes, i)
    }

    /// The block `i` is under.
    pub(super) fn parent(&self, i: usize) -> Option<usize> {
        let depth = self.node(i)?.depth;
        (0..i).rev().find(|p| self.node(*p).is_some_and(|n| n.depth < depth))
    }

    /// The block before `i` at its depth under the same parent.
    pub(super) fn previous_sibling(&self, i: usize) -> Option<usize> {
        let depth = self.node(i)?.depth;
        (0..i).rev().find(|p| self.node(*p).is_some_and(|n| n.depth <= depth)).filter(|p| self.node(*p).is_some_and(|n| n.depth == depth))
    }

    /// The depth of the outermost list item of those `i` is nested under: where its list stands.
    pub(super) fn list_base(&self, i: usize) -> u8 {
        let mut at = i;
        while let Some(p) = self.parent(at).filter(|p| self.node(*p).is_some_and(|n| n.content.is_item())) {
            at = p;
        }
        self.node(at).map_or(0, |n| n.depth)
    }

    /// The file body with the blocks as they are now. Unchanged blocks keep their bytes.
    pub(super) fn render(&self, field: &str) -> Result<String, CmdError> {
        // Where a changed block would run into its neighbour, a blank line parts them.
        self.render_as(field, false).or_else(|refused| self.render_as(field, true).map_err(|_| refused))
    }

    fn render_as(&self, field: &str, apart: bool) -> Result<String, CmdError> {
        self.stuck.set(None);
        let how = Writing { apart, field };
        let body = write_blocks(&self.plain_doc(), &self.nodes, 0, None, Some(&self.doc), &how)?;
        // What stands next to a block can change what it is: read the result back.
        if body != self.text {
            let reread = contents(&Document::parse(&body));
            let read = compared(reread.iter());
            let want = compared(self.nodes.iter());
            let same = |a: &(usize, u8, Content), b: &(usize, u8, Content)| a.1 == b.1 && a.2 == b.2;
            if read.len() != want.len() || !read.iter().zip(&want).all(|(a, b)| same(a, b)) {
                let n = read.iter().zip(&want).take_while(|(a, b)| same(a, b)).count();
                let at = want.get(n).map_or(self.nodes.len(), |w| w.0);
                self.stuck.set(Some(at));
                return Err(invalid(field, &self.in_the_way(at)).with_detail("reason", "unrepresentable"));
            }
        }
        Ok(body)
    }

    /// The file body after a move. A block that would read differently, moved or not and however
    /// far from where the move was made, is written in its normal form (SPEC §5.1.7); the move is
    /// refused when it has none. No other block is given another form.
    pub(super) fn render_moved(&mut self, field: &str) -> Result<String, CmdError> {
        let refused = match self.render(field) {
            Ok(body) => return Ok(body),
            Err(refused) => refused,
        };
        let Some(first) = self.stuck.get() else { return Err(refused) };
        let mut at = first;
        'forms: for _ in 0..NORMAL_FORMS {
            // The block that reads differently, else the one it now runs into.
            for i in [Some(at), at.checked_add(1), at.checked_sub(1)].into_iter().flatten() {
                let Some(before) = self.give_normal_form(i) else { continue };
                match self.render(field) {
                    Ok(body) => return Ok(body),
                    Err(_) => {
                        if let Some(further) = self.stuck.get().filter(|s| *s > at) {
                            at = further;
                            continue 'forms;
                        }
                        if let Some(node) = self.nodes.get_mut(i) {
                            *node = before;
                        }
                    }
                }
            }
            break;
        }
        let neighbour = self.neighbour_at(first);
        let what = neighbour.map_or_else(|| "the text".to_string(), Self::named);
        let message = format!("this cannot be done here: {what} would then be read differently; nothing was changed");
        let refused = invalid(field, &message).with_detail("reason", "unrepresentable");
        Err(match neighbour {
            Some(node) => refused.with_detail("block", node.id.to_string()),
            None => refused,
        })
    }

    /// Writes block `i` in its normal form, when it has one; returns the block as it was.
    fn give_normal_form(&mut self, i: usize) -> Option<Node> {
        let node = self.nodes.get_mut(i).filter(|n| !n.content.is_item())?;
        let source = normal_form(block_kind(&node.content), node.old.as_deref()?)?;
        let read = Document::parse_fragment(&source);
        let before = node.clone();
        // Tab-indented code is read as a block kept as written; fenced, it is code.
        let fenced = matches!(node.content, Content::Raw(_)).then(|| read_code(&source)).flatten();
        if let Some(code) = fenced {
            node.content = Content::Code(code);
        }
        match &mut node.content {
            Content::Raw(raw) => *raw = source.trim_end_matches(['\r', '\n']).to_string(),
            Content::Text(block) => *block = read.text_block(0)?,
            Content::Code(code) => *code = read_code(&source)?,
            Content::Table(table) => *table = read_table(&source)?,
            Content::Media(media) => *media = read_media(&source)?,
            Content::Item { .. } | Content::Box { .. } | Content::Divider => {}
        }
        node.old = Some(source);
        node.read = None;
        Some(before)
    }

    /// The block at or next to `at` that did not move.
    fn neighbour_at(&self, at: usize) -> Option<&Node> {
        let near = [Some(at), at.checked_sub(1), at.checked_add(1)];
        near.into_iter().flatten().filter_map(|i| self.node(i)).find(|n| !self.moved.contains(&n.id))
    }

    /// The quotes and callouts that have no text of their own, and hold blocks of which the first
    /// is not a paragraph: a paragraph put before them would be read as that text. An empty one is
    /// not among them: it takes a paragraph as Tab gives it one.
    pub(super) fn without_room(&self) -> Vec<Id> {
        let textless = |(i, n): (usize, &Node)| {
            let Content::Box { wrap: Wrap::Quote | Wrap::Callout { .. }, text } = &n.content else { return None };
            let first = self.node(i + 1).filter(|c| c.depth > n.depth)?;
            // A placeholder that is written already makes room.
            let held = n.old.as_deref().and_then(|o| read_container(o.trim_end_matches(['\r', '\n'])));
            let placeholder = held.is_some_and(|c| Document::parse_fragment(&c.inner).text_block(0).is_some_and(|t| t.text.is_empty()));
            (text.is_empty() && !placeholder && !first.content.reads_as_paragraph()).then_some(n.id)
        };
        self.nodes.iter().enumerate().filter_map(textless).collect()
    }

    /// Whether one of [`Open::closed_to_paragraphs`] now starts with a paragraph.
    pub(super) fn needs_placeholder(&self) -> bool {
        self.nodes.windows(2).any(|w| match w {
            [holder, first] => first.depth > holder.depth && first.content.reads_as_paragraph() && self.closed_to_paragraphs.contains(&holder.id),
            _ => false,
        })
    }

    /// What to call `node` in a message: its type and id. Its text is page content, which a
    /// message must not carry (SPEC §10.2).
    fn named(node: &Node) -> String {
        let fenced = node.old.as_deref().is_some_and(|o| o.trim_start().starts_with(['`', '~']));
        let what = match &node.content {
            Content::Code(_) if fenced => "the code block",
            Content::Code(_) => "the indented code",
            Content::Raw(_) => "the block kept as written",
            Content::Item { .. } => "the list item",
            Content::Text(t) if t.kind == TextKind::Paragraph => "the paragraph",
            Content::Text(_) => "the heading",
            Content::Table(_) => "the table",
            Content::Box { .. } => "the quote, callout or toggle",
            Content::Divider => "the divider",
            Content::Media(m) if m.image => "the image",
            Content::Media(_) => "the file",
        };
        format!("{what} (block {})", node.id)
    }

    /// The ids of the blocks as they are read back from `text`. Link reference definitions that
    /// became neighbours read as one block, which keeps the id of the one that moved, else of the
    /// first.
    pub(super) fn lasting_ids(&self, text: &str) -> Vec<Id> {
        let all: Vec<Id> = self.nodes.iter().map(|n| n.id).collect();
        let runs = compared(self.nodes.iter());
        if runs.len() == all.len() || contents(&Document::parse(text)).len() != runs.len() {
            return all;
        }
        let ends = runs.iter().skip(1).map(|r| r.0).chain(std::iter::once(all.len()));
        runs.iter()
            .zip(ends)
            .filter_map(|(run, end)| {
                let held = all.get(run.0..end)?;
                held.iter().find(|id| self.moved.contains(id)).or_else(|| held.first()).copied()
            })
            .collect()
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
    pub(super) fn write_next_plain(&mut self) -> bool {
        let Some(removed) = self.removed_at else { return false };
        let top = |n: &Node| n.at.filter(|a| a.scope.is_none()).map(|a| a.pos);
        // A list that goes on around the gap is not the next block.
        let before = removed.checked_sub(1).and_then(|i| self.node(i)).and_then(top);
        let mut next: Vec<usize> = Vec::new();
        for p in self.nodes.iter().skip(removed).filter_map(top) {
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
        let text = doc.block_text(p).unwrap_or("").to_string();
        for node in self.nodes.iter_mut().filter(|n| top(n) == Some(p) && !n.content.is_item()) {
            node.old = Some(text.clone());
            node.read = None;
            match &mut node.content {
                Content::Raw(raw) => *raw = text.trim_end_matches(['\r', '\n']).to_string(),
                Content::Text(block) => {
                    if let Some(read) = doc.text_block(p) {
                        *block = read;
                    }
                }
                Content::Code(code) => {
                    if let Some(read) = read_code(&text) {
                        *code = read;
                    }
                }
                Content::Item { .. } | Content::Box { .. } | Content::Table(_) | Content::Divider | Content::Media(_) => {}
            }
        }
        true
    }

    /// Why the blocks cannot be written, naming the block kept as written near block `at`.
    fn in_the_way(&self, at: usize) -> String {
        let near = (at.saturating_sub(1)..=at + 1).filter_map(|i| self.node(i)).find_map(|n| match &n.content {
            Content::Raw(text) => Some((false, text.as_str())),
            Content::Code(_) => Some((true, n.old.as_deref().unwrap_or(""))),
            _ => None,
        });
        let what = match near {
            Some((true, t)) if !t.starts_with("```") && !t.starts_with("~~~") => "the indented code",
            Some((true, _)) => "the code block",
            Some(_) => "the block kept as written",
            None => "the text",
        };
        format!("this cannot be done here: {what} next to it would then be read differently; nothing was changed. Move or delete that block first")
    }
}
