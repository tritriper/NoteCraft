//! The top-level headings of a page, the addresses of its sections (commands.md §3,
//! `section.replace` matching): levels 1 to 6, ATX or setext, in document order. A heading inside a
//! quote, a list or a `<details>` toggle is not top-level.

use std::ops::Range;

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

use crate::{frontmatter, options};

/// One top-level heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    /// 1 to 6.
    pub level: u8,
    /// The plain text (marks removed), trimmed.
    pub text: String,
    /// The bytes of its line or lines in the file text, the line ending included.
    pub span: Range<usize>,
}

/// The top-level headings of `source`, a whole file or a fragment. Never fails.
pub fn headings(source: &str) -> Vec<Heading> {
    let (_, body) = frontmatter::split_front_matter(source.strip_prefix('\u{FEFF}').unwrap_or(source));
    let base = source.len() - body.len();
    let mut options = options();
    // The front matter is already cut off; a later `---` pair hides no heading.
    options.remove(pulldown_cmark::Options::ENABLE_YAML_STYLE_METADATA_BLOCKS);
    let mut out: Vec<Heading> = Vec::new();
    let mut current: Option<Heading> = None;
    // Positions of the `<details>` not closed yet, and the outermost closed toggles.
    let mut open: Vec<usize> = Vec::new();
    let mut toggles: Vec<Range<usize>> = Vec::new();
    let mut depth = 0usize;
    for (event, span) in Parser::new_ext(body, options).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    if let Tag::Heading { level, .. } = tag {
                        current = Some(Heading { level: level as u8, text: String::new(), span: line_span(body, &span) });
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
        let after = toggles.partition_point(|t| t.start <= h.span.start);
        !after.checked_sub(1).and_then(|i| toggles.get(i)).is_some_and(|t| h.span.start < t.end)
    });
    for h in &mut out {
        h.span = h.span.start + base..h.span.end + base;
    }
    out
}

/// The whole lines that `span` touches.
fn line_span(body: &str, span: &Range<usize>) -> Range<usize> {
    let start = body.get(..span.start).and_then(|b| b.rfind(['\n', '\r'])).map_or(0, |i| i + 1);
    let used = body.get(span.clone()).unwrap_or("");
    let end = if used.ends_with(['\n', '\r']) {
        span.end
    } else {
        match body.get(span.end..).and_then(|rest| rest.find('\n')) {
            Some(i) => span.end + i + 1,
            None => body.len(),
        }
    };
    start..end
}

/// Notes the `<details>` tags of one HTML block that starts at `at`; a pair that closes becomes a
/// toggle and swallows the toggles inside it. An unclosed tag hides nothing.
fn scan_toggles(block: &str, at: usize, open: &mut Vec<usize>, toggles: &mut Vec<Range<usize>>) {
    if block.trim_start().starts_with("<!--") {
        return;
    }
    let lower = block.to_ascii_lowercase();
    for (i, _) in lower.match_indices('<') {
        let tag = lower.get(i + 1..).unwrap_or("");
        let named = |name: &str| tag.strip_prefix(name).is_some_and(|r| r.is_empty() || r.starts_with(['>', '/', ' ', '\t', '\r', '\n']));
        if named("details") {
            open.push(at + i);
        } else if named("/details")
            && let Some(start) = open.pop()
        {
            while toggles.last().is_some_and(|t| t.start >= start) {
                toggles.pop();
            }
            toggles.push(start..at + i);
        }
    }
}
