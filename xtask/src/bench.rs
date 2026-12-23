//! `cargo xtask bench`: deterministic work counters of a few hot paths on corpus S (ADR 0012).
//!
//! Wall-clock time on a shared runner is too noisy to gate on a 15 % budget, and the workspace
//! forbids `unsafe` (so no counting allocator). The gate is therefore a set of integer work
//! counters (pages and blocks parsed, bytes read and written, files committed) that are the same
//! on every machine and OS; times are printed for information only. `--check` fails when a
//! counter exceeds its baseline by more than 15 %; `--update` rewrites the baseline.
//!
//! Folding, Markdown parsing and search (AT-L1-10-e) have a budget of 10 %, on their counters and,
//! on Linux with valgrind, on their instruction counts (`instr.*`, `instr.rs`, ADR 0012).
//! `--search` also times searches on 10,000 pages (ENF-04), for information.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use notecraft_md::{BlockKind, Document};
use notecraft_search::{Options as SearchOptions, Query, fold};
use notecraft_store::{Journal, JournalOp, OpKind, OpenMode, Project, RelPath, Workspace, digest, journal_path};

use crate::corpus::{self, Spec};
use crate::instr;
/// A counter may exceed its baseline by this many percent before `--check` fails.
const BUDGET_PERCENT: u64 = 15;
/// The budget of folding, Markdown parsing and the search query (AT-L1-10-e).
const HOT_BUDGET_PERCENT: u64 = 10;
const HOT_PREFIXES: [&str; 4] = ["fold.", "md.", "search.", instr::PREFIX];
/// The pages the informational search timing indexes (ENF-04).
const SEARCH_PAGES: usize = 10_000;
/// The pages and rounds of the search counters.
const SEARCH_BENCH_PAGES: usize = 300;
const SEARCH_ROUNDS: usize = 25;
/// Test hook: makes the Markdown round trip do this many percent more work.
const REGRESS_ENV: &str = "XTASK_BENCH_REGRESS_PERCENT";
const SEED: u64 = 1;
/// Pages the commit benchmark rewrites.
const COMMIT_PAGES: usize = 50;

type Metrics = BTreeMap<String, u64>;

/// What `bench` was asked to do.
pub struct Options {
    pub check: bool,
    pub update: bool,
    pub baseline: Option<PathBuf>,
    pub search: bool,
}

fn count(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// Every `.md` file below `dir`, sorted.
fn markdown_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).map_err(|e| format!("cannot read {}: {e}", d.display()))? {
            let path = entry.map_err(|e| format!("cannot read {}: {e}", d.display()))?.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x == "md") {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

fn regress_percent() -> usize {
    std::env::var(REGRESS_ENV).ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0)
}

/// Fold every page.
fn folding(texts: &[String], m: &mut Metrics) {
    let (mut pages, mut bytes_in, mut bytes_out) = (0u64, 0u64, 0u64);
    for text in instr::repeated(texts, regress_percent()) {
        pages += 1;
        bytes_in += count(text.len());
        bytes_out += count(fold(text).len());
    }
    m.insert("fold.pages".into(), pages);
    m.insert("fold.bytes_in".into(), bytes_in);
    m.insert("fold.bytes_out".into(), bytes_out);
}

/// Index a small corpus, then run the query list over and over. The test hook indexes more pages
/// into a second index and adds rounds of queries, so each counter grows by no more than its share.
fn searching(m: &mut Metrics) -> Result<(), String> {
    let extra = regress_percent();
    let texts = instr::pages(SEARCH_BENCH_PAGES, SEED)?;
    let index = instr::index_of(&texts);
    let more: Vec<String> = instr::repeated(&texts, extra).cloned().collect();
    let pages = if extra == 0 { index.len() } else { instr::index_of(&more).len() };
    let (mut candidates, mut hits, mut text_bytes) = (0u64, 0u64, 0u64);
    for text in (0..SEARCH_ROUNDS + SEARCH_ROUNDS * extra / 100).flat_map(|_| instr::QUERIES) {
        let found = index.search(&Query::parse(text), SearchOptions { titles_only: false, limit: 20 }, &|_| true);
        candidates += count(found.work.candidates);
        hits += count(found.hits.len());
        text_bytes += count(found.work.text_bytes);
    }
    m.insert("search.pages".into(), count(pages));
    m.insert("search.candidates".into(), candidates);
    m.insert("search.hits".into(), hits);
    m.insert("search.text_bytes".into(), text_bytes);
    Ok(())
}

