//! The model of bulleted, numbered and to-do lists (US-L1-04, file-format.md §4.5).
//!
//! A list is a flat sequence of items in file order, each with its depth, so nothing here recurses
//! on the input. An item holds inline text, and after it child blocks (US-L1-05: paragraphs, quotes,
//! callouts, code, dividers, toggles, tables), each an entry of its own holding its Markdown. A list with
//! anything else in an item (a heading, a numbered to-do, more than `MAX_LIST_DEPTH`
//! levels) has no model and stays raw. A new list is written in the canonical form: `- `, `- [ ] `, `- [x] `
//! or numbers from 1, children indented under their parent's text; a list that was read is
//! written over its own source (`patch` module).

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

use crate::text::{has_blank_line, has_long_line, read, render_text, unescape_line};
use crate::{BlockKind, Document, TextError, TextKind, options};

/// The most levels of items a list can have (file-format §10: block nesting depth 32).
pub const MAX_LIST_DEPTH: u8 = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Bulleted,
    Numbered,
    /// Checked or not.
    Todo(bool),
    /// Not an item: one block under the item one level up; `text` is its Markdown without the
    /// indentation, lines separated by `\n`.
    Block,
}

/// One item: how deep it is nested (0 at top level), what it is and its inline Markdown text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    pub depth: u8,
    pub kind: ListKind,
    pub text: String,
}

/// An item as the parser reports it, before its text is read.
pub(crate) struct Found {
    depth: u8,
    numbered: bool,
    checked: Option<bool>,
    pub(crate) start: usize,
    end: usize,
    first_inline: Option<usize>,
    paragraph: bool,
    /// Something followed the text: a list or a block.
    nested: bool,
    block: bool,
}

/// The item structure of a list block's source; `None` when the model cannot hold it.
pub(crate) fn found(src: &str) -> Option<Vec<Found>> {
    let mut lists: Vec<bool> = Vec::new();
    let mut items: Vec<Found> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut roots = 0usize;
    let parser = Parser::new_ext(src, options());
    // A link reference definition has no event: rewriting the list would drop it.
    if parser.reference_definitions().iter().next().is_some() {
        return None;
    }
    // How deep inside a child block the parser is, how many `<details>` are open there, and the
    // entry of that block.
    let (mut inside, mut details, mut child) = (0usize, 0usize, 0usize);
    for (event, span) in parser.into_offset_iter() {
        if inside > 0 || (details > 0 && !matches!(event, Event::End(TagEnd::Item))) {
            match event {
                Event::Start(Tag::HtmlBlock) if inside == 0 => {
                    details = open_toggles(details, src.get(span.clone())?);
                    inside = 1;
                }
                Event::Start(_) => inside += 1,
                Event::End(_) => inside = inside.checked_sub(1)?,
                _ => {}
            }
            let entry = items.get_mut(child)?;
            entry.end = entry.end.max(span.end);
            continue;
        }
        details = 0;
        // A block after the text of an item is a child of that item.
        let block = match &event {
            Event::Start(Tag::Paragraph) => open.last().and_then(|i| items.get(*i)).is_some_and(|item| item.paragraph || item.nested),
            Event::Start(Tag::BlockQuote(_) | Tag::CodeBlock(_) | Tag::Table(_)) | Event::Rule => true,
            Event::Start(Tag::HtmlBlock) => src.get(span.clone())?.trim_start().starts_with("<details"),
            _ => false,
        };
        if block {
            let item = items.get_mut(*open.last()?)?;
            // Only under a text, on lines of its own.
            if item.first_inline.is_none() || !src.get(item.start..span.start)?.contains('\n') {
                return None;
            }
            if !item.nested {
                item.nested = true;
                item.end = span.start;
            }
            let depth = item.depth.checked_add(1).filter(|d| *d < MAX_LIST_DEPTH)?;
            child = items.len();
            items.push(Found {
                depth,
                numbered: false,
                checked: None,
                start: span.start,
                end: span.end,
                first_inline: None,
                paragraph: false,
                nested: false,
                block: true,
            });
            if matches!(event, Event::Start(Tag::HtmlBlock)) {
                details = open_toggles(0, src.get(span.clone())?);
            }
            inside = usize::from(!matches!(event, Event::Rule));
            continue;
        }
        let inline = match event {
            Event::Start(Tag::List(start)) => {
                if lists.is_empty() {
                    roots += 1;
                }
                if let Some(item) = open.last().and_then(|i| items.get_mut(*i))
                    && !item.nested
                {
                    item.nested = true;
                    item.end = span.start;
                }
                lists.push(start.is_some());
                if roots > 1 || lists.len() > usize::from(MAX_LIST_DEPTH) {
                    return None;
                }
                false
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
                false
            }
            Event::Start(Tag::Item) => {
                open.push(items.len());
                items.push(Found {
                    depth: u8::try_from(lists.len().checked_sub(1)?).ok()?,
                    numbered: *lists.last()?,
                    checked: None,
                    start: span.start,
                    end: span.end,
                    first_inline: None,
                    paragraph: false,
                    nested: false,
                    block: false,
                });
                false
            }
            Event::End(TagEnd::Item) => {
                open.pop();
                false
            }
            Event::Start(Tag::Paragraph) => {
                let item = items.get_mut(*open.last()?)?;
                if item.paragraph || item.nested {
                    return None;
                }
                item.paragraph = true;
                false
            }
            Event::TaskListMarker(checked) => {
                items.get_mut(*open.last()?)?.checked = Some(checked);
                false
            }
            Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. })
            | Event::Text(_)
            | Event::Code(_)
            | Event::InlineHtml(_)
            | Event::FootnoteReference(_)
            | Event::SoftBreak
            | Event::HardBreak => true,
            Event::End(_) => false,
            _ => return None,
        };
        if inline {
            let item = items.get_mut(*open.last()?)?;
            if item.nested {
                return None;
            }
            item.first_inline.get_or_insert(span.start);
        }
    }
    (!items.is_empty()).then_some(items)
}

