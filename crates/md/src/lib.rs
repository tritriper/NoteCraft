//! NoteCraft Markdown (layer L2): reads and writes pages as Markdown with a front matter header,
//! so a file edited by hand reads back correctly.
//!
//! A document is its source text plus the top-level blocks found by `pulldown-cmark`, each with
//! the byte span it occupies (ADR 0011). Writing re-emits the source and only replaces blocks that
//! were edited, so an untouched file is byte-identical and an edit changes nothing outside its own
//! block (file-format.md §1: unchanged blocks keep their source text). Paragraphs and headings 1
//! to 3 have a text model (`text` module, US-L1-03), lists an item model (`list` module,
//! US-L1-04); blocks can be inserted, removed and rearranged.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod container;
pub mod frontmatter;
mod headings;
mod html;
mod inline;
pub mod links;
mod list;
mod media;
mod patch;
mod table;
mod text;

pub use container::{CalloutKind, Code, Container, Wrap, read_code, read_container, write_code, write_container};
pub use headings::{Heading, Stretch, code_and_headings, headings, marks};
pub use html::{HTML_MARK, from_html, to_html};
pub use inline::{
    Changed, Definitions, INLINE_MAX, Link, Marks, Piece, Run, Shown, ShownRun, Side, Typed, Unrepresentable, autolinks_in, block_holds, close_signs,
    cuts_a_pair, erase, excerpt, in_code, join, link_at, link_at_in, links_in as inline_links, pieces, reference_definitions, runs, runs_in,
    set_link, set_link_in, shown, split, toggle_mark, toggle_mark_in, type_text, write,
};
pub use list::{ListItem, ListKind, MAX_LIST_DEPTH, render_list};
pub use media::{Media, read_media, write_media};
pub use patch::{Origin, rewrite_list};
pub use table::{Align, MAX_MODEL_CELLS, MAX_TABLE_COLUMNS, MAX_TABLE_ROWS, Table, read_table, write_table};
pub use text::{TextBlock, TextError, TextKind, render_text};

use std::ops::Range;

use pulldown_cmark::{BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag};

/// The longest line that is read as text (file-format §10): a block with a longer one is kept as
/// raw text.
pub const MAX_LINE_BYTES: usize = 1 << 20;

/// What a top-level block is, in the terms of file-format.md §4.5. Anything NoteCraft does not
/// map is `Other` and stays verbatim (a raw block).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockKind {
    /// The YAML header between `---` lines at the top of the file.
    FrontMatter,
    Paragraph,
    /// A heading of level 1 to 3, ATX or setext. Deeper headings are `Other`.
    Heading,
    /// Bulleted, numbered or to-do list, with its nested items.
    List,
    Quote,
    /// A quote opened by `[!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, `[!WARNING]` or `[!CAUTION]`.
    Callout,
    Code,
    Divider,
    Table,
    /// An HTML `<details>` toggle.
    Toggle,
    /// Any other HTML block.
    Html,
    Other,
}

/// A top-level block and where it sits in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub kind: BlockKind,
    /// Byte range in the source; on `char` boundaries, ordered and without overlap.
    pub span: Range<usize>,
}

/// One block of the working sequence: an original block (by index) or a new one, with the
/// replacement text when it was edited.
#[derive(Debug, Clone)]
struct Item {
    orig: Option<usize>,
    kind: BlockKind,
    edit: Option<String>,
}

/// One block of a new working sequence (see [`Document::arrange`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slot {
    /// The block now at this position, as it is.
    Keep(usize),
    /// A block written anew. `from` is the position it takes the place of, whose line ending it
    /// keeps.
    Write { from: Option<usize>, kind: BlockKind, source: String },
}

/// A parsed Markdown file. Positions given to the editing methods index the working sequence (the
/// parsed blocks with the inserts, removals and replacements made since); `blocks()` stays the
/// list as parsed.
#[derive(Debug, Clone)]
pub struct Document {
    source: String,
    blocks: Vec<Block>,
    items: Vec<Item>,
    dirty: bool,
    apart: bool,
    /// The inside of a container: the blank lines at its end stay whatever block ends it.
    fragment: bool,
}

fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_FOOTNOTES | Options::ENABLE_GFM
}

