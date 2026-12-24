//! Acceptance tests of US-L1-30: `page.renameFile` (AT-L1-30-a, -b) and its refusals. Every check
//! reads the files back.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use notecraft_engine::{Actor, CmdError, DirEntry, EntryKind, FileError, Files, Session};
use serde_json::{Value, json};

use crate::support::*;

fn hid(tail: &str) -> String {
    format!("01JDX3Q5A0Z9V8K3F9{}", tail.to_ascii_uppercase())
}

fn page_text(tail: &str, title: &str, body: &str) -> String {
    format!("---\nid: {}\ntitle: {title}\norder: a\ncreated: 2026-11-25T10:14:03Z\n---\n\n{body}", hid(tail))
}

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
        let made = s.run("workspace.create", &path_param(&project), &Actor::app()).unwrap();
        let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
        W { _dir: dir, ws, s }
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.s.run(id, &params, &Actor::app()).unwrap_or_else(|e| panic!("{id} {params} failed: {e}"))
    }

    fn err(&mut self, id: &str, params: Value) -> CmdError {
        self.s.run(id, &params, &Actor::app()).expect_err("the command should fail")
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.ws.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.ws.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    /// Every file and folder below `pages/`: path to bytes (`None` for a folder).
    fn tree(&self) -> BTreeMap<String, Option<Vec<u8>>> {
        fn walk(root: &std::path::Path, cur: &std::path::Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
            for e in std::fs::read_dir(cur).unwrap().flatten() {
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
}

fn rev(text: &str) -> String {
    notecraft_store::digest(text.as_bytes())[..10].to_string()
}

fn ids(v: &Value) -> BTreeSet<String> {
    v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
}

fn reason(e: &CmdError) -> String {
    e.details.get("reason").and_then(Value::as_str).unwrap_or("").to_string()
}

/// A page "Old name" (retitled "New Name") with a child and a grandchild, a page linking to it and
/// a loose Markdown file linking into its subtree.
fn scene(w: &W) {
    w.put("pages/old-name-aaaaaaa1.md", &page_text("AAAAAAA1", "New Name", "[kid](old-name-aaaaaaa1/kid-kkkkkkk1.md) and [x](x-xxxxxxx1.md)\n"));
    w.put(
        "pages/old-name-aaaaaaa1/kid-kkkkkkk1.md",
        &page_text("KKKKKKK1", "Kid", "[up](../old-name-aaaaaaa1.md) and [grand](kid-kkkkkkk1/grand-ggggggg1.md)\n"),
    );
    w.put("pages/old-name-aaaaaaa1/kid-kkkkkkk1/grand-ggggggg1.md", &page_text("GGGGGGG1", "Grand", "[top](../../old-name-aaaaaaa1.md)\n"));
    w.put("pages/old-name-aaaaaaa1/data.csv", "a,b\n");
    w.put("pages/x-xxxxxxx1.md", &page_text("XXXXXXX1", "X", "[A](old-name-aaaaaaa1.md#h \"tip\") ![d](old-name-aaaaaaa1/data.csv)\n"));
    w.put("pages/loose.md", "see [grand](old-name-aaaaaaa1/kid-kkkkkkk1/grand-ggggggg1.md)\n");
}

// AT-L1-30-a
#[test]
fn at_l1_30_a_the_file_and_child_folder_get_the_new_slug_links_follow_and_it_is_one_undo_step() {
    let w = &mut W::new();
    scene(w);
    let before = w.tree();

    let r = w.ok("page.renameFile", json!({ "page": hid("AAAAAAA1") }));
    assert_eq!(r["page"], json!(hid("AAAAAAA1")));
    assert_eq!(r["path"], json!("pages/new-name-aaaaaaa1.md"), "new slug, same short id");
    let page = w.read("pages/new-name-aaaaaaa1.md");
    assert_eq!(r["rev"], json!(rev(&page)));
    let after = w.tree();
    assert!(!after.keys().any(|k| k.contains("old-name")), "nothing is left behind: {:?}", after.keys());
    for moved in ["kid-kkkkkkk1.md", "kid-kkkkkkk1/grand-ggggggg1.md", "data.csv"] {
        assert!(after.contains_key(&format!("pages/new-name-aaaaaaa1/{moved}")), "{moved}");
    }

    assert!(page.contains("(new-name-aaaaaaa1/kid-kkkkkkk1.md)") && page.contains("(x-xxxxxxx1.md)"), "{page}");
    let kid = w.read("pages/new-name-aaaaaaa1/kid-kkkkkkk1.md");
    assert!(kid.contains("(../new-name-aaaaaaa1.md)") && kid.contains("(kid-kkkkkkk1/grand-ggggggg1.md)"), "{kid}");
    let grand = w.read("pages/new-name-aaaaaaa1/kid-kkkkkkk1/grand-ggggggg1.md");
    assert!(grand.contains("(../../new-name-aaaaaaa1.md)"), "{grand}");
    let x = w.read("pages/x-xxxxxxx1.md");
    assert!(x.contains("(new-name-aaaaaaa1.md#h \"tip\")") && x.contains("(new-name-aaaaaaa1/data.csv)"), "{x}");
    assert_eq!(w.read("pages/loose.md"), "see [grand](new-name-aaaaaaa1/kid-kkkkkkk1/grand-ggggggg1.md)\n");

    let linked = ids(&r["updatedLinks"]);
    for tail in ["AAAAAAA1", "KKKKKKK1", "GGGGGGG1", "XXXXXXX1"] {
        assert!(linked.contains(&hid(tail)), "{tail} in {linked:?}");
    }
    assert_eq!(linked.len(), 5, "and the loose file: {linked:?}");
    let listed = w.ok("page.list", json!({ "parent": hid("AAAAAAA1") }));
    assert_eq!(listed["items"][0]["id"], json!(hid("KKKKKKK1")));

    let done = w.tree();
    assert_eq!(w.ok("edit.undo", json!({}))["undone"], json!("page.renameFile"));
    assert_eq!(w.tree(), before, "every path and every byte");
    w.ok("edit.redo", json!({}));
    assert_eq!(w.tree(), done);
}

// AT-L1-30-b
#[test]
fn at_l1_30_b_a_title_change_alone_renames_no_file() {
    let w = &mut W::new();
    let made = w.ok("page.create", json!({ "title": "First title" }));
    let (id, path) = (made["page"].as_str().unwrap().to_string(), made["path"].as_str().unwrap().to_string());
    w.ok("page.create", json!({ "title": "Child", "parent": id }));
    let paths: Vec<String> = w.tree().into_keys().collect();
    w.ok("page.rename", json!({ "page": id, "title": "Another title entirely" }));
    assert_eq!(w.tree().into_keys().collect::<Vec<_>>(), paths);
    assert!(w.ws.join(&path).exists());
}

#[test]
fn a_taken_name_is_refused_and_nothing_changes() {
    let w = &mut W::new();
    w.put("pages/old-aaaaaaa1.md", &page_text("AAAAAAA1", "New", ""));
    w.put("pages/new-aaaaaaa1.md", "squatter\n");
    let before = w.tree();
    let e = w.err("page.renameFile", json!({ "page": hid("AAAAAAA1") }));
    assert_eq!((code(&e), reason(&e).as_str()), ("invalid_params", "exists"), "{e}");
    assert_eq!(w.tree(), before);

    // A folder at the target name that holds something would become the page's children.
    std::fs::remove_file(w.ws.join("pages/new-aaaaaaa1.md")).unwrap();
    w.put("pages/new-aaaaaaa1/orphan.md", "orphan\n");
    let before = w.tree();
    let e = w.err("page.renameFile", json!({ "page": hid("AAAAAAA1") }));
    assert_eq!((code(&e), reason(&e).as_str()), ("invalid_params", "exists"), "{e}");
    assert_eq!(w.tree(), before);
}

#[test]
fn an_adopted_file_gains_its_short_id_and_keeps_its_identity() {
    let w = &mut W::new();
    w.put("pages/My Notes.md", "# Just notes\n");
    w.put("pages/l-mmmmmmm2.md", &page_text("MMMMMMM2", "L", "[n](My%20Notes.md)\n"));
    let items = w.ok("page.list", json!({}))["items"].as_array().unwrap().clone();
    let id = items.iter().find(|i| i["title"] == "My Notes").unwrap()["id"].as_str().unwrap().to_string();
    let before = w.tree();
    let r = w.ok("page.renameFile", json!({ "page": id }));
    let want = format!("pages/my-notes-{}.md", id[id.len() - 8..].to_ascii_lowercase());
    assert_eq!(r["path"], json!(want));
    let text = w.read(&want);
    assert!(text.contains(&format!("id: {id}")) && text.ends_with("# Just notes\n"), "{text}");
    let l = w.read("pages/l-mmmmmmm2.md");
    assert!(l.contains(&format!("({})", want.strip_prefix("pages/").unwrap())), "{l}");
    w.ok("edit.undo", json!({}));
    assert_eq!(w.tree(), before);
}

#[test]
fn a_folder_without_a_page_gets_a_page_that_keeps_its_id_and_children() {
    let w = &mut W::new();
    w.put("pages/Loose/idea.md", "idea\n");
    w.ok("workspace.rescan", json!({}));
    let before = w.tree();
    let items = w.ok("page.list", json!({}))["items"].clone();
    let node = items[0]["id"].clone();
    let r = w.ok("page.renameFile", json!({ "page": node }));
    let path = r["path"].as_str().unwrap().to_string();
    assert!(path.starts_with("pages/loose-"), "{path}");
    let text = w.read(&path);
    assert!(text.contains(&format!("id: {}\n", node.as_str().unwrap())) && text.contains("title: Loose\n"), "{text}");
    let after = w.tree();
    let kept = format!("{}/idea.md", path.strip_suffix(".md").unwrap());
    assert!(after[&kept].as_ref().unwrap().ends_with(b"idea\n"));
    assert_eq!(after.len(), 3, "the page, its folder and the file in it: {:?}", after.keys());
    let items = w.ok("page.list", json!({ "depth": 2 }))["items"].clone();
    assert_eq!((&items[0]["id"], items[0]["children"].as_array().unwrap().len()), (&node, 1));
    w.ok("edit.undo", json!({}));
    assert_eq!(w.tree(), before);
}

#[test]
fn a_name_that_already_matches_writes_nothing_and_keeps_the_rev() {
    let w = &mut W::new();
    let made = w.ok("page.create", json!({ "title": "Same" }));
    let id = made["page"].as_str().unwrap().to_string();
    let before = w.tree();
    let r = w.ok("page.renameFile", json!({ "page": id }));
    assert_eq!((&r["rev"], &r["path"]), (&made["rev"], &made["path"]));
    assert_eq!(r["updatedLinks"], json!([]));
    assert_eq!(w.tree(), before);
    assert_eq!(w.ok("edit.undo", json!({}))["undone"], json!("page.create"), "no undo step of its own");
}

#[test]
fn a_conflicted_page_or_linking_page_is_refused_and_nothing_changes() {
    let w = &mut W::new();
    let markers = "<<<<<<< a\none\n=======\ntwo\n>>>>>>> b\n";
    w.put("pages/old-aaaaaaa1.md", &page_text("AAAAAAA1", "New", markers));
    let before = w.tree();
    assert_eq!(code(&w.err("page.renameFile", json!({ "page": hid("AAAAAAA1") }))), "conflict");
    assert_eq!(w.tree(), before);

    w.put("pages/old-aaaaaaa1.md", &page_text("AAAAAAA1", "New", ""));
    w.put("pages/x-xxxxxxx1.md", &page_text("XXXXXXX1", "X", &format!("[a](old-aaaaaaa1.md)\n{markers}")));
    let before = w.tree();
    let e = w.err("page.renameFile", json!({ "page": hid("AAAAAAA1") }));
    assert_eq!(code(&e), "conflict");
    assert_eq!(e.details["path"], json!("pages/x-xxxxxxx1.md"));
    assert_eq!(w.tree(), before);
}

#[test]
fn a_stale_expected_rev_and_a_trashed_page_are_refused() {
    let w = &mut W::new();
    w.put("pages/old-aaaaaaa1.md", &page_text("AAAAAAA1", "New", ""));
    let e = w.err("page.renameFile", json!({ "page": hid("AAAAAAA1"), "expectedRev": "0000000000" }));
    assert_eq!(code(&e), "conflict");
    w.ok("page.trash", json!({ "page": hid("AAAAAAA1") }));
    assert_eq!(code(&w.err("page.renameFile", json!({ "page": hid("AAAAAAA1") }))), "not_found");
    assert!(w.ws.join("pages/old-aaaaaaa1.md").exists());
}

#[test]
fn a_case_only_rename_works_on_disk_and_undoes() {
    let w = &mut W::new();
    w.put("pages/Name-aaaaaaa1.md", &page_text("AAAAAAA1", "name", "[k](Name-aaaaaaa1/kid-kkkkkkk1.md)\n"));
    w.put("pages/Name-aaaaaaa1/kid-kkkkkkk1.md", &page_text("KKKKKKK1", "Kid", "[u](../Name-aaaaaaa1.md)\n"));
    let before = w.tree();
    let r = w.ok("page.renameFile", json!({ "page": hid("AAAAAAA1") }));
    assert_eq!(r["path"], json!("pages/name-aaaaaaa1.md"));
    let keys: Vec<String> = w.tree().into_keys().collect();
    assert_eq!(keys, ["pages/name-aaaaaaa1", "pages/name-aaaaaaa1.md", "pages/name-aaaaaaa1/kid-kkkkkkk1.md"]);
    assert_eq!(w.ok("edit.undo", json!({}))["undone"], json!("page.renameFile"));
    assert_eq!(w.tree(), before);
}

#[test]
fn renaming_a_page_whose_file_ends_in_capital_md_keeps_its_whole_child_folder() {
    let w = &mut W::new();
    w.put("pages/name-aaaaaaa1.MD", &page_text("AAAAAAA1", "name", "body\n"));
    w.put("pages/name-aaaaaaa1/kid-kkkkkkk1.md", &page_text("KKKKKKK1", "Kid", "no links\n"));
    w.put("pages/name-aaaaaaa1/kid-kkkkkkk1/grand-ggggggg1.md", &page_text("GGGGGGG1", "Grand", "[up](../../name-aaaaaaa1.MD)\n"));
    w.put("pages/name-aaaaaaa1/adopted.md", "no front matter\n");
    w.put("pages/name-aaaaaaa1/broken-bbbbbbb1.md", "---\n: [\n---\nbroken\n");
    w.put("pages/name-aaaaaaa1/data.csv", "a,b\n");
    let before = w.tree();

    let r = w.ok("page.renameFile", json!({ "page": hid("AAAAAAA1") }));
    assert_eq!(r["path"], json!("pages/name-aaaaaaa1.md"));
    let after = w.tree();
    let mut expected = before.clone();
    let root = expected.remove("pages/name-aaaaaaa1.MD").unwrap();
    expected.insert("pages/name-aaaaaaa1.md".to_string(), root);
    let grand = "pages/name-aaaaaaa1/kid-kkkkkkk1/grand-ggggggg1.md";
    let relinked = String::from_utf8(before[grand].clone().unwrap()).unwrap().replace("name-aaaaaaa1.MD", "name-aaaaaaa1.md");
    expected.insert(grand.to_string(), Some(relinked.into_bytes()));
    assert_eq!(after, expected, "nothing else changes and nothing is lost");

    w.ok("edit.undo", json!({}));
    assert_eq!(w.tree(), before);
}

#[test]
fn a_name_held_by_a_spelling_a_file_system_would_fold_together_is_taken() {
    let w = &mut W::new();
    w.put("pages/old-aaaaaaa1.md", &page_text("AAAAAAA1", "Strasse", ""));
    w.put("pages/Straße-aaaaaaa1.md", "squatter\n");
    let before = w.tree();
    let e = w.err("page.renameFile", json!({ "page": hid("AAAAAAA1") }));
    assert_eq!((code(&e), reason(&e).as_str()), ("invalid_params", "exists"), "{e}");
    assert_eq!(w.tree(), before);
}

// ---- a file system that ignores case ----

/// Full case folding, as far as the standard library gives it: `ß`, `ẞ` and `ss` are one name,
/// as are `ſ` and `s`, or the ligature `ﬁ` and `fi`.
fn fold(name: &str) -> String {
    name.to_lowercase().to_uppercase().to_lowercase()
}

/// An in-memory file system that finds names ignoring case and keeps the spelling a file was
/// first created with, even when written over.
#[derive(Clone, Default)]
struct Folding {
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    /// Refuse, once, to write this exact path.
    fail: Arc<Mutex<Option<String>>>,
}

impl Folding {
    fn spelled(&self, path: &str) -> Option<String> {
        self.files.lock().unwrap().keys().find(|k| fold(k) == fold(path)).cloned()
    }
    fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        self.files.lock().unwrap().clone()
    }
}

impl Files for Folding {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        Ok(self.spelled(path).and_then(|k| self.files.lock().unwrap().get(&k).cloned()))
    }
    fn list(&self, folder: &str) -> Result<Vec<DirEntry>, FileError> {
        let depth = folder.split('/').count();
        let mut out: BTreeMap<String, EntryKind> = BTreeMap::new();
        for k in self.files.lock().unwrap().keys() {
            let parts: Vec<&str> = k.split('/').collect();
            if parts.len() <= depth || fold(&parts[..depth].join("/")) != fold(folder) {
                continue;
            }
            let kind = if parts.len() == depth + 1 { EntryKind::File } else { EntryKind::Dir };
            out.insert(parts[depth].to_string(), kind);
        }
        Ok(out.into_iter().map(|(name, kind)| DirEntry { name, kind }).collect())
    }
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), FileError> {
        let mut fail = self.fail.lock().unwrap();
        if fail.as_deref() == Some(path) {
            *fail = None;
            return Err(FileError { path: path.to_string(), message: "simulated I/O error".into() });
        }
        drop(fail);
        let key = self.spelled(path).unwrap_or_else(|| path.to_string());
        self.files.lock().unwrap().insert(key, bytes.to_vec());
        Ok(())
    }
    fn remove(&mut self, path: &str) -> Result<(), FileError> {
        if let Some(k) = self.spelled(path) {
            self.files.lock().unwrap().remove(&k);
        }
        Ok(())
    }
}

