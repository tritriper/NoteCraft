//! Acceptance tests of US-L1-10 and US-L1-20: `search.query` and `workspace.rescan`.

use notecraft_engine::{Actor, ErrorCode, Registry, Session};
use serde_json::{Value, json};

use crate::support::TempDir;

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params, &Actor::app()).unwrap_or_else(|e| panic!("{id}: {e:?}"))
}

fn workspace() -> (TempDir, Session) {
    let dir = TempDir::new();
    let mut s = Session::new(Registry::builtin());
    run(&mut s, "workspace.create", json!({ "path": dir.path().to_str().unwrap() }));
    (dir, s)
}

fn page(s: &mut Session, title: &str, markdown: &str) -> String {
    run(s, "page.create", json!({ "title": title, "markdown": markdown }))["page"].as_str().unwrap().to_string()
}

fn search(s: &mut Session, params: Value) -> Vec<Value> {
    run(s, "search.query", params)["results"].as_array().unwrap().clone()
}

fn items(results: &[Value]) -> Vec<&str> {
    results.iter().map(|r| r["item"].as_str().unwrap()).collect()
}

/// The workspace-relative path of the one page file whose name starts with `slug`.
fn file_of(dir: &TempDir, slug: &str) -> std::path::PathBuf {
    let pages = dir.path().join("notecraft/pages");
    std::fs::read_dir(&pages)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.is_file() && p.file_name().unwrap().to_string_lossy().starts_with(slug))
        .unwrap()
}

#[test]
fn at_l1_10_a_the_title_match_ranks_first_and_the_body_match_has_a_highlighted_snippet() {
    let (_dir, mut s) = workspace();
    let body = page(&mut s, "Notes", "We planted a willow by the water.\n");
    let title = page(&mut s, "Willow", "nothing here\n");
    let results = search(&mut s, json!({ "text": "willow" }));
    assert_eq!(items(&results), [title.as_str(), body.as_str()]);
    assert_eq!(results[0]["snippet"], results[0]["title"]);
    assert_eq!(results[0]["kind"], "page");
    let snippet = results[1]["snippet"].as_str().unwrap();
    let range = &results[1]["ranges"][0];
    let (a, b) = (range[0].as_u64().unwrap() as usize, range[1].as_u64().unwrap() as usize);
    assert_eq!(snippet.chars().skip(a).take(b - a).collect::<String>(), "willow");
    assert!(results[0]["score"].as_u64() > results[1]["score"].as_u64());
}

#[test]
fn at_l1_10_b_a_file_changed_outside_is_found_as_it_is_after_the_rescan() {
    let (dir, mut s) = workspace();
    let id = page(&mut s, "Diary", "about herons\n");
    let gone = page(&mut s, "Gone", "about crows\n");
    assert_eq!(items(&search(&mut s, json!({ "text": "herons" }))), [id.as_str()]);
    let file = file_of(&dir, "diary");
    let changed = std::fs::read_to_string(&file).unwrap().replace("herons", "kingfishers");
    std::fs::write(&file, changed).unwrap();
    std::fs::remove_file(file_of(&dir, "gone")).unwrap();
    std::fs::write(file.with_file_name("by-hand.md"), "about swifts\n").unwrap();

    let report = run(&mut s, "workspace.rescan", json!({}));
    assert_eq!(report["changed"], json!([id]));
    assert_eq!(report["removed"], json!([gone]));
    assert_eq!(report["added"].as_array().unwrap().len(), 1);
    assert_eq!(items(&search(&mut s, json!({ "text": "kingfishers" }))), [id.as_str()]);
    assert_eq!(search(&mut s, json!({ "text": "swifts" })).len(), 1);
    assert!(search(&mut s, json!({ "text": "herons" })).is_empty());
    assert!(search(&mut s, json!({ "text": "crows" })).is_empty());
    // The undo steps of the reloaded pages are dropped: undo never writes over the outside change.
    assert!(s.history().is_empty());
}

#[test]
fn a_rescan_of_given_paths_reloads_only_those() {
    let (dir, mut s) = workspace();
    let a = page(&mut s, "Aye", "one\n");
    page(&mut s, "Bee", "one\n");
    assert_eq!(search(&mut s, json!({ "text": "one" })).len(), 2);
    for slug in ["aye", "bee"] {
        let file = file_of(&dir, slug);
        std::fs::write(&file, std::fs::read_to_string(&file).unwrap().replace("one", "two")).unwrap();
    }
    let path = format!("pages/{}", file_of(&dir, "aye").file_name().unwrap().to_string_lossy());
    assert_eq!(run(&mut s, "workspace.rescan", json!({ "paths": [path] }))["changed"], json!([a]));
    assert_eq!(items(&search(&mut s, json!({ "text": "two" }))), [a.as_str()]);
    for bad in ["../x.md", "/etc/passwd", "workspace.json"] {
        let e = s.run("workspace.rescan", &json!({ "paths": [bad] }), &Actor::app()).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidParams, "{bad}");
    }
}

