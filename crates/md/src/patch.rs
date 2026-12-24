//! Writing a changed list back over its own source (US-L1-04, file-format.md §4.5 "Blank lines in
//! a list" and §8): an item that did not change keeps its bytes, a changed one keeps its marker, a
//! new one takes the marker and the blank lines of its neighbours; numbered items are renumbered.

use crate::list::{content_start, found, item_source, push_indented, read_list, render_list};
use crate::{BlockKind, Document, ListItem, ListKind, MAX_LIST_DEPTH, TextError};

/// An item of a new list, with the item it was read from: (which source, which item of it).
pub type Origin = Option<(usize, usize)>;

/// One item as its source writes it.
struct Written {
    item: ListItem,
    /// Its lines, without the last line break.
    own: String,
    /// The blank lines between it and the next item, each with its line break.
    gap: String,
    /// Columns before the marker, and how many of them belong to the parent.
    column: usize,
    parent_column: usize,
    /// Bytes of the first line before the marker, and of the marker itself.
    indent_len: usize,
    marker_len: usize,
    /// `-`, `*` or `+`; for a numbered item `.` or `)`.
    symbol: char,
    /// Columns between the marker and the content.
    spaces: usize,
}

impl Written {
    fn numbered(&self) -> bool {
        self.item.kind == ListKind::Numbered
    }

    /// The column its text and children start at.
    fn content_column(&self) -> usize {
        self.column + self.marker_len + self.spaces
    }
}

/// The width of leading blanks, tabs going to the next multiple of 4.
fn width(from: usize, blanks: &str) -> usize {
    blanks.chars().fold(from, |at, c| if c == '\t' { at + 4 - at % 4 } else { at + 1 })
}

fn blanks(s: &str) -> &str {
    let rest = s.trim_start_matches([' ', '\t']);
    s.get(..s.len() - rest.len()).unwrap_or("")
}

/// The items of a list's source (line breaks as LF), each with its bytes; `None` when the model
/// cannot hold the list or two items start on one line.
fn written_items(src: &str) -> Option<Vec<Written>> {
    let items = read_list(src)?;
    let starts: Vec<usize> = found(src)?.iter().map(|f| src.get(..f.start).map(|b| b.rfind('\n').map_or(0, |i| i + 1))).collect::<Option<_>>()?;
    if starts.first() != Some(&0) || starts.iter().zip(starts.iter().skip(1)).any(|(a, b)| a >= b) {
        return None;
    }
    let mut out: Vec<Written> = Vec::with_capacity(items.len());
    // The content column of the open item at each depth.
    let mut columns: Vec<usize> = Vec::new();
    for (i, item) in items.into_iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(src.len());
        let chunk = src.get(*starts.get(i)?..end)?;
        let mut at = 0;
        let mut own_end = 0;
        for line in chunk.split_inclusive('\n') {
            if !line.trim().is_empty() {
                own_end = at + line.trim_end_matches('\n').len();
            }
            at += line.len();
        }
        let own = chunk.get(..own_end)?;
        let rest = chunk.get(own_end..)?;
        let gap = rest.strip_prefix('\n').unwrap_or(rest);
        let indent = blanks(own);
        if item.kind == ListKind::Block {
            let column = width(0, indent);
            let depth = usize::from(item.depth);
            columns.truncate(depth);
            let parent_column = columns.last().copied().unwrap_or(0);
            let (indent_len, own, gap) = (indent.len(), own.to_string(), gap.to_string());
            out.push(Written { item, own, gap, column, parent_column, indent_len, marker_len: 0, symbol: '-', spaces: 0 });
            continue;
        }
        let marker = own.get(indent.len()..)?;
        let digits = marker.len() - marker.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let symbol = marker.get(digits..)?.chars().next()?;
        let marker_len = digits + symbol.len_utf8();
        let after = marker.get(marker_len..)?;
        let column = width(0, indent);
        let space = blanks(after);
        let used = width(column + marker_len, space) - column - marker_len;
        let bare = after.get(space.len()..).is_none_or(|r| r.is_empty() || r.starts_with('\n'));
        let spaces = if bare || used == 0 || used > 4 { 1 } else { used };
        let depth = usize::from(item.depth);
        columns.truncate(depth);
        let parent_column = columns.last().copied().unwrap_or(0);
        let written =
            Written { item, own: own.to_string(), gap: gap.to_string(), column, parent_column, indent_len: indent.len(), marker_len, symbol, spaces };
        columns.push(written.content_column());
        out.push(written);
    }
    Some(out)
}

