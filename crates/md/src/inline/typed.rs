//! Changes to what a block shows (US-L1-14): text typed or erased, a block split or joined. The
//! offsets are characters of the source; what is shown changes by exactly the change asked for,
//! the delimiters stay paired, and a character that would read as a sign is escaped.
//!
//! The bytes are first changed where the change is and read back. Where that does not show what is
//! wanted, the part around it is written again (see [`super::render`]), then the whole text.

use std::ops::Range;

use super::shown::{INLINE_MAX, char_offsets, of};
use super::{Atom, Link, LinkInfo, Marks, Model, Scan, atoms_in, bytes_of, close_of, part_of, render, same, scan, tighten};

/// Text typed into a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typed {
    pub text: String,
    /// The source characters that write what was typed; a caret is at `to`.
    pub from: usize,
    pub to: usize,
    /// The marks the next typed text is to get (`true`) or to be without, at the caret.
    pub waiting: Vec<(Marks, bool)>,
}

const MARKS: [Marks; 4] = [Marks::BOLD, Marks::ITALIC, Marks::STRIKE, Marks::CODE];

fn read(text: &str, defs: &str) -> Option<Scan> {
    if text.len() > INLINE_MAX { None } else { scan(text, defs) }
}

fn byte_of(text: &str, at: usize) -> usize {
    text.char_indices().nth(at).map_or(text.len(), |(i, _)| i)
}

/// The atoms `[from, to)` bytes meet; where they are equal, the border before the atom at `from`.
fn met(atoms: &[Atom], from: usize, to: usize) -> Range<usize> {
    let start = atoms.partition_point(|a| a.at.end <= from);
    let end = if from < to { atoms.partition_point(|a| a.at.start < to).max(start) } else { start };
    start..end
}

/// The byte where typed text goes before atom `k` (see [`super::shown::Shown::typing`]).
fn typing_byte(text: &str, scan: &Scan, k: usize) -> usize {
    let shown = of(text, scan);
    // The border before atom `k`, in shown characters.
    let border = scan.model.atoms.get(..k).and_then(<[Atom]>::last).map_or(0, |a| {
        let end = text.get(..a.at.end).map_or(0, |s| s.chars().count());
        shown.to_shown(end)
    });
    byte_of(text, shown.typing(border))
}

/// A text written again, and what it reads as.
struct New {
    text: String,
    read: Scan,
}

/// `text` with the atoms `r` replaced by `new`; `at` is the byte a change at a caret goes.
fn rewrite(text: &str, defs: &str, scan_: &Scan, links: Vec<LinkInfo>, r: Range<usize>, new: &[Atom], at: usize) -> Option<New> {
    let atoms = &scan_.model.atoms;
    let mut want = Model { atoms: atoms.clone(), links };
    want.atoms.splice(r.clone(), new.iter().cloned());
    let removed = atoms.get(r.clone())?;
    // First the bytes of the change alone: what is removed, with the signs left with nothing.
    let mut cuts: Vec<Range<usize>> = removed.iter().map(|a| a.at.clone()).collect();
    if new.is_empty() {
        let within = |e: &&Range<usize>| {
            let inside = atoms_in(atoms, e);
            !inside.is_empty() && inside.start >= r.start && inside.end <= r.end
        };
        cuts.extend(scan_.elements.iter().filter(within).cloned());
    }
    cuts.sort_by_key(|c| c.start);
    let insert = removed.first().map_or(at, |a| a.at.start);
    let typed: String = new.iter().map(|a| if a.marks.has(Marks::CODE) { a.plain.as_str() } else { a.md.as_str() }).collect();
    let mut out = String::with_capacity(text.len() + typed.len());
    let mut from = 0;
    let mut put = false;
    for cut in cuts.iter().chain(std::iter::once(&(text.len()..text.len()))) {
        if !put && insert <= cut.start.max(from) {
            out.push_str(text.get(from..insert.max(from))?);
            out.push_str(&typed);
            from = insert.max(from);
            put = true;
        }
        if cut.start >= from {
            out.push_str(text.get(from..cut.start)?);
        }
        from = from.max(cut.end);
    }
    let holds = |read: &Scan| same(&want, &read.model);
    if let Some(read) = scan(&out, defs).filter(holds) {
        return Some(New { text: out, read });
    }
    tighten(&mut want.atoms);
    let seg = part_of(&scan_.elements, bytes_of(atoms, &r, at));
    let old = atoms_in(atoms, &seg);
    let (start, end) = if old.is_empty() { (r.start, r.end) } else { (old.start.min(r.start), old.end.max(r.end)) };
    let bytes = bytes_of(atoms, &(start..end), seg.start);
    let seg = if start == end { seg } else { seg.start.min(bytes.start)..seg.end.max(bytes.end) };
    let part = start..end - r.len() + new.len();
    // Where Markdown cannot hold a mark as it falls (punctuation next to a word), the text shown
    // matters more: the mark gives way at the punctuation first, then over the whole part.
    for give_way in [None, Some(false), Some(true)] {
        if let Some(all) = give_way {
            unmark(&mut want.atoms, &part, all);
        }
        let written = render(text, defs, &want, part.clone(), seg.clone())
            // What has to be escaped can stand outside the part.
            .or_else(|_| render(text, defs, &want, 0..want.atoms.len(), 0..text.len()));
        if let Ok(written) = written {
            return Some(New { text: written.text, read: written.read });
        }
    }
    None
}

