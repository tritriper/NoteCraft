//! The model of simple tables (US-L1-15, file-format.md §4.5): a GFM table as its lines, each cut
//! at its pipes, so that a line no change concerns is written back byte for byte.
//!
//! A cell's text is its inline Markdown without the spaces around it and without the backslash
//! that keeps a `|` in the cell. A space or tab at an end of the text is written as `&#32;` or
//! `&#9;` (the spaces around a cell are no part of it), and text that looks like that form is
//! written with one backslash more. Cells past the last column, which a viewer does not show, are
//! kept.

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

use crate::{TextError, options};

/// The most rows, the header included, a command makes a table have (SPEC §5.1.9).
pub const MAX_TABLE_ROWS: usize = 100;
/// The most columns a command makes a table have.
pub const MAX_TABLE_COLUMNS: usize = 20;
/// The most cells (rows times columns) of a table that has a model; a larger one, written by hand,
/// stays source. It bounds the work and the memory of showing and writing one.
pub const MAX_MODEL_CELLS: usize = 20_000;

/// Where a column's text stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

impl Align {
    pub fn name(self) -> &'static str {
        match self {
            Align::None => "none",
            Align::Left => "left",
            Align::Center => "center",
            Align::Right => "right",
        }
    }
}

/// One line: what stands before it, its cells as written between the pipes, and its closing pipe
/// with what follows it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    indent: String,
    lead: bool,
    cells: Vec<String>,
    trail: Option<String>,
    /// Its line ending; empty for the last line.
    end: String,
}

impl Row {
    fn read(line: &str, end: &str) -> Row {
        let rest = line.trim_start_matches([' ', '\t']);
        let indent = line.get(..line.len() - rest.len()).unwrap_or("").to_string();
        let (lead, rest) = rest.strip_prefix('|').map_or((false, rest), |r| (true, r));
        let bytes = rest.as_bytes();
        let mut cells = Vec::new();
        let mut from = 0;
        for (at, b) in bytes.iter().enumerate() {
            // A pipe after a backslash, however many there are, is text.
            if *b == b'|' && (at == 0 || bytes.get(at - 1) != Some(&b'\\')) {
                cells.push(rest.get(from..at).unwrap_or("").to_string());
                from = at + 1;
            }
        }
        cells.push(rest.get(from..).unwrap_or("").to_string());
        let closed = cells.len() > 1 && cells.last().is_some_and(|c| blank(c));
        let trail = if closed { cells.pop().map(|c| format!("|{c}")) } else { None };
        Row { indent, lead, cells, trail, end: end.to_string() }
    }

    /// A blank first or last cell needs its outer pipe, or it would be no cell.
    fn closed(&mut self) {
        if self.cells.is_empty() {
            self.cells.push("  ".to_string());
        }
        self.lead |= self.cells.first().is_some_and(|c| blank(c));
        if self.trail.is_none() && self.cells.last().is_some_and(|c| blank(c)) {
            self.trail = Some("|".to_string());
        }
    }

    fn write(&self, out: &mut String) {
        out.push_str(&self.indent);
        if self.lead {
            out.push('|');
        }
        out.push_str(&self.cells.join("|"));
        out.push_str(self.trail.as_deref().unwrap_or(""));
    }
}

fn blank(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_whitespace())
}

/// The written spaces and tabs of the ends of a cell.
const REFERENCES: [(&str, char); 2] = [("&#32;", ' '), ("&#9;", '\t')];

/// The reference (behind any backslashes) `s` starts with: its backslashes, itself and what it
/// stands for.
fn leading(s: &str) -> Option<(usize, &'static str, char)> {
    let slashes = s.len() - s.trim_start_matches('\\').len();
    let rest = s.get(slashes..)?;
    REFERENCES.iter().find(|(r, _)| rest.starts_with(r)).map(|(r, c)| (slashes, *r, *c))
}

/// What stands before the reference `s` ends with, the reference and what it stands for.
fn trailing(s: &str) -> Option<(&str, &'static str, char)> {
    REFERENCES.iter().find_map(|(r, c)| Some((s.strip_suffix(r)?, *r, *c)))
}