struct Sources(Vec<Option<Vec<Written>>>);

impl Sources {
    fn get(&self, origin: Origin) -> Option<&Written> {
        let (s, i) = origin?;
        self.0.get(s)?.as_ref()?.get(i)
    }

    /// The blank lines after an item, when another followed it in its source.
    fn gap_after(&self, origin: Origin) -> Option<&str> {
        let (s, i) = origin?;
        let list = self.0.get(s)?.as_ref()?;
        // The blank lines around a child block say nothing about the spacing of the items.
        let block = |w: &Written| w.item.kind == ListKind::Block;
        if block(list.get(i + 1)?) || block(list.get(i)?) {
            return None;
        }
        Some(&list.get(i)?.gap)
    }

    /// The blank lines to put between new items `at` and `at + 1` when one is a child block:
    /// those there were when the two followed each other, else one before a block.
    fn block_gap(&self, items: &[(ListItem, Origin)], at: usize) -> Option<&str> {
        let next = items.get(at + 1)?;
        let block = |x: &(ListItem, Origin)| x.0.kind == ListKind::Block;
        if !block(next) && !items.get(at).is_some_and(block) {
            return None;
        }
        // HTML runs on until a blank line.
        let html = items.get(at).is_some_and(|x| block(x) && x.0.text.starts_with('<'));
        let adjacent = items.get(at).and_then(|x| x.1).zip(next.1).filter(|((a, i), (b, j))| a == b && i + 1 == *j);
        if let Some(((s, i), _)) = adjacent {
            let gap = &self.0.get(s)?.as_ref()?.get(i)?.gap;
            return Some(if html && gap.is_empty() { "\n" } else { gap });
        }
        Some(if block(next) || html { "\n" } else { "" })
    }

    /// The blank lines to put between new items `at` and `at + 1`: those the sources had there,
    /// else those of the nearest neighbours.
    fn gap(&self, items: &[(ListItem, Origin)], at: usize) -> &str {
        let origin = |i: usize| items.get(i).and_then(|x| x.1);
        self.gap_after(origin(at))
            .or_else(|| origin(at + 1).and_then(|(s, i)| self.gap_after(Some((s, i.checked_sub(1)?)))))
            .or_else(|| (0..at).rev().find_map(|i| self.gap_after(origin(i))))
            .or_else(|| (at + 1..items.len()).find_map(|i| self.gap_after(origin(i))))
            .or_else(|| (0..self.0.len()).find_map(|s| self.gap_after(Some((s, 0)))))
            .unwrap_or("")
    }

    /// The item whose marker and indentation a new (or re-typed) item at `at` follows: the
    /// nearest sibling of its family, else any item of its family.
    fn model(&self, items: &[(ListItem, Origin)], at: usize) -> Option<&Written> {
        let (item, _) = items.get(at)?;
        let numbered = item.kind == ListKind::Numbered;
        let fits = |x: &(ListItem, Origin)| self.get(x.1).filter(|w| w.numbered() == numbered && w.item.kind != ListKind::Block);
        let sibling = |x: &&(ListItem, Origin)| x.0.depth >= item.depth;
        let same = |x: &(ListItem, Origin)| if x.0.depth == item.depth { fits(x) } else { None };
        items
            .get(..at)
            .and_then(|b| b.iter().rev().take_while(sibling).find_map(same))
            .or_else(|| items.get(at + 1..).and_then(|a| a.iter().take_while(sibling).find_map(same)))
            .or_else(|| items.iter().find_map(fits))
            .or_else(|| self.0.iter().flatten().flatten().find(|w| w.numbered() == numbered && w.item.kind != ListKind::Block))
    }
}