fn folding() -> (Folding, Session) {
    let mut fs = Folding::default();
    fs.write("pages/Name-aaaaaaa1.md", page_text("AAAAAAA1", "name", "body\n").as_bytes()).unwrap();
    fs.write("pages/Name-aaaaaaa1/kid-kkkkkkk1.md", page_text("KKKKKKK1", "Kid", "[u](../Name-aaaaaaa1.md)\n").as_bytes()).unwrap();
    let s = Session::with_files(registry(), Box::new(fs.clone()));
    (fs, s)
}

#[test]
fn a_case_only_rename_loses_nothing_where_names_ignore_case() {
    let (fs, mut s) = folding();
    let before = fs.snapshot();
    s.run("page.renameFile", &json!({ "page": hid("AAAAAAA1") }), &Actor::app()).unwrap();
    let after = fs.snapshot();
    let names: Vec<&String> = after.keys().collect();
    assert_eq!(names, ["pages/name-aaaaaaa1.md", "pages/name-aaaaaaa1/kid-kkkkkkk1.md"]);
    assert_eq!(after["pages/name-aaaaaaa1.md"], before["pages/Name-aaaaaaa1.md"]);
    assert!(String::from_utf8_lossy(&after["pages/name-aaaaaaa1/kid-kkkkkkk1.md"]).contains("(../name-aaaaaaa1.md)"));

    s.run("edit.undo", &json!({}), &Actor::app()).unwrap();
    assert_eq!(fs.snapshot(), before);
    s.run("edit.redo", &json!({}), &Actor::app()).unwrap();
    assert_eq!(fs.snapshot(), after);
}