/// The text of a cell as it is between the pipes, without the spaces around it.
fn decode(written: &str) -> String {
    let mut plain = String::with_capacity(written.len());
    // One backslash of those before a pipe is the table's.
    let mut chars = written.chars().peekable();
    while let Some(c) = chars.next() {
        if !(c == '\\' && chars.peek() == Some(&'|')) {
            plain.push(c);
        }
    }
    let mut out = String::with_capacity(plain.len());
    let mut rest = plain.as_str();
    if let Some((slashes, reference, c)) = leading(rest) {
        match slashes {
            0 => out.push(c),
            n => {
                out.push_str(&"\\".repeat(n - 1));
                out.push_str(reference);
            }
        }
        rest = rest.get(slashes + reference.len()..).unwrap_or("");
    }
    match trailing(rest) {
        Some((before, reference, c)) => match before.strip_suffix('\\') {
            Some(fewer) => {
                out.push_str(fewer);
                out.push_str(reference);
            }
            None => {
                out.push_str(before);
                out.push(c);
            }
        },
        None => out.push_str(rest),
    }
    out
}

/// The inverse of [`decode`].
fn encode(text: &str) -> String {
    let reference = |c: char| REFERENCES.iter().find(|r| r.1 == c).map(|r| r.0);
    let mut out = String::with_capacity(text.len() + 8);
    let mut rest = text;
    if let Some(first) = rest.chars().next()
        && let Some(r) = reference(first)
    {
        out.push_str(r);
        rest = rest.get(1..).unwrap_or("");
    } else if let Some((slashes, r, _)) = leading(rest) {
        let used = slashes + r.len();
        out.push('\\');
        out.push_str(rest.get(..used).unwrap_or(""));
        rest = rest.get(used..).unwrap_or("");
    }
    match (rest.chars().last().and_then(reference), trailing(rest)) {
        (Some(r), _) => {
            out.push_str(rest.get(..rest.len() - 1).unwrap_or(""));
            out.push_str(r);
        }
        (None, Some((before, r, _))) => {
            out.push_str(before);
            out.push('\\');
            out.push_str(r);
        }
        (None, None) => out.push_str(rest),
    }
    out.replace('|', "\\|")
}

/// A simple table: the header row, the rule under it and the body rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    head: Row,
    rule: Row,
    body: Vec<Row>,
}

impl Table {
    /// An empty table as NoteCraft writes it, `rows` counting the header.
    pub fn new(columns: usize, rows: usize) -> Table {
        let columns = columns.clamp(1, MAX_TABLE_COLUMNS);
        let row = |cell: &str| Row {
            indent: String::new(),
            lead: true,
            cells: vec![cell.to_string(); columns],
            trail: Some("|".to_string()),
            end: "\n".to_string(),
        };
        Table { head: row("  "), rule: row(" --- "), body: vec![row("  "); rows.clamp(1, MAX_TABLE_ROWS) - 1] }
    }

    pub fn columns(&self) -> usize {
        self.rule.cells.len()
    }

    /// The header counted in.
    pub fn rows(&self) -> usize {
        1 + self.body.len()
    }

    fn row(&self, r: usize) -> Option<&Row> {
        match r.checked_sub(1) {
            None => Some(&self.head),
            Some(i) => self.body.get(i),
        }
    }

    /// The inline Markdown of the cell; `None` when the table has no such cell.
    pub fn cell(&self, row: usize, column: usize) -> Option<String> {
        let row = self.row(row)?;
        (column < self.columns())
            .then(|| row.cells.get(column).map_or_else(String::new, |c| decode(c.trim_matches(|c: char| c.is_ascii_whitespace()))))
    }

