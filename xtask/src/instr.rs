//! Instruction counts of text folding, Markdown parsing and the search query (AT-L1-10-e, ADR 0012).
//!
//! `bench` runs this binary again under `valgrind --tool=callgrind`, once per probe, with
//! collection switched on only inside [`notecraft_bench_probe`]. It needs Linux with valgrind;
//! elsewhere the counts are not measured and `bench` says so.

use std::hint::black_box;
use std::path::Path;
use std::process::Command;

use notecraft_md::Document;
use notecraft_search::{Doc, Index, Options, Query, fold};

use crate::corpus::{self, Spec};

pub const PROBES: [&str; 3] = ["fold", "md_parse", "search_query"];
/// The metric names start with this.
pub const PREFIX: &str = "instr.";
/// Small enough to run under valgrind in seconds.
const PAGES: usize = 127;
/// The first corpus pages are pathological files, far bigger than the rest: the probes leave
/// them out to stay quick.
const PATHOLOGICAL: usize = 7;
/// Words of the corpus: in titles and bodies, only in bodies together, a phrase, a prefix, none.
pub const QUERIES: [&str; 8] =
    ["a", "garden", "harbour lantern meadow ledger", "\"river signal\"", "copper win", "quartz lagoon bakery", "beacon", "zzzz"];
/// How many times a probe runs its workload. The test hook adds whole rounds, so it adds exactly
/// its share of instructions: under 20 % it adds none.
const ROUNDS: usize = 5;

/// Keeps the pages of a generated corpus in memory.
#[derive(Default)]
struct Pages(Vec<String>, corpus::Tally);

impl corpus::Sink for Pages {
    fn workspace(&mut self, _: notecraft_model::Workspace) -> Result<(), String> {
        Ok(())
    }
    fn file(&mut self, _rel: &str, data: &[u8]) -> Result<(), String> {
        self.0.push(String::from_utf8_lossy(data).into_owned());
        Ok(())
    }
    fn tally(&self) -> &corpus::Tally {
        &self.1
    }
}

pub fn pages(count: usize, seed: u64) -> Result<Vec<String>, String> {
    let mut sink = Pages::default();
    corpus::generate(Spec { pages: count, rows: 0 }, seed, &mut sink)?;
    Ok(sink.0)
}

/// The items, each `100 + extra` percent of the time, the extra spread over big and small alike.
pub fn repeated<T>(items: &[T], extra: usize) -> impl Iterator<Item = &T> {
    items.iter().enumerate().flat_map(move |(i, item)| std::iter::repeat_n(item, 1 + ((i + 1) * extra / 100 - i * extra / 100)))
}

pub fn index_of(texts: &[String]) -> Index {
    let mut index = Index::new();
    for (i, text) in texts.iter().enumerate() {
        let (meta, body) = notecraft_md::frontmatter::split_front_matter(text);
        let title = meta.and_then(|m| m.title).unwrap_or_default();
        index.upsert(&format!("{i}"), Doc { title: &title, body, modified: 0 });
    }
    index
}

/// The measured work and nothing else: callgrind counts from here to the return.
#[inline(never)]
fn notecraft_bench_probe(work: &mut dyn FnMut()) {
    work();
    black_box(());
}

/// Runs one probe (the child process).
pub fn probe(name: &str, extra: usize) -> Result<(), String> {
    let mut texts = pages(PAGES, 1)?;
    texts.drain(..PATHOLOGICAL.min(texts.len()));
    let rounds = ROUNDS + ROUNDS * extra / 100;
    match name {
        "fold" => notecraft_bench_probe(&mut || {
            for text in (0..rounds).flat_map(|_| &texts) {
                black_box(fold(black_box(text)));
            }
        }),
        "md_parse" => notecraft_bench_probe(&mut || {
            for text in (0..rounds).flat_map(|_| &texts) {
                black_box(Document::parse(black_box(text)));
            }
        }),
        "search_query" => {
            let index = index_of(&texts);
            notecraft_bench_probe(&mut || {
                for text in (0..rounds).flat_map(|_| QUERIES) {
                    let options = Options { titles_only: false, limit: 20 };
                    black_box(index.search(&Query::parse(black_box(text)), options, &|_| true));
                }
            });
        }
        other => return Err(format!("unknown probe `{other}`")),
    }
    Ok(())
}

/// Whether instruction counts can be measured here.
pub fn available() -> bool {
    cfg!(target_os = "linux") && Command::new("valgrind").arg("--version").output().is_ok_and(|o| o.status.success())
}

/// The instructions one probe executes.
pub fn count(name: &str, scratch: &Path) -> Result<u64, String> {
    // A copy of the running binary: under `xtask ci` the test step rebuilds it, so its own path no
    // longer names it.
    let exe = scratch.join("xtask-probe");
    std::fs::copy("/proc/self/exe", &exe).map_err(|e| format!("cannot copy the xtask binary: {e}"))?;
    let out = scratch.join(format!("callgrind.{name}"));
    let run = Command::new("valgrind")
        .args(["--tool=callgrind", "--collect-atstart=no", "--toggle-collect=*notecraft_bench_probe*"])
        .arg(format!("--callgrind-out-file={}", out.display()))
        .arg(exe)
        .args(["bench-probe", name])
        .output()
        .map_err(|e| format!("cannot run valgrind: {e}"))?;
    if !run.status.success() {
        return Err(format!("valgrind failed on the `{name}` probe ({}): {}", run.status, String::from_utf8_lossy(&run.stderr).trim()));
    }
    let report = std::fs::read_to_string(&out).map_err(|e| format!("cannot read the callgrind report: {e}"))?;
    let total = report.lines().find_map(|l| l.strip_prefix("totals: ")).and_then(|n| n.trim().parse::<u64>().ok());
    total.filter(|n| *n > 0).ok_or_else(|| format!("callgrind counted nothing for the `{name}` probe"))
}
