//! Acceptance tests of US-L1-13, engine half: conflicted files are listed and never damaged,
//! external changes are reloaded, and the change feed records both. Real files on disk; the
//! conflicted ones are written as `git merge` writes them.

use std::collections::BTreeMap;
use std::path::PathBuf;

use notecraft_engine::{Actor, ChangeKind, CmdError, ErrorCode, Registry, Session};
use serde_json::{Value, json};

use crate::support::*;

const A: &str = "01JDX3Q5A0F9V8MPQRAAAAAAA1";
const B: &str = "01JDX3Q5A0F9V8MPQRBBBBBBB1";
const C: &str = "01JDX3Q5A0F9V8MPQRCCCCCCC1";
const K: &str = "01JDX3Q5A0F9V8MPQRKKKKKKK1";

const A_PATH: &str = "pages/alpha-aaaaaaa1.md";
const B_PATH: &str = "pages/beta-bbbbbbb1.md";
const C_PATH: &str = "pages/clash-ccccccc1.md";
const K_PATH: &str = "pages/clash-ccccccc1/kid-kkkkkkk1.md";

fn page(id: &str, title: &str, order: &str, body: &str) -> String {
    format!("---\nid: {id}\ntitle: {title}\norder: {order}\ncreated: 2026-11-25T10:14:03Z\n---\n\n{body}")
}

/// A body merge conflict, as `git merge` writes it.
fn conflicted() -> String {
    page(C, "Clash", "a2", "## Notes\n\n<<<<<<< HEAD\nour line\n=======\ntheir line\n>>>>>>> origin/main\n\nafter\n")
}

struct W {
    _dir: TempDir,
    project: PathBuf,
    ws: PathBuf,
    s: Session,
}

impl W {
    /// A workspace holding `files`, opened after they were written.
    fn new(files: &[(&str, &str)]) -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Session::new(registry());
        s.run("workspace.create", &path_param(&project), &Actor::app()).unwrap();
        let ws = project.join("notecraft");
        let mut w = W { _dir: dir, project, ws, s };
        for (path, text) in files {
            w.put(path, text);
        }
        w.reopen();
        w
    }

    /// Two plain pages, a conflicted one and a child of it.
    fn standard() -> W {
        W::new(&[
            (A_PATH, &page(A, "Alpha", "a0", "alpha text\n\n- [ ] item\n")),
            (B_PATH, &page(B, "Beta", "a1", "beta text\n")),
            (C_PATH, &conflicted()),
            (K_PATH, &page(K, "Kid", "a0", "kid text\n")),
        ])
    }

    fn reopen(&mut self) -> Value {
        let params = path_param(&self.project);
        self.s.run("workspace.open", &params, &Actor::app()).unwrap()
    }

    fn run(&mut self, id: &str, params: Value) -> Result<Value, CmdError> {
        self.s.run(id, &params, &Actor::app())
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.run(id, params).unwrap_or_else(|e| panic!("{id} failed: {e}"))
    }

    fn err(&mut self, id: &str, params: Value) -> CmdError {
        self.run(id, params).expect_err(id)
    }

    fn put(&self, path: &str, text: &str) {
        let p = self.ws.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn text(&self, path: &str) -> String {
        std::fs::read_to_string(self.ws.join(path)).unwrap()
    }

    /// Every file under `pages/`, by its exact name.
    fn files(&self) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        let mut stack = vec![self.ws.join("pages")];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.insert(p.strip_prefix(&self.ws).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(&p).unwrap());
                }
            }
        }
        out
    }

    fn conflicts(&mut self) -> Vec<(String, String, String)> {
        let found = self.ok("conflict.list", json!({}));
        let s = |c: &Value, k: &str| c[k].as_str().unwrap().to_string();
        found["conflicts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                assert_eq!(c["kind"], json!("page"), "{c}");
                (s(c, "item"), s(c, "path"), s(c, "reason"))
            })
            .collect()
    }

    fn rev(&mut self, id: &str) -> String {
        self.ok("page.get", json!({ "page": id, "format": "source" }))["rev"].as_str().unwrap().to_string()
    }
}

fn entry(item: &str, path: &str, reason: &str) -> (String, String, String) {
    (item.to_string(), path.to_string(), reason.to_string())
}

// ---- AT-L1-13-a ----