/// How many `<details>` are open after the HTML block `text`.
fn open_toggles(open: usize, text: &str) -> usize {
    let lower = text.to_ascii_lowercase();
    (open + lower.matches("<details").count()).saturating_sub(lower.matches("</details").count())
}

/// The column the text of the item starting at `start` begins at.
fn content_column(src: &str, start: usize) -> Option<usize> {
    let line = src.get(..start)?.rfind('\n').map_or(0, |i| i + 1);
    let line = src.get(line..)?.split('\n').next()?.trim_end_matches('\r');
    let marker = line.trim_start_matches([' ', '\t']);
    let indent = line.get(..line.len() - marker.len())?;
    let digits = marker.len() - marker.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let width = indent.chars().fold(0, |at, c| if c == '\t' { at + 4 - at % 4 } else { at + 1 });
    let after = marker.get(digits + 1..)?;
    let spaces = after.len() - after.trim_start_matches(' ').len();
    let bare = after.trim().is_empty();
    Some(width + digits + 1 + if bare || spaces == 0 || spaces > 4 { 1 } else { spaces })
}

/// The Markdown of the child block in `range`, `column` columns taken off each line; `None` when a
/// line is indented less (a lazy line) or with a tab, or when it is not one block the model keeps.
fn child_source(src: &str, range: std::ops::Range<usize>, column: usize) -> Option<String> {
    let start = src.get(..range.start)?.rfind('\n').map_or(0, |i| i + 1);
    let chunk = src.get(start..range.end)?.replace("\r\n", "\n");
    let mut lines: Vec<&str> = chunk.split('\n').collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let lines: Vec<&str> = lines
        .into_iter()
        .map(|l| {
            let spaces = l.len() - l.trim_start_matches(' ').len();
            if l.trim().is_empty() { Some(l.get(column..).unwrap_or("")) } else { l.get(column..).filter(|_| spaces >= column) }
        })
        .collect::<Option<_>>()?;
    let text = lines.join("\n");
    one_block(&text).then_some(text)
}

/// Whether `text` alone reads as one block that can stand under a list item.
fn one_block(text: &str) -> bool {
    let doc = Document::parse_fragment(text);
    doc.len() == 1
        && matches!(
            doc.kind(0),
            Some(
                BlockKind::Paragraph
                    | BlockKind::Code
                    | BlockKind::Quote
                    | BlockKind::Callout
                    | BlockKind::Divider
                    | BlockKind::Toggle
                    | BlockKind::Table
            )
        )
}

/// What follows the list marker (and the to-do box), as an offset in `item`.
pub(crate) fn content_start(item: &str, task: bool) -> Option<usize> {
    const BLANK: [char; 4] = [' ', '\t', '\r', '\n'];
    let marker = item.trim_start_matches(BLANK);
    let rest = match marker.strip_prefix(['-', '*', '+']) {
        Some(r) => r,
        None => marker.trim_start_matches(|c: char| c.is_ascii_digit()).strip_prefix(['.', ')'])?,
    };
    let mut rest = rest.trim_start_matches(BLANK);
    if task {
        rest = rest.strip_prefix('[')?.get(1..)?.strip_prefix(']')?.trim_start_matches(BLANK);
    }
    Some(item.len() - rest.len())
}

