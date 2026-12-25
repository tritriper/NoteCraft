//! US-L1-28, engine half: `workspace.openSample`.
use notecraft_engine::{Actor, Registry, Roots, Session};
use serde_json::{Value, json};

use crate::support::{TempDir, snapshot};

fn run(s: &mut Session, id: &str, params: Value) -> Result<Value, notecraft_engine::CmdError> {
    s.run(id, &params, &Actor::app())
}

#[test]
fn at_l1_28_a_the_sample_is_made_in_an_empty_folder_with_its_links_and_nothing_to_undo() {
    let dir = TempDir::new();
    std::fs::write(dir.path().join(".DS_Store"), "x").unwrap();
    let mut s = Session::new(Registry::builtin());
    let made = run(&mut s, "workspace.openSample", json!({ "path": dir.path().to_str().unwrap() })).unwrap();
    assert!(made["workspace"].is_string() && made["path"].is_string(), "{made}");
    let info = run(&mut s, "workspace.info", json!({})).unwrap();
    assert_eq!((info["name"].as_str(), info["pages"].as_u64(), info["readOnly"].as_bool()), (Some("Marée basse"), Some(5), Some(false)));
    let list = run(&mut s, "page.list", json!({ "depth": 5 })).unwrap();
    assert_eq!(list["items"][0]["title"], "Start here", "{list}");
    let links = run(&mut s, "link.list", json!({})).unwrap();
    assert!(links["total"].as_u64().unwrap() >= 4 && links["links"].as_array().unwrap().iter().all(|l| l["state"] == "ok"), "{links}");
    assert!(!s.can_undo());
    // Every block of it is one the editor knows.
    let mut kinds = std::collections::BTreeSet::new();
    for l in list["items"].as_array().unwrap() {
        let page = run(&mut s, "page.get", json!({ "page": l["id"], "format": "blocks" })).unwrap();
        kinds.extend(page["blocks"].as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap().to_owned()));
    }
    assert!(!kinds.contains("raw") && kinds.len() >= 8, "{kinds:?}");
}

#[test]
fn the_sample_never_goes_in_a_folder_that_holds_something_or_is_out_of_the_roots() {
    let dir = TempDir::new();
    let full = dir.path().join("full");
    std::fs::create_dir_all(&full).unwrap();
    std::fs::write(full.join("mine.txt"), "x").unwrap();
    let empty = dir.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let mut s = Session::new(Registry::builtin());
    let before = snapshot(&dir);
    let e = run(&mut s, "workspace.openSample", json!({ "path": full.to_str().unwrap() })).unwrap_err();
    assert_eq!((e.code.as_str(), &e.details["reason"]), ("invalid_params", &json!("notEmpty")));
    assert_eq!(
        run(&mut s, "workspace.openSample", json!({ "path": dir.path().join("none").to_str().unwrap() })).unwrap_err().code.as_str(),
        "not_found"
    );
    s.set_roots(Some(Roots::new(&full, &full).unwrap()));
    assert_eq!(run(&mut s, "workspace.openSample", json!({ "path": empty.to_str().unwrap() })).unwrap_err().code.as_str(), "outside_roots");
    assert_eq!(snapshot(&dir), before);
    assert!(!s.is_open());
}