/// Where the front matter at the head of `body` ends; 0 when there is none. Only the head of a file
/// is front matter (file-format §4.0): everything that reads Markdown takes it from here and then
/// parses the rest without metadata blocks, or a later pair of `---` lines (two dividers, one in a
/// quote) would swallow what stands between them.
pub(crate) fn front_end(body: &str) -> usize {
    // The parser's own rule, checked against it in the tests: asked for its first event, it reads the
    // whole page first.
    let mut lines = body.split_inclusive('\n');
    let Some(open) = lines.next().filter(|l| l.strip_prefix("---").is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_whitespace()))) else {
        return 0;
    };
    // Where a closing line ends without its line ending: three marks, then spaces.
    let closes = |line: &str| {
        let rest = line.strip_prefix("---").or_else(|| line.strip_prefix("..."))?;
        let after = rest.trim_start_matches(' ');
        (after.is_empty() || after.starts_with(['\n', '\r'])).then(|| line.len() - after.len())
    };
    let mut at = open.len();
    for (n, line) in lines.enumerate() {
        let closed = closes(line);
        // The first line is neither blank nor the closing one.
        let blank = || line.trim_start_matches([' ', '\t', '\x0b', '\x0c']).starts_with(['\n', '\r']);
        if n == 0 && (closed.is_some() || blank()) {
            return 0;
        }
        if let Some(end) = closed {
            return at + end;
        }
        at += line.len();
    }
    0
}

/// Where the block whose content starts at `start` begins: at the start of its line when only
/// spaces and tabs come before it there, else at `start`. The parser leaves that indentation out of
/// a block's span, but it is the block's own (four spaces make a code block). Never before `floor`.
/// Over 4 columns or more (a tab always gets there) only code takes it: the parser read anything
/// else as a continuation line, and written after other neighbours it would turn into code.
fn with_indent(body: &str, kind: BlockKind, start: usize, floor: usize) -> usize {
    let before = body.get(floor..start).unwrap_or("");
    let kept = before.trim_end_matches([' ', '\t']);
    let indent = before.get(kept.len()..).unwrap_or("");
    let own = kind == BlockKind::Code || (indent.len() < 4 && !indent.contains('\t'));
    if own && (kept.is_empty() || kept.ends_with(['\n', '\r'])) { floor + kept.len() } else { start }
}

/// Where a block ends: after its last line that is not blank. The parser runs a list or a table on
/// over blank lines and into the indentation of the next line, which belongs to the next block.
/// Code and HTML may end with blank lines of their own, so their span stays as reported.
fn own_end(body: &str, kind: BlockKind, span: &Range<usize>) -> usize {
    if matches!(kind, BlockKind::Code | BlockKind::Html | BlockKind::Toggle) {
        return span.end;
    }
    let text = body.get(span.clone()).unwrap_or("");
    let kept = text.trim_end_matches([' ', '\t', '\r', '\n']).len();
    let tail = text.get(kept..).unwrap_or("");
    tail.find(['\n', '\r']).map_or(span.end, |i| {
        let eol = if tail.get(i..).is_some_and(|t| t.starts_with("\r\n")) { 2 } else { 1 };
        span.start + kept + i + eol
    })
}

fn kind_of(tag: &Tag<'_>, text: &str) -> BlockKind {
    match tag {
        // Display math (`$$`) has no mapping: it stays a raw block.
        Tag::Paragraph if text.trim_start().starts_with("$$") => BlockKind::Other,
        Tag::Paragraph => BlockKind::Paragraph,
        // Headings 1 to 3 are mapped (file-format §4.5), ATX or setext; deeper ones stay raw.
        Tag::Heading { level: HeadingLevel::H1 | HeadingLevel::H2 | HeadingLevel::H3, .. } => BlockKind::Heading,
        Tag::Heading { .. } => BlockKind::Other,
        Tag::List(_) => BlockKind::List,
        Tag::BlockQuote(Some(
            BlockQuoteKind::Note | BlockQuoteKind::Tip | BlockQuoteKind::Important | BlockQuoteKind::Warning | BlockQuoteKind::Caution,
        )) => BlockKind::Callout,
        Tag::BlockQuote(None) => BlockKind::Quote,
        Tag::CodeBlock(_) => BlockKind::Code,
        Tag::Table(_) => BlockKind::Table,
        Tag::MetadataBlock(_) => BlockKind::FrontMatter,
        Tag::HtmlBlock if text.trim_start().starts_with("<details") => BlockKind::Toggle,
        Tag::HtmlBlock => BlockKind::Html,
        _ => BlockKind::Other,
    }
}

