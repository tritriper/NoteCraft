//! Acceptance tests of US-L1-01 on the command line: `run page.create` (AT-L1-01-f, CLI half),
//! `run --script` (AT-L1-01-g, commands.md 9.1.1) and the L0 carry-overs AT-L0-05-a and AT-L0-11-a
//! re-run with `page.create` on the built binary.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::support::*;

fn pages(project: &Path) -> Vec<(String, String)> {
    fn walk(cur: &Path, out: &mut Vec<(String, String)>) {
        let Ok(rd) = std::fs::read_dir(cur) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "md") {
                out.push((p.to_string_lossy().replace('\\', "/"), std::fs::read_to_string(&p).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(&project.join("notecraft/pages"), &mut out);
    out.sort();
    out
}

fn script_file(s: &Scratch, name: &str, body: &str) -> PathBuf {
    let f = s.path().join(name);
    std::fs::write(&f, body).unwrap();
    f
}

fn script_args(script: &Path, ws: &Path) -> Vec<OsString> {
    os(&[&"run", &"--script", &script, &"--workspace", &ws])
}

// AT-L0-05-a, verbatim with page.create on the built binary (US-L1-01 carry-over)
#[test]
fn at_l0_05_a_run_creates_a_page_and_prints_only_its_result() {
    let s = Scratch::new();
    let p = s.dir("proj");
    let made = bin(&os(&[&"run", &"workspace.create", &"--workspace", &p]));
    assert_eq!(made.code, 0, "{}", made.stderr_text());
    let out = bin(&run_args("page.create", &json!({ "title": "X" }), &p));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    assert!(out.stderr.is_empty(), "a clean run says nothing on stderr: {}", out.stderr_text());
    let r = out.json();
    assert_eq!(r["page"].as_str().unwrap().len(), 26);
    let file = p.join("notecraft").join(r["path"].as_str().unwrap());
    let text = std::fs::read_to_string(file).unwrap();
    assert!(text.starts_with("---\n") && text.contains("title: X"), "{text}");
    assert_eq!(pages(&p).len(), 1);
}

// AT-L1-01-f (CLI half; the window's listing moves to US-L1-24, G2-12)
#[test]
fn at_l1_01_f_cli_run_page_create_writes_the_file_and_returns_the_page_id() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let out = bin(&os(&[&"run", &"page.create", &"--params", &"{\"title\":\"X\"}", &"--workspace", &p]));
    let r = out.json();
    let id = r["page"].as_str().unwrap().to_string();
    let all = pages(&p);
    assert_eq!(all.len(), 1);
    assert!(all[0].1.contains(&format!("id: {id}")));
}

// AT-L0-11-a, with two `notecraft run page.create` processes (US-L1-01 carry-over)
#[test]
fn at_l0_11_a_two_processes_creating_pages_in_one_workspace_lose_nothing() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    const EACH: usize = 8;
    let work = |who: &'static str| {
        let p = p.clone();
        std::thread::spawn(move || {
            for i in 0..EACH {
                let out = bin(&run_args("page.create", &json!({ "title": format!("{who}-{i}") }), &p));
                assert_eq!(out.code, 0, "{}", out.stderr_text());
            }
        })
    };
    let (a, b) = (work("a"), work("b"));
    a.join().unwrap();
    b.join().unwrap();
    let all = pages(&p);
    assert_eq!(all.len(), 2 * EACH, "a page was lost");
    let orders: BTreeSet<String> =
        all.iter().map(|(_, t)| t.lines().find_map(|l| l.strip_prefix("order: ")).expect("every page has an order key").to_string()).collect();
    assert_eq!(orders.len(), 2 * EACH, "every process saw the other's pages: keys are distinct");
    for who in ["a", "b"] {
        for i in 0..EACH {
            assert!(all.iter().any(|(_, t)| t.contains(&format!("title: {who}-{i}\n"))), "{who}-{i}");
        }
    }
}

// AT-L1-01-g
#[test]
fn at_l1_01_g_a_script_stops_at_the_first_failing_step_and_keeps_the_earlier_ones() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let missing = "01JDX3Q5A0Z9V8K3F9X2AB0000";
    let script = script_file(
        &s,
        "s.json",
        &json!({ "commands": [
            { "command": "page.create", "params": { "title": "One" } },
            { "command": "page.create", "params": { "title": "Two", "parent": missing } },
            { "command": "page.create", "params": { "title": "Three" } },
        ] })
        .to_string(),
    );
    let out = bin(&script_args(&script, &p));
    assert_eq!(out.code, 1, "{}", out.stderr_text());
    assert!(out.stdout.is_ascii());
    let stdout: Value = serde_json::from_slice(out.stdout.strip_suffix(b"\n").unwrap()).unwrap();
    assert_eq!(stdout["failedStep"], json!(2));
    let results = stdout["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(stdout.as_object().unwrap().len(), 2);
    let err: Value = serde_json::from_slice(out.stderr.strip_suffix(b"\n").unwrap()).unwrap();
    assert_eq!(err["code"], json!("not_found"));
    assert_eq!(err["details"]["step"], json!(2));
    assert_eq!(err["details"]["command"], json!("page.create"));
    let all = pages(&p);
    assert_eq!(all.len(), 1, "step 1 stays, step 3 did not run");
    assert!(all[0].1.contains(&format!("id: {}", results[0]["page"].as_str().unwrap())));
}

