//! The inverted index, the ranking (SPEC §8) and the snippets.

use std::collections::{BTreeMap, HashMap};
use std::ops::{Bound, Range};

use crate::fold::{Word, prefix_len, words};
use crate::plain::{self, Line};
use crate::query::{Query, Term};

/// The longest snippet, in characters.
const SNIPPET_MAX: usize = 160;
/// How much text a snippet shows before its match.
const SNIPPET_LEAD: usize = 40;
/// Separates blocks in a stream of words, so a phrase never crosses them.
const BLOCK_BREAK: &str = "\u{1}";

/// An item to index.
#[derive(Debug, Clone, Copy)]
pub struct Doc<'a> {
    pub title: &'a str,
    /// Markdown, without front matter.
    pub body: &'a str,
    /// Milliseconds since the Unix epoch; ranks the more recent first.
    pub modified: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub titles_only: bool,
    pub limit: usize,
}

/// One result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub key: String,
    /// Higher is better; the order of the results.
    pub score: u64,
    pub snippet: String,
    /// Character offsets into `snippet`, start and end (excluded), in order and apart.
    pub ranges: Vec<(usize, usize)>,
}

/// What a search did, in counts that do not depend on the machine (`cargo xtask bench`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Work {
    /// Items that matched every term.
    pub candidates: usize,
    /// Bytes of text read to build the snippets.
    pub text_bytes: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub hits: Vec<Hit>,
    pub work: Work,
}

struct Entry {
    key: String,
    title: String,
    lines: Vec<Line>,
    title_words: String,
    heading_words: String,
    body_words: String,
    modified: u64,
}

/// Word, then item slot, then how often.
type Postings = BTreeMap<String, BTreeMap<u32, u32>>;

/// The index.
#[derive(Default)]
pub struct Index {
    slots: Vec<Option<Entry>>,
    free: Vec<u32>,
    by_key: HashMap<String, u32>,
    all: Postings,
    titles: Postings,
}

/// Words as ` a b c `, so that a needle with spaces around it matches whole words.
fn stream(out: &mut String, text: &str) {
    if out.is_empty() {
        out.push(' ');
    }
    for w in words(text) {
        out.push_str(&w.folded);
        out.push(' ');
    }
}

fn stream_words(s: &str) -> impl Iterator<Item = &str> {
    s.split(' ').filter(|w| !w.is_empty() && *w != BLOCK_BREAK)
}

fn add(postings: &mut Postings, word: &str, slot: u32) {
    let by_slot = match postings.get_mut(word) {
        Some(p) => p,
        None => postings.entry(word.to_owned()).or_default(),
    };
    let n = by_slot.entry(slot).or_insert(0);
    *n = n.saturating_add(1);
}

fn forget(postings: &mut Postings, word: &str, slot: u32) {
    if let Some(by_slot) = postings.get_mut(word) {
        by_slot.remove(&slot);
        if by_slot.is_empty() {
            postings.remove(word);
        }
    }
}

/// The items that have `word`, with how often; with `prefix`, any word that starts with it.
fn counts(postings: &Postings, word: &str, prefix: bool) -> HashMap<u32, u64> {
    let mut out: HashMap<u32, u64> = HashMap::new();
    let mut take = |by_slot: &BTreeMap<u32, u32>| {
        for (slot, n) in by_slot {
            *out.entry(*slot).or_insert(0) += u64::from(*n);
        }
    };
    if prefix {
        postings.range::<str, _>((Bound::Included(word), Bound::Unbounded)).take_while(|(w, _)| w.starts_with(word)).for_each(|(_, p)| take(p));
    } else if let Some(p) = postings.get(word) {
        take(p);
    }
    out
}

/// Where `term` starts at word `i` of `found`, the bytes it marks in `text`.
fn match_at(text: &str, found: &[Word], i: usize, term: &Term) -> Option<Range<usize>> {
    let window = found.get(i..i.checked_add(term.words.len())?)?;
    let (last_word, last_want) = (window.last()?, term.words.last()?);
    let heads = window.iter().zip(&term.words).take(term.words.len() - 1).all(|(w, want)| w.folded == *want);
    let tail = if term.prefix { last_word.folded.starts_with(last_want.as_str()) } else { last_word.folded == *last_want };
    if !(heads && tail) {
        return None;
    }
    let mut end = last_word.span.end;
    if term.prefix && last_word.folded.len() > last_want.len() {
        let raw = text.get(last_word.span.clone())?;
        end = last_word.span.start + prefix_len(raw, last_want.chars().count());
    }
    Some(window.first()?.span.start..end)
}

