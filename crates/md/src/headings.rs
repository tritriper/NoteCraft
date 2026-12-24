//! The top-level headings of a page, the addresses of its sections (commands.md §3,
//! `section.replace` matching): levels 1 to 6, ATX or setext, in document order. A heading inside a
//! quote, a list or a `<details>` toggle is not top-level. A top-level toggle heading
//! (`<details data-heading="n">`) has no address, but it ends sections like a heading of level n.

use std::ops::Range;

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

use crate::{frontmatter, options};

/// A closed outermost `<details>` pair, up to its closing tag.
struct Toggle {
    span: Range<usize>,
    /// The level of a toggle heading.
    level: Option<u8>,
}

/// One top-level heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    /// 1 to 6.
    pub level: u8,
    /// The plain text (marks removed), trimmed.
    pub text: String,
    /// The bytes of its line or lines in the file text, the line ending included.
    pub span: Range<usize>,
    /// A toggle heading: it has no text here and no address; only `marks` reports it.
    pub toggle: bool,
}

/// A stretch of a body that is read differently from the text around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stretch {
    /// A code block, inside this many quotes.
    Code { quotes: usize },
    /// A heading of any level.
    Heading,
}

/// Where the code blocks and headings of `body` (a file without its front matter) stand, at any
/// depth: in quotes, list items and toggles too. In order, none inside another. Never fails.
pub fn code_and_headings(body: &str) -> Vec<(Range<usize>, Stretch)> {
    let mut out = Vec::new();
    let mut quotes = 0usize;
    for (event, span) in Parser::new_ext(body, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::BlockQuote(_)) => quotes += 1,
            Event::End(TagEnd::BlockQuote(_)) => quotes = quotes.saturating_sub(1),
            Event::Start(Tag::CodeBlock(_)) => out.push((span, Stretch::Code { quotes })),
            Event::Start(Tag::Heading { .. }) => out.push((span, Stretch::Heading)),
            _ => {}
        }
    }
    out
}

/// The top-level headings of `source`, a whole file or a fragment. Never fails.
pub fn headings(source: &str) -> Vec<Heading> {
    let mut out = marks(source);
    out.retain(|h| !h.toggle);
    out
}

/// What bounds the sections of `source`: its top-level headings and toggle headings, in order.
/// Never fails.
pub fn marks(source: &str) -> Vec<Heading> {
    let (_, body) = frontmatter::split_front_matter(source.strip_prefix('\u{FEFF}').unwrap_or(source));
    let base = source.len() - body.len();
    let lines = LineStarts::new(body);
    let mut out: Vec<Heading> = Vec::new();
    let mut current: Option<Heading> = None;
    // Positions of the `<details>` not closed yet, and the outermost closed toggles.
    let mut open: Vec<(usize, Option<u8>)> = Vec::new();
    let mut toggles: Vec<Toggle> = Vec::new();
    let mut depth = 0usize;
    for (event, span) in Parser::new_ext(body, options()).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    if let Tag::Heading { level, .. } = tag {
                        current = Some(Heading { level: level as u8, text: String::new(), span: lines.span(body, &span), toggle: false });
                    } else if matches!(tag, Tag::HtmlBlock) {
                        scan_toggles(body.get(span.clone()).unwrap_or(""), span.start, &mut open, &mut toggles);
                    }
                }
                depth += 1;
            }
            Event::End(end) => {
                depth = depth.saturating_sub(1);
                if depth == 0
                    && matches!(end, TagEnd::Heading(_))
                    && let Some(mut h) = current.take()
                {
                    h.text = h.text.trim().to_string();
                    out.push(h);
                }
            }
            Event::Text(t) | Event::Code(t) => {
                if let Some(h) = current.as_mut() {
                    h.text.push_str(&t);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some(h) = current.as_mut() {
                    h.text.push(' ');
                }
            }
            _ => {}
        }
    }
    // The toggles are disjoint and in order, so each heading needs one binary search.
    out.retain(|h| {
        let after = toggles.partition_point(|t| t.span.start <= h.span.start);
        !after.checked_sub(1).and_then(|i| toggles.get(i)).is_some_and(|t| h.span.start < t.span.end)
    });
    // Only toggle headings need their line; plain toggles only hide what they hold.
    out.extend(toggles.iter().filter_map(|t| {
        let level = t.level?;
        let span = lines.span(body, &(t.span.start..t.span.start + 1));
        Some(Heading { level, text: String::new(), span, toggle: true })
    }));
    out.sort_by_key(|h| h.span.start);
    for h in &mut out {
        h.span = h.span.start + base..h.span.end + base;
    }
    out
}