#[test]
fn a_case_only_rename_that_fails_half_way_puts_everything_back() {
    let (fs, mut s) = folding();
    let before = fs.snapshot();
    *fs.fail.lock().unwrap() = Some("pages/name-aaaaaaa1.md".to_string());
    s.run("page.renameFile", &json!({ "page": hid("AAAAAAA1") }), &Actor::app()).unwrap_err();
    assert_eq!(fs.snapshot(), before);
    assert!(!s.can_undo());
}

#[test]
fn names_that_only_full_case_folding_makes_equal_lose_nothing() {
    for (old, slug) in [("Straße", "strasse"), ("STRAẞE", "strasse"), ("ſun", "sun"), ("ﬁn", "fin")] {
        let mut fs = Folding::default();
        fs.write(&format!("pages/{old}-aaaaaaa1.md"), page_text("AAAAAAA1", old, "body\n").as_bytes()).unwrap();
        fs.write(&format!("pages/{old}-aaaaaaa1/kid-kkkkkkk1.md"), page_text("KKKKKKK1", "Kid", "kid\n").as_bytes()).unwrap();
        fs.write(&format!("pages/{old}-aaaaaaa1/data.csv"), b"a,b\n").unwrap();
        let before = fs.snapshot();
        let mut s = Session::with_files(registry(), Box::new(fs.clone()));
        s.run("page.renameFile", &json!({ "page": hid("AAAAAAA1") }), &Actor::app()).unwrap();
        let after = fs.snapshot();
        let renamed: BTreeMap<String, Vec<u8>> = before.iter().map(|(k, v)| (k.replace(old, slug), v.clone())).collect();
        assert_eq!(after, renamed, "{old}");
        s.run("edit.undo", &json!({}), &Actor::app()).unwrap();
        assert_eq!(fs.snapshot(), before, "{old}");
        s.run("edit.redo", &json!({}), &Actor::app()).unwrap();
        assert_eq!(fs.snapshot(), after, "{old}");
    }
}