// commands.md 1.0: a large page goes through --params-file (the entry point caps a request at 64 MiB)
#[test]
fn a_page_over_1_mib_goes_through_params_file_and_one_over_10_mib_is_refused() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let file = |name: &str, markdown: String| {
        let f = s.path().join(name);
        std::fs::write(&f, json!({ "title": "Big", "markdown": markdown }).to_string()).unwrap();
        f
    };
    let ok = file("ok.json", "a".repeat((1 << 20) + 1));
    let out = bin(&os(&[&"run", &"page.create", &"--params-file", &ok, &"--workspace", &p]));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    let written = std::fs::read_to_string(p.join("notecraft").join(out.json()["path"].as_str().unwrap())).unwrap();
    assert!(written.len() > 1 << 20);

    let before = pages(&p);
    let over = file("over.json", "a".repeat((10 << 20) + 1));
    let out = bin(&os(&[&"run", &"page.create", &"--params-file", &over, &"--workspace", &p]));
    let e = out.error();
    assert_eq!(e["code"], json!("invalid_params"));
    assert_eq!(e["details"]["param"], json!("markdown"));
    assert_eq!(e["details"]["limit"], json!(10 << 20));
    assert_eq!(pages(&p), before, "nothing written");

    // Over the entry point's own cap: a usage error before anything is opened.
    let huge = s.path().join("huge.json");
    std::fs::write(&huge, vec![b' '; (64 << 20) + 1]).unwrap();
    let out = bin(&os(&[&"run", &"page.create", &"--params-file", &huge, &"--workspace", &p]));
    assert_eq!(out.code, 2);
    assert!(out.stderr_text().contains("64 MiB"), "{}", out.stderr_text());
}

// commands.md 9.1.1: success
#[test]
fn a_script_that_succeeds_prints_every_result_in_order() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let script = script_file(
        &s,
        "s.json",
        &json!({ "commands": [
            { "command": "page.create", "params": { "title": "One" } },
            { "command": "page.create", "params": { "title": "Two" } },
            { "command": "workspace.info" },
        ] })
        .to_string(),
    );
    let out = bin(&script_args(&script, &p));
    let v = out.json();
    let results = v["results"].as_array().unwrap();
    assert_eq!(results.len(), 3);
    assert_ne!(results[0]["page"], results[1]["page"]);
    assert_eq!(results[2]["pages"], json!(2));
    assert_eq!(v.as_object().unwrap().len(), 1);
    assert_eq!(pages(&p).len(), 2);
}

// commands.md 9.1.1: the pre-check, exit 2, nothing runs
#[test]
fn a_script_with_an_unknown_command_bad_params_or_shape_is_exit_2_and_runs_nothing() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let long = "x".repeat(1001);
    let bodies = [
        json!({ "commands": [{ "command": "page.create", "params": {} }, { "command": "nosuch.command" }] }).to_string(),
        json!({ "commands": [{ "command": "page.create", "params": {} }, { "command": "page.create", "params": { "title": long } }] }).to_string(),
        json!({ "commands": [{ "command": "page.create", "params": {} }, { "command": "page.rename", "params": { "page": "nope", "title": "x" } }] })
            .to_string(),
        json!({ "commands": [{ "command": "page.create", "params": { "zzz": 1 } }] }).to_string(),
        json!({ "commands": [{ "command": "workspace.close" }] }).to_string(),
        json!({ "commands": [{ "params": {} }] }).to_string(),
        json!({ "commands": "page.create" }).to_string(),
        json!({ "steps": [] }).to_string(),
        "[1,2]".to_string(),
        "not json".to_string(),
        String::new(),
    ];
    for (i, body) in bodies.iter().enumerate() {
        let script = script_file(&s, &format!("s{i}.json"), body);
        let out = bin(&script_args(&script, &p));
        assert_eq!(out.code, 2, "case {i}: {}", out.stderr_text());
        assert!(out.stdout.is_empty() && !out.stderr.is_empty(), "case {i}");
        assert!(pages(&p).is_empty(), "case {i}: nothing ran");
    }
    let gone = bin(&script_args(&s.path().join("missing.json"), &p));
    assert_eq!(gone.code, 2);
    let both = bin(&os(&[&"run", &"page.create", &"--script", &script_file(&s, "b.json", "{\"commands\":[]}"), &"--workspace", &p]));
    assert_eq!(both.code, 2, "a command id and a script together are a usage error");
}
