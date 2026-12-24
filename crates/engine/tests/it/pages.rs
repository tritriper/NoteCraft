//! Acceptance tests of US-L1-01: create, rename, trash, restore and delete pages. Pages are
//! Markdown files in a workspace made by `workspace.create`; every check reads the files back.

use std::collections::BTreeMap;
use std::path::PathBuf;

use notecraft_engine::{CmdError, Session};
use notecraft_model::Id;
use notecraft_store::digest;
use serde_json::{Value, json};

use crate::support::*;

/// A workspace in a temp folder and a session that created it.
struct W {
    _dir: TempDir,
    ws: PathBuf,
    s: Session,
}

impl W {
    fn new() -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Session::new(registry());
        let made = s.run("workspace.create", &path_param(&project), &notecraft_engine::Actor::app()).unwrap();
        let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
        W { _dir: dir, ws, s }
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.s.run(id, &params, &notecraft_engine::Actor::app()).unwrap_or_else(|e| panic!("{id} failed: {e}"))
    }

    fn err(&mut self, id: &str, params: Value) -> CmdError {
        self.s.run(id, &params, &notecraft_engine::Actor::app()).expect_err("the command should fail")
    }

    /// Creates a page and returns (id, path).
    fn create(&mut self, params: Value) -> (String, String) {
        let r = self.ok("page.create", params);
        (r["page"].as_str().unwrap().to_string(), r["path"].as_str().unwrap().to_string())
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.ws.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    fn exists(&self, rel: &str) -> bool {
        self.ws.join(rel).is_file()
    }

    /// Every `.md` file below `pages/`: workspace-relative path to text.
    fn pages(&self) -> BTreeMap<String, String> {
        fn walk(root: &std::path::Path, cur: &std::path::Path, out: &mut BTreeMap<String, String>) {
            let Ok(rd) = std::fs::read_dir(cur) else { return };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(root, &p, out);
                } else if p.extension().is_some_and(|x| x == "md") {
                    let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                    out.insert(rel, std::fs::read_to_string(&p).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.ws, &self.ws.join("pages"), &mut out);
        out
    }

    fn put(&mut self, files: &[(&str, &str)]) {
        write_ok(&mut self.s, files);
    }
}

/// The lines of the front matter (between the first two `---` lines), line endings removed.
fn fm(text: &str) -> Vec<String> {
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("---"), "no front matter in {text:?}");
    lines.take_while(|l| *l != "---").map(str::to_string).collect()
}

fn key(text: &str, name: &str) -> Option<String> {
    fm(text).iter().find_map(|l| l.strip_prefix(&format!("{name}: ")).map(str::to_string))
}

fn short_of(id: &str) -> String {
    id[id.len() - 8..].to_lowercase()
}

fn rev_of(text: &str) -> String {
    digest(text.as_bytes())[..10].to_string()
}

const HAND_ID: &str = "01JDX3Q5A0Z9V8K3F9X2AB0000";

// AT-L1-01-a
#[test]
fn at_l1_01_a_create_writes_a_markdown_file_with_front_matter_in_the_parents_folder() {
    let mut w = W::new();
    let r = w.ok("page.create", json!({ "title": "Film brief" }));
    let id = r["page"].as_str().unwrap();
    assert!(Id::parse(id).is_ok(), "the result carries the page id: {r}");
    let path = r["path"].as_str().unwrap();
    assert_eq!(path, format!("pages/film-brief-{}.md", short_of(id)), "a root page sits in pages/, named from its title and short id");
    let text = w.read(path);
    assert_eq!(key(&text, "id").as_deref(), Some(id));
    assert_eq!(key(&text, "title").as_deref(), Some("Film brief"));
    let created = key(&text, "created").expect("created");
    assert!(created.len() == 20 && created.ends_with('Z') && created.as_bytes().get(10) == Some(&b'T'), "UTC timestamp: {created}");
    assert!(key(&text, "order").is_some(), "G2-11: a created page always has an order key");
    assert_eq!(r["rev"].as_str(), Some(rev_of(&text).as_str()), "rev is the first 10 hex of the file's SHA-256");

    // A child goes into its parent's folder (same name without .md).
    let child = w.ok("page.create", json!({ "title": "Script", "parent": id }));
    let child_path = child["path"].as_str().unwrap();
    assert!(child_path.starts_with(&format!("pages/film-brief-{}/script-", short_of(id))), "{child_path}");
    assert!(w.exists(child_path) && w.exists(path), "the parent stays where it was");
    assert_eq!(w.pages().len(), 2);
}

