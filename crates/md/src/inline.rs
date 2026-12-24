//! The inline model of a block's text (US-L1-14, file-format §4.5): bold, italic, strikethrough,
//! inline code and links over plain text.
//!
//! A text is cut into atoms: a character, an escape, a character reference, or a whole construct
//! the model does not hold (HTML, an image, an autolink, a footnote mark), which is kept as it is
//! written. The delimiters of the marks are not atoms. A change writes the atoms again with the
//! delimiters their marks need and reads the result back; when no form reads back as the same
//! atoms and marks, nothing is changed. A text that is not changed is never written again.
//!
//! Offsets taken and given are characters of the Markdown text. One pass over the parser's events
//! and one over the atoms, so the time is linear in the text.

use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};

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

    fn typed(plain: char, link: Option<usize>, marks: Marks) -> Atom {
        Atom { at: 0..0, plain: plain.to_string(), md: escaped(&plain.to_string(), false), raw: false, opaque: false, marks, link }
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

/// Reads `text`. `None` when it cannot be read as inline content.
fn scan(text: &str) -> Option<Scan> {
    let (aug, map) = augment(text);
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
                cover(&mut depth, &span, 0);
                mark(&mut markup, span.start..span.start + 2);
                mark(&mut markup, span.end.saturating_sub(2)..span.end);
            }
            Event::Start(Tag::Emphasis) => {
                cover(&mut depth, &span, 1);
                mark(&mut markup, span.start..span.start + 1);
                mark(&mut markup, span.end.saturating_sub(1)..span.end);
            }
            Event::Start(Tag::Strikethrough) => {
                let n = run_of(src.as_bytes(), b'~').min(2);
                cover(&mut depth, &span, 2);
                mark(&mut markup, span.start..span.start + n);
                mark(&mut markup, span.end.saturating_sub(n)..span.end);
            }
            Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => {}
            Event::Code(_) => {
                cover(&mut depth, &span, 3);
                let content = code_span(src).content;
                mark(&mut markup, span.start..span.start + content.start);
                mark(&mut markup, span.start + content.end..span.end);
            }
            Event::Start(Tag::Link { link_type, dest_url, title, .. }) => {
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
    Some(Scan { model: Model { atoms, links }, markup })
}

/// The parts of `text` as they are drawn, in order and covering it. A text that cannot be read as
/// inline content is one plain part.
pub fn runs(text: &str) -> Vec<Run> {
    let plain = |range| Run { range, marks: Marks::NONE, link: false, markup: false };
    let Some(Scan { model, markup }) = scan(text) else { return vec![plain(0..text.len())] };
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
            (marks, link) = (a.marks, a.link.is_some());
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
    let Some(Scan { model, .. }) = scan(markdown) else {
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
        model.atoms.extend(p.text.chars().map(|c| Atom::typed(c, link, p.marks)));
    }
    tighten(&mut model.atoms);
    Ok(render(&model)?.0)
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
    /// Escape every ASCII punctuation character of the text.
    escape: bool,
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
    style: Style,
    out: String,
    /// What is open, outermost first, with the atom before which it ends.
    stack: Vec<(Open, usize)>,
    /// The content of the code span being written, and the places of its atoms in it.
    code: String,
    code_atoms: Vec<(usize, Range<usize>)>,
    /// Where each atom was written, in bytes.
    places: Vec<Range<usize>>,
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
        let mut runs = vec![false; code.len() + 2];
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

fn emit(model: &Model, style: Style) -> (String, Vec<Range<usize>>) {
    let atoms = &model.atoms;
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
    let mut w =
        Writer { model, style, out: String::new(), stack: Vec::new(), code: String::new(), code_atoms: Vec::new(), places: vec![0..0; atoms.len()] };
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
            if a.opaque || a.plain == "\n" {
                w.out.push_str(&a.md);
            } else if a.raw || (style.escape && a.plain.chars().all(|c| c.is_ascii_punctuation())) {
                w.out.push_str(&escaped(&a.plain, style.escape));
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

/// The model as Markdown, with the place of each atom in it. The simplest delimiters that read
/// back as the same model.
fn render(model: &Model) -> Result<(String, Vec<Range<usize>>), Unrepresentable> {
    for escape in [false, true] {
        for reorder in [true, false] {
            for bold in ["**", "__"] {
                for italic in ["*", "_"] {
                    let (out, places) = emit(model, Style { bold, italic, escape, reorder });
                    if scan(&out).is_some_and(|back| same(model, &back.model)) {
                        return Ok((out, places));
                    }
                }
            }
        }
    }
    Err(Unrepresentable)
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

/// Writes the model and gives the characters that cover `atoms`.
fn changed(model: &Model, atoms: Range<usize>) -> Result<Changed, Unrepresentable> {
    let (text, places) = render(model)?;
    let from = places.get(atoms.start).map_or(text.len(), |p| p.start);
    let to = atoms.end.checked_sub(1).and_then(|i| places.get(i)).map_or(from, |p| p.end.max(from));
    let (from, to) = (chars_to(&text, from), chars_to(&text, to));
    Ok(Changed { text, from, to })
}

/// The links of a block's text: the bytes each takes and where it goes.
pub fn links(text: &str) -> Vec<(Range<usize>, Link)> {
    scan(text).map_or_else(Vec::new, |s| s.model.links.into_iter().map(|l| (l.whole, l.link)).collect())
}

/// The first link under the selection, or the one around the caret.
pub fn link_at(text: &str, from: usize, to: usize) -> Option<Link> {
    let model = scan(text)?.model;
    let found = if from < to {
        model.atoms.get(under(&model, text, from, to))?.iter().find_map(|a| a.link)
    } else {
        let caret = byte_at(text, from);
        model.links.iter().position(|l| l.whole.start < caret && caret < l.whole.end)
    };
    model.links.get(found?).map(|l| l.link.clone())
}

/// Puts `mark` on the atoms under the selection when one of them lacks it, else takes it off.
/// `Ok(None)`: there is no text under the selection to mark.
pub fn toggle_mark(text: &str, from: usize, to: usize, mark: Marks) -> Result<Option<Changed>, Unrepresentable> {
    let mut model = scan(text).ok_or(Unrepresentable)?.model;
    let range = under(&model, text, from, to);
    let counts = |a: &&Atom| mark == Marks::CODE || !a.is_space();
    let selected = model.atoms.get(range.clone()).unwrap_or(&[]);
    if !selected.iter().any(|a| counts(&a)) {
        return Ok(None);
    }
    let add = selected.iter().filter(counts).any(|a| !a.marks.has(mark));
    for a in model.atoms.get_mut(range.clone()).unwrap_or(&mut []) {
        a.marks = if add { a.marks.with(mark) } else { a.marks.without(mark) };
    }
    tighten(&mut model.atoms);
    changed(&model, range).map(Some)
}

/// Sets, changes or (with `None`) removes the link of the selection. A link the selection touches
/// is taken whole. With a caret: the link around it is changed or removed; outside a link, the
/// text `label` is inserted with the link. `Ok(None)`: nothing to do.
pub fn set_link(text: &str, from: usize, to: usize, dest: Option<&str>, label: &str) -> Result<Option<Changed>, Unrepresentable> {
    let mut model = scan(text).ok_or(Unrepresentable)?.model;
    let caret = byte_at(text, from);
    let mut range = if from < to {
        under(&model, text, from, to)
    } else {
        // The link around the caret, if any.
        match model.links.iter().position(|l| l.whole.start < caret && caret < l.whole.end) {
            Some(l) => {
                let start = model.atoms.iter().position(|a| a.link == Some(l)).unwrap_or(0);
                let end = model.atoms.iter().rposition(|a| a.link == Some(l)).map_or(start, |i| i + 1);
                start..end
            }
            None => {
                let at = model.atoms.iter().position(|a| a.at.start >= caret).unwrap_or(model.atoms.len());
                at..at
            }
        }
    };
    let link = dest.map(|d| Link { dest: d.to_string(), title: String::new() });
    if range.is_empty() {
        let Some(link) = link else { return Ok(None) };
        // The marks around the caret carry on over the new text.
        let at = range.start;
        let before = at.checked_sub(1).and_then(|i| model.atoms.get(i)).map_or(Marks::NONE, |a| a.marks);
        let marks = model.atoms.get(at).map_or(Marks::NONE, |a| if a.marks.has(before) { before } else { a.marks });
        let id = model.links.len();
        model.links.push(LinkInfo { close: close_of(&link), link, whole: 0..0 });
        let new: Vec<Atom> = label.chars().filter(|c| !matches!(c, '\n' | '\r')).map(|c| Atom::typed(c, Some(id), marks)).collect();
        let count = new.len();
        model.atoms.splice(at..at, new);
        let out = changed(&model, at..at + count)?;
        return Ok(Some(Changed { from: out.to, ..out }));
    }
    // Links the selection touches are taken whole.
    let link_at = |i: usize| model.atoms.get(i).and_then(|a| a.link);
    if let Some(l) = link_at(range.start) {
        while range.start > 0 && link_at(range.start - 1) == Some(l) {
            range.start -= 1;
        }
    }
    if let Some(l) = range.end.checked_sub(1).and_then(link_at) {
        while link_at(range.end) == Some(l) {
            range.end += 1;
        }
    }
    let id = link.map(|link| {
        model.links.push(LinkInfo { close: close_of(&link), link, whole: 0..0 });
        model.links.len() - 1
    });
    if id.is_none() && model.atoms.get(range.clone()).is_some_and(|a| a.iter().all(|a| a.link.is_none())) {
        return Ok(None);
    }
    for a in model.atoms.get_mut(range.clone()).unwrap_or(&mut []) {
        a.link = id;
    }
    changed(&model, range).map(Some)
}