/// Where each line of a text starts, found once, so that a line lookup is a binary search instead
/// of a scan of the text (a page may hold many thousands of headings or toggles).
struct LineStarts(Vec<usize>);

impl LineStarts {
    /// A line starts at 0 and after each `\n`, and after each `\r` not followed by `\n`.
    fn new(body: &str) -> LineStarts {
        let bytes = body.as_bytes();
        let mut starts = vec![0];
        for (i, b) in bytes.iter().enumerate() {
            let ends = *b == b'\n' || (*b == b'\r' && bytes.get(i + 1) != Some(&b'\n'));
            if ends {
                starts.push(i + 1);
            }
        }
        LineStarts(starts)
    }

    /// The whole lines that `span` touches, the last line ending included.
    fn span(&self, body: &str, span: &Range<usize>) -> Range<usize> {
        let starts = &self.0;
        let start = starts.partition_point(|&s| s <= span.start).checked_sub(1).and_then(|i| starts.get(i)).copied().unwrap_or(0);
        let used = body.get(span.clone()).unwrap_or("");
        // A span that ends with its line ending stops there; otherwise its line runs on to the
        // next line start.
        let at = if used.ends_with(['\n', '\r']) { starts.partition_point(|&s| s < span.end) } else { starts.partition_point(|&s| s <= span.end) };
        let end = starts.get(at).copied().unwrap_or(body.len());
        start..end
    }
}

/// Notes the `<details>` tags of one HTML block that starts at `at`; a pair that closes becomes a
/// toggle and swallows the toggles inside it. An unclosed tag hides nothing.
fn scan_toggles(block: &str, at: usize, open: &mut Vec<(usize, Option<u8>)>, toggles: &mut Vec<Toggle>) {
    if block.trim_start().starts_with("<!--") {
        return;
    }
    let lower = block.to_ascii_lowercase();
    for (i, _) in lower.match_indices('<') {
        let tag = lower.get(i + 1..).unwrap_or("");
        let named = |name: &str| tag.strip_prefix(name).is_some_and(|r| r.is_empty() || r.starts_with(['>', '/', ' ', '\t', '\r', '\n']));
        if named("details") {
            open.push((at + i, heading_level(tag)));
        } else if named("/details")
            && let Some((start, level)) = open.pop()
        {
            while toggles.last().is_some_and(|t| t.span.start >= start) {
                toggles.pop();
            }
            toggles.push(Toggle { span: start..at + i, level });
        }
    }
}

/// Where the tag whose text starts `tag` ends: at `>`, or at a `<` when it is never closed, neither
/// inside quotes. A quote left open runs on until a later tag closes it, so few scans go far and a
/// block of unclosed tags stays linear.
fn tag_end(tag: &str) -> usize {
    let mut quote = None;
    for (i, b) in tag.bytes().enumerate() {
        match (quote, b) {
            (None, b'<' | b'>') => return i,
            (None, b'"' | b'\'') => quote = Some(b),
            (Some(q), _) if q == b => quote = None,
            _ => {}
        }
    }
    tag.len()
}

/// The level in the `data-heading="n"` attribute of the tag whose text (lower case, after `<`)
/// starts `tag`; `None` for a plain toggle.
fn heading_level(tag: &str) -> Option<u8> {
    let attributes = tag.get(..tag_end(tag)).unwrap_or("");
    attributes.match_indices("data-heading").find_map(|(i, name)| {
        if !attributes.get(..i)?.ends_with(|c: char| c.is_ascii_whitespace()) {
            return None;
        }
        let value = attributes.get(i + name.len()..)?.trim_start().strip_prefix('=')?.trim_start();
        let value = value.strip_prefix(['"', '\'']).unwrap_or(value);
        value.chars().next()?.to_digit(10).filter(|n| (1..=6).contains(n)).map(|n| n as u8)
    })
}
