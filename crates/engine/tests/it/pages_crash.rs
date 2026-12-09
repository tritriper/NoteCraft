//! US-L1-01 carry-over (G2-14): AT-L0-10-a with the real commands. A crash at every mutating step
//! of `page.delete` and `page.emptyTrash`; after reopening the tree is the state before or the
//! state after, never between, and nothing is left behind.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::crash::*;
use crate::support::*;

/// A workspace with a trashed page holding two children (and a grandchild) and a live page.
/// Returns the fixture and the id of the trashed page.
fn base() -> (Fixture, String) {
    let dir = TempDir::new();
    let project = dir.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let mut s = bare_session();
    let made = s.run("workspace.create", &path_param(&project), &notecraft_engine::Actor::app()).unwrap();
    let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
    let mut create = |p: Value| s.run("page.create", &p, &notecraft_engine::Actor::app()).unwrap()["page"].as_str().unwrap().to_string();
    create(json!({ "title": "Live" }));
    let doomed = create(json!({ "title": "Doomed" }));
    let kid = create(json!({ "title": "Kid", "parent": doomed }));
    create(json!({ "title": "Kid two", "parent": doomed }));
    create(json!({ "title": "Grandchild", "parent": kid }));
    s.run("page.trash", &json!({ "page": doomed }), &notecraft_engine::Actor::app()).unwrap();
    drop(s);
    (Fixture { dir, project, ws }, doomed)
}

fn run_with_crash(base: &Fixture, id: &str, params: &Value, k: usize) -> (Fixture, Vec<(Op, String)>) {
    let fx = clone_fixture(base);
    let (mut s, ctl) = crash_session(&fx, k);
    let _ = s.run(id, params, &notecraft_engine::Actor::app());
    let log = ctl.ops();
    (fx, log)
}

fn crash_at_every_step(id: &str, params: &Value, base: &Fixture) {
    let before = content(&base.ws);
    let (done, log) = run_with_crash(base, id, params, usize::MAX);
    let after = content(&done.ws);
    assert_ne!(before, after, "{id} changes the tree");
    let h = journal_position(&log, Op::Write, 0).expect("a multi-file delete is journaled");
    for k in 0..=mutating(&log).len() {
        let (fx, _) = run_with_crash(base, id, params, k);
        let (_s, opened) = reopen(&fx);
        assert_eq!(opened["readOnly"], json!(false), "{id} k={k}");
        let state = content(&fx.ws);
        if k < h {
            assert_eq!(state, before, "{id} k={k}: a crash before the commit point gives the state before");
        } else {
            assert_eq!(state, after, "{id} k={k}: a crash at or after the commit point rolls forward");
        }
        assert!(journal_files(&fx.ws).is_empty(), "{id} k={k}: journals remain");
        assert!(leftovers(&fx.ws).is_empty(), "{id} k={k}: leftovers {:?}", leftovers(&fx.ws));
    }
}

// AT-L0-10-a (carry-over to US-L1-01)
#[test]
fn at_l0_10_a_crash_at_every_step_of_page_delete_reopens_before_or_after() {
    let (b, doomed) = base();
    crash_at_every_step("page.delete", &json!({ "page": doomed }), &b);
}

// AT-L0-10-a (carry-over to US-L1-01)
#[test]
fn at_l0_10_a_crash_at_every_step_of_page_empty_trash_reopens_before_or_after() {
    let (b, _) = base();
    crash_at_every_step("page.emptyTrash", &json!({}), &b);
}

fn page_file(tail: &str, title: &str, order: Option<&str>, body: &str) -> String {
    let order = order.map(|o| format!("order: {o}\n")).unwrap_or_default();
    format!("---\nid: 01JDX3Q5A0Z9V8K3F9{tail}\ntitle: {title}\n{order}created: 2026-11-25T10:14:03Z\n---\n\n{body}")
}

/// A workspace where moving `A` under `B` rewrites a link in `X`, a link in `A`'s child, and the
/// order keys of two siblings in `B` that share one key.
fn move_base() -> Fixture {
    let dir = TempDir::new();
    let project = dir.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let mut s = bare_session();
    let made = s.run("workspace.create", &path_param(&project), &notecraft_engine::Actor::app()).unwrap();
    let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
    drop(s);
    let put = |rel: &str, text: String| {
        let p = ws.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    put("pages/a-aaaaaaa1.md", page_file("AAAAAAA1", "A", Some("a"), "Up to [C](c-ccccccc1.md).\n"));
    put("pages/a-aaaaaaa1/kid-kkkkkkk1.md", page_file("KKKKKKK1", "K", Some("a"), "Up to [A](../a-aaaaaaa1.md).\n"));
    put("pages/b-bbbbbbb1.md", page_file("BBBBBBB1", "B", Some("b"), ""));
    put("pages/c-ccccccc1.md", page_file("CCCCCCC1", "C", Some("c"), ""));
    put("pages/x-xxxxxxx1.md", page_file("XXXXXXX1", "X", Some("d"), "See [A](a-aaaaaaa1.md).\n"));
    put("pages/b-bbbbbbb1/s1-sssssss1.md", page_file("SSSSSSS1", "S1", Some("m"), ""));
    put("pages/b-bbbbbbb1/s2-sssssss2.md", page_file("SSSSSSS2", "S2", Some("m"), ""));
    Fixture { dir, project, ws }
}

// AT-L0-10-a (carry-over to US-L1-02, review R9)
#[test]
fn at_l0_10_a_crash_at_every_step_of_page_move_reopens_before_or_after() {
    let b = move_base();
    let a = "01JDX3Q5A0Z9V8K3F9AAAAAAA1";
    let bb = "01JDX3Q5A0Z9V8K3F9BBBBBBB1";
    let s1 = "01JDX3Q5A0Z9V8K3F9SSSSSSS1";
    // Between the two equal keys: both neighbours are rewritten.
    crash_at_every_step("page.move", &json!({ "page": a, "parent": bb, "after": s1 }), &b);
}
