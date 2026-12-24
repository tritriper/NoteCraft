//! The text model of paragraphs and headings 1 to 3 (US-L1-03, file-format.md §4.5).
//!
//! The text of a block is its inline Markdown as it stands in the file (marks are not parsed
//! here, US-L1-14). Reading accepts ATX and setext headings; a changed heading is written as ATX.
//! Writing checks that the text reads back as the same block: text that would start another kind
//! of block (a lone `#`, a leading `-`) gets a backslash in front, and text that cannot be made
//! to read back is refused. Per file-format §4.5: an empty paragraph is written `&nbsp;` (an empty
//! block cannot exist in a file), trailing spaces typed at the end of a block are written as typed,
//! and typed text that looks like a written form (`&nbsp;` alone, a leading `&#32;`, `\# x`) is
//! escaped in turn (`\&nbsp;`, `\&#32;`, `\\# x`).

use crate::{BlockKind, Document, MAX_LINE_BYTES};

/// What a text block is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKind {
    Paragraph,
    /// Level 1 to 3.
    Heading(u8),
}

/// A paragraph or heading and its inline Markdown source text (line breaks as `\n`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextBlock {
    pub kind: TextKind,
    pub text: String,
}

/// Why a text cannot be written as a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextError {
    /// A heading is one line.
    LineBreak,
    /// A blank line would split a paragraph in two.
    BlankLine,
    /// The text has the form the file keeps for an image, an attachment or an embedded view.
    ReservedForm,
    /// The text would not read back as the block it is written for.
    Unrepresentable,
    /// A line is over 1 MiB (file-format §10).
    LineTooLong,
}

impl TextError {
    /// A stable word for `details.reason`.
    pub fn reason(self) -> &'static str {
        match self {
            TextError::LineBreak => "line_break",
            TextError::BlankLine => "blank_line",
            TextError::ReservedForm => "reserved_form",
            TextError::Unrepresentable => "unrepresentable",
            TextError::LineTooLong => "line_too_long",
        }
    }
}

/// The empty paragraph's written form (file-format §4.5).
const EMPTY_PARAGRAPH: &str = "&nbsp;";

/// Whether the text is the empty paragraph's marker behind any number of backslashes.
fn is_nbsp_run(t: &str) -> bool {
    t.trim_start_matches('\\') == EMPTY_PARAGRAPH
}

/// Whether the text is a character reference of a space or tab behind any number of backslashes.
fn is_ref_run(t: &str) -> bool {
    is_ref_lead(t.trim_start_matches('\\'))
}

/// The text as it is written at the end of a block: as typed (file-format §4.5 and §8).
fn written_end(text: &str) -> String {
    text.to_string()
}

fn strip_ending(s: &str) -> &str {
    s.trim_end_matches(['\r', '\n'])
}

/// Paragraphs that are an image, an attachment link or an embedded view: raw blocks in this story.
fn is_special(text: &str) -> bool {
    let t = text.trim();
    t.starts_with("![")
        || t.contains("\"notecraft:view")
        || (t.starts_with('[') && !t.contains('\n') && t.rsplit_once("](").is_some_and(|(_, dest)| is_attachment(dest)))
}

/// Whether what follows `](` leads to a file under `attachments/` of the workspace: a relative
/// path, not an address with a scheme (`https://host/user-attachments/...`).
fn is_attachment(dest: &str) -> bool {
    let dest = dest.trim_start_matches([' ', '<']);
    let first = dest.split(['/', '?', '#', ' ', ')']).next().unwrap_or("");
    !first.contains(':') && dest.contains("attachments/")
}