/// On macOS `Café.md` and the folder `Café` can code the `é` differently, and one name then opens
/// the other: the folder is a node of its own, but its file would be the other page. Where the two
/// names are apart (Linux), the commands succeed and must leave the other page alone all the same.
#[test]
fn writing_a_folder_node_never_touches_a_page_whose_name_codes_an_accent_differently() {
    for (id, extra) in [("page.renameFile", json!({})), ("page.rename", json!({ "title": "Tea" })), ("page.trash", json!({}))] {
        let w = &mut W::new();
        w.put("pages/Caf\u{e9}.md", "another page\n");
        w.put("pages/Cafe\u{301}/idea.md", "idea\n");
        w.ok("workspace.rescan", json!({}));
        let items = w.ok("page.list", json!({}))["items"].clone();
        let node = items.as_array().unwrap().iter().find(|i| i["title"] == json!("Cafe\u{301}")).unwrap_or_else(|| panic!("{items}"))["id"].clone();
        let mut params = extra;
        params["page"] = node;
        let _ = w.s.run(id, &params, &Actor::app());
        assert_eq!(w.read("pages/Caf\u{e9}.md"), "another page\n", "{id}");
        let ideas = w.tree().iter().filter(|(k, v)| k.ends_with("/idea.md") && v.as_ref().unwrap().ends_with(b"idea\n")).count();
        assert_eq!(ideas, 1, "{id}");
    }
}