/// The part of `gap` from its first non-blank line to the end of its last one, as offsets in
/// `gap`; `None` when it is all blank.
fn raw_part(gap: &str) -> Option<Range<usize>> {
    let mut at = 0usize;
    let (mut first, mut last) = (None, 0usize);
    for line in gap.split_inclusive('\n') {
        let end = at + line.len();
        if !line.trim().is_empty() {
            first.get_or_insert(at);
            last = end;
        }
        at = end;
    }
    first.map(|f| f..last)
}

/// A list's span as whole lines: from the start of its first line (its indentation is part of
/// its structure) to the end of its last line that is not blank (blank lines separate blocks).
fn list_span(body: &str, span: Range<usize>, floor: usize) -> Range<usize> {
    let before = body.get(floor..span.start).unwrap_or("");
    let line = before.rfind(['\n', '\r']).map_or(0, |i| i + 1);
    let indented = before.get(line..).is_some_and(|s| !s.is_empty() && s.chars().all(|c| c == ' ' || c == '\t'));
    let start = if indented { floor + line } else { span.start };
    let text = body.get(start..span.end).unwrap_or("");
    let kept = text.trim_end_matches([' ', '\t', '\r', '\n']).len();
    let tail = text.get(kept..).unwrap_or("");
    let end = tail.find(['\n', '\r']).map_or(span.end, |i| {
        let eol = if tail.get(i..).is_some_and(|t| t.starts_with("\r\n")) { 2 } else { 1 };
        start + kept + i + eol
    });
    start..end
}

/// Joins the blocks from a `<details>` with its summary to the matching `</details>` into one
/// toggle block (the parser ends an HTML block at the first blank line). Only the outermost pair
/// of nested ones is joined; a `<details>` written any other way joins nothing.
fn with_toggles(source: &str, parsed: Vec<Block>) -> Vec<Block> {
    // Each open tag: the block that starts a joinable toggle, else none.
    let mut open: Vec<Option<usize>> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (i, block) in parsed.iter().enumerate() {
        if !matches!(block.kind, BlockKind::Html | BlockKind::Toggle) {
            continue;
        }
        let text = source.get(block.span.clone()).unwrap_or("").trim_end();
        let mut lines = text.lines();
        let strict = lines.next() == Some("<details>")
            && lines.next().is_some_and(|l| l.starts_with("<summary>") && l.ends_with("</summary>"))
            && lines.next().is_none();
        if strict {
            open.push(Some(i));
        } else if text == "</details>" {
            if let Some(Some(first)) = open.pop() {
                while pairs.last().is_some_and(|p| p.0 >= first) {
                    pairs.pop();
                }
                pairs.push((first, i));
            }
        } else if !text.starts_with("<!--") {
            let lower = text.to_ascii_lowercase();
            let opens = lower.matches("<details").count();
            let closes = lower.matches("</details").count();
            open.extend(std::iter::repeat_n(None, opens.saturating_sub(closes)));
            open.truncate(open.len().saturating_sub(closes.saturating_sub(opens)));
        }
    }
    if pairs.is_empty() {
        return parsed;
    }
    let mut pairs = pairs.into_iter().peekable();
    let mut out: Vec<Block> = Vec::with_capacity(parsed.len());
    let mut until = None;
    for (i, block) in parsed.into_iter().enumerate() {
        if let Some(last) = until {
            if let Some(joined) = out.last_mut() {
                joined.span.end = block.span.end;
            }
            if i == last {
                until = None;
            }
            continue;
        }
        match pairs.next_if(|p| p.0 == i) {
            Some((_, last)) => {
                until = Some(last);
                out.push(Block { kind: BlockKind::Toggle, span: block.span });
            }
            None => out.push(block),
        }
    }
    out
}

