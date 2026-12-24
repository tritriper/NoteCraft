//! `cargo xtask fuzz` (US-L1-21): a seeded mutator of our own over the pathological corpus and the
//! test sources, against every reader of hostile bytes. A panic, a broken promise or an input over
//! its time bound stops the run with the seed and the smallest input found that still does it.
//!
//! A case is fixed by the seed and its number, so a failure is found again by the same command. A
//! stack overflow aborts the process and prints nothing: run again with the same seed.

use std::cell::Cell;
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
/// proportional to the size, which quadratic code leaves far behind.
const BASE_TIME: Duration = Duration::from_millis(1500);
const TIME_PER_BYTE: Duration = Duration::from_micros(60);

/// How long a case may run before the process is stopped, as a multiple of its bound.
const HANG: u32 = 10;

fn bound(len: usize) -> Duration {
    BASE_TIME + TIME_PER_BYTE.saturating_mul(u32::try_from(len).unwrap_or(u32::MAX))
}

/// When to stop.
#[derive(Clone, Copy)]
pub enum Until {
    Cases(u64),
    Time(Duration),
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
        r#"{{"format": "notecraft-journal1", "txid": "01KB0A1B2C3D4E5F6G7H8J9KMN", "command": "page.create", "actor": {{"kind": "cli", "name": "n"}}, "ops": [{{"op": "delete", "path": "pages/a.md", "before": "{hash}", "after": null}}, {{"op": "write", "path": "pages/b.md", "temp": "pages/.b.md.0.craft_tmp", "before": null, "after": "{hash}"}}]}}"#
    )
}

/// The starting inputs: the corpus, the two JSON files, and the Rust sources of the tests, which
/// hold many Markdown and front matter literals.
fn seeds(root: &Path) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = corpus(SEED).into_iter().map(|s| s.bytes).collect();
    out.push(MANIFEST.as_bytes().to_vec());
    out.push(journal().into_bytes());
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