/// Times a search over 10,000 pages (nothing is gated on a time).
fn search_timing() -> Result<(), String> {
    let texts = instr::pages(SEARCH_PAGES, SEED)?;
    let start = Instant::now();
    let index = instr::index_of(&texts);
    let built = start.elapsed().as_secs_f64() * 1000.0;
    println!("bench: {} pages indexed in {built:.0} ms (informational)", index.len());
    println!("bench: ENF-04 holds on a built index only: a search that has to build it first takes that long as well");
    for text in instr::QUERIES {
        let start = Instant::now();
        let found = index.search(&Query::parse(text), SearchOptions { titles_only: false, limit: 20 }, &|_| true);
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        println!("  {text:<32} {:>6} matches, {ms:>7.1} ms (informational; ENF-04: under 100 ms)", found.work.candidates);
    }
    Ok(())
}

/// Parse each page, replace its first block after the front matter (which cannot be replaced) and
/// write it back.
fn md_round_trip(texts: &[String], m: &mut Metrics) {
    let extra = regress_percent();
    let (mut pages, mut blocks, mut bytes_in, mut bytes_out) = (0u64, 0u64, 0u64, 0u64);
    // The hook repeats every `100 / extra`-th page, so the extra work is spread over big and small pages alike.
    let runs = texts.iter().enumerate().flat_map(|(i, text)| {
        let repeats = 1 + ((i + 1) * extra / 100 - i * extra / 100);
        std::iter::repeat_n(text, repeats)
    });
    for text in runs {
        let mut doc = Document::parse(text);
        let at = doc.blocks().iter().position(|b| b.kind != BlockKind::FrontMatter).unwrap_or(0);
        let first = doc.block_text(at).unwrap_or("").trim_end().to_owned();
        doc.replace_block(at, &format!("{first} edited"));
        pages += 1;
        blocks += count(doc.blocks().len());
        bytes_in += count(text.len());
        bytes_out += count(doc.write().len());
    }
    m.insert("md.pages".into(), pages);
    m.insert("md.blocks".into(), blocks);
    m.insert("md.bytes_in".into(), bytes_in);
    m.insert("md.bytes_out".into(), bytes_out);
}

/// A journaled multi-file commit of `COMMIT_PAGES` pages, the way the engine does one.
fn commit(ws: &Workspace, m: &mut Metrics) -> Result<(), String> {
    let root = ws.dir().to_path_buf();
    let files = markdown_files(&root.join("pages"))?;
    let (mut ops, mut staged, mut bytes) = (Vec::new(), Vec::new(), 0u64);
    for file in files.iter().take(COMMIT_PAGES) {
        let rel = file.strip_prefix(&root).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
        let path = RelPath::parse(&rel).map_err(|e| format!("{rel}: {e}"))?;
        let before = ws.read(&path).map_err(|e| e.to_string())?.unwrap_or_default();
        let mut after = before.clone();
        after.extend_from_slice(b"\nEdited by the benchmark.\n");
        let temp = ws.stage(&path, &after).map_err(|e| e.to_string())?;
        bytes += count(after.len());
        ops.push(JournalOp {
            path: path.clone(),
            kind: OpKind::Write { temp: temp.clone() },
            before: Some(digest(&before)),
            after: Some(digest(&after)),
        });
        staged.push((temp, path, after));
    }
    let txid = "0BENCH00000000000000000TX".to_owned();
    let journal = Journal { txid: txid.clone(), command: "bench.commit".to_owned(), actor: None, ops }.to_bytes();
    let journal_file = root.join(journal_path(&txid));
    if let Some(parent) = journal_file.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&journal_file, &journal).map_err(|e| e.to_string())?;
    for (temp, path, _) in &staged {
        ws.rename(temp, path).map_err(|e| e.to_string())?;
    }
    fs::remove_file(&journal_file).map_err(|e| e.to_string())?;
    for (_, path, after) in &staged {
        if ws.read(path).map_err(|e| e.to_string())?.as_deref() != Some(after.as_slice()) {
            return Err(format!("commit check failed: {} does not hold the committed bytes", path.as_str()));
        }
    }
    m.insert("store.commit_ops".into(), count(staged.len()));
    m.insert("store.commit_bytes".into(), bytes);
    Ok(())
}

