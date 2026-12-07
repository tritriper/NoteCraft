//! NoteCraft Markdown (layer L2): reads and writes pages as Markdown with a front matter header,
//! so a file edited by hand reads back correctly.
//!
//! Prototype (US-L0-14, ADR 0011): a document is its source text plus the top-level blocks found
//! by `pulldown-cmark`, each with the byte span it occupies. Writing re-emits the source and only
//! replaces blocks that were edited, so an untouched file is byte-identical and an edit changes
//! nothing outside its own block (file-format.md §1: unchanged blocks keep their source text).
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod frontmatter;

use std::ops::Range;

use pulldown_cmark::{BlockQuoteKind, Event, Options, Parser, Tag};

/// What a top-level block is, in the terms of file-format.md §4.5. Anything NoteCraft does not
/// map is `Other` and stays verbatim (a raw block).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockKind {
    /// The YAML header between `---` lines at the top of the file.
    FrontMatter,
    Paragraph,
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

/// A parsed Markdown file.
#[derive(Debug, Clone)]
pub struct Document {
    source: String,
    blocks: Vec<Block>,
    /// Replacement text per block (with the original line ending kept), `None` when untouched.
    edits: Vec<Option<String>>,
}

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
}

fn kind_of(tag: &Tag<'_>, text: &str) -> BlockKind {
    match tag {
        Tag::Paragraph => BlockKind::Paragraph,
        Tag::Heading { .. } => BlockKind::Heading,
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

impl Document {
    /// Reads any text; never fails. Spans that the parser reports out of order or off a `char`
    /// boundary are dropped, so the source is always reproduced.
    pub fn parse(source: &str) -> Self {
        let mut blocks: Vec<Block> = Vec::new();
        let mut depth = 0usize;
        let mut floor = 0usize;
        let mut push = |kind: BlockKind, span: Range<usize>| {
            let ok = span.start >= floor && span.start <= span.end && source.is_char_boundary(span.start) && source.is_char_boundary(span.end);
            if ok {
                floor = span.end;
                blocks.push(Block { kind, span });
            }
        };
        for (event, span) in Parser::new_ext(source, options()).into_offset_iter() {
            match event {
                Event::Start(tag) => {
                    if depth == 0 {
                        let text = source.get(span.clone()).unwrap_or("");
                        push(kind_of(&tag, text), span);
                    }
                    depth += 1;
                }
                Event::End(_) => depth = depth.saturating_sub(1),
                Event::Rule if depth == 0 => push(BlockKind::Divider, span),
                _ => {}
            }
        }
        let edits = vec![None; blocks.len()];
        Self { source: source.to_owned(), blocks, edits }
    }

    /// The top-level blocks, in source order.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// The original text of block `index`.
    pub fn block_text(&self, index: usize) -> Option<&str> {
        self.source.get(self.blocks.get(index)?.span.clone())
    }

    /// Replaces the text of block `index`; the block's own trailing line ending is kept. Returns
    /// `false` when there is no such block.
    pub fn replace_block(&mut self, index: usize, text: &str) -> bool {
        let Some(original) = self.block_text(index) else { return false };
        let ending = ["\r\n", "\n", "\r"].into_iter().find(|e| original.ends_with(e)).unwrap_or("");
        let mut replacement = text.trim_end_matches(['\r', '\n']).to_owned();
        replacement.push_str(ending);
        match self.edits.get_mut(index) {
            Some(slot) => {
                *slot = Some(replacement);
                true
            }
            None => false,
        }
    }

    /// The file text: the source with edited blocks replaced and everything else untouched.
    pub fn write(&self) -> String {
        let mut out = String::with_capacity(self.source.len());
        let mut at = 0usize;
        for (block, edit) in self.blocks.iter().zip(&self.edits) {
            out.push_str(self.source.get(at..block.span.start).unwrap_or(""));
            match edit {
                Some(text) => out.push_str(text),
                None => out.push_str(self.source.get(block.span.clone()).unwrap_or("")),
            }
            at = block.span.end;
        }
        out.push_str(self.source.get(at..).unwrap_or(""));
        out
    }
}