    /// Writes `text`, one line, in a cell the table has; a line break becomes a space.
    pub fn set_cell(&mut self, row: usize, column: usize, text: &str) {
        if column >= self.columns() || self.cell(row, column).is_none_or(|was| was == text) {
            return;
        }
        let encoded = encode(&text.replace("\r\n", " ").replace(['\n', '\r'], " "));
        let Some(row) = (match row.checked_sub(1) {
            None => Some(&mut self.head),
            Some(i) => self.body.get_mut(i),
        }) else {
            return;
        };
        if row.cells.len() <= column {
            row.cells.resize(column + 1, "  ".to_string());
            row.trail.get_or_insert_with(|| "|".to_string());
        }
        if let Some(cell) = row.cells.get_mut(column) {
            let space = |c: char| c.is_ascii_whitespace();
            let held = cell.trim_matches(space);
            *cell = if encoded.is_empty() {
                "  ".to_string()
            } else if held.is_empty() {
                format!(" {encoded} ")
            } else {
                // The spacing of the cell stays.
                let before = cell.len() - cell.trim_start_matches(space).len();
                let after = before + held.len();
                let mut new = format!("{}{encoded}{}", cell.get(..before).unwrap_or(""), cell.get(after..).unwrap_or(""));
                // A backslash at the end would take the pipe.
                if new.ends_with('\\') {
                    new.push(' ');
                }
                new
            };
        }
        row.closed();
    }

    pub fn align(&self, column: usize) -> Align {
        let rule = self.rule.cells.get(column).map_or("", |c| c.trim());
        match (rule.starts_with(':'), rule.ends_with(':')) {
            (true, true) => Align::Center,
            (true, false) => Align::Left,
            (false, true) => Align::Right,
            (false, false) => Align::None,
        }
    }

    /// An empty row that takes the place `at` (0: it becomes the header), laid out as the row
    /// before it.
    pub fn insert_row(&mut self, at: usize) {
        let at = at.min(self.rows());
        let like = self.row(at.saturating_sub(1)).unwrap_or(&self.head);
        let mut row = Row { cells: vec!["  ".to_string(); self.columns()], end: self.rule.end.clone(), ..like.clone() };
        row.closed();
        match at.checked_sub(1) {
            Some(i) => self.body.insert(i.min(self.body.len()), row),
            None => {
                let old = std::mem::replace(&mut self.head, row);
                self.body.insert(0, old);
            }
        }
    }

    /// An empty column that takes the place `at`.
    pub fn insert_column(&mut self, at: usize) {
        let at = at.min(self.columns());
        for (row, cell) in
            std::iter::once((&mut self.head, "  ")).chain(std::iter::once((&mut self.rule, " --- "))).chain(self.body.iter_mut().map(|r| (r, "  ")))
        {
            // A row that ends before the place shows the new cell empty as it is.
            if at <= row.cells.len() {
                row.cells.insert(at, cell.to_string());
                row.closed();
            }
        }
    }

    /// Takes the row away. `Err` when it is the only one, or when the header would become a row
    /// with more cells than the table has columns, which no table can be.
    pub fn delete_row(&mut self, at: usize) -> Result<(), TextError> {
        if at >= self.rows() || self.body.is_empty() {
            return Err(TextError::Unrepresentable);
        }
        match at.checked_sub(1) {
            Some(i) => {
                self.body.remove(i);
            }
            None => {
                let columns = self.columns();
                if self.body.first().is_some_and(|r| r.cells.len() > columns) {
                    return Err(TextError::Unrepresentable);
                }
                let mut head = self.body.remove(0);
                if head.cells.len() < columns {
                    head.cells.resize(columns, "  ".to_string());
                    head.trail.get_or_insert_with(|| "|".to_string());
                    head.closed();
                }
                self.head = head;
            }
        }
        Ok(())
    }

    /// Takes the column away; the only one stays.
    pub fn delete_column(&mut self, at: usize) {
        if at >= self.columns() || self.columns() == 1 {
            return;
        }
        for row in [&mut self.head, &mut self.rule].into_iter().chain(self.body.iter_mut()) {
            if at < row.cells.len() {
                row.cells.remove(at);
                row.closed();
            }
        }
    }

    /// Gives every line `\n` as its ending: two tables that differ in line endings only are then
    /// equal.
    pub fn unix_endings(&mut self) {
        for row in [&mut self.head, &mut self.rule].into_iter().chain(self.body.iter_mut()) {
            row.end = "\n".to_string();
        }
    }

