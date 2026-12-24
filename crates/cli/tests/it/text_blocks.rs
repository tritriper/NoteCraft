//! US-L1-03 on the command line: `page.get` and `block.*` reach the built binary. Block ids are
//! session ids, so a CLI process can use only the ids it was given in its own run (`block.insert`
//! returns one); the text commands need a caret that lives in one session, so run alone they are
//! `disabled` (the MCP server and the app keep one session).

use std::path::Path;

use serde_json::{Value, json};

use crate::support::*;

fn run(ws: &Path, id: &str, params: Value) -> Out {
    bin(&run_args(id, &params, ws))
}

#[test]
fn page_get_and_block_insert_work_from_the_command_line_and_text_commands_are_disabled_alone() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let made = run(&p, "page.create", json!({ "title": "T", "markdown": "First\n\n<div>raw</div>\n" }));
    assert_eq!(made.code, 0, "{}", made.stderr_text());
    let (page, path) = (made.json()["page"].as_str().unwrap().to_string(), made.json()["path"].as_str().unwrap().to_string());

    let ins = run(&p, "block.insert", json!({ "page": page, "type": "heading", "props": { "level": 2 }, "markdown": "Added" }));
    assert_eq!(ins.code, 0, "{}", ins.stderr_text());
    let file = std::fs::read_to_string(p.join("notecraft").join(&path)).unwrap();
    assert!(file.contains("<div>raw</div>\n\n## Added\n"), "{file:?}");

    let got = run(&p, "page.get", json!({ "page": page, "format": "blocks" }));
    assert_eq!(got.code, 0, "{}", got.stderr_text());
    let types: Vec<String> = got.json()["blocks"].as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap().to_string()).collect();
    assert_eq!(types, vec!["paragraph", "raw", "heading"]);

    let typed = run(&p, "text.insert", json!({ "text": "x" }));
    assert_ne!(typed.code, 0);
    assert_eq!(typed.error_code(), "disabled");
    let later = run(&p, "block.insert", json!({ "page": page, "type": "table" }));
    assert_eq!(later.error_code(), "invalid_params");
}