/// Adds a raw `Other` block for every non-blank stretch between (and around) the parsed blocks.
fn with_raw_gaps(source: &str, bom: usize, parsed: Vec<Block>) -> Vec<Block> {
    let mut out = Vec::with_capacity(parsed.len());
    let mut at = bom;
    let end = Block { kind: BlockKind::Other, span: source.len()..source.len() };
    for block in parsed.into_iter().chain(std::iter::once(end)) {
        let gap = source.get(at..block.span.start).unwrap_or("");
        if let Some(part) = raw_part(gap) {
            out.push(Block { kind: BlockKind::Other, span: at + part.start..at + part.end });
        }
        at = block.span.end;
        if block.span.start < source.len() || !block.span.is_empty() {
            out.push(block);
        }
    }
    out
}

/// Whether two stretches of Markdown say the same, apart from how they are laid out: they mean
/// the same to a CommonMark viewer. Indented code reads as fenced code without a language, line
/// endings do not count, and neither does the indentation of HTML lines outside preformatted text.
/// Used to check a source that was given another form.
pub fn same_reading(a: &str, b: &str) -> bool {
    // With a last line break: without one the parser leaves it out of a code block's last line.
    let unix = |s: &str| format!("{}\n", s.replace("\r\n", "\n").replace('\r', "\n").trim_end_matches('\n'));
    let (a, b) = (unix(a), unix(b));
    said(&a) == said(&b)
}

/// Whether the lines of a quote mean inside it what `inner` means on its own.
pub(crate) fn same_inside(quote: &str, inner: &str) -> bool {
    let unix = |s: &str| format!("{}\n", s.replace("\r\n", "\n").trim_end_matches('\n'));
    let (quote, inner) = (unix(quote), unix(inner));
    let (definitions, mut outer) = said(&quote);
    // The quote itself: its start first, its end before the end of the text.
    let end = outer.len().checked_sub(2);
    if !matches!(outer.first(), Some((_, Some(Event::Start(Tag::BlockQuote(_)))))) {
        return false;
    }
    if let Some(end) = end.filter(|e| matches!(outer.get(*e), Some((_, Some(Event::End(_)))))) {
        outer.remove(end);
        outer.remove(0);
    }
    (definitions, outer) == said(&inner)
}

/// What [`same_reading`] compares: the link reference definitions (they have no event), and each
/// event with the text before it, which comes in pieces that depend on the source's form.
fn said(source: &str) -> (Vec<String>, Vec<(String, Option<Event<'_>>)>) {
    let lower = source.to_ascii_lowercase();
    let preformatted = ["<pre", "<textarea", "<script", "<style"].iter().any(|t| lower.contains(t));
    let parser = Parser::new_ext(source, options());
    let mut definitions: Vec<String> =
        parser.reference_definitions().iter().map(|(name, d)| format!("{name:?} {:?} {:?}", d.dest.as_ref(), d.title.as_deref())).collect();
    definitions.sort();
    let mut out = Vec::new();
    let mut text = String::new();
    // HTML is not the text that spells it. The parser gives no NUL, so these marks stand apart.
    let mut html = false;
    for event in parser {
        let event = match event {
            Event::Text(t) => {
                if std::mem::take(&mut html) {
                    text.push('\0');
                }
                text.push_str(&t);
                continue;
            }
            Event::Html(h) | Event::InlineHtml(h) if !preformatted => {
                if !std::mem::replace(&mut html, true) {
                    text.push('\0');
                }
                text.extend(h.split_inclusive('\n').map(|l| l.trim_start_matches([' ', '\t'])));
                continue;
            }
            Event::Start(Tag::CodeBlock(CodeBlockKind::Indented)) => Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced("".into()))),
            other => other,
        };
        html = false;
        out.push((std::mem::take(&mut text), Some(event)));
    }
    out.push((text, None));
    (definitions, out)
}

impl Document {
    /// Reads any text; never fails. Spans that the parser reports out of order or off a `char`
    /// boundary are dropped, so the source is always reproduced. Text between the parsed blocks
    /// that is not blank (link reference definitions, for one) becomes a raw `Other` block, so
    /// every part of the file that NoteCraft does not map shows up as a block.
    pub fn parse(source: &str) -> Self {
        // A byte order mark is not part of any block; the parser must not see it, or it would
        // not recognise a front matter after it.
        let bom = if source.starts_with('\u{FEFF}') { '\u{FEFF}'.len_utf8() } else { 0 };
        let front = front_end(source.get(bom..).unwrap_or(""));
        Self::read(source, bom, (front > 0).then_some(front))
    }