fn read_heading(src: &str) -> Option<TextBlock> {
    let normal = src.replace("\r\n", "\n");
    let body = strip_ending(&normal);
    let lines: Vec<&str> = body.split('\n').collect();
    let first = lines.first()?.trim_start_matches(' ');
    if first.starts_with('#') {
        if lines.len() != 1 {
            return None;
        }
        let hashes = first.chars().take_while(|c| *c == '#').count();
        let rest = first.get(hashes..)?;
        if !(1..=3).contains(&hashes) || !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
            return None;
        }
        let rest = rest.trim_start_matches([' ', '\t']);
        let end = rest.trim_end_matches([' ', '\t']);
        let text = if end.ends_with('#') {
            let before = end.trim_end_matches('#');
            if before.is_empty() || before.ends_with([' ', '\t']) { before.trim_end_matches([' ', '\t']) } else { rest }
        } else {
            rest
        };
        return Some(TextBlock { kind: TextKind::Heading(u8::try_from(hashes).ok()?), text: text.to_string() });
    }
    let (underline, content) = lines.split_last()?;
    let level = match underline.trim().chars().next()? {
        '=' => 1,
        '-' => 2,
        _ => return None,
    };
    let text: Vec<&str> = content.iter().map(|l| l.trim()).collect();
    Some(TextBlock { kind: TextKind::Heading(level), text: text.join(" ") })
}

/// A heading text that ends in `#`, apart from trailing spaces: what stands before the last `#`
/// without its backslashes, how many those are, and the spaces after it. `None` unless that `#`,
/// written bare, would read as the closing mark of the heading.
fn closing_hash(text: &str) -> Option<(&str, usize, &str)> {
    let body = text.trim_end_matches([' ', '\t']);
    let before = body.strip_suffix('#')?;
    let core = before.trim_end_matches('\\');
    let mark_from = core.trim_end_matches('#');
    let closes = mark_from.is_empty() || mark_from.ends_with([' ', '\t']);
    closes.then(|| (core, before.len() - core.len(), text.get(body.len()..).unwrap_or("")))
}

/// A heading's text as the file writes it: one backslash more before a last `#` that would read
/// as the closing mark (file-format §4.5: the escape is in the file only).
fn escape_hash(text: &str) -> String {
    match closing_hash(text) {
        Some((core, slashes, tail)) => format!("{core}{}#{tail}", "\\".repeat(slashes + 1)),
        None => text.to_string(),
    }
}

/// The inverse of `escape_hash`.
fn unescape_hash(text: String) -> String {
    match closing_hash(&text) {
        Some((core, slashes, tail)) if slashes > 0 => format!("{core}{}#{tail}", "\\".repeat(slashes - 1)),
        _ => text,
    }
}

/// Whether a line of `text` is over [`MAX_LINE_BYTES`].
pub(crate) fn has_long_line(text: &str) -> bool {
    text.len() > MAX_LINE_BYTES && text.split(['\n', '\r']).any(|line| line.len() > MAX_LINE_BYTES)
}

pub(crate) fn read(kind: BlockKind, src: &str) -> Option<TextBlock> {
    if has_long_line(src) {
        return None;
    }
    match kind {
        BlockKind::Paragraph => {
            // The first line's indentation is in the block's source, not in its text.
            let text = strip_ending(src).trim_start_matches([' ', '\t']).replace("\r\n", "\n");
            if is_special(&text) {
                None
            } else if text == EMPTY_PARAGRAPH {
                Some(TextBlock { kind: TextKind::Paragraph, text: String::new() })
            } else if let Some(rest) = text.strip_prefix('\\').filter(|r| is_nbsp_run(r)) {
                Some(TextBlock { kind: TextKind::Paragraph, text: rest.to_string() })
            } else {
                Some(TextBlock { kind: TextKind::Paragraph, text: unescape_lines(&text) })
            }
        }
        BlockKind::Heading => read_heading(src).map(|mut h| {
            h.text = unescape_hash(match h.text.strip_prefix('\\').filter(|r| is_ref_run(r)) {
                Some(r) => r.to_string(),
                None => unref_lead(&h.text),
            });
            h
        }),
        _ => None,
    }
}

fn block_kind(kind: TextKind) -> BlockKind {
    match kind {
        TextKind::Paragraph => BlockKind::Paragraph,
        TextKind::Heading(_) => BlockKind::Heading,
    }
}

/// Whether `source` alone reads back as exactly the block `want`.
fn reads_back(source: &str, want: &TextBlock) -> bool {
    let doc = Document::parse(&format!("{source}\n"));
    doc.len() == 1 && doc.kind(0) == Some(block_kind(want.kind)) && doc.text_block(0).as_ref() == Some(want)
}