// AT-L1-01-a
#[test]
fn at_l1_01_a_a_page_without_a_title_is_called_untitled_and_the_slug_folds_the_title() {
    let mut w = W::new();
    let (id, path) = w.create(json!({}));
    assert_eq!(path, format!("pages/untitled-{}.md", short_of(&id)));
    assert_eq!(key(&w.read(&path), "title").as_deref(), Some("\"\""), "no title is an empty title; the UI shows Untitled");
    let cases = [
        ("Café Münster – Été", "cafe-munster-ete"),
        ("  --Hello,   World!!  ", "hello-world"),
        ("日本語", "untitled"),
        ("../../etc/passwd", "etc-passwd"),
        ("CON", "con"),
    ];
    for (title, slug) in cases {
        let (id, path) = w.create(json!({ "title": title }));
        assert_eq!(path, format!("pages/{slug}-{}.md", short_of(&id)), "{title:?}");
    }
    let long = "a".repeat(200);
    let (_, path) = w.create(json!({ "title": long }));
    let stem = path.strip_prefix("pages/").unwrap().strip_suffix(".md").unwrap();
    assert!(stem.len() <= 60 + 1 + 8, "the slug has at most 60 characters: {stem}");
}

// AT-L1-01-a (markdown, icon)
#[test]
fn at_l1_01_a_create_with_markdown_and_icon_writes_the_body_after_the_front_matter() {
    let mut w = W::new();
    let (id, path) = w.create(json!({ "title": "Brief", "icon": "🎬", "markdown": "## Logline\r\n\r\nA harbour town.\r\n\r\n\r\n" }));
    let text = w.read(&path);
    assert_eq!(key(&text, "icon").as_deref(), Some("🎬"));
    let body = text.split("\n---\n").nth(1).unwrap();
    assert!(body.contains("## Logline") && body.contains("A harbour town."), "{text}");
    assert!(!text.contains('\r') && text.ends_with("town.\n") && !text.ends_with("\n\n"), "LF endings and one final newline: {text:?}");
    assert_eq!(key(&text, "id").as_deref(), Some(id.as_str()));
}

// AT-L1-01-b
#[test]
fn at_l1_01_b_rename_changes_only_the_title_line_and_is_one_undo_step() {
    let mut w = W::new();
    let (id, path) = w.create(json!({ "title": "Old name", "icon": "📄" }));
    let before = w.read(&path);
    let r = w.ok("page.rename", json!({ "page": id, "title": "New name" }));
    assert_eq!(r["page"], json!(id));
    assert_eq!(r["updatedMentions"], json!([]), "no page mentions another until US-L1-09");
    let after = w.read(&path);
    assert!(w.exists(&path), "the file name does not change");
    assert_eq!(w.pages().len(), 1, "no second file");
    assert_eq!(r["rev"].as_str(), Some(rev_of(&after).as_str()));
    let (b, a) = (before.lines().collect::<Vec<_>>(), after.lines().collect::<Vec<_>>());
    assert_eq!(b.len(), a.len());
    let differing: Vec<_> = b.iter().zip(&a).filter(|(x, y)| x != y).collect();
    assert_eq!(differing, vec![(&"title: Old name", &"title: New name")], "only the title line changes");
    assert_eq!(key(&after, "id").as_deref(), Some(id.as_str()));

    // One undo step: it gives back the old bytes, and the step before it is the create.
    assert_eq!(w.ok("edit.undo", json!({}))["undone"], json!("page.rename"));
    assert_eq!(w.read(&path), before);
    assert_eq!(w.ok("edit.redo", json!({}))["redone"], json!("page.rename"));
    assert_eq!(w.read(&path), after);
    w.ok("edit.undo", json!({}));
    assert_eq!(w.ok("edit.undo", json!({}))["undone"], json!("page.create"));
    assert!(!w.exists(&path));
}

