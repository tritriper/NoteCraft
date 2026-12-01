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

// AT-L0-12-a
#[test]
fn at_l0_12_a_the_same_seed_gives_a_byte_identical_corpus() {
    // Size M's shape (pages and a database of rows), scaled down so the test stays fast.
    let (a, b) = (scratch("a1"), scratch("a2"));
    for out in [&a, &b] {
        let r = run_gen(&["--size", "M", "--pages", "300", "--rows", "200", "--seed", "7"], out);
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    }
    let (ta, tb) = (tree(&a), tree(&b));
    assert!(ta.len() > 500, "pages and rows were generated");
    assert_eq!(ta, tb);
    let _ = (std::fs::remove_dir_all(&a), std::fs::remove_dir_all(&b));
}

// AT-L0-12-a
#[test]
fn at_l0_12_a_another_seed_gives_another_corpus_and_the_workspace_opens_with_its_counts() {
    let (a, b) = (scratch("s1"), scratch("s2"));
    assert!(run_gen(&["--size", "S", "--seed", "1"], &a).status.success());
    assert!(run_gen(&["--size", "S", "--seed", "2"], &b).status.success());
    assert_ne!(tree(&a), tree(&b));
    let ws = notecraft_store::Workspace::open(&notecraft_store::Project::new(&a), notecraft_store::OpenMode::ReadWrite).unwrap();
    assert_eq!(ws.count_items().map(|c| c.pages), Some(100));
    // A corpus is never written over an existing workspace.
    assert!(!run_gen(&["--size", "S", "--seed", "1"], &a).status.success());
    let _ = (std::fs::remove_dir_all(&a), std::fs::remove_dir_all(&b));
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