/// `line` moved `by` columns to the right (negative: to the left, as far as it has blanks).
fn shifted(line: &str, from: usize, to: usize) -> String {
    if from == to {
        return line.to_string();
    }
    let indent = blanks(line);
    let columns = (width(0, indent) + to).saturating_sub(from);
    format!("{}{}", " ".repeat(columns), line.get(indent.len()..).unwrap_or(""))
}

fn state(checked: bool) -> &'static str {
    if checked { "x" } else { " " }
}

/// `w` as it is written at `column` with `marker`, its text unchanged.
fn moved(w: &Written, item: &ListItem, column: usize, marker: &str) -> Option<String> {
    let mut lines = w.own.split('\n');
    let first = lines.next()?;
    let after = first.get(w.indent_len + w.marker_len..)?;
    let indent = if column == w.column { first.get(..w.indent_len)?.to_string() } else { " ".repeat(column) };
    let mut after = after.to_string();
    if let (ListKind::Todo(old), ListKind::Todo(new)) = (w.item.kind, item.kind)
        && old != new
    {
        let at = after.find('[')? + 1;
        after.replace_range(at..at + 1, state(new));
    }
    let mut out = format!("{indent}{marker}{after}");
    let to = column + marker.len() + w.spaces;
    for line in lines {
        out.push('\n');
        out.push_str(&shifted(line, w.content_column(), to));
    }
    Some(out)
}

/// An item written anew, keeping what it can of the line it was (`old`).
fn fresh(old: Option<&Written>, item: &ListItem, column: usize, marker: &str, spaces: usize, empty: &str) -> Result<String, TextError> {
    let text = item_source(&item.text)?;
    let text = if text.is_empty() { empty } else { &text };
    let mut out = format!("{}{marker}", " ".repeat(column));
    if let ListKind::Todo(checked) = item.kind {
        out.push_str(&" ".repeat(spaces));
        // The box and the blanks after it, as they were.
        let kept = old.filter(|w| matches!(w.item.kind, ListKind::Todo(_))).and_then(|w| {
            let first = w.own.split('\n').next()?;
            let boxed = first.get(first.find('[')?..content_start(first, true)?)?;
            boxed.ends_with([' ', '\t']).then(|| format!("[{}{}", state(checked), boxed.get(2..).unwrap_or("] ")))
        });
        out.push_str(&kept.unwrap_or_else(|| format!("[{}] ", state(checked))));
    } else if !text.is_empty() {
        out.push_str(&" ".repeat(spaces));
    }
    let under = column + marker.len() + spaces;
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(&" ".repeat(under));
        }
        out.push_str(line);
    }
    Ok(out)
}