/// Takes bold, italic and strikethrough off the atoms of `part`: all of them, or the punctuation
/// at the ends of their runs.
fn unmark(atoms: &mut [Atom], part: &Range<usize>, all: bool) {
    let punctuation = |a: &Atom| !a.marks.has(Marks::CODE) && a.plain.chars().all(|c| c.is_ascii_punctuation());
    for mark in [Marks::BOLD, Marks::ITALIC, Marks::STRIKE] {
        for _ in 0..2 {
            let mut open = false;
            for i in part.clone() {
                let Some(a) = atoms.get_mut(i) else { break };
                if !a.marks.has(mark) {
                    open = false;
                } else if all || !open && punctuation(a) {
                    a.marks = a.marks.without(mark);
                } else {
                    open = true;
                }
            }
            if let Some(found) = atoms.get_mut(part.clone()) {
                found.reverse();
            }
        }
    }
    tighten(atoms);
}

/// The source characters of the `count` atoms from `k` of a text written again; with none, the
/// caret before atom `k`.
fn places(new: &New, k: usize, count: usize) -> (usize, usize) {
    let chars = char_offsets(&new.text);
    let char_of = |byte: usize| chars.get(byte).copied().unwrap_or(0);
    let atom = |i: usize| new.read.model.atoms.get(i);
    match (count.checked_sub(1).and_then(|n| atom(k + n)), atom(k)) {
        (Some(last), Some(first)) => (char_of(first.at.start), char_of(last.at.end)),
        _ => {
            let at = char_of(typing_byte(&new.text, &new.read, k));
            (at, at)
        }
    }
}

/// A change strictly inside the address of an autolink, which shows it, stays an autolink when
/// that still reads as one.
fn in_autolink(text: &str, defs: &str, scan_: &Scan, from: usize, to: usize, typed: &str) -> Option<Typed> {
    let inside = |a: &Atom| a.opaque && a.at.start < from && to < a.at.end && scan_.autolinks.iter().any(|x| x.0 == a.at.start);
    let start = scan_.model.atoms.iter().find(|a| inside(a))?.at.start;
    let out = format!("{}{typed}{}", text.get(..from)?, text.get(to..)?);
    let read = scan(&out, defs)?;
    let still = read.autolinks.iter().any(|x| x.0 == start);
    let end = out.get(..from + typed.len())?.chars().count();
    let begin = out.get(..from)?.chars().count();
    (still && read.model.atoms.len() == scan_.model.atoms.len()).then_some(Typed { text: out, from: begin, to: end, waiting: Vec::new() })
}

