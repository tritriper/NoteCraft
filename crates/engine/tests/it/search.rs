//! Acceptance tests of US-L1-10 and US-L1-20: `search.query` and its index.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use notecraft_engine::{Actor, DirEntry, ErrorCode, FileError, Files, IndexStatus, Registry, Session};
use serde_json::{Value, json};

use crate::support::{DirFiles, TempDir};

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

/// AT-L1-10-b, through the hook for known paths, `Session::mark_search_stale`.
#[test]
fn at_l1_10_b_a_file_changed_outside_is_found_as_it_is_after_the_reload() {
    let (dir, mut s) = workspace();
    let id = page(&mut s, "Diary", "about herons\n");
    page(&mut s, "Gone", "about crows\n");
    assert_eq!(items(&search(&mut s, json!({ "text": "herons" }))), [id.as_str()]);
    let (file, gone) = (file_of(&dir, "diary"), file_of(&dir, "gone"));
    let relative = |p: &std::path::Path| format!("pages/{}", p.file_name().unwrap().to_string_lossy());
    let changed = std::fs::read_to_string(&file).unwrap().replace("herons", "kingfishers");
    std::fs::write(&file, changed).unwrap();
    std::fs::remove_file(&gone).unwrap();
    std::fs::write(file.with_file_name("by-hand.md"), "about swifts\n").unwrap();

    let paths = [relative(&file), relative(&gone), "pages/by-hand.md".to_owned(), "../outside.md".to_owned()];
    s.mark_search_stale(&paths.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(items(&search(&mut s, json!({ "text": "kingfishers" }))), [id.as_str()]);
    assert_eq!(search(&mut s, json!({ "text": "swifts" })).len(), 1);
    assert!(search(&mut s, json!({ "text": "herons" })).is_empty());
    assert!(search(&mut s, json!({ "text": "crows" })).is_empty());
}

/// AT-L1-10-b, through the command: whether or not a search built the index before the change.
#[test]
fn at_l1_10_b_a_rescan_brings_outside_changes_into_the_search() {
    for searched_before in [true, false] {
        let (dir, mut s) = workspace();
        let id = page(&mut s, "Diary", "about herons\n");
        page(&mut s, "Gone", "about crows\n");
        if searched_before {
            assert_eq!(items(&search(&mut s, json!({ "text": "herons" }))), [id.as_str()]);
        }
        let (file, gone) = (file_of(&dir, "diary"), file_of(&dir, "gone"));
        let changed = std::fs::read_to_string(&file).unwrap().replace("herons", "kingfishers");
        std::fs::write(&file, changed).unwrap();
        std::fs::remove_file(&gone).unwrap();
        std::fs::write(file.with_file_name("by-hand.md"), "about swifts\n").unwrap();

        s.run("workspace.rescan", &json!({}), &Actor::app()).unwrap();
        assert_eq!(items(&search(&mut s, json!({ "text": "kingfishers" }))), [id.as_str()]);
        assert_eq!(search(&mut s, json!({ "text": "swifts" })).len(), 1);
        assert!(search(&mut s, json!({ "text": "herons" })).is_empty());
        assert!(search(&mut s, json!({ "text": "crows" })).is_empty());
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
fn without_a_workspace_search_is_disabled() {
    let mut s = Session::new(Registry::builtin());
    let e = s.run("search.query", &json!({ "text": "a" }), &Actor::app()).unwrap_err();
    assert_eq!(e.code, ErrorCode::Disabled);
}

/// The port of a folder that counts the pages read whole, as the index reads them.
struct Counting(DirFiles, Arc<AtomicUsize>);

impl Files for Counting {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        self.0.read(path)
    }
    fn read_head(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, FileError> {
        if max == 10 << 20 {
            self.1.fetch_add(1, Ordering::SeqCst);
        }
        self.0.read_head(path, max)
    }
    fn list(&self, folder: &str) -> Result<Vec<DirEntry>, FileError> {
        self.0.list(folder)
    }
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), FileError> {
        self.0.write(path, bytes)
    }
    fn remove(&mut self, path: &str) -> Result<(), FileError> {
        self.0.remove(path)
    }
}

#[test]
fn a_search_after_a_staged_write_reads_again_only_what_was_written() {
    let dir = TempDir::new();
    let reads = Arc::new(AtomicUsize::new(0));
    let mut s = Session::with_files(Registry::builtin(), Box::new(Counting(DirFiles(dir.path().to_path_buf()), Arc::clone(&reads))));
    for title in ["One", "Two", "Three", "Four"] {
        page(&mut s, title, "shared\n");
    }
    assert_eq!(search(&mut s, json!({ "text": "shared" })).len(), 4);
    let before = reads.load(Ordering::SeqCst);
    let calls = vec![
        ("page.create".to_string(), json!({ "title": "Five", "markdown": "shared\n" })),
        ("search.query".to_string(), json!({ "text": "shared" })),
    ];
    let results = s.batch(&calls, &Actor::app()).unwrap();
    assert_eq!(results[1]["results"].as_array().unwrap().len(), 5);
    assert_eq!(reads.load(Ordering::SeqCst), before, "no page on disk is read again");
}

#[test]
fn a_failed_batch_leaves_nothing_of_what_it_staged_in_the_index() {
    for searched_before in [false, true] {
        let (_dir, mut s) = workspace();
        page(&mut s, "Seed", "");
        if searched_before {
            search(&mut s, json!({ "text": "seed" }));
        }
        let calls = vec![
            ("page.create".to_string(), json!({ "title": "Ghost" })),
            ("search.query".to_string(), json!({ "text": "ghost" })),
            ("search.query".to_string(), json!({ "text": " " })),
        ];
        assert!(s.batch(&calls, &Actor::app()).is_err());
        assert!(search(&mut s, json!({ "text": "ghost" })).is_empty(), "searched before: {searched_before}");
        assert_eq!(search(&mut s, json!({ "text": "seed" })).len(), 1);
    }
}

fn wait_until_indexed(s: &mut Session) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while s.index_status() == IndexStatus::Building && std::time::Instant::now() < end {
        s.poll_index();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn an_open_workspace_is_indexed_in_the_background_without_a_query() {
    let (dir, mut s) = workspace();
    page(&mut s, "Seed", "about herons\n");
    run(&mut s, "workspace.close", json!({}));
    s.index_in_background();
    assert_eq!(s.index_status(), IndexStatus::Absent, "nothing to index without a workspace");
    run(&mut s, "workspace.open", json!({ "path": dir.path().to_str().unwrap() }));
    assert_ne!(s.index_status(), IndexStatus::Absent, "opening starts the build");
    // What changes while the index is being built is in it too.
    page(&mut s, "Late", "about swifts\n");
    wait_until_indexed(&mut s);
    assert_eq!(s.index_status(), IndexStatus::Ready);
    for word in ["herons", "swifts"] {
        assert_eq!(search(&mut s, json!({ "text": word })).len(), 1, "{word}");
    }
}

#[test]
fn a_query_during_the_background_build_answers_in_full() {
    let (_dir, mut s) = workspace();
    page(&mut s, "Seed", "about herons\n");
    s.index_in_background();
    assert_eq!(search(&mut s, json!({ "text": "herons" })).len(), 1);
    assert_eq!(s.index_status(), IndexStatus::Ready);
}