fn patched(sources: &Sources, items: &[(ListItem, Origin)], empty: &str) -> Result<String, TextError> {
    let mut out = String::new();
    // Per depth: the content column of the open item, and the last number given.
    let mut columns: Vec<usize> = Vec::new();
    let mut numbers: Vec<u64> = Vec::new();
    for (at, (item, origin)) in items.iter().enumerate() {
        let depth = usize::from(item.depth);
        if depth > columns.len() || item.depth >= MAX_LIST_DEPTH {
            return Err(TextError::Unrepresentable);
        }
        if item.kind == ListKind::Block {
            columns.truncate(depth);
            numbers.truncate(depth);
            let column = *columns.last().ok_or(TextError::Unrepresentable)?;
            let old = sources.get(*origin).filter(|w| w.item.kind == ListKind::Block);
            if at > 0 {
                out.push('\n');
                out.push_str(sources.block_gap(items, at - 1).unwrap_or("\n"));
            }
            match old.filter(|w| w.item.text == item.text) {
                Some(w) => {
                    let lines: Vec<String> = w.own.split('\n').map(|l| shifted(l, w.column, column)).collect();
                    out.push_str(&lines.join("\n"));
                }
                None => {
                    let mut own = String::new();
                    push_indented(&mut own, &item.text, column);
                    out.push_str(own.get(1..).unwrap_or(""));
                }
            }
            continue;
        }
        let sibling = columns.get(depth).copied();
        columns.truncate(depth);
        numbers.resize(depth + 1, 0);
        let number = numbers.get_mut(depth).ok_or(TextError::Unrepresentable)?;
        let numbered = item.kind == ListKind::Numbered;
        *number = if numbered { *number + 1 } else { 0 };
        let old = sources.get(*origin);
        let like = old.filter(|w| w.numbered() == numbered).or_else(|| sources.model(items, at));
        let symbol = like.map_or(if numbered { '.' } else { '-' }, |w| w.symbol);
        let marker = if numbered { format!("{number}{symbol}") } else { symbol.to_string() };
        let parent = columns.last().copied().unwrap_or(0);
        let mut column = parent + like.map_or(0, |w| w.column.saturating_sub(w.parent_column).min(3));
        // Further in than the content of the item before, it would be that item's child.
        if sibling.is_some_and(|s| column >= s) {
            column = parent;
        }
        let spaces = old.filter(|w| w.numbered() == numbered).map_or(1, |w| w.spaces);
        let same_kind = |w: &Written| w.item.kind == item.kind || matches!((w.item.kind, item.kind), (ListKind::Todo(_), ListKind::Todo(_)));
        // An empty item kept as a bare marker may not read as an item where it now is: the second
        // pass writes it anew.
        let own = match old.filter(|w| same_kind(w) && w.item.text == item.text && (empty.is_empty() || !item.text.is_empty())) {
            Some(w) => moved(w, item, column, &marker).ok_or(TextError::Unrepresentable)?,
            None => fresh(old, item, column, &marker, spaces, empty)?,
        };
        if at > 0 {
            out.push('\n');
            out.push_str(sources.block_gap(items, at - 1).unwrap_or_else(|| sources.gap(items, at - 1)));
        }
        out.push_str(&own);
        columns.push(column + marker.len() + spaces);
    }
    Ok(out)
}

/// The source of a list (no final line break) written over the lists it was read from. Falls
/// back to the canonical form when keeping the source would read as something else.
pub fn rewrite_list(sources: &[&str], items: &[(ListItem, Origin)]) -> Result<String, TextError> {
    let sources = Sources(sources.iter().map(|s| written_items(&s.replace("\r\n", "\n"))).collect());
    // A source whose items cannot be told apart leaves nothing to keep (and nothing to search).
    if sources.0.is_empty() || sources.0.iter().any(Option::is_none) {
        return render_list(&items.iter().map(|x| x.0.clone()).collect::<Vec<_>>());
    }
    let wanted: Vec<ListItem> = items.iter().map(|x| x.0.clone()).collect();
    for empty in ["", "&nbsp;"] {
        let out = patched(&sources, items, empty)?;
        let doc = Document::parse(&format!("{out}\n"));
        if doc.len() == 1 && doc.list_items(0).as_ref() == Some(&wanted) {
            return Ok(out);
        }
    }
    render_list(&wanted)
}

impl Document {
    /// The bullet (`-`, `*`, `+`) or number delimiter (`.`, `)`) of the list at `pos`: two
    /// adjacent lists with the same one read as one list.
    pub fn list_symbol(&self, pos: usize) -> Option<char> {
        if self.kind(pos)? != BlockKind::List {
            return None;
        }
        let line = self.block_text(pos)?.trim_start_matches([' ', '\t']);
        line.trim_start_matches(|c: char| c.is_ascii_digit()).chars().next()
    }
}