    /// As [`Document::parse`], for the Markdown inside a container: it has no front matter and no
    /// byte order mark, so a `---` there is a divider or a heading mark.
    pub fn parse_fragment(source: &str) -> Self {
        let mut doc = Self::read(source, 0, None);
        doc.fragment = true;
        doc
    }

    fn read(source: &str, bom: usize, front: Option<usize>) -> Self {
        let body = source.get(bom..).unwrap_or("");
        let mut parsed: Vec<Block> = Vec::new();
        let mut depth = 0usize;
        let mut floor = 0usize;
        let mut push = |kind: BlockKind, span: Range<usize>| {
            let span = if kind == BlockKind::List { list_span(body, span, floor) } else { span };
            let ok = span.start >= floor && span.start <= span.end && body.is_char_boundary(span.start) && body.is_char_boundary(span.end);
            if ok {
                let end = own_end(body, kind, &span);
                let start = with_indent(body, kind, span.start, floor);
                floor = end;
                parsed.push(Block { kind, span: start + bom..end + bom });
            }
        };
        if let Some(end) = front {
            push(BlockKind::FrontMatter, 0..end);
        }
        let after = front.unwrap_or(0);
        for (event, span) in Parser::new_ext(body.get(after..).unwrap_or(""), options()).into_offset_iter() {
            let span = span.start + after..span.end + after;
            match event {
                Event::Start(tag) => {
                    if depth == 0 {
                        let text = body.get(span.clone()).unwrap_or("");
                        push(kind_of(&tag, text), span);
                    }
                    depth += 1;
                }
                Event::End(_) => depth = depth.saturating_sub(1),
                Event::Rule if depth == 0 => push(BlockKind::Divider, span),
                _ => {}
            }
        }
        let parsed = with_toggles(source, parsed);
        let blocks = with_raw_gaps(source, bom, parsed);
        let items = blocks.iter().enumerate().map(|(i, b)| Item { orig: Some(i), kind: b.kind, edit: None }).collect();
        Self { source: source.to_owned(), blocks, items, dirty: false, apart: false, fragment: false }
    }

    /// The top-level blocks as parsed, in source order.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// How many blocks the working sequence has.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The kind of the block at `pos`.
    pub fn kind(&self, pos: usize) -> Option<BlockKind> {
        self.items.get(pos).map(|i| i.kind)
    }

    /// The text of the block at `pos`: its replacement, else its original source.
    pub fn block_text(&self, pos: usize) -> Option<&str> {
        let item = self.items.get(pos)?;
        match (&item.edit, item.orig) {
            (Some(t), _) => Some(t),
            (None, Some(o)) => self.source.get(self.blocks.get(o)?.span.clone()),
            (None, None) => None,
        }
    }

    /// Whether every line ending of the file is CRLF.
    fn crlf(&self) -> bool {
        self.source.contains("\r\n") && !self.source.replace("\r\n", "").contains('\n')
    }

    /// `text` as a block's source: no trailing line breaks, `ending` as its own line ending, line
    /// breaks inside as CRLF in a CRLF block or file.
    fn shaped(text: &str, ending: &str, crlf: bool) -> String {
        let body = text.trim_end_matches(['\r', '\n']).replace("\r\n", "\n");
        let mut out = if crlf { body.replace('\n', "\r\n") } else { body };
        out.push_str(ending);
        out
    }

    /// Replaces the text of the block at `pos`; the block's own trailing line ending is kept, and
    /// in a CRLF block (or file) the replacement's line endings are written as CRLF. Returns
    /// `false` when there is no such block.
    pub fn replace_block(&mut self, pos: usize, text: &str) -> bool {
        match self.kind(pos) {
            Some(k) => self.replace_block_as(pos, k, text),
            None => false,
        }
    }

