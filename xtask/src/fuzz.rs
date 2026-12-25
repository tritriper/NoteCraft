//! `cargo xtask fuzz` (US-L1-21): a seeded mutator of our own over the pathological corpus and the
//! test sources, against every reader of hostile bytes. A panic, a broken promise or an input over
//! its time bound stops the run with the seed and the smallest input found that still does it.
//!
//! Each target has its own seeds and its own stream of cases: the case `n` of a target is fixed by
//! the seed, so a failure is found again by the same command. The target that has had the least
//! time runs next, so a slow one does not starve the others. The case that runs is kept in a file
//! under `target/`, for a stack overflow, which aborts the process and prints nothing.

use std::cell::Cell;
use std::io::{Seek, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notecraft_md::frontmatter;
use notecraft_md::{BlockKind, Document, Marks, TextKind, links};
use notecraft_store::{Journal, Manifest};

use crate::pathological::{SEED, corpus};

/// The most bytes of a case: big enough that quadratic code misses its bound.
const MAX_INPUT: usize = 32 * 1024;
/// The most bytes of the text of one block given to the editing functions, which read it many
/// times over.
const MAX_BLOCK: usize = 2 * 1024;

/// The time bound of one input: generous for a slow machine and a build without optimisation, and
/// proportional to the size, which quadratic code leaves far behind. Over it, the time is compared
/// with that of half the input before it counts as a failure.
const BASE_TIME: Duration = Duration::from_millis(1000);
const TIME_PER_BYTE: Duration = Duration::from_micros(20);

/// How long a case may run before the process is stopped, as a multiple of its bound.
const HANG: u32 = 10;

fn bound(len: usize) -> Duration {
    BASE_TIME + TIME_PER_BYTE.saturating_mul(u32::try_from(len).unwrap_or(u32::MAX))
}

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number below `n` (0 when `n` is 0).
    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n.max(1)).unwrap_or(1)).unwrap_or(0)
    }
}

/// Pieces of the syntax the readers look for.
const TOKENS: &[&[u8]] = &[
    b"\n",
    b"\r\n",
    b"\r",
    b"\n\n",
    b" ",
    b"    ",
    b"\t",
    b"---\n",
    b"...\n",
    b": ",
    b"- ",
    b"1. ",
    b"- [ ] ",
    b"> ",
    b"# ",
    b"===\n",
    b"```",
    b"~~~",
    b"`",
    b"**",
    b"*",
    b"_",
    b"~~",
    b"[",
    b"]",
    b"(",
    b")",
    b"](",
    b"]:",
    b"[[",
    b"<",
    b">",
    b"<details>",
    b"</details>",
    b"<!--",
    b"-->",
    b"&nbsp;",
    b"&#32;",
    b"\\",
    b"\"",
    b"'",
    b"|",
    b"{",
    b"}",
    b",",
    b"&a ",
    b"*a ",
    b"<<<<<<< ",
    b"=======\n",
    b">>>>>>> ",
    b"\0",
    b"\xff",
    b"\xc3",
    b"\xef\xbb\xbf",
    b"id: ",
    b"title: ",
    b"null",
    b"1e999",
    b"\\u0000",
];

const MANIFEST: &str = r#"{"format": "notecraft-workspace1", "id": "01JDX3PA00TQ4W8E2R6Y0ZK1MN", "name": "n", "created": "2026-01-01T00:00:00Z", "settings": {"defaultMode": "pages", "trashRetentionDays": 30}, "x": [1, {"y": null}]}"#;

fn journal() -> String {
    let hash = "a".repeat(64);
    format!(
        r#"{{"format": "notecraft-journal1", "txid": "01KB0A1B2C3D4E5F6G7H8J9KMN", "command": "page.create", "actor": {{"kind": "cli", "name": "n"}}, "ops": [{{"op": "delete", "path": "pages/a.md", "before": "{hash}", "after": null}}, {{"op": "write", "path": "pages/b.md", "temp": "pages/.b.md.1-0.craft_tmp", "before": null, "after": "{hash}"}}]}}"#
    )
}

/// The kinds of input: each target is seeded with its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Markdown,
    Manifest,
    Journal,
}