#[test]
fn at_l1_10_c_accents_and_case_do_not_matter() {
    let (_dir, mut s) = workspace();
    let id = page(&mut s, "Résumé", "Crème BRÛLÉE\n");
    for text in ["resume", "RÉSUMÉ", "creme brulee"] {
        assert_eq!(items(&search(&mut s, json!({ "text": text }))), [id.as_str()], "{text}");
    }
}

#[test]
fn at_l1_20_a_etang_is_found_with_or_without_its_accent() {
    let (_dir, mut s) = workspace();
    let id = page(&mut s, "Lieux", "Un « étang » calme.\n");
    for text in ["ETANG", "etang"] {
        assert_eq!(items(&search(&mut s, json!({ "text": text }))), [id.as_str()], "{text}");
    }
}

#[test]
fn an_empty_text_is_invalid_params() {
    let (_dir, mut s) = workspace();
    for text in ["", "   ", "\n\t"] {
        let e = s.run("search.query", &json!({ "text": text }), &Actor::app()).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidParams, "{text:?}");
        assert_eq!(e.details["field"], "text");
    }
}

#[test]
fn one_s_own_changes_are_searchable_at_once_and_undo_takes_them_back() {
    let (_dir, mut s) = workspace();
    let id = page(&mut s, "First", "body\n");
    assert!(search(&mut s, json!({ "text": "renamed" })).is_empty());
    run(&mut s, "page.rename", json!({ "page": id, "title": "Renamed" }));
    assert_eq!(search(&mut s, json!({ "text": "renamed" })).len(), 1);
    run(&mut s, "edit.undo", json!({}));
    assert!(search(&mut s, json!({ "text": "renamed" })).is_empty());
    let other = page(&mut s, "Second", "freshly written\n");
    assert_eq!(items(&search(&mut s, json!({ "text": "freshly" }))), [other.as_str()]);
}

#[test]
fn trashed_pages_and_their_children_show_only_when_asked_for() {
    let (_dir, mut s) = workspace();
    let parent = page(&mut s, "Orchard", "");
    let child = run(&mut s, "page.create", json!({ "title": "Orchard child", "parent": parent }))["page"].as_str().unwrap().to_string();
    let found = search(&mut s, json!({ "text": "child" }));
    assert_eq!(found[0]["breadcrumb"], "Orchard");
    run(&mut s, "page.trash", json!({ "page": parent }));
    assert!(search(&mut s, json!({ "text": "orchard" })).is_empty());
    let all = search(&mut s, json!({ "text": "orchard", "includeTrashed": true }));
    assert_eq!(items(&all), [parent.as_str(), child.as_str()]);
}

#[test]
fn scope_limit_and_database_are_honoured_or_refused() {
    let (_dir, mut s) = workspace();
    let title = page(&mut s, "Maple", "");
    page(&mut s, "Other", "maple\n");
    assert_eq!(items(&search(&mut s, json!({ "text": "maple", "scope": "titles" }))), [title.as_str()]);
    assert_eq!(search(&mut s, json!({ "text": "maple", "limit": 1 })).len(), 1);
    for bad in [json!({ "text": "a", "limit": 0 }), json!({ "text": "a", "limit": 201 }), json!({ "text": "a", "scope": "bodies" })] {
        assert_eq!(s.run("search.query", &bad, &Actor::app()).unwrap_err().code, ErrorCode::InvalidParams);
    }
    let e = s.run("search.query", &json!({ "text": "a", "database": title }), &Actor::app()).unwrap_err();
    assert_eq!(e.code, ErrorCode::Unsupported);
}

#[test]
fn a_search_inside_a_batch_sees_what_the_batch_staged() {
    let (_dir, mut s) = workspace();
    page(&mut s, "Seed", "");
    let calls = vec![("page.create".to_string(), json!({ "title": "Staged" })), ("search.query".to_string(), json!({ "text": "staged" }))];
    let results = s.batch(&calls, &Actor::app()).unwrap();
    assert_eq!(results[1]["results"].as_array().unwrap().len(), 1);
}

#[test]
fn without_a_workspace_search_and_rescan_are_disabled() {
    let mut s = Session::new(Registry::builtin());
    for (id, params) in [("search.query", json!({ "text": "a" })), ("workspace.rescan", json!({}))] {
        assert_eq!(s.run(id, &params, &Actor::app()).unwrap_err().code, ErrorCode::Disabled, "{id}");
    }
}
