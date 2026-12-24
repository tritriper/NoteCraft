//! Minimal rewrite of link destinations (file-format §4.6, US-L1-02, gate 2.2). Only the bytes of a
//! destination change. Inline links, inline images and reference definitions are offered;
//! autolinks, reference-style uses, code and the front matter are not. A destination the parser
//! reads differently from its bytes (an entity or a backslash escape inside it) is not offered
//! either, so it can never be mangled.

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

/// Where the raw destination of the reference definition at `span` sits, as a range of `body`, and
/// whether it is written in angle brackets: `[label]: destination "title"`, the destination being
/// on the same line or the next.
fn definition_destination(body: &str, span: &Range<usize>) -> Option<(Range<usize>, bool)> {
    let bytes = body.as_bytes();
    let head = body.get(span.clone())?;
    let mut i = span.start + head.find("]:")? + 2;
    while matches!(bytes.get(i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        i += 1;
    }
    if i >= span.end {
        return None;
    }
    if bytes.get(i) == Some(&b'<') {
        let start = i + 1;
        let len = bytes.get(start..span.end)?.iter().position(|&b| b == b'>' || b == b'\n' || b == b'<')?;
        let end = start + len;
        return (bytes.get(end) == Some(&b'>')).then_some((start..end, true));
    }
    let len = bytes.get(i..span.end)?.iter().position(|b| b.is_ascii_whitespace()).unwrap_or(span.end - i);
    (len > 0).then_some((i..i + len, false))
}

fn options() -> pulldown_cmark::Options {
    pulldown_cmark::Options::ENABLE_TABLES
        | pulldown_cmark::Options::ENABLE_TASKLISTS
        | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
        | pulldown_cmark::Options::ENABLE_FOOTNOTES
        | pulldown_cmark::Options::ENABLE_GFM
        | pulldown_cmark::Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
}

/// Where a destination's bytes sit in the text, and whether they are in angle brackets.
type Found = (Range<usize>, bool);

/// A link or image being read: where its text ends so far, what the parser made of its
/// destination, and whether it is written inline (`[text](destination)`).
struct Open {
    at: usize,
    parsed: String,
    inline: bool,
}

/// Walks the inline links, inline images and reference definitions of `body` and gives each
/// destination to `visit` as the parser reads it, with where its bytes sit and whether it is in
/// angle brackets when they equal that (`None`: the rewrite leaves it alone). Links and images
/// come in source order, then the definitions in source order. More than `max_links` of them is an
/// error.
fn walk(body: &str, max_links: usize, visit: &mut dyn FnMut(Option<Found>, &str)) -> Result<(), TooManyLinks> {
    let mut count = 0usize;
    let mut stack: Vec<Open> = Vec::new();
    let mut iter = Parser::new_ext(body, options()).into_offset_iter();
    for (event, span) in iter.by_ref() {
        match event {
            Event::Start(Tag::Link { link_type, dest_url, .. }) => {
                grow(&mut stack, span.end);
                stack.push(Open { at: span.start + 1, parsed: dest_url.to_string(), inline: link_type == LinkType::Inline });
            }
            Event::Start(Tag::Image { link_type, dest_url, .. }) => {
                grow(&mut stack, span.end);
                stack.push(Open { at: span.start + 2, parsed: dest_url.to_string(), inline: link_type == LinkType::Inline });
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                let Some(open) = stack.pop() else { continue };
                if !open.inline {
                    continue;
                }
                count += 1;
                if count > max_links {
                    return Err(TooManyLinks);
                }
                let found = destination(body, open.at).filter(|(range, _)| body.get(range.clone()) == Some(open.parsed.as_str()));
                visit(found, &open.parsed);
            }
            _ => grow(&mut stack, span.end),
        }
    }
    let mut defs: Vec<_> = iter.reference_definitions().iter().map(|(_, d)| (d.span.clone(), d.dest.to_string())).collect();
    defs.sort_by_key(|(span, _)| span.start);
    for (span, parsed) in defs {
        count += 1;
        if count > max_links {
            return Err(TooManyLinks);
        }
        let found = definition_destination(body, &span).filter(|(range, _)| body.get(range.clone()) == Some(parsed.as_str()));
        visit(found, &parsed);
    }
    Ok(())
}

/// Records that everything open reaches at least `end`.
fn grow(stack: &mut [Open], end: usize) {
    for open in stack {
        open.at = open.at.max(end);
    }
}

/// Offers the destination of every inline link `[text](destination "title")`, inline image
/// `![alt](destination)` and reference definition `[label]: destination "title"` in `text` to `f`,
/// in order (links and images first, then the definitions), and replaces the ones for which `f`
/// returns a new destination. `Ok(None)`: nothing changed. More than `max_links` of them is an
/// error: nothing is rewritten then.
pub fn rewrite_link_destinations(text: &str, max_links: usize, f: &mut dyn FnMut(&str) -> Option<String>) -> Result<Option<String>, TooManyLinks> {
    // A byte order mark is no part of the Markdown; offsets are shifted back by it.
    let bom = if text.starts_with('\u{FEFF}') { '\u{FEFF}'.len_utf8() } else { 0 };
    let body = text.get(bom..).unwrap_or("");
    if !body.contains("](") && !body.contains("]:") {
        return Ok(None);
    }
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    walk(body, max_links, &mut |found, raw| {
        if let Some((range, angle)) = found
            && let Some(new) = f(raw)
            && new != raw
            && let Some(written) = adapt(&new, angle)
        {
            edits.push((range, written));
        }
    })?;
    if edits.is_empty() {
        return Ok(None);
    }
    edits.sort_by_key(|(range, _)| range.start);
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
    /// An inline link or image, or a definition, whose bytes equal what the parser reads: the
    /// rewrite offers it.
    pub offered: bool,
}

/// Every destination a Markdown file holds that links to something: inline links, inline images,
/// and the definitions of reference-style links. More than `max_links` of them is an error. Used to
/// tell which links a rewrite leaves alone (rule 15).
pub fn destinations(text: &str, max_links: usize) -> Result<Vec<Destination>, TooManyLinks> {
    let bom = if text.starts_with('\u{FEFF}') { '\u{FEFF}'.len_utf8() } else { 0 };
    let body = text.get(bom..).unwrap_or("");
    if !body.contains("](") && !body.contains("]:") {
        return Ok(Vec::new());
    }
    let mut out: Vec<Destination> = Vec::new();
    walk(body, max_links, &mut |found, raw| out.push(Destination { dest: raw.to_string(), offered: found.is_some() }))?;
    Ok(out)
}

/// A link to something, as a reader meets it: `[text](destination)` or a reference to a
/// definition. Images and autolinks are not among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextLink {
    /// The destination as the parser reads it.
    pub dest: String,
    /// What the link says, when it is words only, possibly inside marks that cover all of them;
    /// `None` when it holds anything else (code, an image, a mark on part of the words).
    pub text: Option<String>,
    /// All the words of the link as a reader sees them, code included.
    pub label: String,
    /// Where the link begins, a byte of the text.
    pub at: usize,
    /// The bytes the words are written in, when they can be replaced: not for `[label]` and
    /// `[label][]`, whose words name their definition.
    words: Option<Range<usize>>,
}