/// The item's text lines: continuation lines without their indentation, no blank lines at the end.
fn content_lines(content: &str) -> String {
    let normal = content.replace("\r\n", "\n");
    let mut lines: Vec<&str> = normal.split('\n').collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    lines.iter().enumerate().map(|(i, l)| if i == 0 { *l } else { l.trim_start_matches([' ', '\t']) }).collect::<Vec<_>>().join("\n")
}

/// Whether an item whose first line is `line` would read as something else than that text: a
/// to-do box, or dashes that make a divider with the `-` marker. Any backslashes before are
/// counted in, so text typed like the escape is escaped in turn.
fn item_special(line: &str) -> bool {
    let core = line.trim_start_matches('\\');
    let boxed = ["[ ]", "[x]", "[X]"].iter().any(|b| core.strip_prefix(b).is_some_and(|r| r.is_empty() || r.starts_with([' ', '\t'])));
    let dashes = core.starts_with('-') && core.chars().all(|c| matches!(c, '-' | ' ' | '\t')) && core.matches('-').count() > 1;
    boxed || dashes
}

fn item_text(content: &str) -> Option<String> {
    if content.is_empty() {
        return Some(String::new());
    }
    if has_blank_line(content) {
        return None;
    }
    let (first, rest) = content.split_once('\n').map_or((content, None), |(f, r)| (f, Some(r)));
    match first.strip_prefix('\\').filter(|p| item_special(p)) {
        Some(plain) => {
            let mut lines = vec![plain.to_string()];
            lines.extend(rest.into_iter().flat_map(|r| r.split('\n')).enumerate().map(|(i, l)| unescape_line(l, i + 1)));
            Some(lines.join("\n"))
        }
        None => read(BlockKind::Paragraph, content).map(|b| b.text),
    }
}

/// The items of a list block's source, in file order; `None` when the model cannot hold it.
pub(crate) fn read_list(src: &str) -> Option<Vec<ListItem>> {
    // A lone CR cannot be written back.
    if src.replace("\r\n", "").contains('\r') || has_long_line(src) {
        return None;
    }
    // The content column of the open item at each depth.
    let mut columns: Vec<usize> = Vec::new();
    found(src)?
        .into_iter()
        .map(|f| {
            if f.block {
                columns.truncate(usize::from(f.depth));
                let column = *columns.last()?;
                let text = child_source(src, f.start..f.end, column)?;
                return Some(ListItem { depth: f.depth, kind: ListKind::Block, text });
            }
            columns.truncate(usize::from(f.depth));
            columns.push(content_column(src, f.start)?);
            read_item(src, &f)
        })
        .collect()
}

fn read_item(src: &str, f: &Found) -> Option<ListItem> {
    let item = src.get(f.start..f.end)?;
    let at = content_start(item, f.checked.is_some())?;
    let content = content_lines(item.get(at..)?);
    // Bytes the parser swallows without an event (a link reference definition) would be lost: the
    // first text must be the first thing after the marker.
    let from = f.start + at;
    let escaped = from + usize::from(content.starts_with('\\'));
    let seen = match f.first_inline {
        Some(i) => i == from || i == escaped,
        None => content.is_empty(),
    };
    let kind = match (f.numbered, f.checked) {
        (false, None) => ListKind::Bulleted,
        (true, None) => ListKind::Numbered,
        (false, Some(c)) => ListKind::Todo(c),
        (true, Some(_)) => return None,
    };
    Some(ListItem { depth: f.depth, kind, text: seen.then(|| item_text(&content))?? })
}

/// The text of one item as it is written after its marker.
pub(crate) fn item_source(text: &str) -> Result<String, TextError> {
    if text.is_empty() {
        return Ok(String::new());
    }
    let (source, _) = render_text(TextKind::Paragraph, text)?;
    let first = text.split('\n').next().unwrap_or("");
    if !item_special(first) {
        return Ok(source);
    }
    Ok(match source.split_once('\n') {
        Some((_, rest)) => format!("\\{first}\n{rest}"),
        None => format!("\\{first}"),
    })
}

/// Appends the lines of `text`, each on a new line `column` spaces in (blank ones empty).
pub(crate) fn push_indented(out: &mut String, text: &str, column: usize) {
    for line in text.split('\n') {
        out.push('\n');
        if !line.is_empty() {
            out.extend(std::iter::repeat_n(' ', column));
            out.push_str(line);
        }
    }
}