// AT-L1-01-b (hand-made files: unknown keys, comments, CRLF and the body stay byte for byte)
#[test]
fn at_l1_01_b_rename_trash_and_restore_keep_unknown_lines_line_endings_and_the_body() {
    let mut w = W::new();
    let hand = format!(
        "---\r\nid: {HAND_ID}\r\ntitle: Old\r\ntags: [a, b]\r\n# a comment\r\nx-extra: {{a: 1}}\r\ncreated: 2026-11-25T10:14:03Z\r\n---\r\n\r\nBody  \r\n- item\r\n"
    );
    w.put(&[("pages/hand-2x2ab.md", &hand)]);
    w.ok("page.rename", json!({ "page": HAND_ID, "title": "Kept: \"quoted\" # not a comment" }));
    let renamed = w.read("pages/hand-2x2ab.md");
    assert_eq!(
        renamed.replace("title: \"Kept: \\\"quoted\\\" # not a comment\"", "title: Old"),
        hand,
        "only the title line changed; the title is quoted because plain YAML could not hold it"
    );
    w.ok("page.rename", json!({ "page": HAND_ID, "title": "Old" }));
    assert_eq!(w.read("pages/hand-2x2ab.md"), hand);

    w.ok("page.trash", json!({ "page": HAND_ID }));
    let trashed = w.read("pages/hand-2x2ab.md");
    let extra: Vec<&str> = trashed.split("\r\n").filter(|l| !hand.split("\r\n").any(|h| h == *l)).collect();
    assert_eq!(extra.len(), 1, "one line added: {extra:?}");
    assert!(extra[0].starts_with("trashed: 20") && extra[0].ends_with('Z'), "{extra:?}");
    assert!(!trashed.replace("\r\n", "").contains('\n'), "the new line uses the file's CRLF");
    w.ok("page.restore", json!({ "page": HAND_ID }));
    assert_eq!(w.read("pages/hand-2x2ab.md"), hand, "restore removes exactly the line trash added");
}

// AT-L1-01-b (a page that is not ours to touch)
#[test]
fn a_page_with_conflict_markers_is_never_changed_and_a_file_without_an_id_is_not_a_page() {
    let mut w = W::new();
    let conflicted = format!("---\nid: {HAND_ID}\ntitle: A\n---\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> other\n");
    w.put(&[("pages/c-xxxxxxx1.md", &conflicted), ("pages/plain-xxxxxxx2.md", "no front matter\n")]);
    for (id, params) in [("page.rename", json!({ "page": HAND_ID, "title": "B" })), ("page.trash", json!({ "page": HAND_ID }))] {
        assert_eq!(w.err(id, params).code.as_str(), "conflict", "{id}");
    }
    assert_eq!(w.read("pages/c-xxxxxxx1.md"), conflicted);
    assert_eq!(w.read("pages/plain-xxxxxxx2.md"), "no front matter\n");
}

// AT-L1-01-c
#[test]
fn at_l1_01_c_restore_puts_the_page_back_with_the_same_bytes_under_the_same_parent() {
    let mut w = W::new();
    let (parent, parent_path) = w.create(json!({ "title": "Parent" }));
    let (a, a_path) = w.create(json!({ "title": "A", "parent": parent, "markdown": "text of a\n" }));
    let (_b, b_path) = w.create(json!({ "title": "B", "parent": parent }));
    let (a_text, b_text) = (w.read(&a_path), w.read(&b_path));

    let t = w.ok("page.trash", json!({ "page": a }));
    assert_eq!(t["page"], json!(a));
    assert!(w.exists(&a_path), "trashing keeps the file where it is");
    let trashed = w.read(&a_path);
    assert!(key(&trashed, "trashed").is_some() && trashed != a_text);
    assert_eq!(w.read(&b_path), b_text, "siblings are not touched");
    assert_eq!(w.err("page.trash", json!({ "page": a })).code.as_str(), "not_found", "a trashed page is not live");

    let r = w.ok("page.restore", json!({ "page": a }));
    assert_eq!(r["restoredAncestors"], json!([]));
    assert_eq!(w.read(&a_path), a_text, "same content, same file, same order key");
    assert_eq!(key(&w.read(&a_path), "order"), key(&a_text, "order"));
    assert!(w.exists(&parent_path));

    // Undo of the restore and of the trash are one step each.
    w.ok("page.trash", json!({ "page": a }));
    w.ok("page.restore", json!({ "page": a }));
    assert_eq!(w.ok("edit.undo", json!({}))["undone"], json!("page.restore"));
    // Replace the whole `trashed:` line: a bare timestamp replace would also hit `created` when both fall in the same second.
    let now = w.read(&a_path);
    let line = |text: &str| format!("trashed: {}", key(text, "trashed").unwrap());
    assert_eq!(now, trashed.replace(&line(&trashed), &line(&now)));
}

