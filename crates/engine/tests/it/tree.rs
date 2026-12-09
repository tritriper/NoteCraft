//! Acceptance tests of US-L1-02, engine half: the nested page tree through `page.list` and
//! `page.move` (AT-L1-02-a, -b, -c). The tree panel, drag and drop and the keyboard (AT-L1-02-d)
//! come with US-L1-24. Every check reads the files back.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use notecraft_engine::{CmdError, Session};
use serde_json::{Value, json};

use crate::support::*;

/// Ids of hand-made pages: 18 fixed characters and an 8-character tail.
fn hid(tail: &str) -> String {
    format!("01JDX3Q5A0Z9V8K3F9{}", tail.to_ascii_uppercase())
}

/// A hand-made page file: name, text.
fn hand(name: &str, tail: &str, title: &str, order: Option<&str>, body: &str) -> (String, String) {
    let order = order.map(|o| format!("order: {o}\n")).unwrap_or_default();
    (
        format!("{name}-{}.md", tail.to_ascii_lowercase()),
        format!("---\nid: {}\ntitle: {title}\n{order}created: 2026-11-25T10:14:03Z\n---\n\n{body}", hid(tail)),
    )
}

struct W {
    _dir: TempDir,
    project: PathBuf,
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
        W { _dir: dir, project, ws, s }
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.s.run(id, &params, &notecraft_engine::Actor::app()).unwrap_or_else(|e| panic!("{id} {params} failed: {e}"))
    }

    fn err(&mut self, id: &str, params: Value) -> CmdError {
        self.s.run(id, &params, &notecraft_engine::Actor::app()).expect_err("the command should fail")
    }

    fn create(&mut self, params: Value) -> (String, String) {
        let r = self.ok("page.create", params);
        (r["page"].as_str().unwrap().to_string(), r["path"].as_str().unwrap().to_string())
    }

    /// Writes a hand-made file straight to disk (any number, any depth).
    fn put(&self, rel: &str, text: &str) {
        let p = self.ws.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.ws.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    fn exists(&self, rel: &str) -> bool {
        self.ws.join(rel).exists()
    }

    /// Every file and folder below `pages/`: path to bytes (`None` for a folder).
    fn tree(&self) -> BTreeMap<String, Option<Vec<u8>>> {
        fn walk(root: &std::path::Path, cur: &std::path::Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
            let Ok(rd) = std::fs::read_dir(cur) else { return };
            for e in rd.flatten() {
                let p = e.path();
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                if p.is_dir() {
                    out.insert(rel, None);
                    walk(root, &p, out);
                } else {
                    out.insert(rel, Some(std::fs::read(&p).unwrap()));
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.ws, &self.ws.join("pages"), &mut out);
        out
    }

    /// The ids `page.list` shows under `parent` (absent: the roots), in order.
    fn list(&mut self, parent: Option<&str>) -> Vec<String> {
        let params = parent.map(|p| json!({ "parent": p })).unwrap_or(json!({}));
        let r = self.ok("page.list", params);
        r["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect()
    }

    /// A new session over the same files: what a reopen shows.
    fn reopen(&self) -> Session {
        let mut s = Session::new(registry());
        s.run("workspace.open", &path_param(&self.project), &notecraft_engine::Actor::app()).unwrap();
        s
    }
}

fn fm_value(text: &str, key: &str) -> Option<String> {
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return None;
    }
    lines.take_while(|l| *l != "---").find_map(|l| l.strip_prefix(&format!("{key}: ")).map(str::to_string))
}

/// The path a relative link written in `from` (a workspace path) points to, normalised.
fn resolve(from: &str, dest: &str) -> String {
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for seg in dest.split('#').next().unwrap().split('/') {
        match seg {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn changed(a: &BTreeMap<String, Option<Vec<u8>>>, b: &BTreeMap<String, Option<Vec<u8>>>) -> BTreeSet<String> {
    a.keys().chain(b.keys()).filter(|k| a.get(*k) != b.get(*k)).cloned().collect()
}

fn ids(v: &Value) -> BTreeSet<String> {
    v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
}

// ---------------------------------------------------------------------------------------------
// page.list

#[test]
fn list_orders_by_key_then_id_with_keyless_pages_last_by_title_then_id() {
    let w = &mut W::new();
    let files = [
        hand("b", "BBBBBBB1", "B", Some("b"), ""),
        hand("a", "AAAAAAA1", "A", Some("a"), ""),
        hand("t2", "TTTTTTT2", "Tie", Some("m"), ""),
        hand("t1", "TTTTTTT1", "Tie", Some("m"), ""),
        hand("z", "ZZZZZZZ1", "Zebra", None, ""),
        hand("k", "KKKKKKK2", "Apple", None, ""),
        hand("j", "KKKKKKK1", "Apple", None, ""),
        hand("bad0", "QQQQQQQ1", "Bad key", Some("a0"), ""),
    ];
    for (name, text) in &files {
        w.put(&format!("pages/{name}"), text);
    }
    let r = w.ok("page.list", json!({}));
    let titles: Vec<&str> = r["items"].as_array().unwrap().iter().map(|i| i["title"].as_str().unwrap()).collect();
    let got: Vec<String> = w.list(None);
    // Keyed by key (an unusable key counts as absent: "Bad key" is keyless, by title), equal
    // keys by id, keyless ones after, by title and then id.
    let expected: Vec<String> =
        ["AAAAAAA1", "BBBBBBB1", "TTTTTTT1", "TTTTTTT2", "KKKKKKK1", "KKKKKKK2", "QQQQQQQ1", "ZZZZZZZ1"].iter().map(|t| hid(t)).collect();
    assert_eq!(got, expected, "titles {titles:?}");
    let first = &r["items"][0];
    assert_eq!(first["kind"], json!("page"));
    assert_eq!(first["trashed"], json!(false));
    assert_eq!(first["hasChildren"], json!(false));
}

#[test]
fn list_shows_children_with_depth_and_hides_the_trash_unless_asked() {
    let w = &mut W::new();
    let (root, _) = w.create(json!({ "title": "Root" }));
    let (kid, _) = w.create(json!({ "title": "Kid", "parent": root }));
    let (grand, _) = w.create(json!({ "title": "Grand", "parent": kid }));
    let (gone, _) = w.create(json!({ "title": "Gone", "parent": root }));
    w.ok("page.trash", json!({ "page": gone }));

    let r = w.ok("page.list", json!({}));
    assert_eq!(r["items"].as_array().unwrap().len(), 1);
    assert_eq!(r["items"][0]["hasChildren"], json!(true));
    assert!(r["items"][0].get("children").is_none(), "depth 1 lists one level");

    assert_eq!(w.list(Some(&root)), vec![kid.clone()], "the trashed child is hidden");
    let all = w.ok("page.list", json!({ "parent": root, "includeTrashed": true }));
    let ids_all: BTreeSet<&str> = all["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert_eq!(ids_all, BTreeSet::from([kid.as_str(), gone.as_str()]));
    let trashed: Vec<bool> = all["items"].as_array().unwrap().iter().map(|i| i["trashed"].as_bool().unwrap()).collect();
    assert!(trashed.contains(&true) && trashed.contains(&false));

    let deep = w.ok("page.list", json!({ "depth": 3 }));
    let top = &deep["items"][0];
    assert_eq!(top["id"], json!(root));
    assert_eq!(top["children"][0]["id"], json!(kid), "children nest inside their item");
    assert_eq!(top["children"][0]["children"][0]["id"], json!(grand));
    assert_eq!(top["children"].as_array().unwrap().len(), 1, "no trashed child at depth");
    let two = w.ok("page.list", json!({ "depth": 2 }));
    assert!(two["items"][0]["children"][0].get("children").is_none(), "levels beyond depth are not listed");
    assert_eq!(two["items"][0]["children"][0]["hasChildren"], json!(true));

    // A trashed page and what lies below it are hidden; an unknown or trashed parent is not found.
    w.ok("page.trash", json!({ "page": kid }));
    assert!(w.list(Some(&root)).is_empty());
    assert_eq!(code(&w.err("page.list", json!({ "parent": kid }))), "not_found");
    assert_eq!(code(&w.err("page.list", json!({ "parent": grand }))), "not_found", "below a trashed page");
    assert_eq!(code(&w.err("page.list", json!({ "parent": hid("NNNNNNN1") }))), "not_found");
    assert_eq!(w.ok("page.list", json!({ "parent": kid, "includeTrashed": true }))["items"][0]["id"], json!(grand));
    assert_eq!(w.ok("page.list", json!({ "includeTrashed": true }))["items"][0]["hasChildren"], json!(true));
}

#[test]
fn list_refuses_a_depth_outside_1_to_64_and_adopted_pages_are_pages() {
    let w = &mut W::new();
    for depth in [0, 65, -1] {
        assert_eq!(code(&w.err("page.list", json!({ "depth": depth }))), "invalid_params", "{depth}");
    }
    w.put("pages/notes.md", "# Just notes\n");
    let r = w.ok("page.list", json!({ "depth": 64 }));
    assert_eq!(r["items"][0]["kind"], json!("page"));
    assert_eq!(r["items"][0]["title"], json!("notes"), "the stem is the title of an adopted file");
    assert!(!w.exists("pages/notes/"), "listing writes nothing");
    assert_eq!(w.read("pages/notes.md"), "# Just notes\n");
}

// ---------------------------------------------------------------------------------------------
// AT-L1-02-a

/// A tree for AT-a: A (with kid K) links to its sibling C and to its child; X links to A and K.
struct Tree {
    a: String,
    b: String,
    k: String,
    x: String,
}

fn at_a_tree(w: &W) -> Tree {
    let a_link = "Back to [C](c-ccccccc1.md), down to [kid](a-aaaaaaa1/kid-kkkkkkk1.md), up to [web](https://example.org/c-ccccccc1.md).\n";
    let files = [
        ("a", "AAAAAAA1", "A", Some("a"), a_link),
        ("b", "BBBBBBB1", "B", Some("b"), "Empty.\n"),
        ("c", "CCCCCCC1", "C", Some("c"), "Plain.\n"),
        (
            "x",
            "XXXXXXX1",
            "X",
            Some("d"),
            "See [A](a-aaaaaaa1.md#sec \"tip\"), [kid](a-aaaaaaa1/kid-kkkkkkk1.md), ![not rewritten](a-aaaaaaa1.md) and [C](c-ccccccc1.md).\n",
        ),
    ];
    for (name, tail, title, order, body) in files {
        let (file, text) = hand(name, tail, title, order, body);
        w.put(&format!("pages/{file}"), &text);
    }
    let (file, text) = hand("kid", "KKKKKKK1", "K", Some("a"), "Up to [C](../c-ccccccc1.md), and [A](../a-aaaaaaa1.md), and [gone](missing.md).\n");
    w.put(&format!("pages/a-aaaaaaa1/{file}"), &text);
    Tree { a: hid("AAAAAAA1"), b: hid("BBBBBBB1"), k: hid("KKKKKKK1"), x: hid("XXXXXXX1") }
}

// AT-L1-02-a
#[test]
fn at_l1_02_a_moving_a_page_onto_another_makes_it_the_last_child_and_keeps_links_working() {
    let w = &mut W::new();
    let t = at_a_tree(w);
    let (existing, _) = w.create(json!({ "title": "Already a child", "parent": t.b }));
    let before = w.tree();

    let r = w.ok("page.move", json!({ "page": t.a, "parent": t.b }));
    assert_eq!(r["page"], json!(t.a));
    assert_eq!(r["path"], json!("pages/b-bbbbbbb1/a-aaaaaaa1.md"), "the file name does not change");
    assert_eq!(r["updatedOrder"], json!([]));
    let moved = w.read("pages/b-bbbbbbb1/a-aaaaaaa1.md");
    assert_eq!(r["rev"].as_str(), Some(notecraft_store::digest(moved.as_bytes())[..10].to_string().as_str()));

    // The tree shows A as the last child of B; its file and its children's folder moved.
    assert_eq!(w.list(Some(&t.b)), vec![existing.clone(), t.a.clone()]);
    assert!(!w.exists("pages/a-aaaaaaa1.md") && !w.exists("pages/a-aaaaaaa1"), "nothing is left behind, not even the folder");
    assert!(w.exists("pages/b-bbbbbbb1/a-aaaaaaa1/kid-kkkkkkk1.md"));
    assert_eq!(w.list(Some(&t.a)), vec![t.k.clone()]);
    let roots = w.list(None);
    assert!(!roots.contains(&t.a));

    // Its order line is set, after its new sibling's.
    let existing_text = w.tree().into_iter().find(|(p, _)| p.contains(&existing[existing.len() - 8..].to_lowercase())).and_then(|(_, b)| b).unwrap();
    let (a_key, e_key) = (fm_value(&moved, "order").expect("order set"), fm_value(&String::from_utf8(existing_text).unwrap(), "order").unwrap());
    assert!(a_key > e_key, "{a_key} after {e_key}");

    // Links: the one in X into A and into A's child, the ones in A and in its child to outside.
    assert_eq!(ids(&r["updatedLinks"]), BTreeSet::from([t.a.clone(), t.k.clone(), t.x.clone()]));
    let x = w.read("pages/x-xxxxxxx1.md");
    let x_before = String::from_utf8(before["pages/x-xxxxxxx1.md"].clone().unwrap()).unwrap();
    assert_eq!(
        x,
        x_before
            .replace("(a-aaaaaaa1.md#sec \"tip\")", "(b-bbbbbbb1/a-aaaaaaa1.md#sec \"tip\")")
            .replace("(a-aaaaaaa1/kid-kkkkkkk1.md)", "(b-bbbbbbb1/a-aaaaaaa1/kid-kkkkkkk1.md)")
            .replace("![not rewritten](a-aaaaaaa1.md)", "![not rewritten](b-bbbbbbb1/a-aaaaaaa1.md)"),
        "only the destination bytes change (the image too, gate 2.2); the link to C stays"
    );
    assert!(moved.contains("[C](../c-ccccccc1.md)") && moved.contains("[kid](a-aaaaaaa1/kid-kkkkkkk1.md)"), "{moved}");
    assert!(moved.contains("https://example.org/c-ccccccc1.md"), "an absolute URL is left alone");
    let kid = w.read("pages/b-bbbbbbb1/a-aaaaaaa1/kid-kkkkkkk1.md");
    assert!(kid.contains("[C](../../c-ccccccc1.md)") && kid.contains("[A](../a-aaaaaaa1.md)"), "{kid}");
    assert!(kid.contains("[gone](missing.md)"), "a link to a file in the moved folder moves with it: {kid}");

    // Every link still opens the page it opened before (read back from the files).
    let dest = |text: &str, label: &str| {
        let start = text.find(&format!("[{label}](")).unwrap() + label.len() + 3;
        text[start..].split([')', ' ']).next().unwrap().to_string()
    };
    let id_at = |path: &str| fm_value(&w.read(path), "id").unwrap();
    assert_eq!(id_at(&resolve("pages/x-xxxxxxx1.md", &dest(&x, "A"))), t.a);
    assert_eq!(id_at(&resolve("pages/x-xxxxxxx1.md", &dest(&x, "kid"))), t.k);
    assert_eq!(id_at(&resolve("pages/b-bbbbbbb1/a-aaaaaaa1.md", &dest(&moved, "C"))), hid("CCCCCCC1"));
    assert_eq!(id_at(&resolve("pages/b-bbbbbbb1/a-aaaaaaa1.md", &dest(&moved, "kid"))), t.k);

    // One undo step restores every file, path and byte, and the folder it created.
    assert_eq!(w.ok("edit.undo", json!({}))["undone"], json!("page.move"));
    assert_eq!(w.tree(), before);
    assert!(w.exists("pages/a-aaaaaaa1/kid-kkkkkkk1.md"));
    assert_eq!(w.ok("edit.redo", json!({}))["redone"], json!("page.move"));
    assert_eq!(w.list(Some(&t.b)), vec![existing, t.a.clone()]);
    assert_eq!(w.read("pages/x-xxxxxxx1.md"), x);
}

// AT-L1-02-a (what a hand move does not break)
#[test]
fn links_resolve_by_short_id_first_so_a_stale_path_is_repaired_by_the_move() {
    let w = &mut W::new();
    let t = at_a_tree(w);
    let (file, text) = hand("s", "SSSSSSS1", "Stale", Some("e"), "Old [A](long/gone/away/a-aaaaaaa1.md) and [B](b-bbbbbbb1.md).\n");
    w.put(&format!("pages/{file}"), &text);
    let r = w.ok("page.move", json!({ "page": t.a, "parent": t.b }));
    assert!(ids(&r["updatedLinks"]).contains(&hid("SSSSSSS1")));
    let s = w.read("pages/s-sssssss1.md");
    assert!(s.contains("[A](b-bbbbbbb1/a-aaaaaaa1.md)"), "the path now says where the page is: {s}");
    assert!(s.contains("[B](b-bbbbbbb1.md)"));
}

#[test]
fn links_to_and_from_adopted_files_and_names_with_spaces_are_rewritten() {
    let w = &mut W::new();
    let t = at_a_tree(w);
    w.put("pages/my notes.md", "# Adopted\n");
    let (file, text) = hand("l", "MMMMMMM1", "Linker", Some("f"), "To [adopted](my%20notes.md) and [angle](<my notes.md>).\n");
    w.put(&format!("pages/{file}"), &text);
    // The page that links to the adopted file moves under B; A is left as it is.
    w.ok("page.move", json!({ "page": hid("MMMMMMM1"), "parent": t.b }));
    let moved = w.read("pages/b-bbbbbbb1/l-mmmmmmm1.md");
    assert!(moved.contains("[adopted](../my%20notes.md)"), "{moved}");
    assert!(moved.contains("[angle](<../my notes.md>)"), "{moved}");
    // Now a link into an adopted page that moves: the adopted file is first written with its derived id.
    let adopted = w.ok("page.list", json!({}))["items"].as_array().unwrap().iter().find(|i| i["title"] == "my notes").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = w.ok("page.move", json!({ "page": adopted, "parent": t.b }));
    assert_eq!(r["path"], json!("pages/b-bbbbbbb1/my notes.md"), "an adopted file keeps its name");
    let text = w.read("pages/b-bbbbbbb1/my notes.md");
    assert_eq!(fm_value(&text, "id").as_deref(), Some(adopted.as_str()), "the derived id is written, so the page keeps its identity");
    assert!(text.ends_with("# Adopted\n"), "the body is untouched");
    assert!(fm_value(&text, "order").is_some());
    let linker = w.read("pages/b-bbbbbbb1/l-mmmmmmm1.md");
    assert!(linker.contains("[adopted](my%20notes.md)") && linker.contains("[angle](<my notes.md>)"), "{linker}");
    assert!(ids(&r["updatedLinks"]).contains(&hid("MMMMMMM1")));
}

#[test]
fn everything_below_the_child_folder_moves_with_the_page_databases_included() {
    let w = &mut W::new();
    let t = at_a_tree(w);
    w.put("pages/a-aaaaaaa1/db-ddddddd1/database.md", "---\nkind: database\n---\n");
    w.put("pages/a-aaaaaaa1/db-ddddddd1/rows/r-rrrrrrr1.md", "---\nid: 01JDX3Q5A0Z9V8K3F9RRRRRRR1\n---\nrow\n");
    w.put("pages/a-aaaaaaa1/loose.txt", "kept\n");
    w.ok("page.move", json!({ "page": t.a, "parent": t.b }));
    for moved in ["db-ddddddd1/database.md", "db-ddddddd1/rows/r-rrrrrrr1.md", "loose.txt"] {
        assert!(w.exists(&format!("pages/b-bbbbbbb1/a-aaaaaaa1/{moved}")), "{moved}");
    }
    assert!(!w.exists("pages/a-aaaaaaa1"), "the old folder is pruned");
    w.ok("edit.undo", json!({}));
    assert_eq!(w.read("pages/a-aaaaaaa1/loose.txt"), "kept\n");
    assert!(!w.exists("pages/b-bbbbbbb1/a-aaaaaaa1") && !w.exists("pages/b-bbbbbbb1"), "the created folders are pruned");
}

// ---------------------------------------------------------------------------------------------
// AT-L1-02-b

// AT-L1-02-b
#[test]
fn at_l1_02_b_a_move_into_the_page_itself_or_its_own_subtree_is_refused_and_changes_nothing() {
    let w = &mut W::new();
    let (b, _) = w.create(json!({ "title": "B" }));
    let (c, _) = w.create(json!({ "title": "C", "parent": b }));
    let (d, _) = w.create(json!({ "title": "D", "parent": c }));
    let before = w.tree();
    for target in [&d, &c, &b] {
        let e = w.err("page.move", json!({ "page": b, "parent": target }));
        assert_eq!(code(&e), "would_create_cycle", "{target}");
        assert_eq!(w.tree(), before, "nothing changed");
    }
    // Moving a middle page under its own child is refused too, and the same with a position.
    let e = w.err("page.move", json!({ "page": c, "parent": d, "after": d }));
    assert!(["would_create_cycle", "invalid_params"].contains(&code(&e)), "{e}");
    assert_eq!(w.tree(), before);
    // An undo step was not recorded for a failed move: the last step is still the create.
    assert_eq!(w.ok("edit.undo", json!({}))["undone"], json!("page.create"));
}

#[test]
fn a_hand_made_folder_that_repeats_a_name_is_not_a_cycle_but_its_own_subtree_still_is() {
    let w = &mut W::new();
    let (file, text) = hand("loop", "MMMMMMM1", "Loop", Some("a"), "");
    w.put(&format!("pages/{file}"), &text);
    let (inner_file, inner) = hand("loop", "MMMMMMM2", "Inner", Some("a"), "");
    w.put(&format!("pages/loop-mmmmmmm1/{inner_file}"), &inner);
    // A folder with a page of the same file name one level down: a distinct page.
    let before = w.tree();
    assert_eq!(code(&w.err("page.move", json!({ "page": hid("MMMMMMM1"), "parent": hid("MMMMMMM2") }))), "would_create_cycle");
    assert_eq!(w.tree(), before);
    w.ok("page.move", json!({ "page": hid("MMMMMMM2"), "parent": null }));
    assert!(w.exists("pages/loop-mmmmmmm2.md") && !w.exists("pages/loop-mmmmmmm1"));
}

#[test]
fn the_target_must_exist_be_live_and_not_a_database_and_the_page_must_be_live() {
    let w = &mut W::new();
    let (a, _) = w.create(json!({ "title": "A" }));
    let (b, _) = w.create(json!({ "title": "B" }));
    let (c, _) = w.create(json!({ "title": "C", "parent": b }));
    w.ok("page.trash", json!({ "page": b }));
    let before = w.tree();
    assert_eq!(code(&w.err("page.move", json!({ "page": a, "parent": hid("NNNNNNN1") }))), "not_found");
    assert_eq!(code(&w.err("page.move", json!({ "page": a, "parent": b }))), "not_found", "a trashed parent");
    assert_eq!(code(&w.err("page.move", json!({ "page": a, "parent": c }))), "not_found", "below a trashed page");
    assert_eq!(code(&w.err("page.move", json!({ "page": b, "parent": null }))), "not_found", "a trashed page");
    assert_eq!(code(&w.err("page.move", json!({ "page": hid("NNNNNNN1") }))), "not_found");
    assert_eq!(code(&w.err("page.move", json!({ "page": a, "after": hid("NNNNNNN1") }))), "not_found");
    assert_eq!(w.tree(), before);

    // A page whose folder holds database.md is not moved into (databases are L2).
    let (p, p_path) = w.create(json!({ "title": "Has a database" }));
    w.put(&format!("{}/database.md", p_path.strip_suffix(".md").unwrap()), "---\nkind: database\n---\n");
    let before = w.tree();
    let e = w.err("page.move", json!({ "page": a, "parent": p }));
    assert_eq!(code(&e), "invalid_params");
    assert_eq!(w.tree(), before);
}

#[test]
fn bad_positions_are_invalid_params() {
    let w = &mut W::new();
    let (a, _) = w.create(json!({ "title": "A" }));
    let (b, _) = w.create(json!({ "title": "B" }));
    let (c, _) = w.create(json!({ "title": "C", "parent": b }));
    let before = w.tree();
    assert_eq!(code(&w.err("page.move", json!({ "page": a, "after": b, "before": b }))), "invalid_params", "both");
    assert_eq!(code(&w.err("page.move", json!({ "page": a, "after": c }))), "invalid_params", "after is not a sibling");
    assert_eq!(code(&w.err("page.move", json!({ "page": a, "parent": b, "before": b }))), "invalid_params", "before is not a child of parent");
    assert_eq!(code(&w.err("page.move", json!({ "page": a, "after": a }))), "invalid_params", "after itself");
    assert_eq!(code(&w.err("page.move", json!({ "page": a, "parent": "nope" }))), "invalid_params");
    assert_eq!(w.tree(), before);
}

// ---------------------------------------------------------------------------------------------
// AT-L1-02-c

// AT-L1-02-c
#[test]
fn at_l1_02_c_moving_the_last_sibling_between_the_first_two_changes_only_its_file() {
    let w = &mut W::new();
    let (s1, _) = w.create(json!({ "title": "One" }));
    let (s2, _) = w.create(json!({ "title": "Two" }));
    let (s3, p3) = w.create(json!({ "title": "Three" }));
    assert_eq!(w.list(None), vec![s1.clone(), s2.clone(), s3.clone()]);
    let before = w.tree();

    let r = w.ok("page.move", json!({ "page": s3, "after": s1 }));
    assert_eq!(r["path"], json!(p3), "a reorder keeps the file where it is");
    assert_eq!(r["updatedOrder"], json!([]));
    assert_eq!(r["updatedLinks"], json!([]));
    assert_eq!(w.list(None), vec![s1.clone(), s3.clone(), s2.clone()]);
    let after = w.tree();
    assert_eq!(changed(&before, &after), BTreeSet::from([p3.clone()]), "only the moved page's file changed");
    let (old, new) = (String::from_utf8(before[&p3].clone().unwrap()).unwrap(), String::from_utf8(after[&p3].clone().unwrap()).unwrap());
    let differing: Vec<_> = old.lines().zip(new.lines()).filter(|(a, b)| a != b).collect();
    assert_eq!(differing.len(), 1, "one line differs: the order line");
    assert!(differing[0].0.starts_with("order: ") && differing[0].1.starts_with("order: "));

    // After a reopen the order is the same.
    let mut again = w.reopen();
    let listed = again.run("page.list", &json!({}), &notecraft_engine::Actor::app()).unwrap();
    let got: Vec<&str> = listed["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert_eq!(got, vec![s1.as_str(), s3.as_str(), s2.as_str()]);

    // `before`, the front, the end and the same place again.
    w.ok("page.move", json!({ "page": s2, "before": s1 }));
    assert_eq!(w.list(None), vec![s2.clone(), s1.clone(), s3.clone()]);
    w.ok("page.move", json!({ "page": s2 }));
    assert_eq!(w.list(None), vec![s1.clone(), s3.clone(), s2.clone()], "no after and no before: last");
    let settled = w.tree();
    let again = w.ok("page.move", json!({ "page": s2 }));
    assert_eq!(w.tree(), settled, "a move to where the page already is writes nothing");
    assert_eq!(again["updatedOrder"], json!([]));
}

#[test]
fn a_null_parent_moves_to_the_root_and_an_absent_parent_keeps_the_parent() {
    let w = &mut W::new();
    let (a, _) = w.create(json!({ "title": "A" }));
    let (k1, _) = w.create(json!({ "title": "K1", "parent": a }));
    let (k2, _) = w.create(json!({ "title": "K2", "parent": a }));
    w.ok("page.move", json!({ "page": k2, "before": k1 }));
    assert_eq!(w.list(Some(&a)), vec![k2.clone(), k1.clone()], "a reorder inside the same parent");
    let r = w.ok("page.move", json!({ "page": k1, "parent": null }));
    assert!(r["path"].as_str().unwrap().starts_with("pages/k1-"), "{r}");
    assert_eq!(w.list(None), vec![a.clone(), k1.clone()]);
    assert_eq!(w.list(Some(&a)), vec![k2.clone()]);
    w.ok("page.move", json!({ "page": k2, "parent": null }));
    assert!(w.tree().values().all(|v| v.is_some()), "no folder is left without a file");
}

#[test]
fn equal_missing_and_unusable_keys_are_repaired_by_rewriting_the_fewest_neighbours() {
    let w = &mut W::new();
    // Three siblings with one key, as a merge leaves them: shown by id.
    for (tail, title) in [("EEEEEEE1", "E1"), ("EEEEEEE2", "E2"), ("EEEEEEE3", "E3"), ("EEEEEEE4", "E4")] {
        let (file, text) = hand("e", tail, title, Some("m"), "");
        w.put(&format!("pages/{file}"), &text);
    }
    let ids4: Vec<String> = ["EEEEEEE1", "EEEEEEE2", "EEEEEEE3", "EEEEEEE4"].iter().map(|t| hid(t)).collect();
    assert_eq!(w.list(None), ids4);
    let before = w.tree();
    let r = w.ok("page.move", json!({ "page": ids4[3], "after": ids4[0] }));
    assert_eq!(w.list(None), vec![ids4[0].clone(), ids4[3].clone(), ids4[1].clone(), ids4[2].clone()]);
    let rewritten = ids(&r["updatedOrder"]);
    assert_eq!(rewritten.len(), 1, "one neighbour got a key of its own: {r}");
    assert!(ids4.contains(rewritten.iter().next().unwrap()));
    assert_eq!(changed(&before, &w.tree()).len(), 2, "the moved page and that neighbour");
    w.ok("edit.undo", json!({}));
    assert_eq!(w.tree(), before);

    // A key over 1,000 characters counts as absent; a key ending in 0 is not usable.
    let long = "a".repeat(1_001);
    let (file, text) = hand("l", "MMMMMMM1", "Long", Some(&long), "");
    w.put(&format!("pages/{file}"), &text);
    let (file, text) = hand("z", "ZZZZZZZ1", "Zero", Some("a0"), "");
    w.put(&format!("pages/{file}"), &text);
    let shown = w.list(None);
    assert_eq!(&shown[shown.len() - 2..], [hid("MMMMMMM1"), hid("ZZZZZZZ1")], "keyless: after the keyed ones, by title");
    let r = w.ok("page.move", json!({ "page": ids4[0], "after": hid("ZZZZZZZ1") }));
    assert_eq!(w.list(None).last().unwrap(), &ids4[0]);
    let updated = ids(&r["updatedOrder"]);
    assert!(updated.contains(&hid("MMMMMMM1")) && updated.contains(&hid("ZZZZZZZ1")), "the keyless pages before it get keys: {r}");
    for page in ["l-mmmmmmm1", "z-zzzzzzz1"] {
        let key = fm_value(&w.read(&format!("pages/{page}.md")), "order").unwrap();
        assert!(key.len() < 1_000 && !key.ends_with('0'), "{key}");
    }
}

#[test]
fn moving_after_an_adopted_page_writes_its_id_and_order_first() {
    let w = &mut W::new();
    w.put("pages/notes.md", "# Notes by hand\n");
    let (p, _) = w.create(json!({ "title": "Created" }));
    let adopted = w.list(None).into_iter().find(|i| *i != p).unwrap();
    assert_eq!(w.list(None), vec![p.clone(), adopted.clone()], "keyed before keyless");
    let r = w.ok("page.move", json!({ "page": p, "after": adopted }));
    assert_eq!(w.list(None), vec![adopted.clone(), p.clone()]);
    assert_eq!(ids(&r["updatedOrder"]), BTreeSet::from([adopted.clone()]));
    let text = w.read("pages/notes.md");
    assert_eq!(fm_value(&text, "id").as_deref(), Some(adopted.as_str()), "the derived id is kept");
    assert!(text.ends_with("# Notes by hand\n"));
    w.ok("edit.undo", json!({}));
    assert_eq!(w.read("pages/notes.md"), "# Notes by hand\n", "undo restores the file as it was");
}

// ---------------------------------------------------------------------------------------------
// hostile

#[test]
fn ten_thousand_siblings_list_and_move() {
    let w = &mut W::new();
    let digits: Vec<char> = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz".chars().collect();
    for i in 0..10_000usize {
        let (n, r) = (i / 61, i % 61 + 1);
        let key: String = [digits[n / 62], digits[n % 62], digits[r]].iter().collect();
        let tail = format!("{:08}", i + 1);
        let (file, text) = hand("s", &tail, &format!("S{i}"), Some(&key), "");
        w.put(&format!("pages/{file}"), &text);
    }
    let (extra, _) = w.create(json!({ "title": "Last" }));
    let all = w.list(None);
    assert_eq!(all.len(), 10_001);
    assert_eq!(all.last(), Some(&extra));
    let r = w.ok("page.move", json!({ "page": extra, "after": hid("00005000") }));
    assert_eq!(r["updatedOrder"], json!([]));
    assert_eq!(w.list(None).iter().position(|i| *i == extra), Some(5_000));
}

#[test]
fn many_equal_keys_are_repaired_on_the_short_side_with_keys_within_the_limit() {
    let w = &mut W::new();
    for i in 0..2_000usize {
        let (file, text) = hand("s", &format!("{:08}", i + 1), &format!("S{i}"), Some("m"), "");
        w.put(&format!("pages/{file}"), &text);
    }
    let r = w.ok("page.move", json!({ "page": hid("00002000"), "after": hid("00000100") }));
    let rewritten = r["updatedOrder"].as_array().unwrap().len();
    assert!((1..=100).contains(&rewritten), "the short side: {rewritten}");
    let shown = w.list(None);
    assert_eq!(shown.iter().position(|i| *i == hid("00002000")), Some(100));
    let longest = w.tree().into_values().flatten().filter_map(|b| fm_value(&String::from_utf8(b).unwrap(), "order")).map(|k| k.len()).max().unwrap();
    assert!(longest <= 8, "bisected keys stay short: {longest}");
}

#[test]
fn a_deep_tree_lists_and_moves_and_a_too_deep_one_is_an_error_not_a_crash() {
    let w = &mut W::new();
    let mut folder = "pages".to_string();
    let mut last = String::new();
    for i in 0..30usize {
        let (file, text) = hand(&format!("d{i}"), &format!("{:08}", i + 1), &format!("D{i}"), Some("a"), "Deep link [up](../x.md)\n");
        w.put(&format!("{folder}/{file}"), &text);
        folder = format!("{folder}/{}", file.strip_suffix(".md").unwrap());
        last = hid(&format!("{:08}", i + 1));
    }
    let top = hid("00000001");
    let r = w.ok("page.list", json!({ "depth": 64 }));
    let mut node = &r["items"][0];
    let mut levels = 1;
    while let Some(next) = node["children"].get(0) {
        node = next;
        levels += 1;
    }
    assert_eq!(levels, 30);
    assert_eq!(code(&w.err("page.move", json!({ "page": top, "parent": last }))), "would_create_cycle");
    // Move the deepest page to the root: the folders it leaves are pruned only where empty.
    w.ok("page.move", json!({ "page": last, "parent": null }));
    assert_eq!(w.list(None).len(), 2);

    // More than the scan allows: a clean error.
    let mut deep = "pages".to_string();
    for i in 0..70 {
        deep = format!("{deep}/n{i}");
    }
    w.put(&format!("{deep}/x.md"), "x\n");
    let e = w.err("page.list", json!({}));
    assert_eq!(code(&e), "io");
    assert_eq!(code(&w.err("page.move", json!({ "page": top, "parent": null }))), "io");
}

#[test]
fn two_files_with_one_id_are_a_conflict_and_nothing_moves() {
    let w = &mut W::new();
    let (file, text) = hand("a", "AAAAAAA1", "A", Some("a"), "");
    w.put(&format!("pages/{file}"), &text);
    w.put("pages/other/a-copy.md", &text);
    let (file, text) = hand("b", "BBBBBBB1", "B", Some("b"), "");
    w.put(&format!("pages/{file}"), &text);
    let before = w.tree();
    assert_eq!(code(&w.err("page.move", json!({ "page": hid("AAAAAAA1"), "parent": hid("BBBBBBB1") }))), "conflict");
    assert_eq!(w.tree(), before);
}

#[test]
fn a_link_in_a_page_with_conflict_markers_blocks_the_move_that_would_rewrite_it() {
    let w = &mut W::new();
    let t = at_a_tree(w);
    let x = w.read("pages/x-xxxxxxx1.md");
    w.put("pages/x-xxxxxxx1.md", &format!("{x}<<<<<<< ours\nA\n=======\nB\n>>>>>>> theirs\n"));
    let before = w.tree();
    assert_eq!(code(&w.err("page.move", json!({ "page": t.a, "parent": t.b }))), "conflict");
    assert_eq!(w.tree(), before, "all or nothing");
}

#[test]
fn a_move_that_would_stage_more_files_than_one_transaction_holds_is_refused() {
    // 60,000 pages below one parent: moving it needs 120,000 operations (a write and a removal each).
    let w = &mut W::new();
    let (file, text) = hand("p", "PPPPPPP1", "Parent", Some("a"), "");
    w.put(&format!("pages/{file}"), &text);
    for i in 0..60_001usize {
        w.put(&format!("pages/p-ppppppp1/c{i}.md"), "x\n");
    }
    let (file, text) = hand("t", "TTTTTTT1", "Target", Some("b"), "");
    w.put(&format!("pages/{file}"), &text);
    let before = w.tree().len();
    assert_eq!(code(&w.err("page.move", json!({ "page": hid("PPPPPPP1"), "parent": hid("TTTTTTT1") }))), "io");
    assert_eq!(w.tree().len(), before);
}

// ---- review fixes (PR #36) ----

/// Hand-made pages nested `count` deep inside `folder` (each in the previous one's child folder).
/// Returns the folder below the last one and the id of the last.
fn nest(w: &W, folder: &str, prefix: &str, base: usize, count: usize) -> (String, String) {
    let mut folder = folder.to_string();
    let mut last = String::new();
    for i in 0..count {
        let tail = format!("{:08}", base + i);
        let (file, text) = hand(&format!("{prefix}{i}"), &tail, &format!("{prefix}{i}"), Some("a"), "x\n");
        w.put(&format!("{folder}/{file}"), &text);
        folder = format!("{folder}/{}", file.strip_suffix(".md").unwrap());
        last = hid(&tail);
    }
    (folder, last)
}

// R1
#[test]
fn a_move_whose_subtree_would_pass_the_scan_depth_is_refused_and_one_that_just_fits_is_not() {
    let w = &mut W::new();
    let (_, end) = nest(w, "pages", "c", 1, 30);
    // Gate 2.3 (file-format §10): at most 32 folders. `end`'s child folder is the 30th; `p` has a subtree 8 pages deep and would reach 38.
    let (file, text) = hand("p", "PPPPPPP1", "P", Some("b"), "");
    w.put(&format!("pages/{file}"), &text);
    nest(w, "pages/p-ppppppp1", "s", 100, 8);
    // `q` has one 2 deep: its deepest file lands in 32 folders, which fits.
    let (file, text) = hand("q", "QQQQQQQ1", "Q", Some("c"), "");
    w.put(&format!("pages/{file}"), &text);
    nest(w, "pages/q-qqqqqqq1", "t", 200, 2);

    let before = w.tree();
    let e = w.err("page.move", json!({ "page": hid("PPPPPPP1"), "parent": end }));
    assert_eq!(code(&e), "invalid_params");
    assert_eq!(e.details.get("reason").and_then(Value::as_str), Some("depth"));
    assert_eq!(w.tree(), before, "nothing was written");

    w.ok("page.move", json!({ "page": hid("QQQQQQQ1"), "parent": end }));
    assert_eq!(w.list(Some(&end)), vec![hid("QQQQQQQ1")], "the tree can still be listed");
}

fn links(n: usize, dest: &str) -> String {
    format!("[l]({dest}) ").repeat(n)
}

// R2
#[test]
fn a_page_with_too_many_links_blocks_a_move_only_when_it_may_link_into_the_moved_subtree() {
    let w = &mut W::new();
    let t = at_a_tree(w);
    let (file, text) = hand("u", "UUUUUUU1", "Unrelated", Some("e"), &links(100_001, "https://example.org/x"));
    w.put(&format!("pages/{file}"), &text);
    let r = w.ok("page.move", json!({ "page": t.a, "parent": t.b }));
    assert!(ids(&r["updatedLinks"]).contains(&t.x), "the real link was still rewritten");
    w.ok("edit.undo", json!({}));

    // The same page, naming the moved page's file: refused as before, nothing changed.
    let (file, text) = hand("u", "UUUUUUU1", "Unrelated", Some("e"), &format!("see a-aaaaaaa1.md {}", links(100_001, "other.md")));
    w.put(&format!("pages/{file}"), &text);
    let before = w.tree();
    let e = w.err("page.move", json!({ "page": t.a, "parent": t.b }));
    assert_eq!(e.details.get("reason").and_then(Value::as_str), Some("link_limit"));
    assert_eq!(w.tree(), before);
}

// R4
#[test]
fn a_moved_descendant_with_unreadable_front_matter_refuses_the_move() {
    let w = &mut W::new();
    let t = at_a_tree(w);
    w.put("pages/a-aaaaaaa1/broken.md", "---\ntitle: bad\nstray line\n---\nbody\n");
    let before = w.tree();
    let e = w.err("page.move", json!({ "page": t.a, "parent": t.b }));
    assert_eq!(code(&e), "read_only");
    assert_eq!(e.details.get("reason").and_then(Value::as_str), Some("unreadable"));
    assert_eq!(w.tree(), before);
}

// R6
#[test]
fn links_a_move_cannot_rewrite_are_reported_one_notice_per_page() {
    let w = &mut W::new();
    let t = at_a_tree(w);
    w.put("pages/a-aaaaaaa1/data.csv", "1,2\n");
    let (file, text) = hand(
        "y",
        "YYYYYYY1",
        "Y",
        Some("f"),
        "![pic](a-aaaaaaa1.md) [ref][r] [csv](a-aaaaaaa1/data.csv) [q](a-aaaaaaa1.md?x=1) [ok](a-aaaaaaa1.md) [c](c-ccccccc1.md)\n\n[r]: a-aaaaaaa1/kid-kkkkkkk1.md\n",
    );
    w.put(&format!("pages/{file}"), &text);
    let r = w.ok("page.move", json!({ "page": t.a, "parent": t.b }));
    let notices = r["notices"].as_array().expect("notices");
    let of = |path: &str| notices.iter().filter(|n| n["path"] == json!(path)).collect::<Vec<_>>();
    assert!(notices.iter().all(|n| n["code"] == json!("links_not_rewritten") && n["message"].is_string()), "{notices:?}");
    let y = of("pages/y-yyyyyyy1.md");
    assert_eq!(y.len(), 1, "one per page: {notices:?}");
    assert_eq!(y[0]["count"], json!(1), "only the query; the image, the definition and (gate 2.3) the loose file are rewritten");
    assert!(of("pages/x-xxxxxxx1.md").is_empty(), "the image in X is rewritten now: {notices:?}");
    assert!(of("pages/c-ccccccc1.md").is_empty());

    // Nothing to report: no `notices` at all.
    let r = w.ok("page.move", json!({ "page": hid("CCCCCCC1"), "parent": t.b }));
    assert!(r.get("notices").is_none(), "{r}");
}

// R8
#[test]
fn order_rewrites_count_in_the_operation_budget_before_anything_is_read() {
    let w = &mut W::new();
    let (file, text) = hand("p", "PPPPPPP1", "P", Some("a"), "");
    w.put(&format!("pages/{file}"), &text);
    for i in 0..40_000usize {
        w.put(&format!("pages/p-ppppppp1/c{i}.md"), "x\n");
    }
    let (file, text) = hand("t", "TTTTTTT1", "T", Some("b"), "");
    w.put(&format!("pages/{file}"), &text);
    // 20,000 children of T without a key: placing P last gives every one a key of its own.
    for i in 0..20_000usize {
        w.put(&format!("pages/t-ttttttt1/k{i}.md"), "x\n");
    }
    let before = w.tree().len();
    let e = w.err("page.move", json!({ "page": hid("PPPPPPP1"), "parent": hid("TTTTTTT1") }));
    assert_eq!(code(&e), "io");
    assert_eq!(e.details.get("reason").and_then(Value::as_str), Some("too_many_order_rewrites"));
    assert_eq!(w.tree().len(), before);
}

// R7
#[test]
fn loose_files_in_the_child_folder_are_capped_by_the_total_bytes_of_a_move() {
    let w = &mut W::new();
    let t = at_a_tree(w);
    let blob = vec![b'x'; 9 << 20];
    for i in 0..8 {
        std::fs::write(w.ws.join(format!("pages/a-aaaaaaa1/blob{i}.bin")), &blob).unwrap();
    }
    let before = w.tree().len();
    let e = w.err("page.move", json!({ "page": t.a, "parent": t.b }));
    assert_eq!(code(&e), "io");
    assert_eq!(e.details.get("reason").and_then(Value::as_str), Some("too_large"));
    assert_eq!(w.tree().len(), before);
}

// R10
#[test]
fn a_move_that_changes_nothing_reports_the_revision_of_the_whole_file() {
    let w = &mut W::new();
    let (file, text) = hand("bg", "BBGGBBG1", "Big", Some("a"), &"y".repeat((10 << 20) + 100));
    w.put(&format!("pages/{file}"), &text);
    let r = w.ok("page.move", json!({ "page": hid("BBGGBBG1") }));
    assert_eq!(r["rev"].as_str(), Some(notecraft_store::digest(text.as_bytes())[..10].to_string().as_str()));
    assert_eq!(r["updatedOrder"], json!([]));
}