fn markdown(bytes: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(bytes);
    let mut doc = Document::parse(&text);
    check(doc.write() == text, "a document that was not edited is not written as read")?;
    let mut at = 0;
    for block in doc.blocks() {
        check(block.span.start >= at && text.get(block.span.clone()).is_some(), "block spans overlap or cut a character")?;
        at = block.span.end;
    }
    for pos in 0..doc.len().min(16) {
        let _ = (doc.text_block(pos), doc.list_symbol(pos));
        if let Some(items) = doc.list_items(pos).filter(|i| i.len() <= 64) {
            let _ = notecraft_md::render_list(&items);
            let source = doc.block_text(pos).unwrap_or("").to_string();
            let origins: Vec<_> = items.into_iter().enumerate().map(|(i, item)| (item, Some((0, i)))).collect();
            let _ = notecraft_md::rewrite_list(&[&source], &origins);
        }
    }
    let _ = doc.insert_block(doc.len(), BlockKind::Paragraph, "added");
    let _ = doc.remove_block(0);
    let _ = Document::parse(&doc.write());
    Ok(())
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
    let _ = notecraft_md::toggle_mark_in(block, &defs, from, to, Marks::BOLD);
    let _ = notecraft_md::toggle_mark_in(block, &defs, from, to, Marks::CODE);
    let _ = notecraft_md::set_link_in(block, &defs, from, to, Some("a b.md"), "l");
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
    let title = frontmatter::scalar(start_of(&text, 64));
    if let Ok(written) = frontmatter::set_key(&text, "title", Some(&title)) {
        check(frontmatter::read_meta(&written).is_ok(), "a key was written into a block that cannot be read back")?;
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
    let _ = links::rewrite_link_destinations(&text, 100_000, &mut |_| Some("moved (1).md".to_string()));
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

type Target = (&'static str, fn(&[u8]) -> Result<(), String>);

const TARGETS: &[Target] = &[
    ("markdown", markdown),
    ("inline", inline),
    ("front matter", front_matter),
    ("links", link_readers),
    ("headings", headings),
    ("manifest", manifest),
    ("journal", recovery_journal),
];

thread_local! {
    /// Set while a case runs on this thread: its panic is reported by the run, not by the hook.
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// What `input` does wrong in `target`: a panic, a broken promise or too much time.
fn failure(target: Target, input: &[u8]) -> Option<String> {
    let once = || {
        let start = Instant::now();
        QUIET.set(true);
        let result = panic::catch_unwind(AssertUnwindSafe(|| (target.1)(input)));
        QUIET.set(false);
        (result, start.elapsed())
    };
    let (result, taken) = once();
    match result {
        Err(panic) => {
            let message = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned());
            Some(format!("panic: {}", message.unwrap_or_default()))
        }
        Ok(Err(broken)) => Some(broken),
        // Measured twice: one slow run can be the machine's doing.
        Ok(Ok(())) if taken > bound(input.len()) && once().1 > bound(input.len()) => {
            Some(format!("too slow: {} ms for {} bytes (bound {} ms)", taken.as_millis(), input.len(), bound(input.len()).as_millis()))
        }
        Ok(Ok(())) => None,
    }
}

/// The smallest input found, by taking pieces out, that still fails in the same way.
fn shrink(target: Target, input: Vec<u8>, what: &str) -> Vec<u8> {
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
            if failure(target, &fewer).is_some_and(|f| same(&f)) {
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

/// The case that runs now, for the watchdog.
type Current = Arc<Mutex<Option<(Instant, Duration, String)>>>;

/// Stops the process when a case runs far over its bound: it may never end.
fn watch(current: Current, done: mpsc::Receiver<()>) {
    while done.recv_timeout(Duration::from_millis(500)) == Err(mpsc::RecvTimeoutError::Timeout) {
        let Ok(case) = current.lock() else { return };
        if let Some((start, most, what)) = case.as_ref()
            && start.elapsed() > *most
        {
            eprintln!("fuzz: a case did not end in {} s\n{what}", most.as_secs());
            std::process::exit(1);
        }
    }
}

/// How many cases ran.
pub fn run(root: &Path, seed: u64, until: Until) -> Result<u64, String> {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let before = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if !QUIET.get() {
                before(info);
            }
        }));
    });
    let seeds = seeds(root);
    let current: Current = Arc::default();
    let (done, waiting) = mpsc::channel();
    let watched = current.clone();
    let watchdog = std::thread::spawn(move || watch(watched, waiting));
    let mut rng = Rng::new(seed);
    let started = Instant::now();
    let mut case = 0u64;
    let outcome = loop {
        let stop = match until {
            Until::Cases(n) => case >= n,
            Until::Time(t) => started.elapsed() >= t,
        };
        if stop {
            break Ok(case);
        }
        let index = usize::try_from(case % u64::try_from(TARGETS.len()).unwrap_or(1)).unwrap_or(0);
        let Some(&target) = TARGETS.get(index) else { break Ok(case) };
        // Every seed is run as it is before any is mutated.
        let own = usize::try_from(case).ok().map(|c| c / TARGETS.len()).and_then(|i| seeds.get(i));
        let input = own.cloned().unwrap_or_else(|| mutate(&mut rng, &seeds));
        if let Ok(mut now) = current.lock() {
            let what = format!("seed {seed}, case {case}, {}: {}", target.0, shown(&input));
            *now = Some((Instant::now(), bound(input.len()).saturating_mul(HANG), what));
        }
        let failed = failure(target, &input);
        if let Ok(mut now) = current.lock() {
            *now = None;
        }
        if let Some(what) = failed {
            let small = shrink(target, input, &what);
            break Err(format!("seed {seed}, case {case}, target `{}`: {what}\ninput: {}", target.0, shown(&small)));
        }
        case += 1;
    };
    drop(done);
    let _ = watchdog.join();
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The short pass of `cargo xtask ci`: a fixed seed and a fixed number of cases.
    const CASES: u64 = 4_000;

    #[test]
    fn at_l1_21_a_the_readers_survive_a_fixed_seed_fuzz_pass_in_bounded_time() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let ran = run(root, 1, Until::Cases(CASES)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(ran, CASES);
    }

    #[test]
    fn a_failing_input_is_reported_and_shrunk() {
        fn planted(input: &[u8]) -> Result<(), String> {
            check(!input.windows(3).any(|w| w == b"bad"), "found it")
        }
        let target: Target = ("planted", planted);
        let input = b"a very bad input".to_vec();
        let what = failure(target, &input).unwrap();
        assert_eq!(shrink(target, input, &what), b"bad");
    }
}