/// The autolinks a change cuts into become their address as plain characters.
fn open_autolinks(scan_: &mut Scan, from: usize, to: usize) {
    for i in (0..scan_.model.atoms.len()).rev() {
        let Some(a) = scan_.model.atoms.get(i).filter(|a| a.opaque && scan_.autolinks.iter().any(|x| x.0 == a.at.start)) else { continue };
        let cut = |x: usize| a.at.start < x && x < a.at.end;
        if !(cut(from) || cut(to)) {
            continue;
        }
        let inner = a.md.trim_start_matches('<').trim_end_matches('>');
        let new: Vec<Atom> = inner
            .char_indices()
            .map(|(k, c)| {
                let at = a.at.start + 1 + k;
                Atom::typed(at..at + c.len_utf8(), c, a.link, a.marks)
            })
            .collect();
        scan_.elements.push(a.at.clone());
        scan_.model.atoms.splice(i..=i, new);
    }
}

fn is_blank(typed: &str) -> bool {
    !typed.is_empty() && typed.chars().all(char::is_whitespace)
}

/// Replaces the source characters `[from, to)` of `text` with `typed`, shown as it is typed. With
/// a selection, what meets it goes, with the signs left around nothing. `armed` are the marks
/// chosen for this text. `None`: the text is not read (too long), or no form shows the change.
pub fn type_text(text: &str, defs: &str, from: usize, to: usize, typed: &str, armed: &[(Marks, bool)]) -> Option<Typed> {
    let mut read_ = read(text, defs)?;
    let (from, to) = (byte_of(text, from), byte_of(text, to.max(from)));
    if armed.is_empty()
        && let Some(done) = in_autolink(text, defs, &read_, from, to, typed)
    {
        return Some(done);
    }
    open_autolinks(&mut read_, from, to);
    let atoms = &read_.model.atoms;
    let mut r = met(atoms, from, to);
    let removed = atoms.get(r.clone())?;
    if typed.is_empty() && removed.is_empty() {
        let at = text.get(..from)?.chars().count();
        return Some(Typed { text: text.to_string(), from: at, to: at, waiting: Vec::new() });
    }
    let before = r.start.checked_sub(1).and_then(|i| atoms.get(i));
    let after = atoms.get(r.end);
    let (first, last) = (removed.first(), removed.last());
    let lead = first.or(before).or(after);
    let flanking = lead.map_or(Marks::NONE, |a| a.marks.without(Marks::CODE));
    // Code and links go on only for text typed inside one.
    let code = |a: &Atom| a.marks.has(Marks::CODE);
    let in_code = match first.zip(last) {
        Some((f, l)) => {
            code(f) && (before.is_some_and(|b| code(b) && b.at.end == f.at.start) || after.is_some_and(|a| code(a) && l.at.end == a.at.start))
        }
        None => before.zip(after).is_some_and(|(b, a)| code(b) && code(a) && b.at.end == a.at.start),
    };
    let link = match first {
        Some(f) => f.link.filter(|l| before.is_some_and(|b| b.link == Some(*l)) || after.is_some_and(|a| a.link == Some(*l))),
        None => before.and_then(|b| b.link).filter(|l| after.is_some_and(|a| a.link == Some(*l))),
    };
    let mut marks = if in_code { flanking.with(Marks::CODE) } else { flanking };
    for (mark, on) in armed {
        marks = if *on { marks.with(*mark) } else { marks.without(*mark) };
    }
    let at = typing_byte(text, &read_, r.start);
    let point = first.map_or(at, |a| a.at.start);
    let mut new: Vec<Atom> = typed
        .chars()
        .map(|c| {
            let mut atom = Atom::typed(point..point, c, link, marks);
            atom.raw = marks.has(Marks::CODE);
            atom
        })
        .collect();
    let count = new.len();
    // A word typed after the spaces that followed marked text is one span with it.
    if !is_blank(typed) {
        let mut start = r.start;
        for (mark, on) in armed {
            let mut j = r.start;
            while j.checked_sub(1).and_then(|i| atoms.get(i)).is_some_and(|a| a.is_space() && !a.marks.has(*mark)) {
                j -= 1;
            }
            if *on && *mark != Marks::CODE && j < r.start && j.checked_sub(1).and_then(|i| atoms.get(i)).is_some_and(|a| a.marks.has(*mark)) {
                start = start.min(j);
            }
        }
        if start < r.start {
            let mut spaces: Vec<Atom> = atoms.get(start..r.start)?.to_vec();
            for a in &mut spaces {
                for (mark, _) in armed.iter().filter(|a| a.1) {
                    a.marks = a.marks.with(*mark);
                }
            }
            spaces.append(&mut new);
            new = spaces;
            r.start = start;
        }
    }
    let done = rewrite(text, defs, &read_, read_.model.links.clone(), r.clone(), &new, at)?;
    let (a, b) = places(&done, r.start + new.len() - count, count);
    let mut waiting = Vec::new();
    if is_blank(typed) {
        // White space shows no bold, italic or strikethrough: they wait for the word.
        let shows = done.read.model.atoms.get(r.start).map_or(Marks::NONE, |a| a.marks);
        waiting = armed.iter().copied().filter(|(m, _)| *m != Marks::CODE).collect();
        for mark in MARKS.into_iter().filter(|m| *m != Marks::CODE) {
            if marks.has(mark) && !shows.has(mark) && !waiting.iter().any(|(m, _)| *m == mark) {
                waiting.push((mark, true));
            }
        }
    }
    Some(Typed { text: done.text, from: a, to: b, waiting })
}

