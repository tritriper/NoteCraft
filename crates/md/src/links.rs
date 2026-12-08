//! Minimal rewrite of inline link destinations (file-format §4.6, US-L1-02). Only the bytes of a
//! destination change. Images, autolinks, reference-style links and definitions, code and the front
//! matter are never offered. A destination the parser reads differently from its bytes (an entity or
//! a backslash escape inside it) is not offered either, so it can never be mangled.

use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};

/// More inline links than the caller allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooManyLinks;

impl std::fmt::Display for TooManyLinks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("too many links")
    }
}

impl std::error::Error for TooManyLinks {}

/// Where the raw destination of the inline link whose text ends at `at` sits, as a range of
/// `body`, and whether it is written in angle brackets.
fn destination(body: &str, at: usize) -> Option<(Range<usize>, bool)> {
    let bytes = body.as_bytes();
    if bytes.get(at) != Some(&b']') || bytes.get(at + 1) != Some(&b'(') {
        return None;
    }
    let mut i = at + 2;
    while matches!(bytes.get(i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        i += 1;
    }
    if bytes.get(i) == Some(&b'<') {
        let start = i + 1;
        let len = bytes.get(start..)?.iter().position(|&b| b == b'>' || b == b'\n' || b == b'<')?;
        let end = start + len;
        return (bytes.get(end) == Some(&b'>')).then_some((start..end, true));
    }
    let start = i;
    let mut depth = 0usize;
    while let Some(&b) = bytes.get(i) {
        match b {
            b' ' | b'\t' | b'\n' | b'\r' => break,
            b'(' => depth += 1,
            b')' if depth == 0 => break,
            b')' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    (i > start).then_some((start..i, false))
}

/// What to write for the new destination `new` where the old one was (`angle`: in angle
/// brackets): `new` as it is when it can stand there, `<new>` when only angle brackets can hold
/// it, `None` when nothing can (a `<`, `>` or line break in it).
fn adapt(new: &str, angle: bool) -> Option<String> {
    if new.contains(['>', '<', '\n', '\r']) {
        return None;
    }
    if angle || plain_fits(new) { Some(new.to_string()) } else { Some(format!("<{new}>")) }
}

/// Whether `new` can stand without angle brackets: no white space or control character, balanced
/// parentheses, not empty.
fn plain_fits(new: &str) -> bool {
    let mut depth = 0usize;
    for c in new.chars() {
        match c {
            c if c.is_whitespace() || c.is_control() => return false,
            '(' => depth += 1,
            ')' => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return false,
            },
            _ => {}
        }
    }
    depth == 0 && !new.is_empty()
}

/// Offers the destination of every inline link `[text](destination "title")` in `text` to `f`,
/// in order, and replaces the ones for which `f` returns a new destination. `Ok(None)`: nothing
/// changed. More than `max_links` links in the file is an error: nothing is rewritten then.
pub fn rewrite_link_destinations(text: &str, max_links: usize, f: &mut dyn FnMut(&str) -> Option<String>) -> Result<Option<String>, TooManyLinks> {
    // A byte order mark is no part of the Markdown; offsets are shifted back by it.
    let bom = if text.starts_with('\u{FEFF}') { '\u{FEFF}'.len_utf8() } else { 0 };
    let body = text.get(bom..).unwrap_or("");
    if !body.contains("](") {
        return Ok(None);
    }
    let options = pulldown_cmark::Options::ENABLE_TABLES
        | pulldown_cmark::Options::ENABLE_TASKLISTS
        | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
        | pulldown_cmark::Options::ENABLE_FOOTNOTES
        | pulldown_cmark::Options::ENABLE_GFM
        | pulldown_cmark::Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut count = 0usize;
    // The link being read: where its text ends so far, and what the parser made of its destination.
    let mut open: Option<(usize, String)> = None;
    for (event, span) in Parser::new_ext(body, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { link_type: LinkType::Inline, dest_url, .. }) => {
                count += 1;
                if count > max_links {
                    return Err(TooManyLinks);
                }
                open = Some((span.start + 1, dest_url.to_string()));
            }
            Event::End(TagEnd::Link) => {
                let Some((at, parsed)) = open.take() else { continue };
                let Some((range, angle)) = destination(body, at) else { continue };
                let Some(raw) = body.get(range.clone()) else { continue };
                if raw != parsed {
                    continue;
                }
                if let Some(new) = f(raw)
                    && new != raw
                    && let Some(written) = adapt(&new, angle)
                {
                    edits.push((range, written));
                }
            }
            _ => {
                if let Some((end, _)) = open.as_mut() {
                    *end = (*end).max(span.end);
                }
            }
        }
    }
    if edits.is_empty() {
        return Ok(None);
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(text.get(..bom).unwrap_or(""));
    let mut from = 0usize;
    for (range, new) in edits {
        out.push_str(body.get(from..range.start).unwrap_or(""));
        out.push_str(&new);
        from = range.end;
    }
    out.push_str(body.get(from..).unwrap_or(""));
    Ok(Some(out))
}

/// A link-like destination of a file and whether [`rewrite_link_destinations`] offers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    /// The destination as the parser reads it.
    pub dest: String,
    /// An inline link whose bytes equal what the parser reads: the rewrite offers it.
    pub offered: bool,
}

/// Every destination a Markdown file holds that links to something: inline links, images, and the
/// definitions of reference-style links. More than `max_links` of them is an error. Used to tell
/// which links a rewrite leaves alone (rule 15).
pub fn destinations(text: &str, max_links: usize) -> Result<Vec<Destination>, TooManyLinks> {
    let bom = if text.starts_with('\u{FEFF}') { '\u{FEFF}'.len_utf8() } else { 0 };
    let body = text.get(bom..).unwrap_or("");
    if !body.contains("](") && !body.contains("]:") {
        return Ok(Vec::new());
    }
    let options = pulldown_cmark::Options::ENABLE_TABLES
        | pulldown_cmark::Options::ENABLE_TASKLISTS
        | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
        | pulldown_cmark::Options::ENABLE_FOOTNOTES
        | pulldown_cmark::Options::ENABLE_GFM
        | pulldown_cmark::Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut out: Vec<Destination> = Vec::new();
    let mut open: Option<(usize, String)> = None;
    let mut iter = Parser::new_ext(body, options).into_offset_iter();
    for (event, span) in iter.by_ref() {
        match event {
            Event::Start(Tag::Link { link_type: LinkType::Inline, dest_url, .. }) => {
                open = Some((span.start + 1, dest_url.to_string()));
            }
            Event::End(TagEnd::Link) => {
                let Some((at, parsed)) = open.take() else { continue };
                let offered = destination(body, at).and_then(|(range, _)| body.get(range)).is_some_and(|raw| raw == parsed);
                out.push(Destination { dest: parsed, offered });
            }
            Event::Start(Tag::Image { dest_url, .. }) => out.push(Destination { dest: dest_url.to_string(), offered: false }),
            _ => {
                if let Some((end, _)) = open.as_mut() {
                    *end = (*end).max(span.end);
                }
            }
        }
        if out.len() > max_links {
            return Err(TooManyLinks);
        }
    }
    for (_, def) in iter.reference_definitions().iter() {
        out.push(Destination { dest: def.dest.to_string(), offered: false });
        if out.len() > max_links {
            return Err(TooManyLinks);
        }
    }
    Ok(out)
}
