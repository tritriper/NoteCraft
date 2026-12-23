//! Acceptance tests of US-L0-12: `cargo xtask gen-corpus` is deterministic and `cargo xtask bench`
//! fails when a hot function does 15 % more work than the committed baseline.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn xtask() -> Command {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("notecraft-bench-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_gen(args: &[&str], out: &Path) -> Output {
    xtask().arg("gen-corpus").args(args).arg("--out").arg(out).output().unwrap()
}

/// Every file below `dir` (relative path with `/`, bytes), sorted.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
                files.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    files
}

/// FNV-1a 64 over the bytes `parts`, in order.
fn fnv(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in *part {
            h = (h ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// The stream digest line of a corpus held in `files` (path relative to the workspace folder):
/// file count, byte count and the wrapping sum of FNV-1a 64 of `path NUL content`.
fn digest_line(files: &BTreeMap<String, Vec<u8>>) -> String {
    let bytes: usize = files.values().map(Vec::len).sum();
    let sum = files.iter().fold(0u64, |acc, (path, data)| acc.wrapping_add(fnv(&[path.as_bytes(), &[0], data])));
    format!("files={} bytes={bytes} digest={sum:016x}", files.len())
}

fn hash_of(args: &[&str]) -> String {
    let r = xtask().arg("gen-corpus").args(args).arg("--hash").output().unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let out = String::from_utf8_lossy(&r.stdout).into_owned();
    out.lines().find(|l| l.starts_with("files=")).map(str::to_owned).unwrap_or_else(|| panic!("no digest line in {out:?}"))
}

// AT-L0-12-a (spec gate-1.7: corpus M itself, hashed in memory, not written twice)
#[test]
fn at_l0_12_a_corpus_m_twice_from_one_seed_is_byte_identical() {
    let (first, second) = (hash_of(&["--size", "M", "--seed", "7"]), hash_of(&["--size", "M", "--seed", "7"]));
    assert_eq!(first, second);
    // 10,000 pages + the database page + 100,000 rows.
    let files: usize = first.split(' ').next().and_then(|f| f.strip_prefix("files=")).and_then(|n| n.parse().ok()).unwrap();
    assert!(files >= 110_000, "{first}");
    assert_ne!(first, hash_of(&["--size", "M", "--seed", "8"]));
}

// AT-L0-12-a
#[test]
fn at_l0_12_a_the_disk_sink_writes_what_the_hasher_hashes() {
    let out = scratch("disk");
    let args = ["--size", "M", "--pages", "300", "--rows", "200", "--seed", "7"];
    let r = run_gen(&args, &out);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let ws = notecraft_store::Workspace::open(&notecraft_store::Project::new(&out), notecraft_store::OpenMode::ReadWrite).unwrap();
    let on_disk: BTreeMap<String, Vec<u8>> = tree(ws.dir()).into_iter().filter(|(path, _)| path.starts_with("pages/")).collect();
    assert!(on_disk.len() > 500);
    assert_eq!(digest_line(&on_disk), hash_of(&args));
    // The run that wrote the files prints the same line.
    assert!(String::from_utf8_lossy(&r.stdout).contains(&digest_line(&on_disk)));
    let _ = std::fs::remove_dir_all(&out);
}

// AT-L0-12-a
#[test]
fn corpus_s_has_the_spec_counts_and_pathological_files_and_never_overwrites_a_workspace() {
    let a = scratch("s1");
    assert!(run_gen(&["--size", "S", "--seed", "1"], &a).status.success());
    let ws = notecraft_store::Workspace::open(&notecraft_store::Project::new(&a), notecraft_store::OpenMode::ReadWrite).unwrap();
    let counts = ws.count_items().unwrap();
    assert_eq!((counts.pages, counts.databases, counts.rows), (1000, 1, 10_000));
    let files = tree(ws.dir());
    assert!(files.values().any(Vec::is_empty), "an empty file");
    assert!(files.values().any(|f| f.len() >= 1 << 20), "a page of 1 MiB");
    assert!(files.values().any(|f| f.windows(2).any(|w| w == b"\r\n")), "a CRLF file");
    assert!(files.values().any(|f| f.split(|b| *b == b'\n').any(|l| l.len() > 100_000)), "a very long line");
    assert!(files.values().any(|f| std::str::from_utf8(f).is_ok_and(|t| !t.is_ascii())), "non-ASCII text");
    // A corpus is never written over an existing workspace.
    assert!(!run_gen(&["--size", "S", "--seed", "1"], &a).status.success());
    assert_ne!(hash_of(&["--size", "S", "--seed", "1"]), hash_of(&["--size", "S", "--seed", "2"]));
    let _ = std::fs::remove_dir_all(&a);
}

#[test]
fn gen_corpus_refuses_an_unknown_size_and_a_missing_out() {
    let out = scratch("bad");
    assert!(!run_gen(&["--size", "XL"], &out).status.success());
    assert!(!xtask().args(["gen-corpus", "--size", "S"]).output().unwrap().status.success());
    let _ = std::fs::remove_dir_all(&out);
}

fn bench(args: &[&str], regress: Option<&str>) -> Output {
    let mut cmd = xtask();
    cmd.arg("bench").args(args);
    if let Some(percent) = regress {
        cmd.env("XTASK_BENCH_REGRESS_PERCENT", percent);
    }
    cmd.output().unwrap()
}

// AT-L0-12-b
#[test]
fn at_l0_12_b_a_twenty_percent_regression_fails_the_check_and_none_passes() {
    let dir = scratch("base");
    let baseline = dir.join("baseline.json");
    let baseline = baseline.to_str().unwrap();
    let r = bench(&["--update", "--baseline", baseline], None);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let ok = bench(&["--check", "--baseline", baseline], None);
    assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
    let slow = bench(&["--check", "--baseline", baseline], Some("20"));
    assert!(!slow.status.success(), "a 20 % regression must fail");
    assert!(String::from_utf8_lossy(&slow.stderr).contains("md."), "the failure names the metric");
    // A 10 % regression stays inside the 15 % budget.
    assert!(bench(&["--check", "--baseline", baseline], Some("10")).status.success());
    let _ = std::fs::remove_dir_all(&dir);
}

// AT-L0-12-b
#[test]
fn at_l0_12_b_the_committed_baseline_holds() {
    let r = bench(&["--check"], None);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(!bench(&["--check"], Some("20")).status.success());
}

// AT-L1-10-e
#[test]
fn at_l1_10_e_more_work_in_folding_parsing_or_the_query_fails_the_check() {
    let dir = scratch("search");
    let baseline = dir.join("baseline.json");
    let baseline = baseline.to_str().unwrap();
    assert!(bench(&["--update", "--baseline", baseline], None).status.success());
    let slow = bench(&["--check", "--baseline", baseline], Some("12"));
    let said = String::from_utf8_lossy(&slow.stderr);
    assert!(!slow.status.success(), "12 % more work is over the 10 % budget");
    for metric in ["fold.", "md.", "search."] {
        assert!(said.contains(metric), "{metric} is not named in {said}");
    }
    // The instruction counts gain whole probe rounds, from 20 % on; they need valgrind.
    if Command::new("valgrind").arg("--version").output().is_ok_and(|o| o.status.success()) {
        let slower = bench(&["--check", "--baseline", baseline], Some("20"));
        let said = String::from_utf8_lossy(&slower.stderr);
        for probe in ["instr.fold", "instr.md_parse", "instr.search_query"] {
            assert!(said.contains(probe), "{probe} is not named in {said}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The Markdown round trip edits a block that can be replaced, so writing back an edit is measured.
#[test]
fn the_markdown_benchmark_writes_back_an_edit() {
    let dir = scratch("writeback");
    let baseline = dir.join("baseline.json");
    assert!(bench(&["--update", "--baseline", baseline.to_str().unwrap()], None).status.success());
    let text = std::fs::read_to_string(&baseline).unwrap();
    let metric = |name: &str| -> u64 {
        let rest = text.split(&format!("\"{name}\": ")).nth(1).unwrap();
        rest.split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
    };
    assert!(metric("md.bytes_out") > metric("md.bytes_in"));
    let _ = std::fs::remove_dir_all(&dir);
}