// AT-L1-01-c
#[test]
fn at_l1_01_c_restoring_a_page_under_a_trashed_parent_restores_the_parent_too() {
    let mut w = W::new();
    let (parent, parent_path) = w.create(json!({ "title": "Parent" }));
    let (child, child_path) = w.create(json!({ "title": "Child", "parent": parent }));
    let (parent_text, child_text) = (w.read(&parent_path), w.read(&child_path));
    w.ok("page.trash", json!({ "page": child }));
    w.ok("page.trash", json!({ "page": parent }));
    // The parent hides the child: the child is not live while the parent is in the trash.
    assert_eq!(w.err("page.create", json!({ "parent": child })).code.as_str(), "not_found");
    let r = w.ok("page.restore", json!({ "page": child }));
    assert_eq!(r["restoredAncestors"], json!([parent]));
    assert_eq!((w.read(&parent_path), w.read(&child_path)), (parent_text, child_text));
}

// AT-L1-01-d
#[test]
fn at_l1_01_d_delete_removes_the_page_and_its_descendants_and_undo_brings_them_back() {
    let mut w = W::new();
    let (_, keep_path) = w.create(json!({ "title": "Keep" }));
    let (parent, parent_path) = w.create(json!({ "title": "Doomed" }));
    let (child, child_path) = w.create(json!({ "title": "Child", "parent": parent }));
    let (grand, grand_path) = w.create(json!({ "title": "Grandchild", "parent": child }));
    w.ok("page.trash", json!({ "page": parent }));
    let before = w.pages();

    let r = w.ok("page.delete", json!({ "page": parent }));
    let mut deleted: Vec<String> = r["deleted"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    deleted.sort();
    let mut want = vec![parent.clone(), child, grand];
    want.sort();
    assert_eq!(deleted, want);
    assert_eq!(r["removedAttachments"], json!([]));
    for p in [&parent_path, &child_path, &grand_path] {
        assert!(!w.exists(p), "{p} is gone");
    }
    assert!(w.exists(&keep_path));
    assert_eq!(w.pages().len(), 1);

    assert_eq!(w.ok("edit.undo", json!({}))["undone"], json!("page.delete"));
    assert_eq!(w.pages(), before, "undo brings every file back, byte for byte, while the session lives");
    w.ok("edit.redo", json!({}));
    assert_eq!(w.pages().len(), 1);
}

// AT-L1-01-d
#[test]
fn at_l1_01_d_a_page_that_is_not_in_the_trash_cannot_be_deleted() {
    let mut w = W::new();
    let (id, path) = w.create(json!({ "title": "Alive" }));
    let before = w.pages();
    let e = w.err("page.delete", json!({ "page": id }));
    assert_eq!((e.code.as_str(), detail(&e, "reason")), ("disabled", Some("not_trashed")));
    assert_eq!(w.err("page.delete", json!({ "page": HAND_ID })).code.as_str(), "not_found");
    assert_eq!(w.pages(), before);
    assert!(w.exists(&path));
}

// AT-L1-01-d (a duplicated id after a merge: `path` names the copy to delete)
#[test]
fn at_l1_01_d_delete_with_a_path_removes_one_copy_of_a_duplicated_id() {
    let mut w = W::new();
    let text = format!("---\nid: {HAND_ID}\ntitle: Twin\n---\n");
    w.put(&[("pages/a-aaaaaaa1.md", &text), ("pages/b-bbbbbbb2.md", &text)]);
    assert_eq!(w.err("page.trash", json!({ "page": HAND_ID })).code.as_str(), "conflict", "two files, one id: nothing is guessed");
    assert_eq!(w.err("page.delete", json!({ "page": HAND_ID })).code.as_str(), "conflict");
    let e = w.err("page.delete", json!({ "page": HAND_ID, "path": "pages/nothing-ccccccc3.md" }));
    assert_eq!((e.code.as_str(), detail(&e, "field")), ("invalid_params", Some("path")), "{e}");
    let r = w.ok("page.delete", json!({ "page": HAND_ID, "path": "pages/b-bbbbbbb2.md" }));
    assert_eq!(r["deleted"], json!([HAND_ID]));
    assert!(w.exists("pages/a-aaaaaaa1.md") && !w.exists("pages/b-bbbbbbb2.md"));
}

// AT-L1-01-d (empty trash)
#[test]
fn at_l1_01_d_empty_trash_deletes_every_trashed_page_with_its_subtree_and_keeps_the_rest() {
    let mut w = W::new();
    let (live, live_path) = w.create(json!({ "title": "Live" }));
    let (t1, t1_path) = w.create(json!({ "title": "Trash one" }));
    let (t2, t2_path) = w.create(json!({ "title": "Trash two", "parent": live }));
    let (kid, kid_path) = w.create(json!({ "title": "Kid", "parent": t1 }));
    w.ok("page.trash", json!({ "page": t1 }));
    w.ok("page.trash", json!({ "page": t2 }));
    let before = w.pages();
    let r = w.ok("page.emptyTrash", json!({}));
    let mut got: Vec<String> = r["deleted"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    got.sort();
    let mut want = vec![t1, t2, kid];
    want.sort();
    assert_eq!(got, want);
    assert!(w.exists(&live_path) && !w.exists(&t1_path) && !w.exists(&t2_path) && !w.exists(&kid_path));
    assert_eq!(w.ok("page.emptyTrash", json!({}))["deleted"], json!([]), "an empty trash is not an error");
    w.ok("edit.undo", json!({}));
    assert_eq!(w.pages(), before);
}

// AT-L1-01-e
#[test]
fn at_l1_01_e_two_siblings_with_one_title_get_different_file_names() {
    let mut w = W::new();
    let (a, a_path) = w.create(json!({ "title": "Same" }));
    let (b, b_path) = w.create(json!({ "title": "Same" }));
    assert_ne!(a, b);
    assert_ne!(a_path, b_path);
    assert!(w.exists(&a_path) && w.exists(&b_path));
    let (c, _) = w.create(json!({ "title": "Same", "parent": a }));
    let (d, _) = w.create(json!({ "title": "Same", "parent": a }));
    assert_ne!(c, d);
    assert_eq!(w.pages().len(), 4);
}

// Errors
#[test]
fn at_l1_01_errors_a_title_over_1000_characters_is_invalid_params_and_nothing_is_written() {
    let mut w = W::new();
    let (id, _) = w.create(json!({ "title": "ok" }));
    let before = w.pages();
    let long = "x".repeat(1001);
    let e = w.err("page.create", json!({ "title": long }));
    assert_eq!((e.code.as_str(), detail(&e, "field")), ("invalid_params", Some("title")));
    let e = w.err("page.rename", json!({ "page": id, "title": long }));
    assert_eq!((e.code.as_str(), detail(&e, "field")), ("invalid_params", Some("title")));
    assert_eq!(w.pages(), before);
    // 1000 characters (twice the bytes) is still fine; a control character is not a title.
    w.ok("page.rename", json!({ "page": id, "title": "é".repeat(1000) }));
    let e = w.err("page.rename", json!({ "page": id, "title": "two\nlines" }));
    assert_eq!((e.code.as_str(), detail(&e, "field")), ("invalid_params", Some("title")));
}

// Errors
#[test]
fn at_l1_01_errors_restoring_a_page_that_is_not_in_the_trash_is_not_found() {
    let mut w = W::new();
    let (id, path) = w.create(json!({ "title": "Alive" }));
    let before = w.read(&path);
    assert_eq!(w.err("page.restore", json!({ "page": id })).code.as_str(), "not_found");
    assert_eq!(w.err("page.restore", json!({ "page": HAND_ID })).code.as_str(), "not_found");
    assert_eq!(w.read(&path), before);
}

// Errors (parent, after, expectedRev)
#[test]
fn page_create_names_missing_parents_and_siblings_and_rename_checks_the_revision() {
    let mut w = W::new();
    let (a, _) = w.create(json!({ "title": "A" }));
    let (b, _) = w.create(json!({ "title": "B", "parent": a }));
    let before = w.pages();
    let e = w.err("page.create", json!({ "parent": HAND_ID }));
    assert_eq!((e.code.as_str(), detail(&e, "field")), ("not_found", Some("parent")));
    let e = w.err("page.create", json!({ "after": HAND_ID }));
    assert_eq!((e.code.as_str(), detail(&e, "field")), ("not_found", Some("after")));
    // `after` must be a child of `parent`.
    let e = w.err("page.create", json!({ "parent": b, "after": a }));
    assert_eq!((e.code.as_str(), detail(&e, "field")), ("invalid_params", Some("after")));
    let e = w.err("page.create", json!({ "icon": "x\ny" }));
    assert_eq!((e.code.as_str(), detail(&e, "field")), ("invalid_params", Some("icon")));
    assert_eq!(w.pages(), before, "failed commands write nothing");

    let e = w.err("page.rename", json!({ "page": a, "title": "A2", "expectedRev": "0000000000" }));
    assert_eq!(e.code.as_str(), "conflict");
    assert!(e.details.get("currentRev").and_then(Value::as_str).is_some_and(|r| r.len() == 10));
    assert_eq!(w.pages(), before);
}

// Carry-over (plan/architecture.md): the first id-typed parameter
#[test]
fn err_invalid_id_param_is_invalid_params() {
    let mut w = W::new();
    for bad in [
        "",
        "abc",
        // Gate 2.3: 8 to 25 characters are short ids now (they resolve, or are not found), so the
        // wrong lengths are those under 8 and over 26.
        "01JDX3Q",
        "01JDX3Q5A0Z9V8K3F9X2AB0000C",
        "ILOU0000000000000000000000",
        "81JDX3Q5A0Z9V8K3F9X2AB0000",
        "é1JDX3Q5A0Z9V8K3F9X2AB",
    ] {
        for (id, params) in [
            ("page.rename", json!({ "page": bad, "title": "x" })),
            ("page.trash", json!({ "page": bad })),
            ("page.restore", json!({ "page": bad })),
            ("page.delete", json!({ "page": bad })),
            ("page.create", json!({ "parent": bad })),
            ("page.create", json!({ "after": bad })),
        ] {
            let e = w.err(id, params.clone());
            let field = params.as_object().unwrap().keys().find(|k| params[k.as_str()] == json!(bad)).unwrap().clone();
            assert_eq!((e.code.as_str(), detail(&e, "field")), ("invalid_params", Some(field.as_str())), "{id} {bad:?}");
        }
    }
    // Lower case is accepted (ADR 0004 #3) and then simply not found.
    let e = w.err("page.trash", json!({ "page": HAND_ID.to_lowercase() }));
    assert_eq!(e.code.as_str(), "not_found");
    // The listed schema says what the check is.
    let schema = w.s.registry().list().into_iter().find(|c| c.id == "page.rename").unwrap().params;
    assert_eq!(schema["properties"]["page"]["type"], json!("string"));
    assert_eq!(schema["properties"]["page"]["minLength"], json!(8), "a short id is 8 to 25 characters, a whole id 26");
    assert_eq!(schema["properties"]["page"]["maxLength"], json!(26));
    assert!(schema["properties"]["page"]["pattern"].is_string());
    assert_eq!(schema["properties"]["title"]["maxLength"], json!(1000));
}

// G2-11, G2-15: order keys
#[test]
fn created_pages_are_ordered_after_their_siblings_and_after_places_a_page_between_two() {
    let mut w = W::new();
    let (a, a_path) = w.create(json!({ "title": "A" }));
    let (_, b_path) = w.create(json!({ "title": "B" }));
    let (_, c_path) = w.create(json!({ "title": "C" }));
    let order = |w: &W, p: &str| key(&w.read(p), "order").unwrap();
    let (ka, kb, kc) = (order(&w, &a_path), order(&w, &b_path), order(&w, &c_path));
    assert!(ka < kb && kb < kc, "append order: {ka} {kb} {kc}");
    // Between A and B, then between A and the new page, many times: always strictly between, never ending in 0.
    let left = ka.clone();
    let mut last = String::new();
    for i in 0..40 {
        let (_, n_path) = w.create(json!({ "title": format!("N{i}"), "after": a }));
        let k = order(&w, &n_path);
        assert!(left < k && k < kb, "{left} < {k} < {kb}");
        assert!(!k.ends_with('0') && k.chars().all(|c| c.is_ascii_alphanumeric()), "{k}");
        if i > 0 {
            assert!(k < last, "each page after A comes before the previous one: {k} vs {last}");
        }
        last = k;
    }
    assert_eq!(order(&w, &a_path), ka, "the neighbours are not rewritten");
    assert_eq!(order(&w, &b_path), kb);
    // A different parent has its own order space.
    let (_, x_path) = w.create(json!({ "title": "X", "parent": a }));
    let (_, y_path) = w.create(json!({ "title": "Y", "parent": a }));
    assert!(order(&w, &x_path) < order(&w, &y_path));
}

// Spec 5.0.2 / ADR 0003: one undo step per command, in a batch too
#[test]
fn a_batch_can_create_a_parent_and_its_child_and_is_one_undo_step() {
    let mut w = W::new();
    let parent = "01KB0A1B2C3D4E5F6G7H8J9KMN";
    // The id is generated by the engine, so the batch uses two creates and the second names the first by `after`.
    let r =
        w.s.batch(
            &[("page.create".to_string(), json!({ "title": "P" })), ("page.create".to_string(), json!({ "title": "Q" }))],
            &notecraft_engine::Actor::app(),
        )
        .unwrap();
    assert_eq!(r.len(), 2);
    let first = r[0]["page"].as_str().unwrap().to_string();
    let second = r[1]["page"].as_str().unwrap().to_string();
    assert_ne!(first, second);
    let pages = w.pages();
    assert_eq!(pages.len(), 2);
    // A later command in the same batch finds what an earlier one staged.
    let batch = w.s.batch(
        &[
            ("page.create".to_string(), json!({ "title": "R", "after": first })),
            ("page.create".to_string(), json!({ "title": "S", "parent": parent })),
        ],
        &notecraft_engine::Actor::app(),
    );
    let e = batch.expect_err("the second command names a parent that does not exist");
    assert_eq!(e.code.as_str(), "not_found");
    assert_eq!(w.pages(), pages, "all or nothing");
    let ok =
        w.s.batch(
            &[
                ("page.create".to_string(), json!({ "title": "R", "after": first })),
                ("page.rename".to_string(), json!({ "page": second, "title": "Q2" })),
            ],
            &notecraft_engine::Actor::app(),
        )
        .unwrap();
    assert_eq!(ok.len(), 2);
    assert_eq!(w.pages().len(), 3);
    assert_eq!(w.ok("edit.undo", json!({}))["undone"], json!("batch"));
    assert_eq!(w.pages(), pages);
}

// Rule 15, F-CMD-03: no workspace, read-only
#[test]
fn page_commands_are_disabled_without_a_workspace_and_refused_in_a_read_only_one() {
    let mut s = bare_session();
    for (id, params) in [
        ("page.create", json!({})),
        ("page.rename", json!({ "page": HAND_ID, "title": "x" })),
        ("page.trash", json!({ "page": HAND_ID })),
        ("page.restore", json!({ "page": HAND_ID })),
        ("page.delete", json!({ "page": HAND_ID })),
        ("page.emptyTrash", json!({})),
    ] {
        let e = s.run(id, &params, &notecraft_engine::Actor::app()).unwrap_err();
        assert_eq!((e.code.as_str(), detail(&e, "reason")), ("disabled", Some("no_workspace")), "{id}");
    }
    let dir = TempDir::new();
    let project = dir.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    s.run("workspace.create", &path_param(&project), &notecraft_engine::Actor::app()).unwrap();
    let (id, _) = {
        let r = s.run("page.create", &json!({ "title": "x" }), &notecraft_engine::Actor::app()).unwrap();
        (r["page"].as_str().unwrap().to_string(), r["path"].as_str().unwrap().to_string())
    };
    s.run("workspace.close", &json!({}), &notecraft_engine::Actor::app()).unwrap();
    let opened = s.run("workspace.open", &json!({ "path": project.to_str().unwrap(), "readOnly": true }), &notecraft_engine::Actor::app()).unwrap();
    assert_eq!(opened["readOnly"], json!(true));
    let before = snapshot(&dir);
    for (cmd, params) in [("page.create", json!({})), ("page.rename", json!({ "page": id, "title": "y" })), ("page.trash", json!({ "page": id }))] {
        assert_eq!(s.run(cmd, &params, &notecraft_engine::Actor::app()).unwrap_err().code.as_str(), "read_only", "{cmd}");
    }
    assert_eq!(snapshot(&dir), before);
}

// commands.md 1.0: whole-page Markdown may be 10 MiB, every other string 1 MiB
#[test]
fn page_markdown_may_be_10_mib_and_every_other_string_stays_at_1_mib() {
    let mut w = W::new();
    // Just over 1 MiB is a normal page; the file can be read back by the next command (file-format 10).
    let big = format!("{}\n", "x".repeat((1 << 20) + 1));
    let (id, path) = w.create(json!({ "title": "Big", "markdown": big }));
    assert!(w.read(&path).len() > 1 << 20);
    w.ok("page.rename", json!({ "page": id, "title": "Big renamed" }));
    // Up to the 10 MiB limit, with the front matter on top: still readable and changeable.
    let ten = "y".repeat(10 << 20);
    let (id10, path10) = w.create(json!({ "markdown": ten }));
    assert!(w.read(&path10).len() > 10 << 20);
    w.ok("page.trash", json!({ "page": id10 }));
    w.ok("page.restore", json!({ "page": id10 }));
    w.ok("page.trash", json!({ "page": id10 }));
    w.ok("page.delete", json!({ "page": id10, "path": path10 }));
    assert!(!w.exists(&path10));

    // Over 10 MiB: refused with param and limit, nothing written.
    let before = w.pages();
    let e = w.err("page.create", json!({ "markdown": "z".repeat((10 << 20) + 1) }));
    assert_eq!(e.code.as_str(), "invalid_params");
    assert_eq!(e.details.get("param"), Some(&json!("markdown")));
    assert_eq!(e.details.get("limit"), Some(&json!(10 << 20)));
    assert_eq!(w.pages(), before);
    // Any other string over 1 MiB is refused the same way.
    let e = w.err("page.rename", json!({ "page": id, "title": "t", "expectedRev": "r".repeat((1 << 20) + 1) }));
    assert_eq!(e.code.as_str(), "invalid_params");
    assert_eq!(e.details.get("param"), Some(&json!("expectedRev")));
    assert!(e.details.get("limit").and_then(Value::as_u64).is_some_and(|l| l <= 1 << 20));
    assert_eq!(w.pages(), before);
}

#[test]
fn the_page_commands_are_registered_with_the_right_flags() {
    let r = registry();
    for id in ["page.create", "page.rename", "page.trash", "page.restore", "page.delete", "page.emptyTrash"] {
        let info = r.list().into_iter().find(|c| c.id == id).unwrap_or_else(|| panic!("{id} is registered"));
        assert!(info.mutates, "{id}");
    }
}
