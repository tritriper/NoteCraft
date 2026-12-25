//! What a reader sees of a block's text (US-L1-14, SPEC §5.1.5): the text without its Markdown
//! signs, and where each border between two shown characters stands in the source.
//!
//! It is made from the atoms of [`super::scan`]: a delimiter, a link's brackets and address, the
//! backslash of an escape, a character reference, the angle brackets of an autolink and what writes
//! a hard line break are not shown. A construct the editor cannot represent (an image, HTML, a
//! footnote mark) stays as it is written. Offsets are characters, as in the commands.

use std::ops::Range;

use super::{Marks, Scan, scan};

/// A text longer than this, in bytes, is not read: it is shown as it is written.
pub const INLINE_MAX: usize = 32 << 10;

/// Where a shown character stands in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    /// Where what writes it starts.
    pub(super) whole: usize,
    /// Where the character itself starts, past the backslash of an escape.
    pub(super) visible: usize,
    pub(super) end: usize,
}

/// A stretch of shown characters with the same look; two links side by side are two.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownRun {
    /// Characters of the shown text.
    pub range: Range<usize>,
    pub marks: Marks,
    pub link: bool,
}

/// One of the two ends of what is hidden at a border.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// After the character before the border.
    Before,
    /// At the character after it.
    After,
}

/// A block's text as it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    text: String,
    places: Vec<Place>,
    /// For each border, where typed text goes.
    typing: Vec<usize>,
    runs: Vec<ShownRun>,
    /// Characters of the source.
    source: usize,
    /// Every character is shown as it is written, so `places` and `typing` are left empty.
    written: bool,
    /// The text is too long to be read, so it is shown with its signs.
    raw: bool,
}