/// Whether the source characters `[from, to)` hold the sign that opens a format without the one
/// that closes it, or the other way round.
pub fn cuts_a_pair(text: &str, defs: &str, from: usize, to: usize) -> bool {
    let Some(scan_) = read(text, defs) else { return false };
    let (from, to) = (byte_of(text, from), byte_of(text, to));
    let atoms = &scan_.model.atoms;
    scan_.elements.iter().any(|e| {
        let inside = atoms_in(atoms, e);
        let first = atoms.get(inside.clone()).and_then(<[Atom]>::first);
        let last = atoms.get(inside).and_then(<[Atom]>::last);
        let (Some(first), Some(last)) = (first, last) else { return false };
        let meets = |a: usize, b: usize| a < b && a < to && from < b;
        meets(e.start, first.at.start) != meets(last.at.end, e.end)
    })
}

/// Removes what meets the source characters `[from, to)`, with the signs left around nothing. The
/// caret is where text typed there would go.
pub fn erase(text: &str, defs: &str, from: usize, to: usize) -> Option<Typed> {
    type_text(text, defs, from, to, "", &[])
}

/// A format whose closing sign was just typed.
struct Closing {
    /// The atoms of the signs and what is between them.
    whole: Range<usize>,
    content: Range<usize>,
    mark: Marks,
    link: Option<Link>,
}

/// Whether atom `i` is the character `sign`, typed as itself outside code.
fn literal(atoms: &[Atom], i: Option<usize>, sign: char) -> bool {
    i.and_then(|i| atoms.get(i)).is_some_and(|a| !a.opaque && !a.marks.has(Marks::CODE) && a.plain.chars().eq([sign]))
}

/// The pair of `n` times `sign` around some content that ends before atom `k`.
fn pair(atoms: &[Atom], k: usize, sign: char, n: usize, mark: Marks) -> Option<Closing> {
    let lit = |i: Option<usize>| literal(atoms, i, sign);
    let close = k.checked_sub(n)?;
    if !(close..k).all(|i| lit(Some(i))) || lit(close.checked_sub(1)) {
        return None;
    }
    // The nearest run of the sign before it must be the opening one.
    let last = (0..close).rev().find(|i| lit(Some(*i)))?;
    let mut open = last;
    while lit(open.checked_sub(1)) {
        open -= 1;
    }
    let content = last + 1..close;
    let edge = |i: Option<&Atom>| i.is_some_and(|a| !a.is_space());
    let inner = atoms.get(content.clone())?;
    let code = mark == Marks::CODE;
    let spaces_only = inner.iter().all(Atom::is_space);
    (last + 1 - open == n && !inner.is_empty() && !spaces_only && (code || edge(inner.first()) && edge(inner.last()))).then_some(Closing {
        whole: open..k,
        content,
        mark,
        link: None,
    })
}