/// The text with its first character written as a character reference when that character is a
/// space or tab (`&#32;`, `&#9;`): a CommonMark viewer shows the space and the file keeps it.
fn lead_fixed(t: &str) -> Option<String> {
    let first = t.chars().next()?;
    let reference = match first {
        ' ' => "&#32;",
        '\t' => "&#9;",
        _ => return None,
    };
    Some(format!("{reference}{}", t.get(first.len_utf8()..)?))
}

/// A leading character reference (`&#32;`, `&#9;`) as the space or tab it stands for.
fn unref_lead(t: &str) -> String {
    if let Some(rest) = t.strip_prefix("&#32;") {
        format!(" {rest}")
    } else if let Some(rest) = t.strip_prefix("&#9;") {
        format!("\t{rest}")
    } else {
        t.to_string()
    }
}

/// Whether the line starts with the character reference of a space or tab.
fn is_ref_lead(line: &str) -> bool {
    line.starts_with("&#32;") || line.starts_with("&#9;")
}

/// The length of the backslashes after a leading number and whether `.` or `)` follows them.
fn number_backslashes(line: &str) -> Option<(usize, usize)> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let rest = line.get(digits..)?;
    let slashes = rest.chars().take_while(|c| *c == '\\').count();
    rest.get(slashes..)?.starts_with(['.', ')']).then_some((digits, slashes))
}

/// Whether `text` (one paragraph source) is read as exactly that paragraph by this reader, before
/// any unescaping.
fn reads_plain(text: &str) -> bool {
    let doc = Document::parse(&format!("{text}\n"));
    doc.len() == 1
        && doc.kind(0) == Some(BlockKind::Paragraph)
        && doc.block_text(0).is_some_and(|raw| strip_ending(raw).replace("\r\n", "\n") == text)
        && !is_special(text)
}

/// Whether line `i` of a paragraph, written as it is, would not stay a plain line of the paragraph
/// (it starts a block, ends the paragraph, is a setext underline, or starts with a space that a
/// viewer strips). The first line is judged alone; a later one after a plain line.
fn needs_escape(line: &str, i: usize) -> bool {
    if line.starts_with([' ', '\t']) || is_ref_lead(line) {
        return true;
    }
    // Text that looks like an escape written by us (`\# x`, `1\. x`) is escaped in turn.
    // A loop, not a recursion: the run of backslashes is as long as the input.
    let rest = line.trim_start_matches('\\');
    if rest.len() != line.len() {
        if rest.starts_with([' ', '\t']) || is_ref_lead(rest) || number_backslashes(rest).is_some_and(|(_, n)| n > 0) {
            return true;
        }
        if rest.chars().next().is_some_and(|c| c.is_ascii_punctuation() || c.is_ascii_digit())
            && !if i == 0 { reads_plain(rest) } else { reads_plain(&format!("x\n{rest}")) }
        {
            return true;
        }
    } else if number_backslashes(line).is_some_and(|(_, n)| n > 0) {
        return true;
    }
    let candidate = line.chars().next().is_some_and(|c| c.is_ascii_punctuation() || c.is_ascii_digit());
    candidate && !if i == 0 { reads_plain(line) } else { reads_plain(&format!("x\n{line}")) }
}

