//! US-L0-11 carry-over: two CLI processes writing one workspace wait for each other. The children
//! are this test binary run again (`support::child_process_entry`) with the fixture commands. No
//! test asserts a timing: a step that must succeed waits long, a step that must be refused waits
//! little, and order is shown with markers and file contents.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::support::*;

fn log_lines(project: &Path) -> Vec<String> {
    std::fs::read_to_string(project.join("notecraft/pages/log.md")).unwrap().lines().map(str::to_string).collect()
}

fn holder_record(project: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(project.join("notecraft/.local/lock.json")).unwrap()).unwrap()
}

fn append(project: &Path, line: &str) -> Vec<String> {
    invoke("test.appendLine", &json!({ "path": "pages/log.md", "line": line }), project)
}

fn hold(project: &Path, ready: &Path, ms: u64, line: &str) -> Vec<String> {
    invoke("test.hold", &json!({ "ready": path_str(ready), "ms": ms, "line": line }), project)
}

#[test]
fn at_l0_11_a_two_cli_processes_writing_one_workspace_wait_and_lose_nothing() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let runs = |who: &str| (0..20).map(|i| append(&p, &format!("{who}-{i}"))).collect::<Vec<_>>();
    let mut a = spawn_child(&s, "a", &runs("a"), LONG);
    let mut b = spawn_child(&s, "b", &runs("b"), LONG);
    assert_eq!(a.wait(), 0, "{}", a.stderr_text());
    assert_eq!(b.wait(), 0, "{}", b.stderr_text());
    let lines = log_lines(&p);
    assert_eq!(lines.len(), 40, "an update was lost: {lines:?}");
    for who in ["a", "b"] {
        let mine: Vec<&String> = lines.iter().filter(|l| l.starts_with(&format!("{who}-"))).collect();
        let expected: Vec<String> = (0..20).map(|i| format!("{who}-{i}")).collect();
        assert_eq!(mine, expected.iter().collect::<Vec<_>>(), "{who}: each line once, in its own order");
    }
}

#[test]
fn a_cli_write_waits_for_a_cli_holder_then_succeeds() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let ready = s.path().join("ready");
    let mut a = spawn_child(&s, "a", &[hold(&p, &ready, 1500, "A")], LONG);
    a.wait_for(&ready);
    // While A holds, the record names it: a CLI process with A's pid.
    let record = holder_record(&p);
    assert_eq!(record["process"], json!("cli"));
    assert_eq!(record["pid"], json!(a.pid()));

    let mut b = spawn_child(&s, "b", &[append(&p, "B")], LONG);
    assert_eq!(b.wait(), 0, "B waited for the lock instead of failing: {}", b.stderr_text());
    assert_eq!(a.wait(), 0, "{}", a.stderr_text());
    // A's handler read the log after its hold and B appended after A's commit: both lines, A first.
    assert_eq!(log_lines(&p), ["A", "B"]);
}

#[test]
fn a_cli_write_refused_after_the_wait_reports_the_cli_holder() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let ready = s.path().join("ready");
    let mut a = spawn_child(&s, "a", &[hold(&p, &ready, 600_000, "A")], LONG);
    a.wait_for(&ready);
    let before = tree_without_record(&p);

    let args = run_args("test.appendLine", &json!({ "path": "pages/log.md", "line": "B" }), &p);
    let out = lib_with(fixtures_config(Duration::from_millis(300)), &args);
    let err = out.error();
    assert_eq!(err["code"], json!("disabled"));
    assert_eq!(err["details"]["reason"], json!("locked"));
    assert_eq!(err["details"]["holder"]["process"], json!("cli"));
    assert_eq!(err["details"]["holder"]["pid"], json!(a.pid()));
    assert_eq!(tree_without_record(&p), before, "a refused write changes nothing");

    a.kill();
    let third = lib_with(fixtures_config(LONG), &args);
    assert_eq!(third.code, 0, "{}", third.stderr_text());
    assert_eq!(log_lines(&p), ["B"], "the killed holder never committed");
}

#[test]
fn the_built_binary_opens_while_a_cli_writer_holds_the_lock() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let ready = s.path().join("ready");
    let mut a = spawn_child(&s, "a", &[hold(&p, &ready, 20_000, "A")], LONG);
    a.wait_for(&ready);
    let out = bin(&run_args("workspace.info", &json!({}), &p));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    out.json();
    assert!(a.running(), "the open did not wait for the writer to finish");
    assert!(out.stderr.is_empty(), "a live holder is not a stale lock: {}", out.stderr_text());
}