/// Runs every benchmark on a fresh corpus S; prints times, returns the counters.
fn measure() -> Result<Metrics, String> {
    let dir = std::env::temp_dir().join(format!("notecraft-bench-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let result = measure_in(&dir);
    let _ = fs::remove_dir_all(&dir);
    result
}

fn measure_in(dir: &Path) -> Result<Metrics, String> {
    let mut m = Metrics::new();
    let timed = |label: &str, start: Instant| println!("  {label:<22} {:>8.1} ms (informational)", start.elapsed().as_secs_f64() * 1000.0);
    let spec = Spec::named("S").ok_or("size S is missing")?;
    let start = Instant::now();
    let mut sink = corpus::DiskSink::new(dir);
    corpus::generate(spec, SEED, &mut sink)?;
    timed("gen-corpus S", start);
    let start = Instant::now();
    let ws = Workspace::open(&Project::new(dir), OpenMode::ReadWrite).map_err(|e| e.to_string())?;
    let counts = ws.count_items().ok_or("workspace.info counts are unavailable")?;
    timed("open + info", start);
    m.insert("store.counted_items".into(), counts.pages + counts.databases + counts.rows);
    let texts: Vec<String> = markdown_files(&ws.dir().join("pages"))?
        .iter()
        .map(|f| fs::read_to_string(f).map_err(|e| format!("cannot read {}: {e}", f.display())))
        .collect::<Result<_, _>>()?;
    let start = Instant::now();
    md_round_trip(&texts, &mut m);
    timed("md parse + write", start);
    let start = Instant::now();
    folding(&texts, &mut m);
    timed("fold", start);
    let start = Instant::now();
    searching(&mut m)?;
    timed("index + queries", start);
    if instr::available() {
        let start = Instant::now();
        for name in instr::PROBES {
            m.insert(format!("{}{name}", instr::PREFIX), instr::count(name, dir)?);
        }
        timed("instruction counts", start);
    } else {
        println!("bench: NOT MEASURED: the instruction counts need Linux with valgrind; their 10 % gate did not run");
    }
    let start = Instant::now();
    commit(&ws, &mut m)?;
    timed("journaled commit", start);
    Ok(m)
}

fn read_baseline(path: &Path) -> Result<Metrics, String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("cannot read the baseline {}: {e} (run `cargo xtask bench --update`)", path.display()))?;
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("the baseline {} is not JSON: {e}", path.display()))?;
    let object =
        value.get("metrics").and_then(|v| v.as_object()).ok_or_else(|| format!("the baseline {} has no `metrics` object", path.display()))?;
    object.iter().map(|(k, v)| v.as_u64().map(|n| (k.clone(), n)).ok_or_else(|| format!("baseline metric `{k}` is not a number"))).collect()
}

fn budget(key: &str) -> u64 {
    if HOT_PREFIXES.iter().any(|p| key.starts_with(p)) { HOT_BUDGET_PERCENT } else { BUDGET_PERCENT }
}

/// The counters above their budget, and those missing on either side. Instruction counts that
/// could not be measured here are left out (`measure` says so).
fn compare(baseline: &Metrics, now: &Metrics, instructions: bool) -> Vec<String> {
    let mut problems = Vec::new();
    for (key, base) in baseline {
        let budget = budget(key);
        match now.get(key) {
            None if !instructions && key.starts_with(instr::PREFIX) => {}
            None => problems.push(format!("{key}: no longer measured (baseline {base})")),
            Some(cur) if u128::from(*cur) * 100 > u128::from(*base) * u128::from(100 + budget) => {
                problems.push(format!("{key}: {cur} is more than {budget} % above the baseline {base}"));
            }
            Some(_) => {}
        }
    }
    for key in now.keys().filter(|k| !baseline.contains_key(*k)) {
        problems.push(format!("{key}: not in the baseline (run `cargo xtask bench --update`)"));
    }
    problems
}

pub fn run(root: &Path, options: &Options) -> Result<(), String> {
    let path = options.baseline.clone().unwrap_or_else(|| root.join("xtask").join("bench-baseline.json"));
    println!("bench: corpus S, seed {SEED}");
    if options.search {
        search_timing()?;
    }
    let now = measure()?;
    for (key, value) in &now {
        println!("  {key:<22} {value:>10}");
    }
    if options.update {
        let mut now = now;
        // Without valgrind the committed instruction counts stay as they are.
        if !instr::available() {
            let kept = read_baseline(&path).unwrap_or_default();
            now.extend(kept.into_iter().filter(|(k, _)| k.starts_with(instr::PREFIX)));
        }
        let body = serde_json::json!({ "corpus": "S", "seed": SEED, "metrics": now });
        let text = serde_json::to_string_pretty(&body).map_err(|e| e.to_string())?;
        fs::write(&path, format!("{text}\n")).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        println!("bench: baseline written to {}", path.display());
    } else if options.check {
        let problems = compare(&read_baseline(&path)?, &now, instr::available());
        if !problems.is_empty() {
            return Err(problems.join("\n"));
        }
        println!("bench: within budget of the baseline ({HOT_BUDGET_PERCENT} % for folding, parsing and search, {BUDGET_PERCENT} % otherwise)");
    }
    Ok(())
}