/// The Markdown seeds: the corpus and the Rust sources of the tests, which hold many Markdown and
/// front matter literals.
fn markdown_seeds(root: &Path) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = corpus(SEED).into_iter().map(|(_, bytes)| bytes).collect();
    let mut sources = Vec::new();
    for name in ["md", "store", "engine"] {
        let folder = root.join("crates").join(name).join("tests/it");
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        sources.extend(entries.flatten().map(|e| e.path()));
    }
    // The folder order differs between file systems.
    sources.sort();
    for path in sources {
        let Ok(bytes) = std::fs::read(path) else { continue };
        // The string literals, with their escapes undone far enough to be Markdown again.
        for literal in bytes.split(|b| *b == b'"').skip(1).step_by(2).filter(|l| l.windows(2).any(|w| w == b"\\n")) {
            let text = String::from_utf8_lossy(literal).replace("\\r", "\r").replace("\\n", "\n").replace("\\t", "\t");
            out.push(text.into_bytes());
        }
    }
    out
}

/// Valid manifests: what the readers make of a change to one of them is what is tested.
fn manifest_seeds() -> Vec<Vec<u8>> {
    let id = "01JDX3PA00TQ4W8E2R6Y0ZK1MN";
    [
        MANIFEST.to_string(),
        format!(r#"{{"format": "notecraft-workspace1", "id": "{id}"}}"#),
        format!(r#"{{"format": "notecraft-workspace2", "format_pending": ["later"], "id": "{id}", "name": "n"}}"#),
        format!("\u{feff}{{\n  \"format\": \"notecraft-workspace1\",\n  \"id\": \"{id}\",\n  \"settings\": {{}}\n}}\n"),
    ]
    .into_iter()
    .map(String::into_bytes)
    .collect()
}

/// Valid journals: one operation of each kind, several, and no actor.
fn journal_seeds() -> Vec<Vec<u8>> {
    let hash = "a".repeat(64);
    let head = r#""format": "notecraft-journal1", "txid": "01KB0A1B2C3D4E5F6G7H8J9KMN", "command": "page.move""#;
    let write = format!(r#"{{"op": "write", "path": "pages/b.md", "temp": "pages/.b.md.1-0.craft_tmp", "before": null, "after": "{hash}"}}"#);
    let replace =
        format!(r#"{{"op": "write", "path": "pages/c/d.md", "temp": "pages/c/.d.md.1-1.craft_tmp", "before": "{hash}", "after": "{hash}"}}"#);
    let delete = format!(r#"{{"op": "delete", "path": "pages/a.md", "before": "{hash}", "after": null}}"#);
    [
        journal(),
        format!(r#"{{{head}, "ops": [{write}]}}"#),
        format!(r#"{{{head}, "ops": [{delete}]}}"#),
        format!(r#"{{{head}, "actor": {{"kind": "mcp"}}, "ops": [{write}, {replace}, {delete}]}}"#),
    ]
    .into_iter()
    .map(String::into_bytes)
    .collect()
}

/// One to four random edits of a seed.
fn mutate(rng: &mut Rng, seeds: &[Vec<u8>]) -> Vec<u8> {
    let pick = |rng: &mut Rng| seeds.get(rng.below(seeds.len())).cloned().unwrap_or_default();
    let mut data = pick(rng);
    for _ in 0..1 + rng.below(4) {
        let at = rng.below(data.len() + 1);
        let end = (at + rng.below(64)).min(data.len());
        match rng.below(8) {
            0 => {
                if let Some(b) = data.get_mut(at) {
                    *b ^= 1 << rng.below(8);
                }
            }
            1 | 2 => {
                let token = TOKENS.get(rng.below(TOKENS.len())).copied().unwrap_or_default();
                data.splice(at..at, token.iter().copied());
            }
            3 => {
                data.drain(at..end);
            }
            4 => {
                let chunk = data.get(at..end).unwrap_or_default().to_vec();
                data.splice(at..at, chunk);
            }
            5 => {
                let other = pick(rng);
                let from = rng.below(other.len() + 1);
                let part = other.get(from..).unwrap_or_default().to_vec();
                data.splice(at.., part);
            }
            // A piece many times over: what finds code that is quadratic.
            6 => {
                let mut unit = data.get(at..(at + 1 + rng.below(8)).min(data.len())).unwrap_or_default().to_vec();
                if unit.is_empty() || rng.below(2) == 0 {
                    unit = TOKENS.get(rng.below(TOKENS.len())).copied().unwrap_or_default().to_vec();
                }
                // Mostly small, now and then up to the most.
                let most = if rng.below(16) == 0 { MAX_INPUT } else { 1024 };
                let times = rng.below(most / unit.len().max(1));
                data.splice(at..at, unit.repeat(times));
            }
            _ => data.truncate(at),
        }
        data.truncate(MAX_INPUT);
    }
    data
}

/// Strings that can stand where a key or a string value stood.
const JSON_STRINGS: &[&str] = &[
    r#""""#,
    r#""write""#,
    r#""delete""#,
    r#""pages/a.md""#,
    r#""pages/../../a""#,
    r#""/etc/passwd""#,
    r#"".local/lock""#,
    r#""CON""#,
    r#""\u0000""#,
    r#""\ud800""#,
    r#""pages/.a.md.1-0.craft_tmp""#,
    r#""notecraft-workspace99999999999999999999""#,
    r#""ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff""#,
];

/// Values that are not strings, and junk that breaks the syntax.
const JSON_OTHERS: &[&str] = &["null", "true", "0", "-1", "18446744073709551616", "1e999", "[]", "{}", "[[[[[[[[", ",", ":", "\""];

/// One to four edits of a JSON seed. Most swap a whole string or value, so that the result is
/// still JSON and reaches the checks behind the parser.
fn mutate_json(rng: &mut Rng, seeds: &[Vec<u8>]) -> Vec<u8> {
    let mut data = seeds.get(rng.below(seeds.len())).cloned().unwrap_or_default();
    let pick = |rng: &mut Rng, list: &[&'static str]| list.get(rng.below(list.len())).copied().unwrap_or_default().as_bytes();
    for _ in 0..1 + rng.below(3) {
        let at = rng.below(data.len() + 1);
        match rng.below(10) {
            0..=6 => {
                // The strings of the text, as pairs of quotes.
                let quotes: Vec<usize> = data.iter().enumerate().filter(|(_, b)| **b == b'"').map(|(i, _)| i).collect();
                let n = rng.below(quotes.len() / 2);
                if let (Some(&from), Some(&to)) = (quotes.get(2 * n), quotes.get(2 * n + 1)) {
                    // A key stays a string.
                    let key = data.get(to + 1) == Some(&b':');
                    let token = if key || rng.below(3) > 0 { pick(rng, JSON_STRINGS) } else { pick(rng, JSON_OTHERS) };
                    data.splice(from..=to, token.iter().copied());
                }
            }
            7 => {
                if let Some(b) = data.get_mut(at) {
                    *b ^= 1 << rng.below(8);
                }
            }
            8 => {
                // A stretch again: repeated keys and operations, or a broken one.
                let end = (at + rng.below(200)).min(data.len());
                let chunk = data.get(at..end).unwrap_or_default().to_vec();
                data.splice(at..at, chunk);
            }
            _ => {
                let token = pick(rng, JSON_OTHERS);
                data.splice(at..(at + rng.below(8)).min(data.len()), token.iter().copied());
            }
        }
        data.truncate(MAX_INPUT);
    }
    data
}

fn check(holds: bool, what: &str) -> Result<(), String> {
    if holds { Ok(()) } else { Err(what.to_string()) }
}

/// The first whole characters of `text` within `max` bytes.
fn start_of(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or("")
}

/// The text of each block of `doc`, without line endings at its end.
fn block_texts(doc: &Document) -> Vec<String> {
    (0..doc.len()).map(|i| doc.block_text(i).unwrap_or("").trim_end_matches(['\r', '\n']).to_string()).collect()
}

/// The blocks the file held, without the one at `pos`.
fn others(doc: &Document, pos: usize) -> Vec<String> {
    let mut texts = block_texts(doc);
    if pos < texts.len() {
        texts.remove(pos);
    }
    texts
}

/// Whether every one of `texts` is in `out`, one after the other.
fn holds_in_order(out: &str, texts: &[String]) -> bool {
    let mut from = 0;
    texts.iter().all(|text| {
        let found = out.get(from..).and_then(|o| o.find(text.as_str()));
        from += found.unwrap_or(0) + text.len();
        found.is_some()
    })
}

/// Editing one block keeps every byte of the others.
fn edits_keep_the_rest(text: &str, doc: &Document) -> Result<(), String> {
    let at = (0..doc.len().min(16)).find(|i| doc.kind(*i) == Some(BlockKind::Paragraph));
    let Some((pos, span)) = at.and_then(|i| Some((i, doc.blocks().get(i)?.span.clone()))) else { return Ok(()) };
    let (before, after) = (text.get(..span.start).unwrap_or(""), text.get(span.end..).unwrap_or(""));
    let kept = after.trim_end_matches(['\r', '\n']);
    let mut replaced = doc.clone();
    check(replaced.replace_block(pos, "edited"), "a block that is there was not replaced")?;
    let out = replaced.write();
    let rest = out.strip_prefix(before).and_then(|r| r.strip_prefix("edited"));
    check(rest.is_some_and(|r| r.trim_end_matches(['\r', '\n']).ends_with(kept)), "replacing a block changed bytes outside it")?;
    let mut removed = doc.clone();
    check(removed.remove_block(pos), "a block that is there was not removed")?;
    let out = removed.write();
    check(out.starts_with(before.trim_end()), "removing a block changed bytes before it")?;
    check(holds_in_order(&out, &others(doc, pos)), "removing a block lost the text of another")?;
    let mut added = doc.clone();
    if added.insert_block(added.len(), BlockKind::Paragraph, "added") {
        let out = added.write();
        check(out.starts_with(text.trim_end()) && out.trim_end().ends_with("added"), "adding a block at the end changed what was there")?;
    }
    Ok(())
}

/// What `render_text` and `render_list` write reads back as what they were given.
fn written_reads_back(doc: &Document) -> Result<(), String> {
    for pos in 0..doc.len().min(16) {
        if let Some(block) = doc.text_block(pos)
            && block.text.len() <= MAX_BLOCK
            && let Ok((source, text)) = notecraft_md::render_text(block.kind, &block.text)
        {
            let again = Document::parse(&format!("{source}\n"));
            check(
                again.len() == 1 && again.text_block(0).is_some_and(|b| b.kind == block.kind && b.text == text),
                "a text block does not read back",
            )?;
        }
        let _ = doc.list_symbol(pos);
        if let Some(source) = doc.block_text(pos).filter(|t| t.len() <= MAX_BLOCK).map(|t| t.trim_end_matches(['\r', '\n'])) {
            if let Some(code) = notecraft_md::read_code(source)
                && let Ok(written) = notecraft_md::write_code(&code, Some(source))
            {
                check(notecraft_md::read_code(&written) == Some(code), "a code block does not read back")?;
            }
            if let Some(held) = notecraft_md::read_container(source)
                && let Ok(written) = notecraft_md::write_container(&held.wrap, &held.inner, Some(source))
            {
                check(notecraft_md::read_container(&written).is_some_and(|c| c.wrap == held.wrap), "a container does not read back")?;
            }
        }
        if let Some(items) = doc.list_items(pos).filter(|i| i.len() <= 64) {
            if let Ok(source) = notecraft_md::render_list(&items) {
                check(Document::parse(&format!("{source}\n")).list_items(0).as_ref() == Some(&items), "a list does not read back")?;
            }
            let old = doc.block_text(pos).unwrap_or("").to_string();
            let origins: Vec<_> = items.iter().cloned().enumerate().map(|(i, item)| (item, Some((0, i)))).collect();
            if let Ok(source) = notecraft_md::rewrite_list(&[&old], &origins) {
                check(Document::parse(&format!("{source}\n")).list_items(0) == Some(items), "a rewritten list does not read back")?;
            }
        }
    }
    Ok(())
}

fn markdown(bytes: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(bytes);
    let doc = Document::parse(&text);
    check(doc.write() == text, "a document that was not edited is not written as read")?;
    let mut at = 0;
    for block in doc.blocks() {
        check(block.span.start >= at && text.get(block.span.clone()).is_some(), "block spans overlap or cut a character")?;
        at = block.span.end;
    }
    edits_keep_the_rest(&text, &doc)?;
    written_reads_back(&doc)
}

fn inline(bytes: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(bytes);
    let mut at = 0;
    for run in notecraft_md::runs(&text) {
        check(run.range.start == at && text.get(run.range.clone()).is_some(), "the runs do not cover the text")?;
        at = run.range.end;
    }
    check(at == text.len(), "the runs stop before the end of the text")?;
    let _ = notecraft_md::write(&notecraft_md::pieces(&text));
    let _ = notecraft_md::inline_links(&text, &notecraft_md::reference_definitions(&text));
    let block = start_of(&text, MAX_BLOCK);
    let chars = block.chars().count();
    let (from, to) = (chars / 3, chars - chars / 3);
    let defs = notecraft_md::Definitions::of(&text).of_text(block);
    // Marks and links change how words look, never which words there are.
    let words = |t: &str| notecraft_md::pieces(t).iter().map(|p| p.text.as_str()).collect::<String>().replace(['\r', '\n'], " ");
    let before = words(block);
    for mark in [Marks::BOLD, Marks::CODE] {
        if let Ok(Some(changed)) = notecraft_md::toggle_mark_in(block, &defs, from, to, mark)
            && defs.is_empty()
        {
            check(words(&changed.text) == before, "marking text changed its words")?;
        }
    }
    if let Ok(Some(changed)) = notecraft_md::set_link_in(block, &defs, from, to, Some("a b.md"), "l")
        && defs.is_empty()
        && from < to
    {
        check(words(&changed.text) == before, "linking text changed its words")?;
    }
    let _ = notecraft_md::link_at_in(block, &defs, from, to);
    let _ = notecraft_md::in_code(block, from, to);
    let _ = notecraft_md::render_text(TextKind::Paragraph, block);
    let _ = notecraft_md::render_text(TextKind::Heading(2), block);
    Ok(())
}

fn front_matter(bytes: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(bytes);
    let _ = (frontmatter::read_meta(&text), frontmatter::read_entries(&text), frontmatter::fence_state(&text));
    let _ = (frontmatter::error_line(&text), frontmatter::key_line(&text, "id"), frontmatter::split_front_matter(&text));
    if frontmatter::has_conflict_markers(&text) {
        let _ = frontmatter::conflict_sides(&text);
    }
    let title = start_of(&text, 64);
    if let Ok(written) = frontmatter::set_key(&text, "title", Some(&frontmatter::scalar(title))) {
        check(frontmatter::read_meta(&written).is_ok_and(|m| m.title.as_deref() == Some(title)), "a title that was written reads as another")?;
        check(frontmatter::split_front_matter(&written).1 == frontmatter::split_front_matter(&text).1, "setting a key changed the body")?;
        let others = |t: &str| frontmatter::read_entries(t).map(|e| e.into_iter().filter(|e| e.key != "title").collect::<Vec<_>>());
        check(others(&written) == others(&text), "setting a key changed another")?;
    }
    let _ = frontmatter::set_key(&text, "title", None);
    Ok(())
}

fn link_readers(bytes: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(bytes);
    let _ = (links::destinations(&text, 100_000), links::text_links(&text, 100_000));
    let _ = links::retitle_links(&text, 100_000, "new *title*", &mut |_| true);
    let same = links::rewrite_link_destinations(&text, 100_000, &mut |raw| Some(raw.to_string()));
    check(matches!(same, Ok(None) | Err(_)), "rewriting every link to where it leads changed the text")?;
    let new = "moved-1.md";
    if let Ok(Some(written)) = links::rewrite_link_destinations(&text, 100_000, &mut |_| Some(new.to_string())) {
        let offered = |t: &str| links::destinations(t, 100_000).unwrap_or_default().into_iter().filter(|d| d.offered).count();
        let moved = links::destinations(&written, 100_000).unwrap_or_default().into_iter().filter(|d| d.offered && d.dest == new).count();
        check(moved == offered(&text), "a link that was rewritten does not lead to its new place")?;
    }
    Ok(())
}

fn headings(bytes: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(bytes);
    let _ = notecraft_md::headings(&text);
    let mut at = 0;
    for mark in notecraft_md::marks(&text) {
        check(mark.span.start >= at && text.get(mark.span.clone()).is_some(), "heading spans are out of order or cut a character")?;
        at = mark.span.start;
    }
    Ok(())
}

fn manifest(bytes: &[u8]) -> Result<(), String> {
    if let Ok(m) = Manifest::parse(bytes) {
        check(Manifest::parse(&m.to_bytes()).is_ok(), "a manifest that was read is written as one that cannot be")?;
    }
    Ok(())
}

fn recovery_journal(bytes: &[u8]) -> Result<(), String> {
    if let Ok(j) = Journal::parse(bytes) {
        check(Journal::parse(&j.to_bytes()).as_ref() == Ok(&j), "a journal does not read back as written")?;
    }
    Ok(())
}

type Target = (&'static str, Kind, fn(&[u8]) -> Result<(), String>);

const TARGETS: &[Target] = &[
    ("markdown", Kind::Markdown, markdown),
    ("inline", Kind::Markdown, inline),
    ("front matter", Kind::Markdown, front_matter),
    ("links", Kind::Markdown, link_readers),
    ("headings", Kind::Markdown, headings),
    ("manifest", Kind::Manifest, manifest),
    ("journal", Kind::Journal, recovery_journal),
];

/// The cases of one target: a stream of its own, so the same seed gives the same cases however
/// long each takes.
struct Cases<'a> {
    target: Target,
    rng: Rng,
    seeds: &'a [Vec<u8>],
}

impl<'a> Cases<'a> {
    fn new(seed: u64, index: usize, target: Target, seeds: &'a [Vec<u8>]) -> Cases<'a> {
        let mixed = Rng::new(seed).next().wrapping_add(u64::try_from(index).unwrap_or(0));
        Cases { target, rng: Rng::new(mixed), seeds }
    }

    /// The next input: always a changed seed.
    fn input(&mut self) -> Vec<u8> {
        match self.target.1 {
            Kind::Markdown => mutate(&mut self.rng, self.seeds),
            Kind::Manifest | Kind::Journal => mutate_json(&mut self.rng, self.seeds),
        }
    }
}

thread_local! {
    /// Set while a case runs on this thread: its panic is reported by the run, not by the hook.
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// What `input` does wrong in `target`: a panic, a broken promise or too much time.
fn failure(target: Target, input: &[u8]) -> Option<String> {
    let once = |input: &[u8]| {
        let start = Instant::now();
        QUIET.set(true);
        let result = panic::catch_unwind(AssertUnwindSafe(|| (target.2)(input)));
        QUIET.set(false);
        (result, start.elapsed())
    };
    let (result, taken) = once(input);
    match result {
        Err(panic) => {
            let message = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned());
            Some(format!("panic: {}", message.unwrap_or_default()))
        }
        Ok(Err(broken)) => Some(broken),
        // A slow machine takes twice as long for twice the text; code that is not linear takes more.
        Ok(Ok(()))
            if taken > bound(input.len()) && {
                let half = once(input.get(..input.len() / 2).unwrap_or(input)).1;
                once(input).1 > bound(input.len()).max(half.saturating_mul(3))
            } =>
        {
            Some(format!("too slow: {} ms for {} bytes (bound {} ms)", taken.as_millis(), input.len(), bound(input.len()).as_millis()))
        }
        Ok(Ok(())) => None,
    }
}

/// The smallest input found, by taking pieces out, that still fails in the same way.
fn shrink(target: Target, input: Vec<u8>, what: &str, guard: &mut Guard) -> Vec<u8> {
    let slow = what.starts_with("too slow");
    let same = |s: &str| if slow { s.starts_with("too slow") } else { s == what };
    let started = Instant::now();
    let mut best = input;
    let mut chunk = best.len() / 2;
    while chunk > 0 {
        let mut at = 0;
        while at < best.len() && started.elapsed() < Duration::from_secs(60) {
            let mut fewer = best.clone();
            fewer.drain(at..(at + chunk).min(best.len()));
            // A shorter input may hang: it is watched like any case.
            guard.enter(&format!("while shrinking, {}: {}", target.0, shown(&fewer)), fewer.len(), None);
            let failed = failure(target, &fewer);
            guard.leave();
            if failed.is_some_and(|f| same(&f)) {
                best = fewer;
            } else {
                at += chunk;
            }
        }
        chunk /= 2;
    }
    best
}

fn shown(input: &[u8]) -> String {
    let cut = input.get(..input.len().min(4000)).unwrap_or_default();
    let more = if cut.len() < input.len() { "..." } else { "" };
    format!("b\"{}\"{more} ({} bytes)", cut.escape_ascii(), input.len())
}

/// Writes to the process's own error output: what `eprintln!` writes under `cargo test` is held
/// back, and lost when the process ends before the test does.
fn say(message: &str) {
    let _ = writeln!(std::io::stderr(), "{message}");
}

/// The case that runs now, for the watchdog.
type Current = Arc<Mutex<Option<(Instant, Duration, String)>>>;

/// Stops the process when a case runs far over its bound: it may never end.
fn watch(current: Current, done: mpsc::Receiver<()>) {
    while done.recv_timeout(Duration::from_millis(500)) == Err(mpsc::RecvTimeoutError::Timeout) {
        let Ok(case) = current.lock() else { return };
        if let Some((start, most, what)) = case.as_ref()
            && start.elapsed() > *most
        {
            say(&format!("fuzz: a case did not end in {} s\n{what}", most.as_secs()));
            std::process::exit(1);
        }
    }
}

/// What outlives a case that never returns: the watchdog's note of it, and a file with its bytes,
/// which is still there after an abort.
struct Guard {
    current: Current,
    /// Kept open and written over from its start: a file that is cut and written again makes some
    /// file systems flush it, a thousand times slower.
    file: Option<std::fs::File>,
}

impl Guard {
    fn enter(&mut self, what: &str, len: usize, keep: Option<&[u8]>) {
        if let Some(input) = keep {
            // Best effort: without the file the run is the same. What an earlier, longer case left
            // past this one's length is no part of it.
            if let Some(file) = self.file.as_mut() {
                let head = format!("{}, {} bytes\n", what.lines().next().unwrap_or(""), input.len());
                let _ = file.rewind().and_then(|()| file.write_all(&[head.as_bytes(), input].concat()));
            }
        }
        if let Ok(mut now) = self.current.lock() {
            *now = Some((Instant::now(), bound(len).saturating_mul(HANG), what.to_string()));
        }
    }

    fn leave(&mut self) {
        if let Ok(mut now) = self.current.lock() {
            *now = None;
        }
    }
}

/// What a target got of a run.
#[derive(Clone, Debug)]
pub struct Share {
    pub target: &'static str,
    pub cases: u64,
    pub time: Duration,
}

impl std::fmt::Display for Share {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} cases in {} ms", self.target, self.cases, self.time.as_millis())
    }
}

/// Fuzzes every target for `budget` in all.
pub fn run(root: &Path, seed: u64, budget: Duration) -> Result<Vec<Share>, String> {
    run_targets(TARGETS, root, seed, budget)
}

fn run_targets(targets: &[Target], root: &Path, seed: u64, budget: Duration) -> Result<Vec<Share>, String> {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let before = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if !QUIET.get() {
                before(info);
            }
        }));
    });
    let (markdown, manifests, journals) = (markdown_seeds(root), manifest_seeds(), journal_seeds());
    let mut streams: Vec<(Cases<'_>, Share)> = targets
        .iter()
        .enumerate()
        .map(|(i, &target)| {
            let seeds = match target.1 {
                Kind::Markdown => &markdown,
                Kind::Manifest => &manifests,
                Kind::Journal => &journals,
            };
            (Cases::new(seed, i, target, seeds), Share { target: target.0, cases: 0, time: Duration::ZERO })
        })
        .collect();
    let folder = root.join("target");
    let _ = std::fs::create_dir_all(&folder);
    let file = folder.join(format!("fuzz-case-{}-{seed}", std::process::id()));
    let mut guard = Guard { current: Arc::default(), file: std::fs::File::create(&file).ok() };
    let (done, waiting) = mpsc::channel();
    let watched = guard.current.clone();
    let watchdog = std::thread::spawn(move || watch(watched, waiting));
    let started = Instant::now();
    let outcome = loop {
        if started.elapsed() >= budget {
            break Ok(());
        }
        let Some((cases, share)) = streams.iter_mut().min_by_key(|(_, s)| s.time) else { break Ok(()) };
        let (target, number) = (cases.target, share.cases);
        let input = cases.input();
        let case = format!("seed {seed}, target `{}`, case {number}", target.0);
        let what = format!("{case}; its input is in {}\n{}", file.display(), shown(&input));
        guard.enter(&what, input.len(), Some(&input));
        let start = Instant::now();
        let failed = failure(target, &input);
        guard.leave();
        share.cases += 1;
        // A case is never free, or one target would get every turn.
        share.time += start.elapsed().max(Duration::from_micros(1));
        if let Some(found) = failed {
            // Said before shrinking, which may itself not end.
            say(&format!("fuzz: {case}: {found}\ninput: {}", shown(&input)));
            let small = shrink(target, input, &found, &mut guard);
            break Err(format!("{case}: {found}\ninput: {}", shown(&small)));
        }
    };
    drop(done);
    let _ = watchdog.join();
    // After a failure the file stays.
    if outcome.is_ok() {
        let _ = std::fs::remove_file(&file);
    }
    outcome.map(|()| streams.into_iter().map(|(_, share)| share).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The short pass of `cargo xtask ci`: a fixed seed, bounded by time and not by a number of
    /// cases, since CI machines differ five-fold in speed.
    const PASS: Duration = Duration::from_secs(4);

    fn root() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
    }

    #[test]
    fn at_l1_21_a_the_readers_survive_a_fixed_seed_fuzz_pass_in_bounded_time() {
        let shares = run(root(), 1, PASS).unwrap_or_else(|e| panic!("{e}"));
        for share in &shares {
            println!("{share}");
            // A real share of the time, and more than a handful of cases, for every target.
            assert!(share.time >= PASS / 20 && share.cases >= 5, "{share}");
        }
        assert_eq!(shares.len(), TARGETS.len());
    }

    #[test]
    fn each_target_gets_changed_seeds_of_its_own_kind_and_seeds_give_other_cases() {
        let (manifests, journals) = (manifest_seeds(), journal_seeds());
        assert!(manifests.iter().all(|s| Manifest::parse(s).is_ok()));
        assert!(journals.iter().all(|s| Journal::parse(s).is_ok()));
        let first = |seed: u64, seeds: &[Vec<u8>], kind: Kind| -> Vec<Vec<u8>> {
            let mut cases = Cases::new(seed, 0, ("t", kind, manifest), seeds);
            (0..1000).map(|_| cases.input()).collect()
        };
        for (seeds, kind, reads) in [
            (&manifests, Kind::Manifest, (|b: &[u8]| Manifest::parse(b).is_ok()) as fn(&[u8]) -> bool),
            (&journals, Kind::Journal, |b: &[u8]| Journal::parse(b).is_ok()),
        ] {
            let inputs = first(1, seeds, kind);
            // Changed seeds, of which enough still pass every check to reach what lies behind.
            let changed: Vec<_> = inputs.iter().filter(|i| !seeds.contains(i)).collect();
            assert!(changed.len() > 800, "{kind:?}: {}", changed.len());
            let read = changed.iter().filter(|i| reads(i)).count();
            assert!(read > 30, "{kind:?}: {read} of the changed inputs are read");
            let refused_as_json = changed.iter().filter(|i| serde_json::from_slice::<serde_json::Value>(i).is_err()).count();
            assert!(refused_as_json < 700, "{kind:?}: {refused_as_json} are not JSON");
            assert_eq!(inputs, first(1, seeds, kind));
            assert_ne!(inputs, first(2, seeds, kind));
        }
    }

    #[test]
    fn a_failing_input_is_reported_and_shrunk() {
        fn planted(input: &[u8]) -> Result<(), String> {
            check(!input.windows(3).any(|w| w == b"bad"), "found it")
        }
        let target: Target = ("planted", Kind::Markdown, planted);
        let mut guard = Guard { current: Arc::default(), file: None };
        let input = b"a very bad input".to_vec();
        let what = failure(target, &input).unwrap();
        assert_eq!(shrink(target, input, &what, &mut guard), b"bad");
    }

    #[test]
    fn a_removal_that_loses_another_block_is_seen() {
        let doc = Document::parse("p1\n\np2\n\np3\n");
        let kept = others(&doc, 0);
        assert!(holds_in_order("p2\n\np3\n", &kept));
        assert!(!holds_in_order("p2\n", &kept));
    }
}
