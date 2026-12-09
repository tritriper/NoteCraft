//! Gate 2.3 on the command line: short ids as id parameters, the folder depth limit and the links a
//! move rewrites, through the built binary.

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

fn title_of(ws: &Path, id: &str) -> String {
    let out = run(ws, "page.list", json!({ "includeTrashed": true }));
    out.json()["items"].as_array().unwrap().iter().find(|i| i["id"] == json!(id)).map(|i| i["title"].as_str().unwrap().to_string()).unwrap()
}

fn hand_page(ws: &Path, rel: &str, id: &str, body: &str) {
    let p = ws.join("notecraft").join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, format!("---\nid: {id}\ntitle: Hand\norder: a\ncreated: 2026-11-25T10:14:03Z\n---\n\n{body}")).unwrap();
}

#[test]
fn a_short_id_names_the_page_on_the_command_line_in_any_case() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let id = create(&p, json!({ "title": "Before" }));
    let short = id[id.len() - 8..].to_ascii_lowercase();
    let out = run(&p, "page.rename", json!({ "page": short, "title": "After" }));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    assert_eq!(out.json()["page"], json!(id));
    assert_eq!(title_of(&p, &id), "After");
    let upper = run(&p, "page.rename", json!({ "page": short.to_ascii_uppercase(), "title": "Again" }));
    assert_eq!(upper.code, 0, "{}", upper.stderr_text());
}

#[test]
fn an_ambiguous_short_id_exits_with_invalid_params_and_the_candidates_and_an_unknown_one_with_not_found() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let (one, two) = ("01JDX3Q5A0Z9V8K3F9SHAREDX1", "01JDX3Q5A0Z9V8K3G0SHAREDX1");
    hand_page(&p, "pages/one-sharedx1.md", one, "");
    hand_page(&p, "pages/two-sharedx1.md", two, "");
    let out = run(&p, "page.trash", json!({ "page": "sharedx1" }));
    let e = out.error();
    assert_eq!(e["code"], json!("invalid_params"));
    assert_eq!(e["details"]["candidates"], json!([one, two]));
    let none = run(&p, "page.trash", json!({ "page": "zzzzzzzz" }));
    assert_eq!(none.error_code(), "not_found");
    let bad = run(&p, "page.trash", json!({ "page": "zzzzzz" }));
    assert_eq!(bad.error_code(), "invalid_params");
}

#[test]
fn a_move_rewrites_the_link_to_a_loose_file_and_a_too_deep_create_is_refused() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let (a, b) = ("01JDX3Q5A0Z9V8K3F9AAAAAAA1", "01JDX3Q5A0Z9V8K3F9BBBBBBB1");
    hand_page(&p, "pages/a-aaaaaaa1.md", a, "");
    hand_page(&p, "pages/b-bbbbbbb1.md", b, "");
    std::fs::create_dir_all(p.join("notecraft/pages/a-aaaaaaa1")).unwrap();
    std::fs::write(p.join("notecraft/pages/a-aaaaaaa1/budget.csv"), "1\n").unwrap();
    hand_page(&p, "pages/c-ccccccc1.md", "01JDX3Q5A0Z9V8K3F9CCCCCCC1", "[sheet](a-aaaaaaa1/budget.csv#top)\n");
    let out = run(&p, "page.move", json!({ "page": a, "parent": b }));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    assert!(out.json().get("notices").is_none(), "{}", out.json());
    let c = std::fs::read_to_string(p.join("notecraft/pages/c-ccccccc1.md")).unwrap();
    assert!(c.contains("](b-bbbbbbb1/a-aaaaaaa1/budget.csv#top)"), "{c}");

    // 33 nested folders: a child of the last page is refused with `depth`.
    let mut folder = "pages".to_string();
    let mut last = String::new();
    for i in 0..33usize {
        let id = format!("01JDX3Q5A0Z9V8K3F9{:08}", i + 1);
        let rel = format!("{folder}/d{i}-{:08}.md", i + 1);
        hand_page(&p, &rel, &id, "");
        folder = rel.strip_suffix(".md").unwrap().to_string();
        last = id;
    }
    let deep = run(&p, "page.create", json!({ "title": "Deeper", "parent": last }));
    let e = deep.error();
    assert_eq!((e["code"].as_str(), e["details"]["reason"].as_str()), (Some("invalid_params"), Some("depth")));
}