/// One canonical form of the list; `empty` is what an item without text holds.
fn written(items: &[ListItem], sources: &[String], empty: &str) -> Result<String, TextError> {
    let mut out = String::new();
    // Per depth: the column of the marker, and the last number given there.
    let mut columns: Vec<usize> = vec![0];
    let mut numbers: Vec<u64> = Vec::new();
    let mut deepest_allowed = 0usize;
    // HTML runs on until a blank line.
    let mut after_html = false;
    for (item, source) in items.iter().zip(sources) {
        if std::mem::replace(&mut after_html, item.kind == ListKind::Block && source.starts_with('<')) {
            out.push('\n');
        }
        let depth = usize::from(item.depth);
        if depth > deepest_allowed || item.depth >= MAX_LIST_DEPTH {
            return Err(TextError::Unrepresentable);
        }
        if item.kind == ListKind::Block {
            // Under an item, after a blank line, in the column of that item's text.
            if depth == 0 {
                return Err(TextError::Unrepresentable);
            }
            deepest_allowed = depth;
            numbers.truncate(depth);
            columns.truncate(depth + 1);
            let column = columns.last().copied().unwrap_or(0);
            if !out.ends_with('\n') {
                out.push('\n');
            }
            push_indented(&mut out, source, column);
            continue;
        }
        deepest_allowed = depth + 1;
        numbers.resize(depth + 1, 0);
        let number = numbers.get_mut(depth).ok_or(TextError::Unrepresentable)?;
        *number = if item.kind == ListKind::Numbered { *number + 1 } else { 0 };
        let marker = match item.kind {
            ListKind::Bulleted => "-".to_string(),
            ListKind::Todo(false) => "- [ ]".to_string(),
            ListKind::Todo(true) => "- [x]".to_string(),
            ListKind::Numbered => format!("{number}."),
            ListKind::Block => return Err(TextError::Unrepresentable),
        };
        // A to-do's children sit under its box, two columns in.
        let width = if item.kind == ListKind::Numbered { marker.len() + 1 } else { 2 };
        columns.truncate(depth + 1);
        let column = columns.last().copied().unwrap_or(0);
        columns.push(column + width);
        let text = if source.is_empty() { empty } else { source };
        for (i, line) in text.split('\n').enumerate() {
            if !out.is_empty() {
                out.push('\n');
            }
            if i == 0 {
                out.extend(std::iter::repeat_n(' ', column));
                out.push_str(&marker);
                // A to-do needs the space after its box to be a to-do.
                if !line.is_empty() || matches!(item.kind, ListKind::Todo(_)) {
                    out.push(' ');
                }
            } else {
                out.extend(std::iter::repeat_n(' ', column + width));
            }
            out.push_str(line);
        }
    }
    Ok(out)
}

/// The source of a list (no final line break). The items must be one list: all numbered or all
/// not at depth 0, each at most one level under the item before it. `Err` when a text cannot be
/// written or the result would not read back as these items.
pub fn render_list(items: &[ListItem]) -> Result<String, TextError> {
    if items.is_empty() {
        return Err(TextError::Unrepresentable);
    }
    let sources =
        items.iter().map(|i| if i.kind == ListKind::Block { Ok(i.text.clone()) } else { item_source(&i.text) }).collect::<Result<Vec<_>, _>>()?;
    // A bare marker for an empty item where it reads back; else the empty paragraph's marker.
    for empty in ["", "&nbsp;"] {
        let out = written(items, &sources, empty)?;
        let doc = Document::parse(&format!("{out}\n"));
        if doc.len() == 1 && doc.list_items(0).as_deref() == Some(items) {
            return Ok(out);
        }
    }
    Err(TextError::Unrepresentable)
}

impl Document {
    /// The items of the list at `pos`; `None` when the block is not a list the model can hold
    /// (it is then a raw block).
    pub fn list_items(&self, pos: usize) -> Option<Vec<ListItem>> {
        if self.kind(pos)? != BlockKind::List {
            return None;
        }
        read_list(self.block_text(pos)?)
    }

    /// Where each item of [`list_items`](Self::list_items) begins, in bytes from the start of its
    /// block.
    pub fn item_starts(&self, pos: usize) -> Option<Vec<usize>> {
        self.list_items(pos)?;
        Some(found(self.block_text(pos)?)?.iter().map(|i| i.start).collect())
    }
}
