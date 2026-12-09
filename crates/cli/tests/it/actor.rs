//! AT-L0-10-d (CLI half, retouch of US-L0-10): the CLI is the actor `{kind: "cli", name}` with the
//! name from `NOTECRAFT_ACTOR`, and the actor is never written into an item file. The engine half
//! (journal and undo step) is in the engine tests; the MCP half is in `mcp.rs`.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::support::*;

/// What a `test.whoami` run printed, with `NOTECRAFT_ACTOR` set to `env` (not set for `None`).
fn who(env: Option<&str>) -> Value {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let runs = vec![invoke("test.whoami", &json!({}), &p)];
    let vars: Vec<(&str, &str)> = env.map(|v| ("NOTECRAFT_ACTOR", v)).into_iter().collect();
    let mut child = spawn_child_env(&s, "who", &runs, Duration::from_secs(5), &vars);
    assert_eq!(child.wait(), 0, "{}", child.stderr_text());
    serde_json::from_str(child_stdout(&s, "who").trim()).unwrap()
}

/// Whether a file of the project outside the machine-local and cache folders holds `needle`.
pub fn items_contain(dir: &Path, needle: &str) -> bool {
    tree(dir).into_iter().any(|(path, entry)| {
        !path.contains(".local")
            && !path.contains(".cache")
            && matches!(entry, Entry::File { bytes, .. } if String::from_utf8_lossy(&bytes).contains(needle))
    })
}

// AT-L0-10-d
#[test]
fn the_cli_actor_is_cli_with_the_name_from_the_environment() {
    assert_eq!(who(Some("bot")), json!({ "kind": "cli", "name": "bot" }));
    assert_eq!(who(None), json!({ "kind": "cli" }));
    assert_eq!(who(Some("")), json!({ "kind": "cli" }), "an empty name is no name");
}

// AT-L0-10-d: the name is free text from the environment, so it is cleaned and bounded.
#[test]
fn a_hostile_actor_name_is_cleaned_and_bounded() {
    let hostile = format!("a\u{1b}[31m\nb{}", "é".repeat(400));
    let actor = who(Some(&hostile));
    let name = actor["name"].as_str().unwrap();
    assert!(name.len() <= 256 && !name.chars().any(char::is_control), "{name:?}");
    assert!(name.starts_with("a[31mb"));
}

// AT-L0-10-d: A3, with the shipped binary and a real write.
#[test]
fn a_cli_write_by_an_actor_leaves_its_name_out_of_every_item_file() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    for title in ["One", "Two"] {
        let out = bin_full(&run_args("page.create", &json!({ "title": title }), &p), None, &[("NOTECRAFT_ACTOR", Path::new("bot"))]);
        assert_eq!(out.code, 0, "{}", out.stderr_text());
    }
    assert!(items_contain(&p, "Two"), "the pages were written");
    assert!(!items_contain(&p, "bot") && !items_contain(&p, "actor"), "the actor is never written into an item file");
}