#[test]
fn at_l1_13_a_a_page_changed_on_disk_is_reloaded_and_its_undo_steps_are_dropped_with_a_notice() {
    let mut w = W::new(&[(A_PATH, &page(A, "Alpha", "a0", "alpha text\n")), (B_PATH, &page(B, "Beta", "a1", "beta text\n"))]);
    w.ok("page.rename", json!({ "page": B, "title": "Beta two" }));
    w.ok("page.rename", json!({ "page": A, "title": "Alpha two" }));
    let outside = page(A, "Alpha outside", "a0", "written by an editor\n");
    w.put(A_PATH, &outside);
    let found = w.ok("workspace.rescan", json!({}));
    assert_eq!(found["changed"], json!([A_PATH]));
    let notices = found["notices"].as_array().unwrap();
    let told = notices.iter().find(|n| n["code"] == json!("undo_history_cleared")).unwrap_or_else(|| panic!("{found}"));
    assert_eq!(told["path"], json!(A_PATH));
    assert!(told["message"].as_str().unwrap().contains("Alpha outside"), "{told}");
    assert!(w.ok("page.get", json!({ "page": A }))["markdown"].as_str().unwrap().contains("written by an editor"));
    // The step on the other page is still there; the one on the reloaded page is gone.
    w.ok("edit.undo", json!({}));
    assert!(w.text(B_PATH).contains("title: Beta\n"));
    assert_eq!(w.text(A_PATH), outside);
    assert_eq!(w.err("edit.undo", json!({})).code, ErrorCode::Disabled);
    // Nothing more to say when nothing changed.
    assert!(w.ok("workspace.rescan", json!({})).get("notices").is_none());
}

// ---- AT-L1-13-b ----

#[test]
fn at_l1_13_b_a_page_with_markers_is_listed_at_open_and_read_only() {
    let mut w = W::standard();
    let before = w.files();
    let opened = w.reopen();
    assert_eq!(opened["conflicts"], json!([C_PATH]));
    assert_eq!(w.conflicts(), vec![entry(C, C_PATH, "markers")]);
    let e = w.err("page.get", json!({ "page": C }));
    assert_eq!(e.code, ErrorCode::Conflict);
    let side = |k: &str| e.details[k].as_str().unwrap().to_string();
    assert!(side("ours").contains("our line") && !side("ours").contains("their line"), "{}", side("ours"));
    assert!(side("theirs").contains("their line") && !side("theirs").contains("our line"), "{}", side("theirs"));
    assert!(side("theirs").contains("after") && !side("theirs").contains(">>>>>>>"));
    // It stays in the tree with its title, and so does its child.
    let tree = w.ok("page.list", json!({ "depth": 3 }));
    assert!(tree.to_string().contains("Clash") && tree.to_string().contains("Kid"), "{tree}");
    assert_eq!(w.files(), before);
}