/// The link `[text](address)` that ends before atom `k`.
fn typed_link(atoms: &[Atom], k: usize, address: &dyn Fn(&str) -> Option<String>) -> Option<Closing> {
    let lit = |i: usize, c: char| literal(atoms, Some(i), c);
    let close = k.checked_sub(1).filter(|i| lit(*i, ')'))?;
    let middle = (0..close.checked_sub(1)?).rev().find(|i| lit(*i, ']') && lit(i + 1, '('))?;
    let dest: String = atoms.get(middle + 2..close)?.iter().map(|a| a.plain.as_str()).collect();
    let mut depth = Some(0usize);
    for c in dest.chars() {
        depth = match c {
            '(' => depth.map(|d| d + 1),
            ')' => depth.and_then(|d| d.checked_sub(1)),
            _ => depth,
        };
    }
    // A `)` that closes a parenthesis of the address does not end the link.
    if depth != Some(0) || dest.is_empty() || dest.contains(char::is_whitespace) {
        return None;
    }
    let mut nested = 0usize;
    let mut open = None;
    for i in (0..middle).rev() {
        if lit(i, ']') {
            nested += 1;
        } else if lit(i, '[') {
            if nested == 0 {
                open = Some(i);
                break;
            }
            nested -= 1;
        }
    }
    let open = open?;
    let content = open + 1..middle;
    let plain = atoms.get(content.clone())?;
    let image = literal(atoms, open.checked_sub(1), '!');
    let linked = atoms.get(open..k)?.iter().any(|a| a.link.is_some() || a.opaque);
    if image || linked || plain.is_empty() {
        return None;
    }
    let dest = address(&dest)?;
    Some(Closing { whole: open..k, content, mark: Marks::NONE, link: Some(Link { dest, title: String::new() }) })
}

/// Applies the format closed by the sign that ends at the source character `caret` of `text`:
/// `**word**`, `*word*`, `~~word~~`, `` `word` `` or `[text](address)`, its signs hidden.
/// `address` gives the destination a link to `url` is written with, or refuses it. `None`: nothing
/// is closed there.
pub fn close_signs(text: &str, defs: &str, caret: usize, address: &dyn Fn(&str) -> Option<String>) -> Option<Typed> {
    let read_ = read(text, defs)?;
    let atoms = &read_.model.atoms;
    let caret = byte_of(text, caret);
    let k = atoms.partition_point(|a| a.at.end <= caret);
    let last = atoms.get(k.checked_sub(1)?)?;
    let closing = match last.plain.as_str() {
        "*" => pair(atoms, k, '*', 2, Marks::BOLD).or_else(|| pair(atoms, k, '*', 1, Marks::ITALIC)),
        "~" => pair(atoms, k, '~', 2, Marks::STRIKE),
        "`" => pair(atoms, k, '`', 1, Marks::CODE),
        ")" => typed_link(atoms, k, address),
        _ => None,
    }?;
    // The signs are one with what is around them: not half in a link.
    let signs = atoms.get(closing.whole.clone())?;
    if closing.link.is_none() && signs.iter().any(|a| a.link != signs.first().and_then(|f| f.link)) {
        return None;
    }
    let mut links = read_.model.links.clone();
    let id = closing.link.map(|link| {
        links.push(LinkInfo { close: close_of(&link), link, whole: 0..0 });
        links.len() - 1
    });
    let mut content: Vec<Atom> = atoms.get(closing.content.clone())?.to_vec();
    for a in &mut content {
        a.marks = a.marks.with(closing.mark);
        if closing.mark == Marks::CODE {
            a.raw = true;
        }
        if id.is_some() {
            a.link = id;
        }
    }
    let count = content.len();
    let at = atoms.get(closing.whole.start)?.at.start;
    let done = rewrite(text, defs, &read_, links, closing.whole.clone(), &content, at)?;
    let (from, to) = places(&done, closing.whole.start, count);
    let off = MARKS.into_iter().filter(|m| *m != Marks::CODE && *m == closing.mark).map(|m| (m, false)).collect();
    Some(Typed { text: done.text, from, to, waiting: off })
}