/// A link while its events are read.
struct Reading {
    dest: String,
    at: usize,
    /// The bytes the words are in, as far as they are known.
    inner: Range<usize>,
    /// Marks open inside the link.
    depth: usize,
    said: String,
    label: String,
    plain: bool,
    /// The words began: no mark may follow.
    began: bool,
    replaceable: bool,
}

/// The links of a Markdown file or of one block's text, in order. More than `max_links` of them is
/// an error.
pub fn text_links(text: &str, max_links: usize) -> Result<Vec<TextLink>, TooManyLinks> {
    let bom = if text.starts_with('\u{FEFF}') { '\u{FEFF}'.len_utf8() } else { 0 };
    let body = text.get(bom..).unwrap_or("");
    let mut out = Vec::new();
    if !body.contains("](") && !body.contains("]:") {
        return Ok(out);
    }
    let mut open: Option<Reading> = None;
    for (event, span) in Parser::new_ext(body, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { link_type, dest_url, .. }) if !matches!(link_type, LinkType::Autolink | LinkType::Email) => {
                let source = body.get(span.clone()).unwrap_or("");
                // The words of `[words][label]` end before `][`.
                let end = if link_type == LinkType::Reference { source.rfind("][").map(|e| span.start + e) } else { None };
                open = Some(Reading {
                    dest: dest_url.to_string(),
                    at: span.start,
                    inner: span.start + 1..end.unwrap_or(span.start + 1),
                    depth: 0,
                    said: String::new(),
                    label: String::new(),
                    plain: true,
                    began: false,
                    replaceable: matches!(link_type, LinkType::Inline | LinkType::Reference),
                });
            }
            Event::End(TagEnd::Link) => {
                let Some(r) = open.take() else { continue };
                if out.len() >= max_links {
                    return Err(TooManyLinks);
                }
                let words = (r.replaceable && r.plain && r.began).then(|| r.inner.start + bom..r.inner.end + bom);
                out.push(TextLink { dest: r.dest, text: r.plain.then_some(r.said), label: r.label, at: r.at + bom, words });
            }
            event => {
                let Some(r) = open.as_mut() else { continue };
                match event {
                    Event::Start(tag @ (Tag::Strong | Tag::Emphasis | Tag::Strikethrough)) => {
                        let source = body.get(span.clone()).unwrap_or("");
                        let width = match tag {
                            Tag::Strong => 2,
                            Tag::Emphasis => 1,
                            _ => source.bytes().take_while(|b| *b == b'~').count(),
                        };
                        // A mark that begins where the words do and ends where they end.
                        let after = body.get(span.end..).unwrap_or("");
                        let covers = !r.began && span.start == r.inner.start && (after.starts_with(']') || span.end == r.inner.end);
                        r.plain &= covers;
                        r.inner = span.start + width..span.end.saturating_sub(width).max(span.start + width);
                        r.depth += 1;
                    }
                    Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => r.depth = r.depth.saturating_sub(1),
                    Event::Text(t) => {
                        r.said.push_str(&t);
                        r.label.push_str(&t);
                        r.began = true;
                        if r.depth == 0 {
                            r.inner.end = r.inner.end.max(span.end);
                        }
                    }
                    Event::SoftBreak => {
                        r.said.push(' ');
                        r.label.push(' ');
                    }
                    Event::Code(code) => {
                        r.label.push_str(&code);
                        r.plain = false;
                    }
                    _ => r.plain = false,
                }
            }
        }
    }
    Ok(out)
}

