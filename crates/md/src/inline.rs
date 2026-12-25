//! The inline model of a block's text (US-L1-14, file-format §4.5): bold, italic, strikethrough,
//! inline code and links over plain text.
//!
//! A text is cut into atoms: a character, an escape, a character reference, or a whole construct
//! the model does not hold (HTML, an image, an autolink, a footnote mark), which is kept as it is
//! written. The delimiters of the marks are not atoms. A change writes the atoms again with the
//! delimiters their marks need and reads the result back; when no form reads back as the same
//! atoms and marks, nothing is changed. Only the part a change concerns is written again: the
//! selection with every mark, code span and link that overlaps or touches it. The rest keeps its
//! bytes, but for a backslash before a punctuation mark next to that part where it would now
//! read as markup.
//!
//! A reference link is one only where its definition is known: the `_in` functions take the
//! definitions of the page (see [`reference_definitions`]).
//!
//! Offsets taken and given are characters of the Markdown text. One pass over the parser's events
//! and one over the atoms, so the time is linear in the text.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};

mod shown;
mod typed;

pub use shown::{INLINE_MAX, Shown, ShownRun, Side, shown};
pub use typed::{Typed, close_signs, cuts_a_pair, erase, excerpt, join, split, type_text};

/// A set of marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Marks(u8);

impl Marks {
    pub const NONE: Marks = Marks(0);
    pub const BOLD: Marks = Marks(1);
    pub const ITALIC: Marks = Marks(2);
    pub const STRIKE: Marks = Marks(4);
    pub const CODE: Marks = Marks(8);
    /// The marks that cannot start or end on white space, which shows no difference with them.
    const FLANKING: Marks = Marks(1 | 2 | 4);

    pub fn has(self, other: Marks) -> bool {
        self.0 & other.0 == other.0
    }

    #[must_use]
    pub fn with(self, other: Marks) -> Marks {
        Marks(self.0 | other.0)
    }

    #[must_use]
    pub fn without(self, other: Marks) -> Marks {
        Marks(self.0 & !other.0)
    }
}

/// Where a link goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub dest: String,
    pub title: String,
}

/// A run of plain text with the same marks and link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub marks: Marks,
    pub link: Option<Link>,
}

/// How a part of the Markdown text is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// Bytes of the text.
    pub range: Range<usize>,
    pub marks: Marks,
    pub link: bool,
    /// A delimiter or a link's destination, not text.
    pub markup: bool,
}

/// Why a change cannot be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unrepresentable;

/// The result of a change: the new text and the selection that covers the same atoms, in
/// characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub text: String,
    pub from: usize,
    pub to: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Atom {
    /// Bytes of the text it was read from.
    at: Range<usize>,
    /// What it shows; an opaque atom shows its own source.
    plain: String,
    /// As it is written outside code.
    md: String,
    /// Read inside code, so `md` is not escaped Markdown.
    raw: bool,
    opaque: bool,
    marks: Marks,
    /// Its link, as a place in [`Model::links`].
    link: Option<usize>,
}

impl Atom {
    fn is_space(&self) -> bool {
        !self.opaque && self.plain.chars().all(char::is_whitespace)
    }

    fn typed(at: Range<usize>, plain: char, link: Option<usize>, marks: Marks) -> Atom {
        Atom { at, plain: plain.to_string(), md: plain.to_string(), raw: false, opaque: false, marks, link }
    }

    /// Whether a backslash before it would leave what it shows as it is.
    fn can_escape(&self) -> bool {
        let punctuation = |s: &str| s.len() == 1 && s.bytes().all(|b| b.is_ascii_punctuation());
        !self.opaque && !self.marks.has(Marks::CODE) && punctuation(&self.plain) && self.md == self.plain
    }
}

#[derive(Debug, Clone)]
struct LinkInfo {
    link: Link,
    /// What closes it, `](destination)` as it was written.
    close: String,
    /// Bytes of the whole link in the text it was read from.
    whole: Range<usize>,
}

#[derive(Debug, Clone, Default)]
struct Model {
    atoms: Vec<Atom>,
    links: Vec<LinkInfo>,
}

/// Put before every line so that no line starts a block: only inline constructs are read.
const PREFIX: &str = "x ";

/// What the parser says about a text, by byte of the text.
struct Scan {
    model: Model,
    markup: Vec<bool>,
    /// The bytes of every mark, code span and link.
    elements: Vec<Range<usize>>,
    /// Those of code spans and links, which typed text at an edge falls outside of.
    tight: Vec<Range<usize>>,
    /// The autolinks: the byte each starts at, and where it goes.
    autolinks: Vec<(usize, String)>,
}

fn options() -> pulldown_cmark::Options {
    pulldown_cmark::Options::ENABLE_STRIKETHROUGH | pulldown_cmark::Options::ENABLE_FOOTNOTES | pulldown_cmark::Options::ENABLE_GFM
}

/// The text with [`PREFIX`] before every line, and for each of its bytes the byte of the text it
/// came from (`None`: a prefix).
fn augment(text: &str) -> (String, Vec<Option<usize>>) {
    let mut out = String::with_capacity(text.len() + PREFIX.len());
    let mut map = Vec::with_capacity(text.len() + PREFIX.len());
    let mut from = 0;
    for line in text.split_inclusive('\n') {
        out.push_str(PREFIX);
        map.extend([None, None]);
        out.push_str(line);
        map.extend((from..from + line.len()).map(Some));
        from += line.len();
    }
    (out, map)
}

/// The length of the run of `byte` at the start of `bytes`.
fn run_of(bytes: &[u8], byte: u8) -> usize {
    bytes.iter().take_while(|b| **b == byte).count()
}

struct Code {
    content: Range<usize>,
}

/// The delimiters of the code span `src`: its content, without the padding space on each side.
fn code_span(src: &str) -> Code {
    let ticks = run_of(src.as_bytes(), b'`');
    let mut content = ticks..src.len().saturating_sub(ticks).max(ticks);
    let inner = src.get(content.clone()).unwrap_or("");
    let edge = |b: Option<&u8>| matches!(b, Some(b' ' | b'\n' | b'\r'));
    if inner.len() >= 2
        && edge(inner.as_bytes().first())
        && edge(inner.as_bytes().last())
        && inner.bytes().any(|b| !matches!(b, b' ' | b'\n' | b'\r'))
    {
        content = content.start + 1..content.end - 1;
    }
    Code { content }
}

/// A link being read.
struct OpenLink {
    start: usize,
    end: usize,
    /// The end of its last child.
    text_end: usize,
    dest: String,
    title: String,
}

