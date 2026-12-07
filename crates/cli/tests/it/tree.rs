//! US-L1-02 on the command line: `run page.move` and `run page.list` on the built binary
//! (AT-L1-02-a, -b and -c through the surface the CLI offers; the tree panel is US-L1-24).

use std::path::Path;

use serde_json::{Value, json};

use crate::support::*;

fn run(ws: &Path, id: &str, params: Value) -> Out {
    bin(&run_args(id, &params, ws))
}

fn create(ws: &Path, params: Value) -> String {
    let out = run(ws, "page.create", params);
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    out.json()["page"].as_str().unwrap().to_string()
}

fn listed(ws: &Path, params: Value) -> Vec<String> {
    let out = run(ws, "page.list", params);
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    out.json()["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect()
}

// AT-L1-02-a, AT-L1-02-c (CLI half)
#[test]
fn at_l1_02_a_c_move_and_reorder_from_the_command_line_survive_a_new_process() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let (one, two, three) = (create(&p, json!({ "title": "One" })), create(&p, json!({ "title": "Two" })), create(&p, json!({ "title": "Three" })));
    let moved = run(&p, "page.move", json!({ "page": three, "after": one }));
    assert_eq!(moved.code, 0, "{}", moved.stderr_text());
    assert_eq!(moved.json()["updatedOrder"], json!([]));
    assert_eq!(listed(&p, json!({})), vec![one.clone(), three.clone(), two.clone()], "a fresh process sees the new order");

    let nested = run(&p, "page.move", json!({ "page": two, "parent": one }));
    assert_eq!(nested.code, 0, "{}", nested.stderr_text());
    let path = nested.json()["path"].as_str().unwrap().to_string();
    assert!(path.starts_with("pages/one-") && path.contains('/'), "{path}");
    assert!(p.join("notecraft").join(&path).is_file());
    assert_eq!(listed(&p, json!({ "parent": one })), vec![two.clone()]);
    let tree = run(&p, "page.list", json!({ "depth": 2 }));
    assert_eq!(tree.json()["items"][0]["children"][0]["id"], json!(two));
}

// AT-L1-02-b (CLI half)
#[test]
fn at_l1_02_b_a_cycle_is_an_error_with_its_own_code_and_exit_status() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let a = create(&p, json!({ "title": "A" }));
    let b = create(&p, json!({ "title": "B", "parent": a }));
    let out = run(&p, "page.move", json!({ "page": a, "parent": b }));
    assert_ne!(out.code, 0);
    assert_eq!(out.error_code(), "would_create_cycle");
    assert_eq!(listed(&p, json!({})), vec![a.clone()]);
    let bad = run(&p, "page.move", json!({ "page": a, "after": a, "before": b }));
    assert_eq!(bad.error_code(), "invalid_params");
}
