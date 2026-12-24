//! Acceptance tests of US-L1-19: order keys after merges. Two clones are two folders with their
//! own session; they are merged file by file with a three-way line merge, as Git does it, each
//! from its own side, and both must then list the same order (AT-L1-19-a). A move into a place
//! crowded with long keys writes the moved page only (AT-L1-19-b).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use notecraft_engine::{Actor, Session};
use serde_json::{Value, json};

use crate::merge3::merge3;
use crate::support::*;

struct W {
    _dir: TempDir,
    project: PathBuf,
    ws: PathBuf,
    s: Session,
}

/// Page files (workspace-relative path to text).
type Files = BTreeMap<String, String>;

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), &target).unwrap();
        }
    }
}

fn walk(root: &Path, cur: &Path, out: &mut Files) {
    let Ok(rd) = std::fs::read_dir(cur) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(root, &p, out);
        } else {
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            out.insert(rel, std::fs::read_to_string(&p).unwrap());
        }
    }
}

impl W {
    fn new() -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Session::new(registry());
        let made = s.run("workspace.create", &path_param(&project), &Actor::app()).unwrap();
        let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
        W { _dir: dir, project, ws, s }
    }

    fn clone_workspace(&self) -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        copy_dir(&self.project, &project);
        let mut s = Session::new(registry());
        let r = s.run("workspace.open", &path_param(&project), &Actor::app()).unwrap();
        let ws = PathBuf::from(r["path"].as_str().unwrap()).join("notecraft");
        W { _dir: dir, project, ws, s }
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.s.run(id, &params, &Actor::app()).unwrap_or_else(|e| panic!("{id} {params} failed: {e}"))
    }

    fn create(&mut self, title: &str, after: Option<&str>) -> String {
        let mut p = json!({ "title": title });
        if let Some(a) = after {
            p["after"] = json!(a);
        }
        self.ok("page.create", p)["page"].as_str().unwrap().to_string()
    }

    fn list(&mut self) -> Vec<String> {
        let r = self.ok("page.list", json!({}));
        r["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect()
    }

    fn files(&self) -> Files {
        let mut out = Files::new();
        walk(&self.ws, &self.ws.join("pages"), &mut out);
        out
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.ws.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// The `order` value of the page `id`.
    fn key(&self, id: &str) -> String {
        let files = self.files();
        let text = files.values().find(|t| t.contains(&format!("id: {id}\n"))).unwrap_or_else(|| panic!("no file for {id}"));
        text.lines().find_map(|l| l.strip_prefix("order: ")).unwrap_or_else(|| panic!("no order: {text}")).to_string()
    }
}

/// The merge of `theirs` into `ours`, file by file, as Git does it: a conflict is an error.
fn merge_trees(base: &Files, ours: &Files, theirs: &Files) -> Result<Files, String> {
    let paths: BTreeSet<&String> = base.keys().chain(ours.keys()).chain(theirs.keys()).collect();
    let mut out = Files::new();
    for path in paths {
        let (b, o, t) = (base.get(path), ours.get(path), theirs.get(path));
        let merged = if o == t || t == b {
            o.cloned()
        } else if o == b {
            t.cloned()
        } else {
            match (b, o, t) {
                (Some(b), Some(o), Some(t)) => Some(merge3(b, o, t).map_err(|e| format!("{path}: {e}"))?),
                _ => return Err(format!("{path}: added or removed on both sides, differently")),
            }
        };
        if let Some(m) = merged {
            out.insert(path.clone(), m);
        }
    }
    Ok(out)
}

/// Each clone pulls the other; both must merge without conflict and end with the same files.
fn sync(base: &Files, a: &mut W, b: &mut W) {
    let (left, right) = (a.files(), b.files());
    let into_a = merge_trees(base, &left, &right).unwrap_or_else(|e| panic!("conflict on a: {e}"));
    let into_b = merge_trees(base, &right, &left).unwrap_or_else(|e| panic!("conflict on b: {e}"));
    for (w, merged) in [(&mut *a, &into_a), (&mut *b, &into_b)] {
        for gone in w.files().keys().filter(|p| !merged.contains_key(*p)) {
            std::fs::remove_file(w.ws.join(gone)).unwrap();
        }
        for (path, text) in merged {
            w.put(path, text);
        }
    }
    assert_eq!(a.files(), b.files());
}

fn changed(before: &Files, after: &Files) -> usize {
    before.keys().chain(after.keys()).collect::<BTreeSet<_>>().into_iter().filter(|p| before.get(*p) != after.get(*p)).count()
}

fn sorted(mut ids: [String; 2]) -> [String; 2] {
    ids.sort();
    ids
}

/// Two clones that each created a page after the first of `[A, B]`, merged: `[A, X, Y, B]` with
/// `X` and `Y` on one key.
fn tied() -> (W, W, [String; 4]) {
    let mut a = W::new();
    let first = a.create("A", None);
    let last = a.create("B", None);
    let mut b = a.clone_workspace();
    let base = a.files();
    let one = a.create("Same title", Some(&first));
    let two = b.create("Same title", Some(&first));
    assert_eq!(a.key(&one), b.key(&two), "both clones compute the same key from the same neighbours");
    let names: BTreeSet<String> = a.files().into_keys().chain(b.files().into_keys()).collect();
    assert_eq!(names.len(), 4, "but the file names differ: {names:?}");
    sync(&base, &mut a, &mut b);
    let [x, y] = sorted([one, two]);
    (a, b, [first, x, y, last])
}

// ---- AT-L1-19-a ----

#[test]
fn at_l1_19_a_two_clones_that_create_a_page_at_the_same_place_merge_and_agree() {
    let (mut a, mut b, ids) = tied();
    assert_eq!(a.list(), ids, "equal keys are ordered by id");
    assert_eq!(b.list(), ids);
}

#[test]
fn at_l1_19_a_two_clones_that_move_pages_to_the_same_place_merge_and_agree() {
    let mut a = W::new();
    let ids: Vec<String> = ["A", "B", "C", "D", "E"].iter().map(|t| a.create(t, None)).collect();
    let mut b = a.clone_workspace();
    let base = a.files();
    a.ok("page.move", json!({ "page": ids[3], "after": ids[0] }));
    b.ok("page.move", json!({ "page": ids[4], "after": ids[0] }));
    sync(&base, &mut a, &mut b);
    let [x, y] = sorted([ids[3].clone(), ids[4].clone()]);
    let expected = vec![ids[0].clone(), x, y, ids[1].clone(), ids[2].clone()];
    assert_eq!(a.list(), expected);
    assert_eq!(b.list(), expected);

    // The same page moved to the same place on both clones: the same line, no conflict.
    let base = a.files();
    a.ok("page.move", json!({ "page": ids[2], "before": ids[0] }));
    b.ok("page.move", json!({ "page": ids[2], "before": ids[0] }));
    sync(&base, &mut a, &mut b);
    assert_eq!(a.list(), b.list());
    assert_eq!(a.list().first(), Some(&ids[2]));
}

#[test]
fn at_l1_19_a_two_clones_that_move_between_tied_pages_rewrite_the_same_neighbour_the_same_way() {
    let (mut a, _, [first, x, y, last]) = tied();
    let one = a.create("One", Some(&last));
    let two = a.create("Two", Some(&one));
    let mut b = a.clone_workspace();
    let base = a.files();
    let ra = a.ok("page.move", json!({ "page": one, "after": x }));
    let rb = b.ok("page.move", json!({ "page": two, "after": x }));
    assert_eq!(ra["updatedOrder"], rb["updatedOrder"]);
    sync(&base, &mut a, &mut b);
    let shown = a.list();
    assert_eq!(b.list(), shown);
    let [p, q] = sorted([one, two]);
    assert_eq!(shown, [first, x, p, q, y, last]);
}

#[test]
fn a_later_move_resolves_equal_keys_with_the_fewest_rewrites() {
    // Moving one of the tied pages rewrites it and nothing else.
    let (mut a, _, [first, x, y, last]) = tied();
    let before = a.files();
    let r = a.ok("page.move", json!({ "page": y, "before": x }));
    assert_eq!(r["updatedOrder"], json!([]));
    assert_eq!(changed(&before, &a.files()), 1);
    assert_eq!(a.list(), [first.clone(), y.clone(), x.clone(), last.clone()]);
    assert_ne!(a.key(&x), a.key(&y));

    // Placing a third page between them needs one neighbour rewritten, not two.
    let (mut a, _, [first, x, y, last]) = tied();
    let c = a.create("C", None);
    let before = a.files();
    let r = a.ok("page.move", json!({ "page": c, "after": x }));
    assert_eq!(r["updatedOrder"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(changed(&before, &a.files()), 2);
    assert_eq!(a.list(), [first, x, c, y, last]);
}

// ---- AT-L1-19-b ----

#[test]
fn at_l1_19_b_a_move_into_a_place_with_long_keys_rewrites_only_the_moved_page() {
    let mut w = W::new();
    let first = w.create("A", None);
    let end = w.create("B", None);
    let mut newest = first.clone();
    let mut previous = end.clone();
    for i in 0..300 {
        previous = std::mem::replace(&mut newest, w.create(&format!("P{i}"), Some(&first)));
    }
    assert!(w.key(&newest).len() > 30, "the keys grew: {}", w.key(&newest));
    for (after, before) in [(&first, &newest), (&newest, &previous)] {
        let tail = w.create("Mover", None);
        let files = w.files();
        let r = w.ok("page.move", json!({ "page": tail, "after": after }));
        assert_eq!(r["updatedOrder"], json!([]), "{r}");
        assert_eq!(changed(&files, &w.files()), 1, "only the moved page's file");
        let shown = w.list();
        let at = shown.iter().position(|i| *i == tail).unwrap();
        assert_eq!((&shown[at - 1], &shown[at + 1]), (after, before));
    }
}

// ---- AT-L1-19-c ----

#[test]
fn at_l1_19_c_create_after_a_page_that_shares_its_key_lands_exactly_there() {
    let (mut a, _, [first, x, y, last]) = tied();
    let before = a.files();
    let r = a.ok("page.create", json!({ "title": "Between", "after": x }));
    let new = r["page"].as_str().unwrap().to_string();
    assert_eq!(a.list(), [first, x.clone(), new.clone(), y.clone(), last]);
    let updated: Vec<String> = r["updatedOrder"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    assert!(!updated.is_empty() && updated.iter().all(|i| *i == x || *i == y), "{r}");
    // The new file and the neighbours named, nothing else.
    let after = a.files();
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!(before.iter().filter(|(p, t)| after.get(*p) != Some(t)).count(), updated.len());
    a.ok("edit.undo", json!({}));
    assert_eq!(a.files(), before, "one step");
}

#[test]
fn at_l1_19_c_create_after_a_page_without_a_key_gives_keys_and_says_so() {
    let mut w = W::new();
    for (i, title) in ["A", "B", "C"].into_iter().enumerate() {
        w.put(&format!("pages/k{i}-kkkkkkk{i}.md"), &format!("---\nid: 01JDX3Q5A0Z9V8K3F9KKKKKKK{i}\ntitle: {title}\n---\n"));
    }
    let ids = w.list();
    let r = w.ok("page.create", json!({ "title": "New", "after": ids[1] }));
    let new = r["page"].as_str().unwrap().to_string();
    assert_eq!(w.list(), [ids[0].clone(), ids[1].clone(), new, ids[2].clone()]);
    assert_eq!(r["updatedOrder"], json!([ids[0], ids[1]]));
}

/// file-format §4.3: equal keys are ordered by id, not by file name.
#[test]
fn equal_keys_are_ordered_by_id_when_the_file_names_sort_the_other_way() {
    let mut w = W::new();
    let (low, high) = ("01JDX3Q5A0Z9V8K3F9NNNNNNN1", "01JDX3Q5A0Z9V8K3F9NNNNNNN2");
    w.put("pages/a-nnnnnnn2.md", &format!("---\nid: {high}\ntitle: A\norder: m\n---\n"));
    w.put("pages/z-nnnnnnn1.md", &format!("---\nid: {low}\ntitle: Z\norder: m\n---\n"));
    assert_eq!(w.list(), [low, high]);
    let r = w.ok("page.create", json!({ "title": "Mid", "after": low }));
    assert_eq!(w.list(), [low, r["page"].as_str().unwrap(), high]);
}

// ---- hostile ----

#[test]
fn hostile_keys_read_from_files_are_listed_and_moved_without_failing() {
    let mut w = W::new();
    let long = "a".repeat(32 * 1024);
    let keys = ["m", "m", "m", "\"a-b\"", "\"é\"", "a0", "\"\"", long.as_str()];
    let ids: Vec<String> = (0..keys.len()).map(|i| format!("01JDX3Q5A0Z9V8K3F9HHHHHHH{}", i + 1)).collect();
    for (i, (id, key)) in ids.iter().zip(keys).enumerate() {
        w.put(&format!("pages/h{i}-hhhhhhh{}.md", i + 1), &format!("---\nid: {id}\ntitle: H{i}\norder: {key}\n---\n"));
    }
    assert_eq!(w.list(), ids, "equal keys by id, then the unusable ones as keyless, by title");
    for at in [1, 5, 7] {
        let page = w.create(&format!("New {at}"), None);
        let shown = w.list();
        let anchor = shown.iter().filter(|i| **i != page).nth(at).unwrap().clone();
        w.ok("page.move", json!({ "page": page, "after": anchor }));
        let shown = w.list();
        let pos = shown.iter().position(|i| *i == page).unwrap();
        assert_eq!(shown[pos - 1], anchor);
    }
}