/// Every match of every term, as byte ranges of `text`, sorted and joined.
fn matches(text: &str, query: &Query) -> Vec<Range<usize>> {
    let found = words(text);
    let mut all: Vec<Range<usize>> = Vec::new();
    for i in 0..found.len() {
        all.extend(query.terms.iter().filter_map(|t| match_at(text, &found, i, t)));
    }
    all.sort_by_key(|r| (r.start, r.end));
    let mut out: Vec<Range<usize>> = Vec::with_capacity(all.len());
    for r in all {
        match out.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

/// The characters `from..to` of `text`, with `found` (byte ranges) as offsets into them.
fn window(text: &str, found: &[Range<usize>], from: usize, to: usize) -> (String, Vec<(usize, usize)>) {
    let snippet: String = text.chars().skip(from).take(to - from).collect();
    let (mut chars, mut at) = (0usize, 0usize);
    let mut position = |byte: usize| {
        chars += text.get(at..byte).map_or(0, |s| s.chars().count());
        at = byte.max(at);
        chars
    };
    let ranges = found
        .iter()
        .filter_map(|r| {
            let (a, b) = (position(r.start), position(r.end));
            let (a, b) = (a.clamp(from, to), b.clamp(from, to));
            (a < b).then_some((a - from, b - from))
        })
        .collect();
    (snippet, ranges)
}

/// At most [`SNIPPET_MAX`] characters of `line` around its first match.
fn excerpt(line: &str, found: &[Range<usize>]) -> (String, Vec<(usize, usize)>) {
    let total = line.chars().count();
    let first = found.first().map_or(0, |r| line.get(..r.start).map_or(0, |s| s.chars().count()));
    let mut from = first.saturating_sub(SNIPPET_LEAD).min(total.saturating_sub(SNIPPET_MAX));
    // Start on a word when one begins before the match.
    if from > 0
        && let Some(space) = line.chars().skip(from).take(first.saturating_sub(from)).position(char::is_whitespace)
    {
        from += space + 1;
    }
    window(line, found, from, total.min(from + SNIPPET_MAX))
}

impl Index {
    pub fn new() -> Index {
        Index::default()
    }

    pub fn len(&self) -> usize {
        self.by_key.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    /// Adds or replaces the item `key`; returns how many words it holds.
    pub fn upsert(&mut self, key: &str, doc: Doc<'_>) -> usize {
        self.remove(key);
        let lines = plain::lines(doc.body);
        let mut title_words = String::new();
        stream(&mut title_words, doc.title);
        let (mut heading_words, mut body_words) = (String::new(), String::new());
        for line in &lines {
            stream(&mut body_words, &line.text);
            body_words.push_str(BLOCK_BREAK);
            body_words.push(' ');
            if line.heading {
                stream(&mut heading_words, &line.text);
                heading_words.push_str(BLOCK_BREAK);
                heading_words.push(' ');
            }
        }
        let slot = match self.free.pop() {
            Some(s) => s,
            None => {
                let Ok(s) = u32::try_from(self.slots.len()) else { return 0 };
                self.slots.push(None);
                s
            }
        };
        let mut total = 0;
        for w in stream_words(&title_words) {
            add(&mut self.titles, w, slot);
        }
        for w in stream_words(&title_words).chain(stream_words(&body_words)) {
            add(&mut self.all, w, slot);
            total += 1;
        }
        if let Some(at) = usize::try_from(slot).ok().and_then(|s| self.slots.get_mut(s)) {
            *at = Some(Entry {
                key: key.to_owned(),
                title: doc.title.to_owned(),
                lines,
                title_words,
                heading_words,
                body_words,
                modified: doc.modified,
            });
            self.by_key.insert(key.to_owned(), slot);
        }
        total
    }

    /// Forgets the item `key`; whether it was there.
    pub fn remove(&mut self, key: &str) -> bool {
        let Some(slot) = self.by_key.remove(key) else { return false };
        let Some(entry) = usize::try_from(slot).ok().and_then(|s| self.slots.get_mut(s)).and_then(Option::take) else { return false };
        for w in stream_words(&entry.title_words) {
            forget(&mut self.titles, w, slot);
        }
        for w in stream_words(&entry.title_words).chain(stream_words(&entry.body_words)) {
            forget(&mut self.all, w, slot);
        }
        self.free.push(slot);
        true
    }

    fn entry(&self, slot: u32) -> Option<&Entry> {
        self.slots.get(usize::try_from(slot).ok()?)?.as_ref()
    }

    /// The items that have `term`, with how often.
    fn candidates(&self, term: &Term, titles_only: bool) -> HashMap<u32, u64> {
        let postings = if titles_only { &self.titles } else { &self.all };
        let mut found: Option<HashMap<u32, u64>> = None;
        for (i, word) in term.words.iter().enumerate() {
            let next = counts(postings, word, term.prefix && i + 1 == term.words.len());
            found = Some(match found {
                None => next,
                Some(mut so_far) => {
                    so_far.retain(|slot, _| next.contains_key(slot));
                    so_far
                }
            });
        }
        let mut found = found.unwrap_or_default();
        if term.words.len() > 1 {
            let needle = term.needle();
            found.retain(|slot, n| {
                let Some(e) = self.entry(*slot) else { return false };
                let mut times = e.title_words.matches(&needle).count();
                if !titles_only {
                    times += e.body_words.matches(&needle).count();
                }
                *n = u64::try_from(times).unwrap_or(u64::MAX);
                times > 0
            });
        }
        found
    }

    /// The items where every term matches, best first. `keep` leaves out items by key.
    pub fn search(&self, query: &Query, options: Options, keep: &dyn Fn(&str) -> bool) -> Outcome {
        let mut found: Option<HashMap<u32, u64>> = None;
        for term in &query.terms {
            let next = self.candidates(term, options.titles_only);
            found = Some(match found {
                None => next,
                Some(mut so_far) => {
                    so_far.retain(|slot, n| match next.get(slot) {
                        Some(more) => {
                            *n = n.saturating_add(*more);
                            true
                        }
                        None => false,
                    });
                    so_far
                }
            });
        }
        let joined = query.terms.iter().flat_map(|t| t.words.iter().map(String::as_str)).collect::<Vec<_>>().join(" ");
        let typing = query.terms.last().is_some_and(|t| t.prefix);
        let needles: Vec<String> = query.terms.iter().map(Term::needle).collect();
        let tier = |e: &Entry| -> u64 {
            let title = e.title_words.trim();
            if title == joined {
                5
            } else if title.strip_prefix(joined.as_str()).is_some_and(|rest| typing || rest.starts_with(' ')) {
                4
            } else if needles.iter().all(|n| e.title_words.contains(n)) {
                3
            } else if needles.iter().all(|n| e.heading_words.contains(n)) {
                2
            } else {
                1
            }
        };
        let mut ranked: Vec<(u64, &Entry)> = found
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(slot, n)| {
                let e = self.entry(slot)?;
                keep(&e.key).then(|| (tier(e) * 1_000_000_000 + n.min(999_999_999), e))
            })
            .collect();
        let mut work = Work { candidates: ranked.len(), text_bytes: 0 };
        ranked.sort_by(|(a, x), (b, y)| {
            b.cmp(a).then(y.modified.cmp(&x.modified)).then_with(|| x.title_words.cmp(&y.title_words)).then_with(|| x.key.cmp(&y.key))
        });
        let hits = ranked
            .into_iter()
            .take(options.limit)
            .map(|(score, e)| {
                let in_title = options.titles_only || score >= 3_000_000_000;
                let body = if in_title {
                    None
                } else {
                    e.lines.iter().find_map(|line| {
                        work.text_bytes += line.text.len();
                        let found = matches(&line.text, query);
                        (!found.is_empty()).then(|| excerpt(&line.text, &found))
                    })
                };
                // A title match, or words spread so that no block shows one: the title.
                let (snippet, ranges) = body.unwrap_or_else(|| window(&e.title, &matches(&e.title, query), 0, e.title.chars().count()));
                Hit { key: e.key.clone(), score, snippet, ranges }
            })
            .collect();
        Outcome { hits, work }
    }
}
