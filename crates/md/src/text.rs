//! The text model of paragraphs and headings 1 to 3 (US-L1-03, file-format.md §4.5).
//!
//! The text of a block is its inline Markdown as it stands in the file (marks are not parsed
//! here, US-L1-14). Reading accepts ATX and setext headings; a changed heading is written as ATX.
//! Writing checks that the text reads back as the same block: text that would start another kind
//! of block (a lone `#`, a leading `-`) gets a backslash in front, and text that cannot be made
//! to read back is refused. Two forms are chosen here: an empty paragraph is written `&nbsp;`
//! (an empty block cannot exist in a file), and trailing spaces typed at the end of a block are
//! kept, so typing a space and then a letter does not lose the space.

use crate::{BlockKind, Document};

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
    /// The text would not read back as the block it is written for (a blank line inside a
    /// paragraph, for one).
    Unrepresentable,
}

/// The empty paragraph's written form. PENDING SPEC ANSWER (US-L1-03): an empty block cannot
/// exist in a file; this is the only place that chooses the form.
const EMPTY_PARAGRAPH: &str = "&nbsp;";

/// The text as it is written at the end of a block. PENDING SPEC ANSWER (US-L1-03): file-format §8
/// says "no trailing spaces", but a space typed at the end must survive until the next letter, so
/// it is kept. Trimming here (`text.trim_end_matches([' ', '\t']).to_string()`) is the one-line
/// change if the spec says so.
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
        || (t.starts_with('[') && !t.contains('\n') && t.contains("](") && t.contains("attachments/"))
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

fn read(kind: BlockKind, src: &str) -> Option<TextBlock> {
    match kind {
        BlockKind::Paragraph => {
            let text = strip_ending(src).replace("\r\n", "\n");
            if is_special(&text) {
                None
            } else if text == EMPTY_PARAGRAPH {
                Some(TextBlock { kind: TextKind::Paragraph, text: String::new() })
            } else {
                Some(TextBlock { kind: TextKind::Paragraph, text })
            }
        }
        BlockKind::Heading => read_heading(src),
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

/// The source of a text block, and the text the block then holds (the given text, or the given
/// text with a backslash that keeps it from reading as another block). `Err` when no form reads
/// back.
pub fn render_text(kind: TextKind, text: &str) -> Result<(String, String), TextError> {
    let text = &written_end(text);
    if text.contains('\r') {
        return Err(TextError::Unrepresentable);
    }
    match kind {
        TextKind::Heading(level) => {
            if !(1..=3).contains(&level) {
                return Err(TextError::Unrepresentable);
            }
            if text.contains('\n') {
                return Err(TextError::LineBreak);
            }
            let mut tries = vec![text.to_string()];
            if let Some(cut) = text.strip_suffix('#') {
                tries.push(format!("{cut}\\#"));
            }
            for t in tries {
                let source = if t.is_empty() { "#".repeat(usize::from(level)) } else { format!("{} {t}", "#".repeat(usize::from(level))) };
                let want = TextBlock { kind, text: t.clone() };
                if reads_back(&source, &want) {
                    return Ok((source, t));
                }
            }
            Err(TextError::Unrepresentable)
        }
        TextKind::Paragraph => {
            if text.is_empty() {
                return Ok((EMPTY_PARAGRAPH.to_string(), String::new()));
            }
            for t in [text.to_string(), format!("\\{text}")] {
                let want = TextBlock { kind, text: t.clone() };
                if reads_back(&t, &want) {
                    return Ok((t.clone(), t));
                }
            }
            Err(TextError::Unrepresentable)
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