/// Parameters that would make each mutating command write the conflicted page or a file with it.
/// A command that is not listed here fails the sweep, so a new one has to be added.
fn attacks(command: &str, rev: &str) -> Vec<Value> {
    let page = json!({ "page": C });
    let block = |extra: Value| {
        let mut p = json!({ "page": C, "block": "01JDX3Q5A0F9V8MPQRZZZZZZZ1" });
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    match command {
        "block.delete" | "block.indent" | "block.outdent" => vec![block(json!({}))],
        "block.insert" => vec![json!({ "page": C, "type": "paragraph", "markdown": "x" })],
        "block.setChecked" => vec![block(json!({ "checked": true }))],
        "block.setText" => vec![block(json!({ "markdown": "x" }))],
        "block.turnInto" => vec![block(json!({ "type": "paragraph" }))],
        "page.create" => vec![],
        "page.delete" => vec![page.clone(), json!({ "page": C, "path": C_PATH })],
        "page.duplicate" => vec![page.clone(), json!({ "page": C, "withChildren": true })],
        "page.emptyTrash" => vec![],
        "page.move" => vec![json!({ "page": C, "parent": A }), json!({ "page": C, "before": B }), json!({ "page": K, "parent": C, "after": A })],
        "page.rename" => vec![json!({ "page": C, "title": "x" })],
        "page.renameFile" => vec![page.clone()],
        "page.restore" => vec![page.clone()],
        "page.setIcon" => vec![json!({ "page": C, "icon": "🎬" })],
        "page.setMarkdown" => vec![json!({ "page": C, "text": "x", "expectedRev": "0000000000" })],
        "page.trash" => vec![page.clone()],
        "section.replace" => vec![json!({ "page": C, "heading": "Notes", "markdown": "x", "expectedRev": rev })],
        // They act on the selection, which no command can put in a conflicted page.
        "text.delete" => vec![json!({ "direction": "backward" })],
        "text.insert" => vec![json!({ "text": "x" })],
        "text.splitBlock" => vec![],
        "edit.undo" | "edit.redo" => vec![],
        other => panic!("{other} writes the workspace: add it to the conflict sweep"),
    }
}

#[test]
fn at_l1_13_b_no_mutating_command_changes_a_conflicted_page() {
    let mut w = W::standard();
    let before = w.files();
    let rev = w.rev(C);
    let commands: Vec<&str> = Registry::builtin().list().iter().filter(|c| c.mutates).map(|c| c.id).collect();
    assert!(commands.len() > 15, "{commands:?}");
    for command in commands {
        for params in attacks(command, &rev) {
            let e = w.run(command, params.clone()).expect_err(&format!("{command} {params}"));
            assert_eq!(w.files(), before, "{command} {params}: {e}");
        }
    }
    // Where the command names the conflicted page itself, the answer says why.
    for command in ["page.rename", "page.trash", "page.setIcon", "page.renameFile", "page.duplicate", "block.insert", "section.replace"] {
        let params = attacks(command, &rev).remove(0);
        assert_eq!(w.err(command, params).code, ErrorCode::Conflict, "{command}");
    }
}

#[test]
fn a_command_added_later_cannot_write_a_conflicted_file_either() {
    let mut w = W::standard();
    let before = w.files();
    let e = w.err("test.writeFiles", json!({ "files": [{ "path": A_PATH, "content": "new" }, { "path": C_PATH, "content": "gone" }] }));
    assert_eq!(e.code, ErrorCode::Conflict, "{e}");
    assert_eq!(w.files(), before);
}

#[test]
fn a_move_or_a_delete_that_would_carry_a_conflicted_child_along_changes_nothing() {
    let child = "pages/beta-bbbbbbb1/clash-ccccccc1.md";
    let mut w = W::new(&[(A_PATH, &page(A, "Alpha", "a0", "a\n")), (B_PATH, &page(B, "Beta", "a1", "b\n")), (child, &conflicted())]);
    let before = w.files();
    assert_eq!(w.err("page.move", json!({ "page": B, "parent": A })).code, ErrorCode::Conflict);
    assert_eq!(w.files(), before);
    w.ok("page.trash", json!({ "page": B }));
    let trashed = w.files();
    assert_eq!(w.err("page.delete", json!({ "page": B })).code, ErrorCode::Conflict);
    assert_eq!(w.err("page.emptyTrash", json!({})).code, ErrorCode::Conflict);
    assert_eq!(w.files(), trashed);
}

// ---- AT-L1-13-c (engine) ----

#[test]
fn at_l1_13_c_set_markdown_writes_a_conflicted_page_until_no_marker_is_left() {
    let mut w = W::standard();
    let original = w.text(C_PATH);
    let still = original.replace("our line", "our line, kept");
    let rev = w.rev(C);
    let r = w.ok("page.setMarkdown", json!({ "page": C, "text": still, "expectedRev": rev }));
    assert_eq!((&r["conflicted"], &r["page"]), (&json!(true), &json!(C)));
    assert_eq!(w.text(C_PATH), still);
    assert_eq!(w.err("page.rename", json!({ "page": C, "title": "x" })).code, ErrorCode::Conflict);
    // Once the markers are gone the text must parse and keep the id.
    let resolved = page(C, "Clash", "a2", "## Notes\n\nour line, kept\ntheir line\n\nafter\n");
    let rev = r["rev"].as_str().unwrap().to_string();
    let other_id = resolved.replace(C, B);
    for bad in [other_id, "no front matter\n".to_string(), resolved.replace("title: Clash", "title: Clash\nstray line")] {
        let e = w.err("page.setMarkdown", json!({ "page": C, "text": bad, "expectedRev": rev }));
        assert_eq!(e.code, ErrorCode::InvalidParams, "{bad}: {e}");
        assert_eq!(w.text(C_PATH), still);
    }
    let r = w.ok("page.setMarkdown", json!({ "page": C, "text": resolved, "expectedRev": rev }));
    assert_eq!(r["conflicted"], json!(false));
    assert_eq!(w.text(C_PATH), resolved);
    assert!(w.conflicts().is_empty());
    w.ok("page.rename", json!({ "page": C, "title": "Clear" }));
    // Undo gives the conflicted file back, byte for byte.
    w.ok("edit.undo", json!({}));
    w.ok("edit.undo", json!({}));
    assert_eq!(w.text(C_PATH), still);
}

#[test]
fn at_l1_13_c_a_conflict_in_the_front_matter_keeps_the_id_outside_it_and_accepts_one_of_two_on_it() {
    let titles = format!("---\nid: {C}\n<<<<<<< HEAD\ntitle: Ours\n=======\ntitle: Theirs\n>>>>>>> other\norder: a0\n---\nbody\n");
    let mut w = W::new(&[(C_PATH, &titles)]);
    assert_eq!(w.conflicts(), vec![entry(C, C_PATH, "markers")]);
    assert!(w.ok("page.list", json!({})).to_string().contains("Ours"));

    let ids = format!("---\n<<<<<<< HEAD\nid: {A}\n=======\nid: {B}\n>>>>>>> other\ntitle: Two ids\n---\nbody\n");
    let mut w = W::new(&[(C_PATH, &ids)]);
    let found = w.conflicts();
    assert_eq!(found.len(), 1);
    let id = found[0].0.clone();
    assert!(id != A && id != B, "neither side is picked while both stand: {id}");
    let rev = w.rev(&id);
    let fixed = |x: &str| format!("---\nid: {x}\ntitle: Two ids\n---\nbody\n");
    let e = w.err("page.setMarkdown", json!({ "page": id, "text": fixed(C), "expectedRev": rev }));
    assert_eq!(e.code, ErrorCode::InvalidParams, "{e}");
    assert_eq!(w.text(C_PATH), ids);
    let r = w.ok("page.setMarkdown", json!({ "page": id, "text": fixed(B), "expectedRev": rev }));
    assert_eq!((&r["page"], &r["conflicted"]), (&json!(B), &json!(false)));
    assert_eq!(w.text(C_PATH), fixed(B));
}

// ---- AT-L1-13-d and -e ----

const HOME: &str = "pages/alpha-aaaaaaa1/moved-ccccccc1.md";
const AWAY: &str = "pages/beta-bbbbbbb1/moved-ccccccc1.md";

/// The same page moved under Alpha on one machine and under Beta on the other, then merged.
fn moved_twice() -> W {
    W::new(&[
        (A_PATH, &page(A, "Alpha", "a0", "a\n")),
        (B_PATH, &page(B, "Beta", "a1", "b\n")),
        (HOME, &page(C, "Moved", "a0", "ours\n")),
        (AWAY, &page(C, "Moved", "a0", "theirs\n")),
    ])
}

#[test]
fn at_l1_13_d_two_files_with_one_id_are_both_read_only_and_nothing_is_written() {
    let mut w = moved_twice();
    let before = w.files();
    assert_eq!(w.reopen()["conflicts"], json!([HOME, AWAY]));
    assert_eq!(w.files(), before, "opening writes nothing");
    let e = w.err("page.get", json!({ "page": C }));
    assert_eq!((e.code, &e.details["reason"]), (ErrorCode::Conflict, &json!("duplicate_id")));
    assert_eq!(e.details["paths"], json!([HOME, AWAY]));
    let copies = e.details["copies"].as_array().unwrap();
    assert!(copies[0]["markdown"].as_str().unwrap().contains("ours") && copies[1]["markdown"].as_str().unwrap().contains("theirs"));
    for (command, params) in [
        ("page.rename", json!({ "page": C, "title": "x" })),
        ("page.setIcon", json!({ "page": C, "icon": null })),
        ("page.trash", json!({ "page": C })),
        ("page.delete", json!({ "page": C })),
        ("page.setMarkdown", json!({ "page": C, "text": "x", "expectedRev": "0000000000" })),
        ("page.move", json!({ "page": C, "parent": null })),
        ("page.duplicate", json!({ "page": C })),
        ("page.duplicate", json!({ "page": A, "withChildren": true })),
        ("test.writeFiles", json!({ "files": [{ "path": HOME, "content": "x" }] })),
    ] {
        let e = w.err(command, params);
        assert_eq!(e.code, ErrorCode::Conflict, "{command}: {e}");
        assert_eq!(w.files(), before, "{command}");
    }
}

#[test]
fn at_l1_13_e_two_moves_of_one_page_are_one_conflict_that_deleting_a_copy_clears() {
    let mut w = moved_twice();
    assert_eq!(w.conflicts(), vec![entry(C, HOME, "duplicate_id"), entry(C, AWAY, "duplicate_id")]);
    let kept = w.text(HOME);
    let gone = w.text(AWAY);
    w.ok("page.delete", json!({ "page": C, "path": AWAY }));
    assert_eq!(w.files().keys().cloned().collect::<Vec<_>>(), vec![A_PATH, HOME, B_PATH]);
    assert!(w.conflicts().is_empty());
    assert_eq!(w.text(HOME), kept);
    w.ok("page.rename", json!({ "page": C, "title": "One again" }));
    w.ok("edit.undo", json!({}));
    w.ok("edit.undo", json!({}));
    assert_eq!(w.text(AWAY), gone);
    assert_eq!(w.conflicts().len(), 2);
    // By hand, then a rescan.
    std::fs::remove_file(w.ws.join(AWAY)).unwrap();
    assert_eq!(w.ok("workspace.rescan", json!({}))["conflicts"], json!([]));
    assert!(w.conflicts().is_empty());
}

#[test]
fn at_l1_13_e_a_path_only_deletes_a_copy_and_leaves_what_lies_below_it() {
    let below = "pages/beta-bbbbbbb1/moved-ccccccc1/kid-kkkkkkk1.md";
    let mut w = moved_twice();
    w.put(below, &page(K, "Kid", "a0", "kid\n"));
    w.ok("page.delete", json!({ "page": C, "path": AWAY }));
    assert!(w.files().contains_key(below) && !w.files().contains_key(AWAY));
}

#[test]
fn a_step_on_a_page_that_has_since_got_a_copy_is_not_undone() {
    let mut w = W::new(&[(A_PATH, &page(A, "Alpha", "a0", "a\n"))]);
    w.ok("page.rename", json!({ "page": A, "title": "Two" }));
    w.put("pages/copy-aaaaaaa1.md", &w.text(A_PATH));
    let before = w.files();
    assert_eq!(w.err("edit.undo", json!({})).code, ErrorCode::Conflict);
    assert_eq!(w.files(), before);
}

// ---- AT-L1-13-f ----

#[test]
fn at_l1_13_f_the_change_feed_holds_one_record_for_a_command_and_one_for_an_editor() {
    let mut w = W::new(&[(A_PATH, &page(A, "Alpha", "a0", "a\n")), (B_PATH, &page(B, "Beta", "a1", "b\n"))]);
    assert!(w.s.changes().is_empty(), "opening changes nothing");
    let a_before = w.rev(A);
    let b_before = w.rev(B);
    let cli = Actor::cli(Some("robot"));
    w.s.run("page.rename", &json!({ "page": A, "title": "Two" }), &cli).unwrap();
    w.put(B_PATH, &page(B, "Beta", "a1", "edited outside\n"));
    w.ok("workspace.rescan", json!({}));
    w.ok("workspace.rescan", json!({}));
    let feed = w.s.changes();
    assert_eq!(feed.len(), 2, "{feed:?}");
    let (a, b) = (&feed[0], &feed[1]);
    assert_eq!((a.item.to_string().as_str(), a.change, a.path.as_str(), a.actor.as_ref()), (A, ChangeKind::Changed, A_PATH, Some(&cli)));
    assert_eq!((a.rev_before.clone(), a.rev_after.clone()), (Some(a_before), Some(w.rev(A))));
    assert_eq!((b.item.to_string().as_str(), b.change, b.path.as_str(), b.actor.as_ref()), (B, ChangeKind::Changed, B_PATH, None));
    assert_eq!((b.rev_before.clone(), b.rev_after.clone()), (Some(b_before), Some(w.rev(B))));
}

#[test]
fn the_change_feed_names_what_happened_and_stays_bounded() {
    let mut w = W::new(&[(A_PATH, &page(A, "Alpha", "a0", "a\n")), (B_PATH, &page(B, "Beta", "a1", "b\n"))]);
    let last = |w: &W| {
        let r = w.s.changes().pop().unwrap();
        (r.item.to_string(), r.change, r.actor.is_none())
    };
    w.ok("page.trash", json!({ "page": A }));
    assert_eq!(last(&w), (A.to_string(), ChangeKind::Trashed, false));
    w.ok("page.restore", json!({ "page": A }));
    assert_eq!(last(&w), (A.to_string(), ChangeKind::Restored, false));
    w.ok("page.move", json!({ "page": B, "parent": A }));
    let moved: Vec<_> = w.s.changes().into_iter().filter(|r| r.change == ChangeKind::Moved).collect();
    assert_eq!(moved.len(), 1);
    w.ok("edit.undo", json!({}));
    assert_eq!(last(&w), (B.to_string(), ChangeKind::Moved, false));
    w.put(A_PATH, &conflicted().replace(C, A));
    w.ok("workspace.rescan", json!({}));
    assert_eq!(last(&w), (A.to_string(), ChangeKind::Conflicted, true));
    std::fs::remove_file(w.ws.join(A_PATH)).unwrap();
    w.put(C_PATH, &page(C, "New", "a9", "n\n"));
    w.ok("workspace.rescan", json!({}));
    let feed = w.s.changes();
    let tail: Vec<_> = feed.iter().rev().take(2).map(|r| (r.item.to_string(), r.change)).collect();
    assert!(tail.contains(&(A.to_string(), ChangeKind::Deleted)) && tail.contains(&(C.to_string(), ChangeKind::Created)), "{tail:?}");
    for i in 0..1_100 {
        w.ok("page.rename", json!({ "page": C, "title": format!("t{i}") }));
    }
    assert!(w.s.changes().len() <= 1_000);
}

#[test]
fn a_command_that_runs_into_an_external_change_records_it_first() {
    let mut w = W::new(&[(A_PATH, &page(A, "Alpha", "a0", "a\n"))]);
    w.put(A_PATH, &page(A, "Alpha", "a0", "edited outside\n"));
    w.ok("page.rename", json!({ "page": A, "title": "Two" }));
    let feed = w.s.changes();
    assert_eq!(feed.iter().map(|r| r.actor.is_none()).collect::<Vec<_>>(), [true, false], "{feed:?}");
    assert_eq!(feed[0].rev_after, feed[1].rev_before);
}

// ---- Hostile ----

#[test]
fn odd_markers_never_crash_and_never_lose_a_file() {
    let body = |b: &str| page(C, "Odd", "a0", b);
    let cases = [
        ("nested", body("<<<<<<< a\n<<<<<<< b\nx\n=======\ny\n>>>>>>> b\n=======\nz\n>>>>>>> a\n"), true),
        ("crlf", conflicted().replace('\n', "\r\n"), true),
        ("fence", body("```\n<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n```\n"), true),
        ("diff3", body("<<<<<<< a\nx\n||||||| base\nw\n=======\ny\n>>>>>>> b\n"), true),
        ("unclosed", body("<<<<<<< a\nx\n=======\ny\n"), false),
        ("setext", body("Title\n=======\n"), false),
        ("no separator", body("<<<<<<< a\nx\n>>>>>>> b\n"), false),
        ("only markers", "<<<<<<<\n=======\n>>>>>>>".to_string(), true),
        ("open fence", "---\n<<<<<<< a\nid: x\n=======\n".to_string(), false),
    ];
    for (name, text, marked) in cases {
        let mut w = W::new(&[(C_PATH, &text)]);
        assert_eq!(!w.conflicts().is_empty(), marked, "{name}");
        let tree = w.ok("page.list", json!({}));
        let id = tree["items"][0]["id"].as_str().unwrap().to_string();
        let got = w.run("page.get", json!({ "page": id }));
        assert_eq!(got.is_err_and(|e| e.code == ErrorCode::Conflict), marked, "{name}");
        if marked {
            let _ = w.run("page.rename", json!({ "page": id, "title": "x" }));
            assert_eq!(w.text(C_PATH), text, "{name}");
        }
    }
}

#[test]
fn ten_thousand_files_with_one_id_are_listed_in_one_pass() {
    let mut w = W::new(&[]);
    std::fs::create_dir_all(w.ws.join("pages")).unwrap();
    let text = page(A, "Same", "a0", "x\n");
    for i in 0..10_000 {
        std::fs::write(w.ws.join(format!("pages/p{i}.md")), &text).unwrap();
    }
    assert_eq!(w.reopen()["conflicts"].as_array().unwrap().len(), 10_000);
    assert_eq!(w.conflicts().len(), 10_000);
    assert_eq!(w.ok("workspace.rescan", json!({}))["conflicts"].as_array().unwrap().len(), 10_000);
    let e = w.err("page.get", json!({ "page": A }));
    assert!(e.details["paths"].as_array().unwrap().len() <= 20 && e.details["copies"].as_array().unwrap().len() <= 2);
}