    /// As `replace_block`, and the block becomes `kind`. The front matter cannot be replaced.
    pub fn replace_block_as(&mut self, pos: usize, kind: BlockKind, text: &str) -> bool {
        let Some(original) = self.block_text(pos) else { return false };
        if self.kind(pos) == Some(BlockKind::FrontMatter) || kind == BlockKind::FrontMatter {
            return false;
        }
        let ending = ["\r\n", "\n", "\r"].into_iter().find(|e| original.ends_with(e)).unwrap_or("");
        let crlf = original.contains("\r\n") || self.crlf();
        let replacement = Self::shaped(text, ending, crlf);
        match self.items.get_mut(pos) {
            Some(item) => {
                item.edit = Some(replacement);
                item.kind = kind;
                self.dirty = true;
                true
            }
            None => false,
        }
    }

    /// Inserts a new block of `kind` at `pos` (`pos == len()` appends). Not before the front
    /// matter. Returns `false` when `pos` is out of range or not allowed.
    pub fn insert_block(&mut self, pos: usize, kind: BlockKind, text: &str) -> bool {
        if pos > self.items.len() || (pos == 0 && self.kind(0) == Some(BlockKind::FrontMatter)) || kind == BlockKind::FrontMatter {
            return false;
        }
        let crlf = self.crlf();
        let ending = if crlf { "\r\n" } else { "\n" };
        let new = Item { orig: None, kind, edit: Some(Self::shaped(text, ending, crlf)) };
        self.items.insert(pos, new);
        self.dirty = true;
        true
    }

    /// Removes the block at `pos`. The front matter cannot be removed.
    pub fn remove_block(&mut self, pos: usize) -> bool {
        if pos >= self.items.len() || self.kind(pos) == Some(BlockKind::FrontMatter) {
            return false;
        }
        self.items.remove(pos);
        self.dirty = true;
        true
    }

    /// Makes the working sequence `slots`: blocks kept, rewritten, added or (left out) removed.
    /// The front matter stays first and as it is. Returns `false`, with nothing changed, when a
    /// slot names no block or would move or rewrite the front matter.
    pub fn arrange(&mut self, slots: Vec<Slot>) -> bool {
        let front = self.kind(0) == Some(BlockKind::FrontMatter);
        if front && slots.first() != Some(&Slot::Keep(0)) {
            return false;
        }
        let same = slots.len() == self.items.len() && slots.iter().enumerate().all(|(n, s)| *s == Slot::Keep(n));
        if same {
            return true;
        }
        let crlf = self.crlf();
        let mut used = vec![false; self.blocks.len()];
        let mut items = Vec::with_capacity(slots.len());
        for (n, slot) in slots.into_iter().enumerate() {
            let mut item = match slot {
                Slot::Keep(p) => match self.items.get(p) {
                    Some(item) if !(front && p == 0 && n != 0) => item.clone(),
                    _ => return false,
                },
                Slot::Write { from, kind, source } => {
                    if kind == BlockKind::FrontMatter || (front && from == Some(0)) {
                        return false;
                    }
                    let old = from.and_then(|p| self.block_text(p));
                    // A block written over another ends as it did: with no line ending of its own, the
                    // text after it brings one.
                    let ending =
                        old.map_or(if crlf { "\r\n" } else { "\n" }, |o| ["\r\n", "\n", "\r"].into_iter().find(|e| o.ends_with(e)).unwrap_or(""));
                    let block_crlf = crlf || old.is_some_and(|o| o.contains("\r\n"));
                    let orig = from.and_then(|p| self.items.get(p)).and_then(|i| i.orig);
                    Item { orig, kind, edit: Some(Self::shaped(&source, ending, block_crlf)) }
                }
            };
            // Each block as read is in one place only; a second block made from it is new.
            if let Some(flag) = item.orig.and_then(|o| used.get_mut(o)) {
                if *flag {
                    item.orig = None;
                }
                *flag = true;
            }
            items.push(item);
        }
        self.items = items;
        self.dirty = true;
        true
    }

    /// Whether the block is a list, as read or as it is now, and was rewritten.
    fn rewritten_list(&self, item: &Item) -> bool {
        item.edit.is_some() && (item.kind == BlockKind::List || item.orig.and_then(|o| self.blocks.get(o)).is_some_and(|b| b.kind == BlockKind::List))
    }