/// The reference definitions of `markdown`, one a line, as the `_in` functions take them.
pub fn reference_definitions(markdown: &str) -> String {
    let parser = Parser::new_ext(markdown, options());
    let mut found: Vec<(usize, String)> = parser
        .reference_definitions()
        .iter()
        .filter(|(label, def)| !label.starts_with('^') && !label.contains(['\n', '\r']) && !def.dest.contains(['<', '>', '\n', '\r']))
        // Read again, a backslash or a `&` must still stand for itself (`C:\docs\` ends in one).
        .map(|(label, def)| (def.span.start, format!("[{label}]: <{}>\n", def.dest.replace('\\', "\\\\").replace('&', "\\&"))))
        .collect();
    found.sort();
    found.into_iter().map(|(_, line)| line).collect()
}

/// A label as references are matched with definitions: case and the width of white space apart.
fn label_key(label: &str) -> String {
    label.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The reference definitions of a page, read once; [`Definitions::of_text`] gives those a block
/// needs, so that a block is not read with all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Definitions {
    lines: HashMap<String, String>,
}

impl Definitions {
    /// Those of `markdown`.
    pub fn of(markdown: &str) -> Definitions {
        let mut lines = HashMap::new();
        for line in reference_definitions(markdown).lines() {
            if let Some((label, _)) = line.strip_prefix('[').and_then(|l| l.split_once("]: <")) {
                lines.entry(label_key(label)).or_insert_with(|| format!("{line}\n"));
            }
        }
        Definitions { lines }
    }