/// The text with new words in some links: see [`retitle_links`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retitled {
    /// `None`: nothing changed.
    pub text: Option<String>,
    /// Links that were to change and could not be written so that they read as the new words.
    pub skipped: usize,
}

/// `words` as Markdown inside the brackets of a link, with the punctuation of `special` escaped,
/// and always what would end a table cell or begin a footnote.
fn link_words(words: &str, special: &str) -> String {
    let mut out = String::with_capacity(words.len());
    for (i, c) in words.chars().enumerate() {
        if c == '|' || (i == 0 && c == '^') || special.contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Writes `new` as the words of every link for which `wanted` says so. Only the bytes of those
/// words change; marks around all of them stay. The result is read back: the links must lead where
/// they led and say `new`. The words are written as they are when that reads back, else escaped;
/// when neither does, nothing is changed and the links are counted as skipped.
pub fn retitle_links(text: &str, max_links: usize, new: &str, wanted: &mut dyn FnMut(&TextLink) -> bool) -> Result<Retitled, TooManyLinks> {
    let links = text_links(text, max_links)?;
    let chosen: Vec<bool> = links.iter().map(wanted).collect();
    let total = chosen.iter().filter(|c| **c).count();
    for special in ["", "\\`*_~[]<>&"] {
        if total == 0 {
            break;
        }
        let written = link_words(new, special);
        let mut out = String::with_capacity(text.len());
        let mut from = 0usize;
        let mut skipped = 0usize;
        for (link, _) in links.iter().zip(&chosen).filter(|(_, c)| **c) {
            match &link.words {
                Some(words) if words.start >= from => {
                    out.push_str(text.get(from..words.start).unwrap_or(""));
                    out.push_str(&written);
                    from = words.end;
                }
                _ => skipped += 1,
            }
        }
        out.push_str(text.get(from..).unwrap_or(""));
        let after = text_links(&out, max_links)?;
        let reads = after.len() == links.len()
            && links.iter().zip(&after).zip(&chosen).all(|((was, is), c)| {
                let words = if *c && was.words.is_some() { Some(new) } else { was.text.as_deref() };
                was.dest == is.dest && is.text.as_deref() == words
            });
        if reads {
            return Ok(Retitled { text: (out != text).then_some(out), skipped });
        }
    }
    Ok(Retitled { text: None, skipped: total })
}