/// The atoms `range` of a model alone, written as `text` has them where that reads as them.
fn alone(defs: &str, model: &Model, range: Range<usize>, tries: &[Option<&str>]) -> Option<String> {
    let want = Model { atoms: model.atoms.get(range)?.to_vec(), links: model.links.clone() };
    if want.atoms.is_empty() {
        return Some(String::new());
    }
    for found in tries.iter().flatten() {
        if scan(found, defs).is_some_and(|read| same(&want, &read.model)) {
            return Some((*found).to_string());
        }
    }
    let mut want = want;
    tighten(&mut want.atoms);
    for a in &mut want.atoms {
        a.at = 0..0;
    }
    render("", defs, &want, 0..want.atoms.len(), 0..0).ok().map(|w| w.text)
}

/// The texts before the source character `from` and after `to`: a format cut in two is closed and
/// opened again.
pub fn split(text: &str, defs: &str, from: usize, to: usize) -> (String, String) {
    let (from, to) = (byte_of(text, from), byte_of(text, to.max(from)));
    let cut = || (text.get(..from).unwrap_or("").to_string(), text.get(to..).unwrap_or("").to_string());
    let Some(mut read_) = read(text, defs) else { return cut() };
    open_autolinks(&mut read_, from, to);
    let atoms = &read_.model.atoms;
    let r = met(atoms, from, to);
    let start = |i: usize| atoms.get(i).map(|a| a.at.start);
    let end = |i: usize| i.checked_sub(1).and_then(|i| atoms.get(i)).map(|a| a.at.end);
    let left = if r.start == atoms.len() {
        Some(text.to_string())
    } else {
        let tries = [start(r.start).and_then(|i| text.get(..i)), end(r.start).and_then(|i| text.get(..i))];
        alone(defs, &read_.model, 0..r.start, &tries)
    };
    let right = if r.end == 0 {
        Some(text.to_string())
    } else {
        let tries = [end(r.end).and_then(|i| text.get(i..)), start(r.end).and_then(|i| text.get(i..))];
        alone(defs, &read_.model, r.end..atoms.len(), &tries)
    };
    left.zip(right).unwrap_or_else(cut)
}

/// The Markdown of the source characters `[from, to)`, with the signs of the formats they are in.
pub fn excerpt(text: &str, defs: &str, from: usize, to: usize) -> String {
    let (from, to) = (byte_of(text, from), byte_of(text, to.max(from)));
    let as_is = text.get(from..to).unwrap_or("");
    let Some(mut read_) = read(text, defs) else { return as_is.to_string() };
    open_autolinks(&mut read_, from, to);
    let atoms = &read_.model.atoms;
    let r = met(atoms, from, to);
    let first = atoms.get(r.start).map(|a| a.at.start);
    let last = r.end.checked_sub(1).and_then(|i| atoms.get(i)).map(|a| a.at.end);
    let bytes = first.zip(last).and_then(|(a, b)| text.get(a..b));
    alone(defs, &read_.model, r, &[bytes]).unwrap_or_else(|| as_is.to_string())
}

/// `a` followed by `b`, showing what each shows.
pub fn join(a: &str, b: &str, defs: &str) -> String {
    let joined = format!("{a}{b}");
    if a.is_empty() || b.is_empty() {
        return joined;
    }
    let Some((left, right)) = read(a, defs).zip(read(b, defs)) else { return joined };
    let mut want = left.model;
    let links = want.links.len();
    want.atoms.extend(right.model.atoms.into_iter().map(|mut x| {
        x.at = x.at.start + a.len()..x.at.end + a.len();
        x.link = x.link.map(|l| l + links);
        x
    }));
    want.links.extend(right.model.links);
    if scan(&joined, defs).is_some_and(|read| same(&want, &read.model)) {
        return joined;
    }
    tighten(&mut want.atoms);
    render(&joined, defs, &want, 0..want.atoms.len(), 0..joined.len()).map_or(joined.clone(), |w| w.text)
}