/// The line with a CommonMark escape where it would start another block: a character reference
/// for a leading space or tab (`&#32;x`), a backslash before the `.` or `)` of a leading number
/// (`1\. x`), else before the first character when that is ASCII punctuation (`\- x`, `\# x`).
fn escape_line(line: &str) -> Option<String> {
    if let Some(t) = lead_fixed(line) {
        return Some(t);
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 {
        let rest = line.get(digits..)?;
        let slashes = rest.chars().take_while(|c| *c == '\\').count();
        return rest.get(slashes..)?.starts_with(['.', ')']).then(|| format!("{}\\{rest}", line.get(..digits).unwrap_or("")));
    }
    line.chars().next().filter(char::is_ascii_punctuation).map(|_| format!("\\{line}"))
}

/// The inverse of `escape_line` for one line: only an escape that was needed is removed.
pub(crate) fn unescape_line(line: &str, i: usize) -> String {
    let lead = unref_lead(line);
    if lead != line {
        return lead;
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let plain = if digits > 0 {
        line.get(digits..)
            .and_then(|r| r.strip_prefix('\\'))
            .filter(|r| r.trim_start_matches('\\').starts_with(['.', ')']))
            .map(|r| format!("{}{r}", line.get(..digits).unwrap_or("")))
    } else {
        line.strip_prefix('\\').filter(|r| r.chars().next().is_some_and(|c| c.is_ascii_punctuation())).map(str::to_string)
    };
    match plain {
        Some(p) if needs_escape(&p, i) => p,
        _ => line.to_string(),
    }
}

fn unescape_lines(text: &str) -> String {
    text.split('\n').enumerate().map(|(i, l)| unescape_line(l, i)).collect::<Vec<_>>().join("\n")
}

fn escape_lines(text: &str) -> Option<String> {
    if is_nbsp_run(text) {
        return Some(format!("\\{text}"));
    }
    let mut out = Vec::new();
    for (i, l) in text.split('\n').enumerate() {
        out.push(if needs_escape(l, i) { escape_line(l)? } else { l.to_string() });
    }
    Some(out.join("\n"))
}

pub(crate) fn has_blank_line(text: &str) -> bool {
    text.contains('\n') && text.split('\n').any(|l| l.trim().is_empty())
}

/// The source of a text block, and the text the block then holds (the given text: every escape
/// that keeps it from reading as something else is in the source only). `Err` when no form reads
/// back.
pub fn render_text(kind: TextKind, text: &str) -> Result<(String, String), TextError> {
    let text = &written_end(text);
    if text.contains('\r') {
        return Err(TextError::Unrepresentable);
    }
    if has_long_line(text) {
        return Err(TextError::LineTooLong);
    }
    match kind {
        TextKind::Heading(level) => {
            if !(1..=3).contains(&level) {
                return Err(TextError::Unrepresentable);
            }
            if text.contains('\n') {
                return Err(TextError::LineBreak);
            }
            let written = escape_hash(text);
            let mut tries = vec![written.clone()];
            tries.extend(lead_fixed(&written));
            if is_ref_run(text) {
                tries.push(format!("\\{written}"));
            }
            let want = TextBlock { kind, text: text.to_string() };
            for t in tries {
                let source = if t.is_empty() { "#".repeat(usize::from(level)) } else { format!("{} {t}", "#".repeat(usize::from(level))) };
                if reads_back(&source, &want) {
                    return Ok((source, text.to_string()));
                }
            }
            Err(TextError::Unrepresentable)
        }
        TextKind::Paragraph => {
            if text.is_empty() {
                return Ok((EMPTY_PARAGRAPH.to_string(), String::new()));
            }
            if has_blank_line(text) {
                return Err(TextError::BlankLine);
            }
            // The escaped form first: a viewer must show the text as typed, whatever this reader accepts.
            let mut tries: Vec<String> = escape_lines(text).into_iter().filter(|e| e != text).collect();
            tries.push(text.to_string());
            let want = TextBlock { kind, text: text.to_string() };
            for source in tries {
                if reads_back(&source, &want) {
                    return Ok((source, text.to_string()));
                }
            }
            Err(if is_special(text) { TextError::ReservedForm } else { TextError::Unrepresentable })
        }
    }
}

impl Document {
    /// The paragraph or heading 1 to 3 at `pos`; `None` for any other block (a raw block).
    pub fn text_block(&self, pos: usize) -> Option<TextBlock> {
        read(self.kind(pos)?, self.block_text(pos)?)
    }

    /// Makes the block at `pos` a text block of `kind` holding `text`. Returns the text the block
    /// holds now (see [`render_text`]). Nothing changes on `Err`, or when `pos` is not a text block
    /// or a block that can be replaced.
    pub fn set_text_block(&mut self, pos: usize, kind: TextKind, text: &str) -> Result<String, TextError> {
        let (source, held) = render_text(kind, text)?;
        if self.replace_block_as(pos, block_kind(kind), &source) { Ok(held) } else { Err(TextError::Unrepresentable) }
    }

    /// Inserts a new text block at `pos`. Returns the text it holds.
    pub fn insert_text_block(&mut self, pos: usize, kind: TextKind, text: &str) -> Result<String, TextError> {
        let (source, held) = render_text(kind, text)?;
        if self.insert_block(pos, block_kind(kind), &source) { Ok(held) } else { Err(TextError::Unrepresentable) }
    }
}