    /// Writes a blank line around every changed block, for neighbours that would otherwise be
    /// read as one with it.
    pub fn keep_apart(&mut self) {
        self.apart = true;
    }

    /// The file text: the source with edited blocks replaced and everything else untouched. A
    /// document that was not changed is returned as it was read. After a change, blocks that
    /// followed each other as read keep the text between them; any other neighbours are separated
    /// by one blank line, and the file ends with one line ending.
    pub fn write(&self) -> String {
        if !self.dirty {
            return self.source.clone();
        }
        let eol = if self.crlf() { "\r\n" } else { "\n" };
        let mut out = String::with_capacity(self.source.len() + 64);
        if let Some(first) = self.blocks.first() {
            out.push_str(self.source.get(..first.span.start).unwrap_or(""));
        }
        let mut prev: Option<usize> = None;
        // Whether the block before is a list that was rewritten.
        let mut after_list = false;
        let mut after_edit = false;
        for (n, item) in self.items.iter().enumerate() {
            if n > 0 {
                match (prev, item.orig) {
                    (Some(p), Some(o)) if o == p + 1 => {
                        let gap = match (self.blocks.get(p), self.blocks.get(o)) {
                            (Some(a), Some(b)) => self.source.get(a.span.end..b.span.start).unwrap_or(""),
                            _ => "",
                        };
                        out.push_str(gap);
                        // A rewritten list and its neighbour need a blank line between them, or
                        // one could read as part of the other.
                        let breaks = gap.matches('\n').count() + usize::from(out.ends_with("\n\n") || out.ends_with("\n\r\n"));
                        let apart = after_list || self.rewritten_list(item) || (self.apart && (after_edit || item.edit.is_some()));
                        if apart && breaks == 0 {
                            out.push_str(eol);
                        }
                    }
                    _ => {
                        if !out.ends_with('\n') && !out.ends_with('\r') {
                            out.push_str(eol);
                        }
                        // The blank line ends as the block before it does: a `\n` after a lone
                        // `\r` would make one line ending of the two, and no blank line.
                        let own = ["\r\n", "\r"].into_iter().find(|e| out.ends_with(e)).unwrap_or(eol);
                        out.push_str(own);
                    }
                }
            }
            out.push_str(self.block_text(n).unwrap_or(""));
            prev = item.orig;
            after_list = self.rewritten_list(item);
            after_edit = item.edit.is_some();
        }
        if let Some(last) = self.blocks.last()
            && (prev.is_some_and(|p| p + 1 == self.blocks.len()) || (self.fragment && !self.items.is_empty()))
        {
            let tail = self.source.get(last.span.end..).unwrap_or("");
            // The last block may have gone elsewhere, with its line ending.
            if prev.is_none_or(|p| p + 1 != self.blocks.len()) && !out.ends_with(['\n', '\r']) {
                out.push_str(eol);
            }
            out.push_str(tail);
        }
        if !out.is_empty() && !out.ends_with('\n') && !out.ends_with('\r') {
            out.push_str(eol);
        }
        out
    }
}

#[cfg(test)]
mod front_tests {
    use super::*;

    /// Only the head is given to the parser: it finds the front matter it would find in the page.
    #[test]
    fn the_front_matter_ends_where_the_parser_ends_it_in_the_whole_page() {
        let whole = |body: &str| match Parser::new_ext(body, options() | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS).into_offset_iter().next() {
            Some((Event::Start(Tag::MetadataBlock(_)), span)) if span.start == 0 => span.end,
            _ => 0,
        };
        let pieces = ["---", "...", "\n", "\r\n", "\r", " ", "a: b", "-", "\u{a0}", "\x0c"];
        let mut found = 0;
        for n in 0..pieces.len().pow(5) {
            let tail: String = (0..5).map(|i| pieces[n / pieces.len().pow(i) % pieces.len()]).collect();
            for head in ["---", "---\n", "---\na\n"] {
                let body = format!("{head}{tail}");
                assert_eq!(front_end(&body), whole(&body), "{body:?}");
                found += usize::from(front_end(&body) > 0);
            }
        }
        assert!(found > 1_000, "{found}");
    }
}
