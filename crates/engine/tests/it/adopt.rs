//! Acceptance tests of US-L1-17 (adopt foreign Markdown files): a foreign file shows at its
//! folder's place (AT-a), two clones write the same id and front matter (AT-b), dot folders are
//! never listed, written or removed (AT-c), and `workspace.rescan` picks up outside changes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use notecraft_engine::{Actor, CmdError, Session, adopted_id};
use serde_json::{Value, json};

use crate::support::*;

struct W {
    _dir: TempDir,
    project: PathBuf,
    ws: PathBuf,
    ws_id: String,
    s: Session,
}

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

impl W {
    fn new() -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Session::new(registry());
        let made = s.run("workspace.create", &path_param(&project), &Actor::app()).unwrap();
        let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
        let ws_id = made["workspace"].as_str().unwrap().to_string();
        W { _dir: dir, project, ws, ws_id, s }
    }

    /// A second clone: the same files in another folder, opened by another session.
    fn clone_workspace(&self) -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        copy_dir(&self.project, &project);
        let mut s = Session::new(registry());
        let r = s.run("workspace.open", &path_param(&project), &Actor::app()).unwrap();
        let ws = PathBuf::from(r["path"].as_str().unwrap()).join("notecraft");
        W { _dir: dir, project, ws, ws_id: self.ws_id.clone(), s }
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.s.run(id, &params, &Actor::app()).unwrap_or_else(|e| panic!("{id} {params} failed: {e}"))
    }

    fn err(&mut self, id: &str, params: Value) -> CmdError {
        self.s.run(id, &params, &Actor::app()).expect_err("the command should fail")
    }

    fn put(&self, rel: &str, bytes: &[u8]) {
        let p = self.ws.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    fn text(&self, rel: &str) -> String {
        std::fs::read_to_string(self.ws.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    fn id_of(&self, rel: &str) -> String {
        adopted_id(&self.ws_id, rel).to_string()
    }

    fn reopen(&mut self) -> Value {
        self.ok("workspace.close", json!({}));
        let mut s = Session::new(registry());
        let r = s.run("workspace.open", &path_param(&self.project), &Actor::app()).unwrap();
        self.s = s;
        r
    }

    /// `page.list` to full depth, as `title` to (`id`, parent title).
    fn tree(&mut self) -> BTreeMap<String, (String, String)> {
        fn walk(items: &[Value], parent: &str, out: &mut BTreeMap<String, (String, String)>) {
            for i in items {
                let title = i["title"].as_str().unwrap().to_string();
                out.insert(title.clone(), (i["id"].as_str().unwrap().to_string(), parent.to_string()));
                if let Some(c) = i["children"].as_array() {
                    walk(c, &title, out);
                }
            }
        }
        let r = self.ok("page.list", json!({ "depth": 64 }));
        let mut out = BTreeMap::new();
        walk(r["items"].as_array().unwrap(), "", &mut out);
        out
    }

    /// Every file of the workspace folder, `.cache` and `.local` left out.
    fn files(&self) -> BTreeMap<String, Vec<u8>> {
        tree(&self.ws)
            .into_iter()
            .filter(|(p, _)| !p.starts_with(".cache") && !p.starts_with(".local"))
            .filter_map(|(p, e)| if let Entry::File { bytes, .. } = e { Some((p, bytes)) } else { None })
            .collect()
    }

    fn page_block(&mut self, page: &str, n: usize) -> String {
        let r = self.ok("page.get", json!({ "page": page, "format": "blocks" }));
        r["blocks"][n]["block"].as_str().unwrap().to_string()
    }

    fn set_block(&mut self, page: &str, n: usize, markdown: &str) {
        let block = self.page_block(page, n);
        self.ok("block.setText", json!({ "page": page, "block": block, "markdown": markdown }));
    }
}

fn front_matter(text: &str) -> Vec<String> {
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("---"), "{text:?}");
    lines.take_while(|l| *l != "---").map(str::to_string).collect()
}

// ---- AT-L1-17-a ----

#[test]
fn at_l1_17_a_a_foreign_file_shows_at_its_folders_place_and_opening_writes_nothing() {
    let mut w = W::new();
    let parent = w.ok("page.create", json!({ "title": "Project" }));
    let folder = parent["path"].as_str().unwrap().trim_end_matches(".md").to_string();
    w.put("pages/notes.md", b"plain\n");
    w.put(&format!("{folder}/notes.md"), b"under a page\n");
    w.put("pages/Loose Folder/Deep/idea.md", b"idea\n");
    w.put("pages/empty-folder/only.txt", b"not a page\n");
    let before = w.files();
    w.reopen();
    let tree = w.tree();
    let root = w.id_of("notes.md");
    assert_eq!(tree["notes"].0.len(), 26);
    let under = w.id_of(&format!("{}/notes.md", folder.trim_start_matches("pages/")));
    let items = w.ok("page.list", json!({ "parent": parent["page"] }));
    assert_eq!(items["items"][0]["id"], json!(under), "the file sits under its folder's page: {items}");
    let roots = w.ok("page.list", json!({}));
    assert!(roots["items"].as_array().unwrap().iter().any(|i| i["id"] == json!(root)), "{roots}");
    // A folder without a page is an untitled page named after the folder (file-format §2.0).
    assert_eq!(tree["Loose Folder"].1, "");
    assert_eq!(tree["Deep"].1, "Loose Folder");
    assert_eq!(tree["idea"].1, "Deep");
    assert_eq!(tree["idea"].0, w.id_of("Loose Folder/Deep/idea.md"));
    assert!(!tree.contains_key("empty-folder"), "a folder with no page in it is not a node: {tree:?}");
    assert_eq!(w.files(), before, "opening and listing write nothing, and no name changes");
}

#[test]
fn a_folder_without_a_page_becomes_a_page_only_when_a_command_writes_it() {
    let mut w = W::new();
    w.put("pages/Loose/idea.md", b"idea\n");
    w.reopen();
    let id = w.tree()["Loose"].0.clone();
    assert_eq!(id, w.id_of("Loose.md"));
    assert_eq!(w.ok("page.get", json!({ "page": id }))["markdown"], json!(""));
    assert!(!w.ws.join("pages/Loose.md").exists(), "reading writes nothing");
    let gone = w.err("page.delete", json!({ "page": id, "path": "pages/Loose.md" }));
    assert_eq!(gone.code.as_str(), "invalid_params", "there is no file to delete");
    assert!(w.ws.join("pages/Loose/idea.md").exists());

    w.ok("page.rename", json!({ "page": id, "title": "Kept" }));
    assert!(w.text("pages/Loose.md").starts_with(&format!("---\nid: {id}\ntitle: Kept\n")));
    assert_eq!(w.tree()["Kept"].0, id);
    assert_eq!(w.tree()["idea"].1, "Kept");
    w.ok("edit.undo", json!({}));
    assert!(!w.ws.join("pages/Loose.md").exists() && w.ws.join("pages/Loose/idea.md").exists());
}

#[test]
fn a_folder_without_a_page_can_be_moved_with_its_content() {
    let mut w = W::new();
    let target = w.ok("page.create", json!({ "title": "Target" }));
    w.put("pages/Loose/idea.md", b"idea\n");
    w.reopen();
    let id = w.id_of("Loose.md");
    let r = w.ok("page.move", json!({ "page": id, "parent": target["page"] }));
    let path = r["path"].as_str().unwrap().to_string();
    assert!(w.text(&path).contains(&format!("id: {id}\n")), "the id is fixed by this first write");
    assert_eq!(w.tree()["Loose"], (id.clone(), "Target".to_string()));
    assert_eq!(w.tree()["idea"].1, "Loose");
    assert!(!w.ws.join("pages/Loose").exists());
}

#[test]
fn a_folder_node_never_writes_over_a_file_whose_name_differs_only_in_case() {
    let mut w = W::new();
    let parent = w.ok("page.create", json!({ "title": "Parent" }));
    let child = w.ok("page.create", json!({ "title": "Child", "parent": parent["page"] }));
    w.put("pages/notes.md", b"mine\n");
    w.put("pages/Notes/x.md", b"x\n");
    w.reopen();
    // On a case-insensitive file system `pages/Notes.md` is `pages/notes.md`.
    let node = w.id_of("Notes.md");
    assert_eq!(w.tree()["Notes"].0, node);
    assert_eq!(w.ok("page.get", json!({ "page": node }))["markdown"], json!(""));
    let rev = w.ok("page.get", json!({ "page": node, "format": "source" }))["rev"].clone();
    let before = w.files();
    for (id, params) in [
        ("page.rename", json!({ "page": node, "title": "Other" })),
        ("page.trash", json!({ "page": node })),
        ("block.insert", json!({ "page": node, "type": "paragraph", "markdown": "more" })),
        ("page.move", json!({ "page": node, "parent": parent["page"] })),
        ("page.setMarkdown", json!({ "page": node, "text": format!("---\nid: {node}\n---\nmore\n"), "expectedRev": rev })),
    ] {
        let e = w.err(id, params);
        assert_eq!((e.code.as_str(), e.details.get("reason").and_then(Value::as_str)), ("io", Some("exists")), "{id}: {e}");
    }
    assert_eq!(w.files(), before, "nothing was written");
    w.ok("page.move", json!({ "page": child["page"], "parent": null }));
    // By name: where case does not matter, `Notes.md` is there as `notes.md`.
    let names: Vec<_> = std::fs::read_dir(w.ws.join("pages")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(!names.iter().any(|n| n == "Notes.md"), "a move next to the node leaves it alone: {names:?}");
    assert_eq!(w.text("pages/notes.md").lines().last(), Some("mine"));
}

#[test]
fn a_folder_named_database_does_not_stop_a_move_next_to_it() {
    for name in ["database", "Database"] {
        let mut w = W::new();
        let parent = w.ok("page.create", json!({ "title": "Parent" }));
        let child = w.ok("page.create", json!({ "title": "Child", "parent": parent["page"] }));
        w.put(&format!("pages/{name}/notes.md"), b"notes\n");
        w.reopen();
        let moved = w.ok("page.move", json!({ "page": child["page"], "parent": null }));
        assert!(w.ws.join(moved["path"].as_str().unwrap()).exists());
        assert!(!w.ws.join(format!("pages/{name}.md")).exists(), "{name}");
        let node = w.id_of(&format!("{name}.md"));
        let e = w.err("page.move", json!({ "page": child["page"], "after": node }));
        assert_eq!(e.details["reason"].as_str(), Some("reserved_name"), "{e}");
    }
}

/// Names the store refuses can only be made where the file system allows them.
#[cfg(unix)]
#[test]
fn foreign_names_the_store_refuses_do_not_break_the_tree() {
    let mut w = W::new();
    w.put("pages/fine.md", b"fine\n");
    for name in ["Meeting: notes", "con", "trailing."] {
        w.put(&format!("pages/{name}/inside.md"), b"inside\n");
    }
    w.put("pages/Re: plan.md", b"plan\n");
    let before = w.files();
    w.reopen();
    assert_eq!(w.tree().keys().collect::<Vec<_>>(), ["fine"]);
    let r = w.ok("workspace.rescan", json!({}));
    assert_eq!((&r["added"], &r["changed"]), (&json!([]), &json!([])), "{r}");
    assert_eq!(w.files(), before);
}

// ---- AT-L1-17-b ----

/// A three-way merge by lines, as a line-based `git merge` does it: each side is its changes to
/// `base`, and two changes that overlap or touch and differ are a conflict.
fn merge3(base: &str, ours: &str, theirs: &str) -> Result<String, String> {
    let lines = |s: &str| s.split_inclusive('\n').map(str::to_string).collect::<Vec<_>>();
    let base = lines(base);
    // Changes as (start, end, replacement) over `base`, from a longest common subsequence.
    let changes = |side: Vec<String>| {
        let (n, m) = (base.len(), side.len());
        let mut len = vec![vec![0usize; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                len[i][j] = if base[i] == side[j] { len[i + 1][j + 1] + 1 } else { len[i + 1][j].max(len[i][j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        let mut out: Vec<(usize, usize, Vec<String>)> = Vec::new();
        let mut open: Option<(usize, Vec<String>)> = None;
        while i < n || j < m {
            if i < n && j < m && base[i] == side[j] {
                if let Some((s, r)) = open.take() {
                    out.push((s, i, r));
                }
                i += 1;
                j += 1;
            } else if j < m && (i == n || len[i][j + 1] >= len[i + 1][j]) {
                open.get_or_insert((i, Vec::new())).1.push(side[j].clone());
                j += 1;
            } else {
                open.get_or_insert((i, Vec::new()));
                i += 1;
            }
        }
        if let Some((s, r)) = open {
            out.push((s, i, r));
        }
        out
    };
    let mut all = changes(lines(ours));
    for t in changes(lines(theirs)) {
        if all.contains(&t) {
            continue;
        }
        if all.iter().any(|a| a.0 <= t.1 && t.0 <= a.1) {
            return Err(format!("conflict at base lines {}..{}", t.0, t.1));
        }
        all.push(t);
    }
    all.sort();
    let mut out = String::new();
    let mut at = 0;
    for (start, end, repl) in all {
        base[at..start].iter().for_each(|l| out.push_str(l));
        repl.iter().for_each(|l| out.push_str(l));
        at = end;
    }
    base[at..].iter().for_each(|l| out.push_str(l));
    Ok(out)
}

const FOREIGN: &str = "# Notes\n\nfirst paragraph\n\nsecond paragraph\n\nthird paragraph\n";

fn pair() -> (W, W, String) {
    let mut a = W::new();
    a.put("pages/notes.md", FOREIGN.as_bytes());
    a.reopen();
    let b = a.clone_workspace();
    let id = a.id_of("notes.md");
    (a, b, id)
}

#[test]
fn at_l1_17_b_two_clones_write_the_same_front_matter_and_the_bodies_merge() {
    let (mut a, mut b, id) = pair();
    a.set_block(&id, 2, "second, edited on one clone");
    // The clocks differ: nothing in the front matter may depend on the time of the write.
    std::thread::sleep(std::time::Duration::from_millis(1_100));
    b.set_block(&id, 3, "third, edited on the other clone");
    let (ours, theirs) = (a.text("pages/notes.md"), b.text("pages/notes.md"));
    assert_eq!(front_matter(&ours), front_matter(&theirs));
    assert!(front_matter(&ours).contains(&format!("id: {id}")));
    let merged = merge3(FOREIGN, &ours, &theirs).unwrap_or_else(|e| panic!("{e}\n{ours}\n{theirs}"));
    assert_eq!(merged.matches("---\n").count(), 2, "one front matter: {merged}");
    assert!(merged.contains("edited on one clone") && merged.contains("edited on the other clone"), "{merged}");
}

#[test]
fn at_l1_17_b_a_rename_and_a_move_write_the_same_id_and_differ_only_in_their_own_key() {
    let (mut a, mut b, id) = pair();
    let target = b.ok("page.create", json!({ "title": "Target" }));
    a.ok("page.rename", json!({ "page": id, "title": "Renamed" }));
    let moved = b.ok("page.move", json!({ "page": id, "parent": target["page"] }));
    let ours = front_matter(&a.text("pages/notes.md"));
    let theirs = front_matter(&b.text(moved["path"].as_str().unwrap()));
    assert_eq!(ours[0], format!("id: {id}"));
    assert_eq!(ours[0], theirs[0]);
    let (x, y): (BTreeSet<_>, BTreeSet<_>) = (ours.iter().collect(), theirs.iter().collect());
    let differ: Vec<&str> = x.symmetric_difference(&y).map(|l| l.split(':').next().unwrap()).collect();
    assert!(differ.iter().all(|k| *k == "title" || *k == "order"), "only the keys each command sets: {ours:?} / {theirs:?}");
}

// ---- AT-L1-17-c ----

const DOT: [&str; 3] = [".sync", ".obsidian", ".tools"];

#[test]
fn at_l1_17_c_dot_folders_are_never_listed_written_or_removed() {
    let mut w = W::new();
    let parent = w.ok("page.create", json!({ "title": "Parent" }));
    let other = w.ok("page.create", json!({ "title": "Other" }));
    let folder = parent["path"].as_str().unwrap().trim_end_matches(".md").to_string();
    w.put(&format!("{folder}/child.md"), b"child\n");
    let mut kept = Vec::new();
    for dot in DOT {
        for base in [String::new(), "pages/".to_string(), format!("{folder}/"), "pages/Only Dot/".to_string()] {
            let rel = format!("{base}{dot}/deep/hidden.md");
            w.put(&rel, b"keep me\n");
            // A leftover that looks like a crash temporary is not ours to clean either.
            let temp = format!("{base}{dot}/.hidden.md.1-2.craft_tmp");
            w.put(&temp, b"keep me too\n");
            kept.extend([rel, temp]);
        }
    }
    let dot_files =
        |w: &W| -> BTreeMap<String, Vec<u8>> { w.files().into_iter().filter(|(p, _)| p.split('/').any(|part| DOT.contains(&part))).collect() };
    let hidden = dot_files(&w);
    assert_eq!(hidden.len(), kept.len(), "{:?}", hidden.keys());
    w.reopen();
    let tree = w.tree();
    assert!(!tree.contains_key("hidden") && !tree.contains_key("Only Dot"), "{tree:?}");
    assert!(DOT.iter().all(|d| !tree.contains_key(*d)));
    let info = w.ok("workspace.info", json!({}));
    assert_eq!(info["pages"], json!(3), "parent, other and child; nothing in a dot folder: {info}");
    assert_eq!(w.ok("workspace.rescan", json!({}))["added"], json!([]));

    w.ok("page.trash", json!({ "page": parent["page"] }));
    w.ok("page.emptyTrash", json!({}));
    w.ok("page.trash", json!({ "page": other["page"] }));
    w.ok("page.delete", json!({ "page": other["page"] }));
    w.reopen();
    assert_eq!(dot_files(&w), hidden, "nothing in a dot folder is added, removed or changed");
    assert!(!w.ws.join(format!("{folder}/child.md")).exists(), "the child went");
    assert!(w.ws.join(&folder).is_dir(), "the folder of the parent stays with its dot folders");
}

// ---- workspace.rescan ----

#[test]
fn rescan_reports_outside_changes_and_adopts_new_files_without_writing_them() {
    let mut w = W::new();
    let made = w.ok("page.create", json!({ "title": "Mine" }));
    let mine = made["path"].as_str().unwrap().to_string();
    w.put("pages/gone.md", b"gone\n");
    w.reopen();
    let quiet = w.ok("workspace.rescan", json!({}));
    for key in ["changed", "added", "removed", "conflicts"] {
        assert_eq!(quiet[key], json!([]), "{key}: {quiet}");
    }
    w.ok("page.rename", json!({ "page": made["page"], "title": "Still mine" }));
    assert_eq!(w.ok("workspace.rescan", json!({}))["changed"], json!([]), "its own writes are not outside changes");

    w.put(&mine, b"---\ntitle: Changed outside\n---\n");
    w.put("pages/new.md", b"new\n");
    w.put("pages/clash.md", b"<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n");
    std::fs::remove_file(w.ws.join("pages/gone.md")).unwrap();
    let before = w.files();
    let r = w.ok("workspace.rescan", json!({}));
    assert_eq!(r["changed"], json!([mine]));
    assert_eq!(r["added"], json!(["pages/clash.md", "pages/new.md"]));
    assert_eq!(r["removed"], json!(["pages/gone.md"]));
    assert_eq!(r["conflicts"], json!(["pages/clash.md"]));
    assert_eq!(w.files(), before, "rescan writes nothing");
    assert!(w.tree().contains_key("new"));
    assert_eq!(w.ok("workspace.rescan", json!({}))["changed"], json!([]), "seen once");
}

#[test]
fn rescan_drops_the_undo_steps_of_reloaded_files_only() {
    let mut w = W::new();
    let one = w.ok("page.create", json!({ "title": "One" }));
    let two = w.ok("page.create", json!({ "title": "Two" }));
    w.ok("page.rename", json!({ "page": two["page"], "title": "Two again" }));
    w.put(one["path"].as_str().unwrap(), b"outside\n");
    w.ok("workspace.rescan", json!({}));
    // The two steps of `two` are still there; the step that made `one` is gone.
    w.ok("edit.undo", json!({}));
    w.ok("edit.undo", json!({}));
    assert_eq!(w.err("edit.undo", json!({})).code.as_str(), "disabled");
    assert_eq!(w.text(one["path"].as_str().unwrap()), "outside\n");
}

#[test]
fn rescan_of_some_paths_leaves_the_others_for_later() {
    let mut w = W::new();
    w.put("pages/a.md", b"a\n");
    w.put("pages/sub/b.md", b"b\n");
    w.reopen();
    w.put("pages/a.md", b"a2\n");
    w.put("pages/sub/b.md", b"b2\n");
    let r = w.ok("workspace.rescan", json!({ "paths": ["pages/sub"] }));
    assert_eq!(r["changed"], json!(["pages/sub/b.md"]));
    assert_eq!(w.ok("workspace.rescan", json!({}))["changed"], json!(["pages/a.md"]));
    for bad in ["../x", "/etc/passwd", "pages/../../x", ""] {
        let e = w.err("workspace.rescan", json!({ "paths": [bad] }));
        assert_eq!(e.code.as_str(), "invalid_params", "{bad:?}");
    }
    w.ok("workspace.close", json!({}));
    assert_eq!(w.err("workspace.rescan", json!({})).code.as_str(), "disabled");
}

#[test]
fn rescan_ignores_a_new_modification_time_on_the_same_bytes() {
    let mut w = W::new();
    let made = w.ok("page.create", json!({ "title": "Mine" }));
    let file = w.ws.join(made["path"].as_str().unwrap());
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3_600);
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(later).unwrap();
    assert_eq!(w.ok("workspace.rescan", json!({}))["changed"], json!([]));
    w.ok("edit.undo", json!({}));
    assert!(!file.exists(), "the undo step is still there");
}

// ---- hostile foreign files (SPEC 5.0.4) ----

#[test]
fn hostile_foreign_files_are_listed_and_written_without_losing_a_byte_of_their_body() {
    let cases: [(&str, &str); 6] =
        [("bom", "\u{feff}text\n"), ("crlf", "one\r\ntwo\r\n"), ("empty", ""), ("dashes", "---"), ("dashes-line", "---\n"), ("bom-only", "\u{feff}")];
    let mut w = W::new();
    for (name, text) in cases {
        w.put(&format!("pages/{name}.md"), text.as_bytes());
    }
    w.reopen();
    assert_eq!(w.tree().len(), cases.len());
    assert_eq!(w.ok("workspace.rescan", json!({}))["changed"], json!([]));
    for (name, text) in cases {
        let id = w.id_of(&format!("{name}.md"));
        w.ok("page.get", json!({ "page": id, "format": "blocks" }));
        w.ok("page.rename", json!({ "page": id, "title": "x" }));
        let after = w.text(&format!("pages/{name}.md"));
        assert!(after.ends_with(text.trim_start_matches('\u{feff}')), "{name}: {after:?}");
        assert!(after.contains(&format!("id: {id}")), "{name}: {after:?}");
        assert_eq!(after.starts_with('\u{feff}'), text.starts_with('\u{feff}'), "{name}");
    }
    w.reopen();
    let r = w.ok("page.list", json!({}));
    assert_eq!(r["items"].as_array().unwrap().len(), cases.len(), "still one page each after the first write");
}