    fn lines(&self) -> impl Iterator<Item = &Row> {
        [&self.head, &self.rule].into_iter().chain(&self.body)
    }

    /// The source as the lines stand, without a final line ending.
    pub fn source(&self) -> String {
        let eol = if self.rule.end.is_empty() { self.head.end.as_str() } else { self.rule.end.as_str() };
        let eol = if eol.is_empty() { "\n" } else { eol };
        let mut out = String::new();
        let mut lines = self.lines().peekable();
        while let Some(row) = lines.next() {
            row.write(&mut out);
            if lines.peek().is_some() {
                out.push_str(if row.end.is_empty() { eol } else { &row.end });
            }
        }
        out
    }

    /// Whether `other` holds the same cells and alignment.
    fn says(&self, other: &Table) -> bool {
        self.rows() == other.rows()
            && self.columns() == other.columns()
            && (0..self.columns()).all(|c| self.align(c) == other.align(c) && (0..self.rows()).all(|r| self.cell(r, c) == other.cell(r, c)))
    }
}

/// The source of a table (no final line ending): its lines as they stand, or with their outer
/// pipes where a line would else not be read as a row. `Err` when it would not read back as the
/// same table.
pub fn write_table(table: &Table) -> Result<String, TextError> {
    let reads = |source: &str| read_table(source).is_some_and(|read| read.says(table));
    let source = table.source();
    if reads(&source) {
        return Ok(source);
    }
    let mut piped = table.clone();
    for row in [&mut piped.head, &mut piped.rule].into_iter().chain(piped.body.iter_mut()) {
        row.lead = true;
        row.trail.get_or_insert_with(|| "|".to_string());
    }
    let source = piped.source();
    if reads(&source) { Ok(source) } else { Err(TextError::Unrepresentable) }
}

/// The table that `src` (one block's source) is; `None` when it is none, has more than
/// [`MAX_MODEL_CELLS`] cells, or a viewer would cut its cells another way.
pub fn read_table(src: &str) -> Option<Table> {
    let src = src.trim_end_matches(['\r', '\n']);
    // A lone CR cannot be written back.
    if src.match_indices('\r').any(|(at, _)| src.as_bytes().get(at + 1) != Some(&b'\n')) {
        return None;
    }
    let mut rows = src.split_inclusive('\n').map(|line| {
        let text = line.trim_end_matches(['\r', '\n']);
        Row::read(text, line.get(text.len()..).unwrap_or(""))
    });
    let (head, rule) = (rows.next()?, rows.next()?);
    let columns = rule.cells.len();
    let count = src.split('\n').count();
    if head.cells.len() != columns || columns.saturating_mul(count) > MAX_MODEL_CELLS {
        return None;
    }
    let table = Table { head, rule, body: rows.collect() };

    // The parser says what a viewer shows: the same rows, cut at the same places.
    let same = |a: &str, b: &str| a.trim_matches(|c: char| c.is_ascii_whitespace()) == b.trim_matches(|c: char| c.is_ascii_whitespace());
    let (mut shown, mut column, mut tables, mut depth) = (0usize, 0usize, 0usize, 0usize);
    for (event, span) in Parser::new_ext(src, options()).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                match tag {
                    Tag::Table(aligns) if depth == 0 && aligns.len() == columns && span.end >= src.len() => tables += 1,
                    Tag::TableHead | Tag::TableRow => column = 0,
                    Tag::TableCell => {
                        let mine = table.row(shown).and_then(|r| r.cells.get(column));
                        if !same(mine.map_or("", String::as_str), src.get(span).unwrap_or("x")) {
                            return None;
                        }
                        column += 1;
                    }
                    _ if depth == 0 => return None,
                    _ => {}
                }
                depth += 1;
            }
            Event::End(end) => {
                depth = depth.checked_sub(1)?;
                if matches!(end, TagEnd::TableHead | TagEnd::TableRow) {
                    shown += 1;
                }
            }
            _ if depth == 0 => return None,
            _ => {}
        }
    }
    (tables == 1 && shown == table.rows()).then_some(table)
}