impl Shown {
    /// A text shown as it is written: code, which has no signs.
    pub fn as_written(text: &str) -> Shown {
        as_written(text, false)
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The number of shown characters.
    pub fn len(&self) -> usize {
        if self.written { self.source } else { self.places.len() }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the text is shown as its source, being too long to be read.
    pub fn is_source(&self) -> bool {
        self.raw
    }

    pub fn runs(&self) -> &[ShownRun] {
        &self.runs
    }

    /// The border a source offset is at; inside what writes a character, the one before it.
    pub fn to_shown(&self, offset: usize) -> usize {
        if self.written { offset.min(self.source) } else { self.places.partition_point(|p| p.end <= offset) }
    }

    /// The border at the end of a selection that ends at `offset`: a character partly selected is
    /// in it.
    pub fn end_to_shown(&self, offset: usize) -> usize {
        if self.written { offset.min(self.source) } else { self.places.partition_point(|p| p.visible < offset) }
    }

    /// The source offset at one end of what is hidden at border `at`.
    pub fn to_source(&self, at: usize, side: Side) -> usize {
        let at = at.min(self.len());
        if self.written {
            return at;
        }
        match side {
            Side::Before => at.checked_sub(1).and_then(|i| self.places.get(i)).map_or(0, |p| p.end),
            Side::After => self.places.get(at).map_or(self.source, |p| p.visible),
        }
    }

    /// The source offset where what writes the character after border `at` starts, the backslash of
    /// an escape included.
    pub fn start_of(&self, at: usize) -> usize {
        if self.written { at.min(self.source) } else { self.places.get(at).map_or(self.source, |p| p.whole) }
    }

    /// The source offset where text typed at border `at` goes: inside the bold, italic or
    /// strikethrough that ends there, outside code and links.
    pub fn typing(&self, at: usize) -> usize {
        if self.written { at.min(self.source) } else { self.typing.get(at.min(self.len())).copied().unwrap_or(self.source) }
    }

    /// The source selection of the shown characters `[from, to)`; a caret where they are equal.
    pub fn selection(&self, from: usize, to: usize) -> (usize, usize) {
        if from >= to { (self.typing(from), self.typing(from)) } else { (self.to_source(from, Side::After), self.to_source(to, Side::Before)) }
    }
}

/// Whether `text` could hold a Markdown sign.
fn has_signs(text: &str) -> bool {
    text.contains(['\\', '*', '_', '~', '`', '[', '<', '&']) || text.contains("  \n")
}

/// The text as written: every character is shown.
fn as_written(text: &str, raw: bool) -> Shown {
    let source = text.chars().count();
    let runs = if source == 0 { Vec::new() } else { vec![ShownRun { range: 0..source, marks: Marks::NONE, link: false }] };
    Shown { text: text.to_string(), places: Vec::new(), typing: Vec::new(), runs, source, written: true, raw }
}

/// The shown form of `text`, with the reference definitions `defs` of the page known.
pub fn shown(text: &str, defs: &str) -> Shown {
    if text.len() > INLINE_MAX {
        return as_written(text, true);
    }
    if !has_signs(text) {
        return as_written(text, false);
    }
    scan(text, defs).map_or_else(|| as_written(text, false), |s| of(text, &s))
}

/// The character offset of each byte offset of `text`, its end included.
pub(super) fn char_offsets(text: &str) -> Vec<usize> {
    let mut out = Vec::with_capacity(text.len() + 1);
    let mut n = 0;
    for c in text.chars() {
        out.extend(std::iter::repeat_n(n, c.len_utf8()));
        n += 1;
    }
    out.push(n);
    out
}

/// The shown form of a text that was read.
pub(super) fn of(text: &str, scan: &Scan) -> Shown {
    let chars = char_offsets(text);
    let char_of = |byte: usize| chars.get(byte).copied().unwrap_or_else(|| chars.last().copied().unwrap_or(0));
    let atoms = &scan.model.atoms;
    let auto = |at: usize| scan.autolinks.binary_search_by_key(&at, |x| x.0).is_ok();
    let mut shown = String::with_capacity(text.len());
    let mut places: Vec<Place> = Vec::new();
    let mut runs: Vec<ShownRun> = Vec::new();
    // The link of the last run: by its number, an autolink by where it starts.
    let mut last_link: Option<(bool, usize)> = None;
    let mut tight: Vec<Range<usize>> = scan.tight.iter().map(|r| char_of(r.start)..char_of(r.end)).collect();
    // The spaces that write a hard line break, found from the break back.
    let mut hidden = vec![false; atoms.len()];
    for (i, a) in atoms.iter().enumerate() {
        if a.md == "\n" && !a.raw {
            let before = atoms.get(..i).unwrap_or(&[]);
            let spaces = before.iter().rev().take_while(|b| b.md == " " && !b.marks.has(Marks::CODE)).count();
            if spaces >= 2 {
                for slot in hidden.get_mut(i - spaces..i).unwrap_or(&mut []) {
                    *slot = true;
                }
            }
        }
    }
    for (a, hidden) in atoms.iter().zip(&hidden) {
        if *hidden {
            continue;
        }
        let (from, to) = (char_of(a.at.start), char_of(a.at.end));
        let own = if a.opaque && auto(a.at.start) { Some((true, a.at.start)) } else { a.link.map(|l| (false, l)) };
        let link = own.is_some();
        let mut goes_on = std::mem::replace(&mut last_link, own) == own;
        let mut push = |c: char, place: Place| {
            let at = places.len();
            shown.push(c);
            places.push(place);
            match runs.last_mut() {
                Some(last) if goes_on && last.marks == a.marks => last.range.end = at + 1,
                _ => runs.push(ShownRun { range: at..at + 1, marks: a.marks, link }),
            }
            goes_on = true;
        };
        if a.opaque && auto(a.at.start) {
            tight.push(from..to);
            let inner = a.md.trim_start_matches('<').trim_end_matches('>');
            for (i, c) in inner.chars().enumerate() {
                let at = from + 1 + i;
                push(c, Place { whole: at, visible: at, end: at + 1 });
            }
        } else if a.opaque {
            for (i, c) in a.md.chars().enumerate() {
                push(c, Place { whole: from + i, visible: from + i, end: from + i + 1 });
            }
        } else {
            let escape = !a.raw && a.md.len() > a.plain.len() && a.md.starts_with('\\');
            // A code span's line break shows as a space.
            for c in a.plain.chars() {
                push(c, Place { whole: from, visible: if escape { from + 1 } else { from }, end: to });
            }
        }
    }
    let source = chars.last().copied().unwrap_or(0);
    let typing = typing_places(&places, &tight, source);
    Shown { text: shown, places, typing, runs, source, written: false, raw: false }
}

/// Where typed text goes at each border (see [`Shown::typing`]).
fn typing_places(places: &[Place], tight: &[Range<usize>], source: usize) -> Vec<usize> {
    // The code spans and links by where they end, to meet them in the order of the borders.
    let mut ends: Vec<&Range<usize>> = tight.iter().collect();
    ends.sort_by_key(|e| e.end);
    let mut next = 0;
    let mut out = Vec::with_capacity(places.len() + 1);
    let first = places.first().map_or(0, |p| {
        tight
            .iter()
            .filter(|e| e.start < p.visible.max(e.start + 1) && e.start <= p.whole && e.end >= p.end)
            .map(|e| e.start)
            .min()
            .unwrap_or(p.whole)
    });
    out.push(first);
    for (i, before) in places.iter().enumerate() {
        let lo = before.end;
        let hi = places.get(i + 1).map_or(source, |p| p.visible);
        let mut at = lo;
        while ends.get(next).is_some_and(|e| e.end < lo) {
            next += 1;
        }
        for e in ends.iter().skip(next).take_while(|e| e.end <= hi) {
            if e.start < lo && e.end >= lo {
                at = at.max(e.end);
            }
        }
        out.push(at);
    }
    out
}