    /// The definitions of the labels written in brackets in `text`, as the `_in` functions take
    /// them.
    pub fn of_text(&self, text: &str) -> String {
        let mut out = String::new();
        if self.lines.is_empty() {
            return out;
        }
        let mut seen = HashSet::new();
        let mut open = None;
        for (i, c) in text.char_indices() {
            match c {
                '[' => open = Some(i + 1),
                ']' => {
                    let Some(label) = open.take().and_then(|from| text.get(from..i)) else { continue };
                    let key = label_key(label);
                    if let Some(line) = self.lines.get(&key)
                        && seen.insert(key)
                    {
                        out.push_str(line);
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// Reads `text`, with the reference definitions `defs` known. `None` when it cannot be read as
/// inline content.
fn scan(text: &str, defs: &str) -> Option<Scan> {
    let (mut aug, map) = augment(text);
    if !defs.is_empty() {
        aug.push_str("\n\n");
        aug.push_str(defs);
    }
    let len = text.len();
    let orig = |i: usize| map.get(i).copied().flatten();
    // The bytes of the text under a range of the augmented one.
    let back = |r: &Range<usize>| -> Range<usize> {
        let from = (r.start..r.end).find_map(orig).unwrap_or(len);
        let to = (r.start..r.end).rev().find_map(orig).map_or(from, |i| i + 1);
        from..to
    };
    let mut markup = vec![false; len];
    // Delimiter counts by byte: how many of each mark cover it, as differences.
    let mut depth = vec![[0i32; 4]; len + 1];
    let mut link_of: Vec<Option<usize>> = vec![None; len];
    // Where an atom longer than a character starts: its end, what it shows, and whether the model
    // holds it.
    let mut wide: Vec<Option<(usize, Option<String>)>> = vec![None; len];
    let mut links: Vec<LinkInfo> = Vec::new();
    let mut elements: Vec<Range<usize>> = Vec::new();
    let mut tight: Vec<Range<usize>> = Vec::new();
    let mut autolinks: Vec<(usize, String)> = Vec::new();
    let mut open: Option<OpenLink> = None;
    // Inside an image or an autolink, which is one atom: the nesting still to close.
    let mut skip = 0usize;
    let mut paragraphs = 0usize;

    let mark = |markup: &mut Vec<bool>, r: Range<usize>| {
        for i in r {
            if let Some(o) = orig(i)
                && let Some(m) = markup.get_mut(o)
            {
                *m = true;
            }
        }
    };
    let cover = |depth: &mut Vec<[i32; 4]>, r: &Range<usize>, kind: usize| {
        let r = back(r);
        if let Some(d) = depth.get_mut(r.start).and_then(|d| d.get_mut(kind)) {
            *d += 1;
        }
        if let Some(d) = depth.get_mut(r.end).and_then(|d| d.get_mut(kind)) {
            *d -= 1;
        }
    };

    for (event, span) in Parser::new_ext(&aug, options()).into_offset_iter() {
        if skip > 0 {
            match event {
                Event::Start(_) => skip += 1,
                Event::End(_) => skip -= 1,
                _ => {}
            }
            continue;
        }
        if let Some(l) = open.as_mut()
            && !matches!(event, Event::End(TagEnd::Link))
        {
            l.text_end = l.text_end.max(span.end);
        }
        let src = aug.get(span.clone()).unwrap_or("");
        let opaque = |wide: &mut Vec<Option<(usize, Option<String>)>>| {
            let r = back(&span);
            if let Some(w) = wide.get_mut(r.start) {
                *w = Some((r.end, None));
            }
        };
        match event {
            Event::Start(Tag::Paragraph) => {
                paragraphs += 1;
                if paragraphs > 1 {
                    return None;
                }
            }
            Event::End(TagEnd::Paragraph) => {}
            Event::Start(Tag::Strong) => {
                elements.push(back(&span));
                cover(&mut depth, &span, 0);
                mark(&mut markup, span.start..span.start + 2);
                mark(&mut markup, span.end.saturating_sub(2)..span.end);
            }
            Event::Start(Tag::Emphasis) => {
                elements.push(back(&span));
                cover(&mut depth, &span, 1);
                mark(&mut markup, span.start..span.start + 1);
                mark(&mut markup, span.end.saturating_sub(1)..span.end);
            }
            Event::Start(Tag::Strikethrough) => {
                let n = run_of(src.as_bytes(), b'~').min(2);
                elements.push(back(&span));
                cover(&mut depth, &span, 2);
                mark(&mut markup, span.start..span.start + n);
                mark(&mut markup, span.end.saturating_sub(n)..span.end);
            }
            Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => {}
            Event::Code(_) => {
                elements.push(back(&span));
                tight.push(back(&span));
                cover(&mut depth, &span, 3);
                let content = code_span(src).content;
                mark(&mut markup, span.start..span.start + content.start);
                mark(&mut markup, span.start + content.end..span.end);
            }
            Event::Start(Tag::Link { link_type, dest_url, title, .. }) => {
                if link_type == LinkType::Autolink {
                    autolinks.push((back(&span).start, dest_url.to_string()));
                } else if link_type == LinkType::Email {
                    autolinks.push((back(&span).start, format!("mailto:{dest_url}")));
                }
                if matches!(link_type, LinkType::Autolink | LinkType::Email) || open.is_some() {
                    opaque(&mut wide);
                    skip = 1;
                } else {
                    open = Some(OpenLink {
                        start: span.start,
                        end: span.end,
                        text_end: span.start + 1,
                        dest: dest_url.to_string(),
                        title: title.to_string(),
                    });
                }
            }
            Event::End(TagEnd::Link) => {
                let l = open.take()?;
                // A link with no text shows nothing to mark: it is kept as it is.
                if l.text_end <= l.start + 1 {
                    let r = back(&(l.start..l.end));
                    if let Some(w) = wide.get_mut(r.start) {
                        *w = Some((r.end, None));
                    }
                    continue;
                }
                mark(&mut markup, l.start..l.start + 1);
                mark(&mut markup, l.text_end..l.end);
                let close = text.get(back(&(l.text_end..l.end))).unwrap_or("").to_string();
                let whole = back(&(l.start..l.end));
                elements.push(whole.clone());
                tight.push(whole.clone());
                let text_part = back(&(l.start + 1..l.text_end));
                for slot in link_of.get_mut(text_part).unwrap_or(&mut []) {
                    *slot = Some(links.len());
                }
                links.push(LinkInfo { link: Link { dest: l.dest, title: l.title }, close, whole });
            }
            Event::Start(Tag::Image { .. }) => {
                opaque(&mut wide);
                skip = 1;
            }
            Event::InlineHtml(_) | Event::Html(_) | Event::FootnoteReference(_) => opaque(&mut wide),
            Event::Text(shown) => {
                // A character reference is one atom.
                if src.starts_with('&') && src.ends_with(';') && src != shown.as_ref() {
                    let r = back(&span);
                    if let Some(w) = wide.get_mut(r.start) {
                        *w = Some((r.end, Some(shown.to_string())));
                    }
                }
            }
            Event::SoftBreak | Event::HardBreak => {}
            // Anything else would be a block: the prefix rules it out.
            _ => return None,
        }
    }

    let mut atoms = Vec::new();
    let mut counts = [0i32; 4];
    let mut counted = 0usize;
    let mut i = 0usize;
    let bytes = text.as_bytes();
    while i < len {
        if markup.get(i).copied().unwrap_or(false) {
            i += 1;
            continue;
        }
        while counted <= i {
            if let Some(d) = depth.get(counted) {
                for (c, d) in counts.iter_mut().zip(d) {
                    *c += d;
                }
            }
            counted += 1;
        }
        let mut marks = Marks::NONE;
        for (c, m) in counts.iter().zip([Marks::BOLD, Marks::ITALIC, Marks::STRIKE, Marks::CODE]) {
            if *c > 0 {
                marks = marks.with(m);
            }
        }
        let link = link_of.get(i).copied().flatten();
        let raw = marks.has(Marks::CODE);
        let next = |i: usize| text.get(i..).and_then(|s| s.chars().next());
        let (end, plain, md, opaque) = if let Some(Some((end, shown))) = wide.get(i) {
            let md = text.get(i..*end)?.to_string();
            let held = shown.is_some();
            (*end, shown.clone().unwrap_or_else(|| md.clone()), md, !held)
        } else if !raw && bytes.get(i) == Some(&b'\\') && next(i + 1).is_some_and(|c| c.is_ascii_punctuation() || c == '\n') {
            let end = i + 2;
            (end, text.get(i + 1..end)?.to_string(), text.get(i..end)?.to_string(), false)
        } else {
            let c = next(i)?;
            let end = i + c.len_utf8();
            let plain = if raw && c == '\n' { " ".to_string() } else { c.to_string() };
            (end, plain, c.to_string(), false)
        };
        atoms.push(Atom { at: i..end, plain, md, raw, opaque, marks, link });
        i = end.max(i + 1);
    }
    Some(Scan { model: Model { atoms, links }, markup, elements, tight, autolinks })
}

/// The parts of `text` as they are drawn, in order and covering it. A text that cannot be read as
/// inline content is one plain part.
pub fn runs(text: &str) -> Vec<Run> {
    runs_in(text, "")
}

/// [`runs`] with the reference definitions of the page.
pub fn runs_in(text: &str, defs: &str) -> Vec<Run> {
    let plain = |range| Run { range, marks: Marks::NONE, link: false, markup: false };
    let Some(Scan { model, markup, autolinks, .. }) = scan(text, defs) else { return vec![plain(0..text.len())] };
    let mut out: Vec<Run> = Vec::new();
    let mut atoms = model.atoms.iter().peekable();
    // The look of the text just before, which delimiters follow.
    let (mut marks, mut link) = (Marks::NONE, false);
    for (i, c) in text.char_indices() {
        while atoms.peek().is_some_and(|a| a.at.end <= i) {
            atoms.next();
        }
        let atom = atoms.peek().filter(|a| a.at.start <= i);
        let is_markup = atom.is_none() && markup.get(i).copied().unwrap_or(false);
        if let Some(a) = atom {
            let auto = a.opaque && autolinks.binary_search_by_key(&a.at.start, |x| x.0).is_ok();
            (marks, link) = (a.marks, a.link.is_some() || auto);
        }
        let run = Run {
            range: i..i + c.len_utf8(),
            marks: if is_markup { Marks::NONE } else { marks },
            link: !is_markup && link && atom.is_some(),
            markup: is_markup,
        };
        match out.last_mut() {
            Some(last) if last.marks == run.marks && last.link == run.link && last.markup == run.markup => last.range.end = run.range.end,
            _ => out.push(run),
        }
    }
    out
}

/// The plain text of `markdown` with its marks and links.
pub fn pieces(markdown: &str) -> Vec<Piece> {
    let Some(Scan { model, .. }) = scan(markdown, "") else {
        return vec![Piece { text: markdown.to_string(), marks: Marks::NONE, link: None }];
    };
    let mut out: Vec<Piece> = Vec::new();
    let mut before = None;
    for a in &model.atoms {
        let link = a.link.and_then(|i| model.links.get(i)).map(|l| l.link.clone());
        match out.last_mut() {
            Some(last) if last.marks == a.marks && before == a.link => last.text.push_str(&a.plain),
            _ => out.push(Piece { text: a.plain.clone(), marks: a.marks, link }),
        }
        before = a.link;
    }
    out
}

/// Markdown that reads back as `pieces`. Neighbouring pieces with an equal link are one link.
/// Marks that start or end on white space leave it out.
pub fn write(pieces: &[Piece]) -> Result<String, Unrepresentable> {
    let mut model = Model::default();
    for p in pieces {
        let link = p.link.as_ref().map(|l| match model.links.last() {
            Some(last) if last.link == *l && model.atoms.last().is_some_and(|a| a.link.is_some()) => model.links.len() - 1,
            _ => {
                model.links.push(LinkInfo { link: l.clone(), close: close_of(l), whole: 0..0 });
                model.links.len() - 1
            }
        });
        model.atoms.extend(p.text.chars().map(|c| Atom::typed(0..0, c, link, p.marks)));
    }
    tighten(&mut model.atoms);
    let all = 0..model.atoms.len();
    Ok(render("", "", &model, all, 0..0)?.text)
}

/// Takes bold, italic and strikethrough off the white space at the ends of their runs.
fn tighten(atoms: &mut [Atom]) {
    for mark in [Marks::BOLD, Marks::ITALIC, Marks::STRIKE] {
        let mut open = false;
        for a in atoms.iter_mut() {
            if !a.marks.has(mark) {
                open = false;
            } else if !open && a.is_space() && !a.marks.has(Marks::CODE) {
                a.marks = a.marks.without(mark);
            } else {
                open = true;
            }
        }
        let mut open = false;
        for a in atoms.iter_mut().rev() {
            if !a.marks.has(mark) {
                open = false;
            } else if !open && a.is_space() && !a.marks.has(Marks::CODE) {
                a.marks = a.marks.without(mark);
            } else {
                open = true;
            }
        }
    }
}

/// Whether two models show the same text with the same marks and links. Bold, italic and
/// strikethrough of white space show nothing and are not compared.
fn same(a: &Model, b: &Model) -> bool {
    if a.atoms.len() != b.atoms.len() {
        return false;
    }
    let link = |m: &Model, i: Option<usize>| i.and_then(|i| m.links.get(i)).map(|l| l.link.clone());
    let mut before: (Option<usize>, Option<usize>) = (None, None);
    for (i, (x, y)) in a.atoms.iter().zip(&b.atoms).enumerate() {
        let seen = |atom: &Atom| if atom.is_space() { atom.marks.without(Marks::FLANKING) } else { atom.marks };
        let text = |atom: &Atom| if atom.marks.has(Marks::CODE) && atom.plain == "\n" { " ".to_string() } else { atom.plain.clone() };
        if text(x) != text(y) || seen(x) != seen(y) || x.opaque != y.opaque || x.link.is_some() != y.link.is_some() {
            return false;
        }
        // The same links start at the same places.
        if i > 0 && (before.0 == x.link) != (before.1 == y.link) {
            return false;
        }
        if before != (x.link, y.link) && link(a, x.link) != link(b, y.link) {
            return false;
        }
        before = (x.link, y.link);
    }
    true
}

/// `plain` with a backslash before each character that could be read as markup; with `all`,
/// before every ASCII punctuation character.
fn escaped(plain: &str, all: bool) -> String {
    let mut out = String::with_capacity(plain.len());
    for c in plain.chars() {
        if c.is_ascii_punctuation() && (all || matches!(c, '\\' | '`' | '*' | '_' | '~' | '[' | ']' | '<' | '>' | '&')) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// An inline image or link written alone (see [`crate::media`]).
pub(crate) fn media_source(image: bool, text: &str, dest: &str, title: &str) -> String {
    let link = Link { dest: dest.to_string(), title: title.to_string() };
    format!("{}[{}{}", if image { "!" } else { "" }, escaped(text, false), close_of(&link))
}

/// What closes a new link to `link`.
fn close_of(link: &Link) -> String {
    // A `&` that would read as a character reference is written as one.
    let mut dest = String::with_capacity(link.dest.len());
    for (i, c) in link.dest.char_indices() {
        let rest = link.dest.get(i + c.len_utf8()..).unwrap_or("");
        let name = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '#')).unwrap_or(rest.len());
        if c == '&' && name > 0 && rest.get(name..).is_some_and(|r| r.starts_with(';')) {
            dest.push_str("&amp;");
        } else {
            dest.push(c);
        }
    }
    if link.title.is_empty() { format!("]({dest})") } else { format!("]({dest} \"{}\")", escaped(&link.title, true)) }
}

/// The delimiters and the way they nest, for one try.
#[derive(Clone, Copy)]
struct Style {
    bold: &'static str,
    italic: &'static str,
    /// Close and reopen marks so that the longer one is outside; else the newer one ends early.
    reorder: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    Link(usize),
    Mark(Marks),
}

/// The markdown being written.
struct Writer<'a> {
    model: &'a Model,
    /// The atoms written with a backslash before them.
    escape: &'a [bool],
    style: Style,
    out: String,
    /// What is open, outermost first, with the atom before which it ends.
    stack: Vec<(Open, usize)>,
    /// The content of the code span being written, and the places of its atoms in it.
    code: String,
    code_atoms: Vec<(usize, Range<usize>)>,
    /// Where each atom was written, in bytes.
    places: Vec<Range<usize>>,
    /// The lengths of the runs of literal backticks in the text: a fence of one of them could
    /// pair with that run.
    ticks: &'a [usize],
}

impl Writer<'_> {
    fn delimiter(&mut self, what: Open, closing: bool) {
        match what {
            Open::Link(i) => {
                let close = self.model.links.get(i).map_or("", |l| &l.close);
                self.out.push_str(if closing { close } else { "[" });
            }
            Open::Mark(Marks::BOLD) => self.out.push_str(self.style.bold),
            Open::Mark(Marks::ITALIC) => self.out.push_str(self.style.italic),
            Open::Mark(Marks::STRIKE) => self.out.push_str("~~"),
            Open::Mark(_) => {
                if closing {
                    self.end_code();
                }
            }
        }
    }

    /// Writes the code span: a fence longer than any run of backticks in it, and a space on each
    /// side where the content would otherwise join the fence or be stripped.
    fn end_code(&mut self) {
        let code = std::mem::take(&mut self.code);
        let mut runs = vec![false; code.len() + self.ticks.len() + 2];
        for n in self.ticks {
            if let Some(seen) = runs.get_mut(*n) {
                *seen = true;
            }
        }
        for run in code.split(|c| c != '`') {
            if let Some(seen) = runs.get_mut(run.len()) {
                *seen = true;
            }
        }
        let fence = "`".repeat((1..runs.len()).find(|n| !runs.get(*n).copied().unwrap_or(false)).unwrap_or(runs.len()));
        let spaced = code.starts_with(' ') && code.ends_with(' ') && code.chars().any(|c| c != ' ');
        let pad = if code.starts_with('`') || code.ends_with('`') || spaced { " " } else { "" };
        self.out.push_str(&fence);
        self.out.push_str(pad);
        let start = self.out.len();
        self.out.push_str(&code);
        self.out.push_str(pad);
        self.out.push_str(&fence);
        for (atom, r) in self.code_atoms.drain(..) {
            if let Some(p) = self.places.get_mut(atom) {
                *p = start + r.start..start + r.end;
            }
        }
    }

    fn close_from(&mut self, at: usize) -> Vec<(Open, usize)> {
        let closed = self.stack.split_off(at.min(self.stack.len()));
        for (what, _) in closed.iter().rev() {
            self.delimiter(*what, true);
        }
        closed
    }
}

/// For each atom, the atom before which each mark's run that holds it ends (bold, italic,
/// strikethrough), and the same for its link.
fn run_ends(atoms: &[Atom]) -> Vec<[usize; 4]> {
    let mut ends = vec![[0usize; 4]; atoms.len()];
    let mut next = [atoms.len(); 4];
    for (i, a) in atoms.iter().enumerate().rev() {
        let after = atoms.get(i + 1);
        for (k, m) in [Marks::BOLD, Marks::ITALIC, Marks::STRIKE].into_iter().enumerate() {
            if let Some(n) = next.get_mut(k)
                && !after.is_some_and(|b| b.marks.has(m))
            {
                *n = i + 1;
            }
        }
        if after.is_none_or(|b| b.link != a.link)
            && let Some(n) = next.get_mut(3)
        {
            *n = i + 1;
        }
        if let Some(e) = ends.get_mut(i) {
            *e = next;
        }
    }
    ends
}

/// Writes `atoms` of `model`; the places given are those of these atoms.
fn emit(model: &Model, atoms: &[Atom], escape: &[bool], ticks: &[usize], style: Style) -> (String, Vec<Range<usize>>) {
    let ends = run_ends(atoms);
    // Where the next link starts, at or after each atom.
    let mut next_link = vec![atoms.len(); atoms.len() + 1];
    for (i, a) in atoms.iter().enumerate().rev() {
        let starts = a.link.is_some() && i.checked_sub(1).and_then(|p| atoms.get(p)).is_none_or(|p| p.link != a.link);
        let after = next_link.get(i + 1).copied().unwrap_or(atoms.len());
        if let Some(n) = next_link.get_mut(i) {
            *n = if starts { i } else { after };
        }
    }
    let mut w = Writer {
        model,
        escape,
        style,
        out: String::new(),
        stack: Vec::new(),
        code: String::new(),
        code_atoms: Vec::new(),
        places: vec![0..0; atoms.len()],
        ticks,
    };
    // The first atom at or after each place that is not white space.
    let mut next_shown = vec![atoms.len(); atoms.len() + 1];
    for (i, a) in atoms.iter().enumerate().rev() {
        let after = next_shown.get(i + 1).copied().unwrap_or(atoms.len());
        if let Some(n) = next_shown.get_mut(i) {
            *n = if a.is_space() && !a.marks.has(Marks::CODE) { after } else { i };
        }
    }
    for (i, a) in atoms.iter().enumerate() {
        // Delimiters do not open before white space, nor close after it.
        let space = a.is_space() && !a.marks.has(Marks::CODE);
        let shown = next_shown.get(i).copied().unwrap_or(atoms.len());
        let ends_here = |o: Open, end: usize| end <= i || (space && matches!(o, Open::Mark(m) if m != Marks::CODE) && end <= shown);
        let wanted = |o: Open| match o {
            Open::Link(l) => a.link == Some(l),
            Open::Mark(m) => a.marks.has(m),
        };
        // Close from the first thing that stops here; nothing opens inside code.
        let mut from = w.stack.iter().position(|(o, end)| !wanted(*o) || ends_here(*o, *end)).unwrap_or(w.stack.len());
        let is_open = |s: &[(Open, usize)], o: Open| s.iter().any(|(x, _)| *x == o);
        let new = |s: &[(Open, usize)]| {
            a.link.is_some_and(|l| !is_open(s, Open::Link(l)))
                || [Marks::BOLD, Marks::ITALIC, Marks::STRIKE, Marks::CODE]
                    .iter()
                    .any(|m| a.marks.has(*m) && !is_open(s, Open::Mark(*m)) && !(space && *m != Marks::CODE))
        };
        let in_code = matches!(w.stack.last(), Some((Open::Mark(Marks::CODE), _)));
        if in_code && from == w.stack.len() && new(&w.stack) {
            from -= 1;
        }
        w.close_from(from);

        // What has to open, each with the atom before which it ends.
        let end = ends.get(i).copied().unwrap_or([atoms.len(); 4]);
        let link_end = end[3];
        let link_start = a.link.is_some() && i.checked_sub(1).and_then(|p| atoms.get(p)).is_none_or(|p| p.link != a.link);
        let mut opening: Vec<(Open, usize)> = Vec::new();
        if let Some(l) = a.link
            && !is_open(&w.stack, Open::Link(l))
        {
            opening.push((Open::Link(l), link_end));
        }
        for (m, k) in [(Marks::STRIKE, 2), (Marks::BOLD, 0), (Marks::ITALIC, 1)] {
            if space || !a.marks.has(m) || is_open(&w.stack, Open::Mark(m)) {
                continue;
            }
            let mut to = end.get(k).copied().unwrap_or(atoms.len());
            // A link is never split: a mark that overlaps one ends at its edge.
            if a.link.is_some() && !link_start {
                to = to.min(link_end);
            } else {
                let next = next_link.get(if a.link.is_some() { link_end } else { i }).copied().unwrap_or(atoms.len());
                let next_end = ends.get(next).map_or(atoms.len(), |e| e[3]);
                if to > next && to < next_end {
                    to = next;
                }
            }
            opening.push((Open::Mark(m), to));
        }
        if style.reorder {
            // What ends later goes outside: close what ends before a newcomer and open it again.
            if let Some(latest) = opening.iter().map(|(_, e)| *e).max() {
                let at = w.stack.iter().position(|(o, e)| !matches!(o, Open::Link(_)) && *e < latest);
                if let Some(at) = at
                    && w.stack.iter().skip(at).all(|(o, _)| !matches!(o, Open::Link(_)))
                {
                    opening.extend(w.close_from(at));
                }
            }
        }
        // Stable: at the same end a link stays outside.
        opening.sort_by_key(|(o, e)| (std::cmp::Reverse(*e), !matches!(o, Open::Link(_))));
        for (what, mut to) in opening {
            if !style.reorder
                && let Some((_, top)) = w.stack.last()
            {
                to = to.min(*top);
            }
            w.delimiter(what, false);
            w.stack.push((what, to));
        }
        if a.marks.has(Marks::CODE) {
            if !is_open(&w.stack, Open::Mark(Marks::CODE)) {
                w.stack.push((Open::Mark(Marks::CODE), atoms.len()));
            }
            let start = w.code.len();
            w.code.push_str(if a.opaque {
                &a.md
            } else if a.md == "\n" {
                "\n"
            } else {
                &a.plain
            });
            w.code_atoms.push((i, start..w.code.len()));
        } else {
            let start = w.out.len();
            // A line break keeps the form it was written in.
            if w.escape.get(i).copied().unwrap_or(false) {
                w.out.push('\\');
                w.out.push_str(&a.plain);
            } else {
                w.out.push_str(&a.md);
            }
            if let Some(p) = w.places.get_mut(i) {
                *p = start..w.out.len();
            }
        }
    }
    w.close_from(0);
    (w.out, w.places)
}

/// The byte offset of character `at` of `text`.
fn byte_at(text: &str, at: usize) -> usize {
    text.char_indices().nth(at).map_or(text.len(), |(i, _)| i)
}

fn chars_to(text: &str, byte: usize) -> usize {
    text.get(..byte).map_or_else(|| text.chars().count(), |s| s.chars().count())
}

/// The atoms under `[from, to)` characters of `text`: a continuous stretch.
fn under(model: &Model, text: &str, from: usize, to: usize) -> Range<usize> {
    let (from, to) = (byte_at(text, from), byte_at(text, to));
    let start = model.atoms.iter().position(|a| a.at.end > from).unwrap_or(model.atoms.len());
    let end = model.atoms.iter().rposition(|a| a.at.start < to).map_or(0, |i| i + 1);
    start..end.max(start)
}

/// A text written again around a change.
struct Written {
    text: String,
    /// The byte each atom of the part starts and ends at.
    places: Vec<Range<usize>>,
    /// What the text reads as.
    read: Scan,
}

/// The atoms next to `part` that could join its delimiters: the run of punctuation on the side
/// `before` or after, nearest first.
fn neighbours(atoms: &[Atom], part: &Range<usize>, seg: &Range<usize>, before: bool) -> Vec<usize> {
    let mut out = Vec::new();
    let mut edge = if before { seg.start } else { seg.end };
    let mut i = if before { part.start.checked_sub(1) } else { Some(part.end) };
    while let Some((at, a)) = i.and_then(|i| Some((i, atoms.get(i)?))) {
        let touches = if before { a.at.end == edge } else { a.at.start == edge };
        if !touches || !a.can_escape() {
            break;
        }
        out.push(at);
        edge = if before { a.at.start } else { a.at.end };
        i = if before { at.checked_sub(1) } else { Some(at + 1) };
    }
    out
}

/// The distinct lengths of the runs of literal, unescaped backticks.
fn tick_runs(atoms: &[Atom]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut run = 0;
    let mut end = 0;
    for a in atoms {
        let tick = a.md == "`" && !a.marks.has(Marks::CODE);
        if run > 0 && !(tick && a.at.start == end) {
            out.push(run);
            run = 0;
        }
        if tick {
            run += 1;
            end = a.at.end;
        }
    }
    if run > 0 {
        out.push(run);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Writes the atoms `part` of `model` in the place of the bytes `seg` of `text`, with the simplest
/// delimiters and the fewest backslashes that make the whole read back as `model`.
fn render(text: &str, defs: &str, model: &Model, part: Range<usize>, seg: Range<usize>) -> Result<Written, Unrepresentable> {
    let atoms = model.atoms.get(part.clone()).ok_or(Unrepresentable)?;
    let before = neighbours(&model.atoms, &part, &seg, true);
    let after = neighbours(&model.atoms, &part, &seg, false);
    let ticks = tick_runs(&model.atoms);
    let inside = |special: bool| {
        let chosen = move |a: &Atom| a.can_escape() && (!special || a.plain.contains(['\\', '`', '*', '_', '~', '[', ']', '<', '>', '&', '!']));
        part.clone().filter(move |i| model.atoms.get(*i).is_some_and(chosen))
    };
    let attempt = |escapes: &[usize], style: Style| -> Option<Written> {
        let mut inner = vec![false; atoms.len()];
        let mut outer: Vec<usize> = Vec::new();
        for i in escapes {
            match i.checked_sub(part.start).and_then(|k| inner.get_mut(k)) {
                Some(slot) => *slot = true,
                None => outer.extend(model.atoms.get(*i).map(|a| a.at.start)),
            }
        }
        outer.sort_unstable();
        let (written, places) = emit(model, atoms, &inner, &ticks, style);
        let mut out = String::with_capacity(text.len() + written.len() + outer.len());
        let mut from = 0;
        for at in outer.iter().filter(|at| **at < seg.start) {
            out.push_str(text.get(from..*at)?);
            out.push('\\');
            from = *at;
        }
        out.push_str(text.get(from..seg.start)?);
        let shift = out.len();
        out.push_str(&written);
        from = seg.end;
        for at in outer.iter().filter(|at| **at >= seg.end) {
            out.push_str(text.get(from..*at)?);
            out.push('\\');
            from = *at;
        }
        out.push_str(text.get(from..)?);
        let read = scan(&out, defs)?;
        let places = places.into_iter().map(|p| p.start + shift..p.end + shift).collect();
        same(model, &read.model).then_some(Written { text: out, places, read })
    };
    let styles = || {
        [true, false].into_iter().flat_map(|reorder| {
            ["**", "__"].into_iter().flat_map(move |bold| ["*", "_"].into_iter().map(move |italic| Style { bold, italic, reorder }))
        })
    };
    let edges = |a: &[usize], b: &[usize]| -> Vec<usize> { a.iter().chain(b).copied().collect() };
    let near = |v: &[usize]| v.iter().take(1).copied().collect::<Vec<_>>();
    let all_edges = edges(&before, &after);
    let tiers: [Vec<usize>; 7] = [
        Vec::new(),
        near(&before),
        near(&after),
        edges(&near(&before), &near(&after)),
        all_edges.clone(),
        all_edges.iter().copied().chain(inside(true)).collect(),
        all_edges.iter().copied().chain(inside(false)).collect(),
    ];
    let mut tried: Option<&Vec<usize>> = None;
    for tier in &tiers {
        if tried == Some(tier) {
            continue;
        }
        tried = Some(tier);
        for style in styles() {
            let Some(mut found) = attempt(tier, style) else { continue };
            // Takes back the backslashes that were not needed; a very long list is left as it is.
            let mut escapes = tier.clone();
            if escapes.len() <= MINIMISED {
                for i in tier {
                    let fewer: Vec<usize> = escapes.iter().copied().filter(|e| e != i).collect();
                    if let Some(better) = attempt(&fewer, style) {
                        (found, escapes) = (better, fewer);
                    }
                }
            }
            return Ok(found);
        }
    }
    Err(Unrepresentable)
}

/// The most backslashes that are taken back one by one.
const MINIMISED: usize = 32;

/// The part of the text that is written again for the bytes `chosen`: with every element that
/// overlaps or touches it, and every element that touches those.
fn part_of(elements: &[Range<usize>], chosen: Range<usize>) -> Range<usize> {
    let mut sorted: Vec<&Range<usize>> = elements.iter().collect();
    sorted.sort_by_key(|e| e.start);
    let mut groups: Vec<Range<usize>> = Vec::new();
    for e in sorted {
        match groups.last_mut() {
            Some(g) if e.start <= g.end => g.end = g.end.max(e.end),
            _ => groups.push(e.clone()),
        }
    }
    let mut out = chosen;
    for g in groups {
        if g.start <= out.end && g.end >= out.start {
            out = out.start.min(g.start)..out.end.max(g.end);
        }
    }
    out
}

/// The places in `atoms` of those that start inside the bytes `seg`.
fn atoms_in(atoms: &[Atom], seg: &Range<usize>) -> Range<usize> {
    atoms.partition_point(|a| a.at.start < seg.start)..atoms.partition_point(|a| a.at.start < seg.end)
}

/// The bytes under the atoms `range`; a point where it is empty.
fn bytes_of(atoms: &[Atom], range: &Range<usize>, or: usize) -> Range<usize> {
    let first = atoms.get(range.start).map(|a| a.at.start);
    let last = range.end.checked_sub(1).and_then(|i| atoms.get(i)).map(|a| a.at.end);
    match first.zip(last) {
        Some((from, to)) if !range.is_empty() => from..to,
        _ => or..or,
    }
}

/// Writes the change of the atoms `chosen`, all inside the bytes `seg`, and gives the characters
/// that cover them.
fn changed(text: &str, defs: &str, model: &Model, seg: Range<usize>, chosen: Range<usize>) -> Result<Changed, Unrepresentable> {
    let part = atoms_in(&model.atoms, &seg);
    let written = render(text, defs, model, part.clone(), seg)?;
    // The atoms keep their order, so the text read back gives the place of each.
    let atoms = &written.read.model.atoms;
    let place = |i: usize| i.checked_sub(part.start).and_then(|k| written.places.get(k)).or_else(|| atoms.get(i).map(|a| &a.at));
    let from = place(chosen.start).map_or(written.text.len(), |p| p.start);
    let to = chosen.end.checked_sub(1).and_then(place).map_or(from, |p| p.end.max(from));
    let (from, to) = (chars_to(&written.text, from), chars_to(&written.text, to));
    Ok(Changed { text: written.text, from, to })
}

/// Whether the selection `[from, to)` (a caret: strictly inside) meets the bytes `r`.
fn meets(r: &Range<usize>, from: usize, to: usize) -> bool {
    if from < to { r.start < to && from < r.end } else { r.start < from && from < r.end }
}

/// The links of a block's text: the bytes each takes and where it goes.
pub fn links_in(text: &str, defs: &str) -> Vec<(Range<usize>, Link)> {
    scan(text, defs).map_or_else(Vec::new, |s| s.model.links.into_iter().map(|l| (l.whole, l.link)).collect())
}

/// The autolinks of a block's text (`<https://…>`, `<a@b.example>`): the bytes each takes,
/// brackets included, and where it goes.
pub fn autolinks_in(text: &str, defs: &str) -> Vec<(Range<usize>, String)> {
    let Some(Scan { model, autolinks, .. }) = scan(text, defs) else { return Vec::new() };
    let found = |a: Atom| {
        let at = autolinks.binary_search_by_key(&a.at.start, |x| x.0).ok().filter(|_| a.opaque)?;
        Some((a.at, autolinks.get(at)?.1.clone()))
    };
    model.atoms.into_iter().filter_map(found).collect()
}

/// The first link under the selection, or the one around the caret.
pub fn link_at(text: &str, from: usize, to: usize) -> Option<Link> {
    link_at_in(text, "", from, to)
}

/// [`link_at`] with the reference definitions of the page.
pub fn link_at_in(text: &str, defs: &str, from: usize, to: usize) -> Option<Link> {
    let Scan { model, autolinks, .. } = scan(text, defs)?;
    let (from, to) = (byte_at(text, from), byte_at(text, to));
    if let Some(l) = model.links.iter().find(|l| meets(&l.whole, from, to)) {
        return Some(l.link.clone());
    }
    let auto = |a: &Atom| autolinks.iter().find(|(at, _)| *at == a.at.start && a.opaque && meets(&a.at, from, to));
    model.atoms.iter().find_map(auto).map(|(_, dest)| Link { dest: dest.clone(), title: String::new() })
}

/// Whether the whole selection lies inside one code span.
pub fn in_code(text: &str, from: usize, to: usize) -> bool {
    let Some(Scan { model, .. }) = scan(text, "") else { return false };
    let range = under(&model, text, from, to);
    let Some(chosen) = model.atoms.get(range).filter(|a| !a.is_empty()) else { return false };
    // One span: no delimiter between two of its atoms, and none inside the selection.
    let one = chosen.iter().all(|a| a.marks.has(Marks::CODE)) && chosen.iter().zip(chosen.iter().skip(1)).all(|(a, b)| a.at.end == b.at.start);
    let inside = chosen.first().is_some_and(|a| a.at.start <= byte_at(text, from)) && chosen.last().is_some_and(|a| byte_at(text, to) <= a.at.end);
    one && inside
}

/// What a text holds that writing it must not turn into something else: its links, and the
/// constructs kept as written (images, autolinks, HTML, footnote marks).
fn constructs(text: &str, defs: &str) -> Option<(Vec<Link>, Vec<String>)> {
    let Scan { model, .. } = scan(text, defs)?;
    let kept = model.atoms.into_iter().filter(|a| a.opaque).map(|a| a.md).collect();
    Some((model.links.into_iter().map(|l| l.link).collect(), kept))
}

/// Whether a paragraph or heading written with `text` still has its links and images: the block
/// writer escapes a text that would be read as another block, which would make them literal text.
/// `true` also where the block cannot be written at all, which writing it reports.
pub fn block_holds(kind: crate::TextKind, text: &str, defs: &str) -> bool {
    let Ok((source, _)) = crate::render_text(kind, text) else { return true };
    constructs(&source, defs) == constructs(text, defs)
}

/// Puts `mark` on the atoms under the selection when one of them lacks it, else takes it off.
/// `Ok(None)`: there is no text under the selection to mark.
pub fn toggle_mark(text: &str, from: usize, to: usize, mark: Marks) -> Result<Option<Changed>, Unrepresentable> {
    toggle_mark_in(text, "", from, to, mark)
}

/// [`toggle_mark`] with the reference definitions of the page.
pub fn toggle_mark_in(text: &str, defs: &str, from: usize, to: usize, mark: Marks) -> Result<Option<Changed>, Unrepresentable> {
    let Scan { mut model, elements, .. } = scan(text, defs).ok_or(Unrepresentable)?;
    let range = under(&model, text, from, to);
    let counts = |a: &&Atom| mark == Marks::CODE || !a.is_space();
    let selected = model.atoms.get(range.clone()).unwrap_or(&[]);
    if !selected.iter().any(|a| counts(&a)) {
        return Ok(None);
    }
    let add = selected.iter().filter(counts).any(|a| !a.marks.has(mark));
    let seg = part_of(&elements, bytes_of(&model.atoms, &range, 0));
    for a in model.atoms.get_mut(range.clone()).unwrap_or(&mut []) {
        a.marks = if add { a.marks.with(mark) } else { a.marks.without(mark) };
        // A line break of a code span shows as a space only while it is in code.
        if a.raw && a.md == "\n" && !a.marks.has(Marks::CODE) {
            a.plain.clone_from(&a.md);
        }
    }
    tighten(&mut model.atoms);
    changed(text, defs, &model, seg, range).map(Some)
}

/// Sets, changes or (with `None`) removes the link of the selection. A link the selection or the
/// caret is in, its address included, is taken whole and keeps its title: there is never a link
/// put inside or beside it. With a caret outside a link, the text `label` is inserted with the
/// link and the caret goes after it. `Ok(None)`: nothing to do.
pub fn set_link(text: &str, from: usize, to: usize, dest: Option<&str>, label: &str) -> Result<Option<Changed>, Unrepresentable> {
    set_link_in(text, "", from, to, dest, label)
}

/// [`set_link`] with the reference definitions of the page.
pub fn set_link_in(text: &str, defs: &str, from: usize, to: usize, dest: Option<&str>, label: &str) -> Result<Option<Changed>, Unrepresentable> {
    let Scan { mut model, elements, autolinks, .. } = scan(text, defs).ok_or(Unrepresentable)?;
    let (at_from, at_to) = (byte_at(text, from), byte_at(text, to));
    let touched: Vec<usize> = (0..model.links.len()).filter(|l| model.links.get(*l).is_some_and(|l| meets(&l.whole, at_from, at_to))).collect();
    let is_auto = |a: &Atom| a.opaque && autolinks.binary_search_by_key(&a.at.start, |x| x.0).is_ok();
    // The atoms to link: those selected, with the whole of every link and autolink met.
    let mut range: Option<Range<usize>> = (from < to).then(|| under(&model, text, from, to)).filter(|r| !r.is_empty());
    for (i, a) in model.atoms.iter().enumerate() {
        let met = a.link.is_some_and(|l| touched.binary_search(&l).is_ok()) || (is_auto(a) && meets(&a.at, at_from, at_to));
        if met {
            range = Some(range.map_or(i..i + 1, |r| r.start.min(i)..r.end.max(i + 1)));
        }
    }
    let old = match touched.as_slice() {
        [one] => model.links.get(*one).map(|l| l.link.clone()),
        _ => None,
    };
    let title = old.as_ref().map_or_else(String::new, |l| l.title.clone());
    let link = dest.map(|d| Link { dest: d.to_string(), title });
    let Some(mut range) = range else {
        // Delimiters alone are selected: there is nothing to link.
        let (Some(link), true) = (link, from == to) else { return Ok(None) };
        let at = model.atoms.partition_point(|a| a.at.start < at_from);
        // The marks around the caret carry on over the new text.
        let before = at.checked_sub(1).and_then(|i| model.atoms.get(i)).map_or(Marks::NONE, |a| a.marks);
        let marks = model.atoms.get(at).map_or(Marks::NONE, |a| if a.marks.has(before) { before } else { a.marks });
        let whole = part_of(&elements, at_from..at_from);
        // The atoms written again, as they stand before the new ones come: an element that ends at
        // the caret is one of them, and the caret is then past its bytes.
        let old = atoms_in(&model.atoms, &whole);
        let id = model.links.len();
        model.links.push(LinkInfo { close: close_of(&link), link, whole: 0..0 });
        let new: Vec<Atom> = label.chars().filter(|c| !matches!(c, '\n' | '\r')).map(|c| Atom::typed(at_from..at_from, c, Some(id), marks)).collect();
        let count = new.len();
        model.atoms.splice(at..at, new);
        // Where the caret is in no element, the link alone is written and what stands around it
        // keeps its bytes; else, or if that does not read back, what the caret touches too.
        let alone = (!elements.iter().any(|e| e.start < at_from && at_from < e.end))
            .then(|| render(text, defs, &model, at..at + count, at_from..at_from).ok())
            .flatten();
        let written = match alone {
            Some(written) => written,
            None => {
                let part = if whole.is_empty() { at..at + count } else { old.start.min(at)..old.end.max(at) + count };
                render(text, defs, &model, part, whole)?
            }
        };
        // The caret goes after the link.
        let end = at
            .checked_add(count)
            .and_then(|e| e.checked_sub(1))
            .and_then(|last| written.read.model.atoms.get(last)?.link)
            .and_then(|l| written.read.model.links.get(l))
            .map_or(written.text.len(), |l| l.whole.end);
        let caret = chars_to(&written.text, end);
        return Ok(Some(Changed { text: written.text, from: caret, to: caret }));
    };
    let linked = model.atoms.get(range.clone()).is_some_and(|a| a.iter().any(|a| a.link.is_some() || is_auto(a)));
    // The same address for the link as it stands: nothing changes, not even how it is written.
    let only_old = old.is_some() && model.atoms.get(range.clone()).is_some_and(|a| a.iter().all(|a| a.link == touched.first().copied()));
    if (link.is_none() && !linked) || (only_old && link == old) {
        return Ok(None);
    }
    let seg = part_of(&elements, bytes_of(&model.atoms, &range, at_from));
    // Autolinks become their address as text; alone, the new address takes its place.
    let alone = range.len() == 1 && link.is_some() && model.atoms.get(range.start).is_some_and(is_auto);
    for i in range.clone().rev() {
        let Some(a) = model.atoms.get(i).filter(|a| is_auto(a)) else { continue };
        let inner = a.md.trim_start_matches('<').trim_end_matches('>');
        let shown = if alone { label } else { inner };
        let new: Vec<Atom> = shown.chars().map(|c| Atom::typed(a.at.clone(), c, None, a.marks)).collect();
        range.end = range.end + new.len() - 1;
        model.atoms.splice(i..=i, new);
    }
    let id = link.map(|link| {
        model.links.push(LinkInfo { close: close_of(&link), link, whole: 0..0 });
        model.links.len() - 1
    });
    for a in model.atoms.get_mut(range.clone()).unwrap_or(&mut []) {
        a.link = id;
    }
    changed(text, defs, &model, seg, range).map(Some)
}
