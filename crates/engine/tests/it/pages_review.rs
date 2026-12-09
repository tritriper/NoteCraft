//! Review fixes of US-L1-01: what delete removes, front matter in `markdown`, pruning of the
//! folders a page leaves empty (file-format §2.0, §4.4; SPEC §5.1.13).

use std::path::PathBuf;

use notecraft_engine::Session;
use serde_json::{Value, json};

use crate::support::*;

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

    fn create(&mut self, params: Value) -> (String, String) {
        let r = self.ok("page.create", params);
        (r["page"].as_str().unwrap().to_string(), r["path"].as_str().unwrap().to_string())
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.ws.join(rel)).unwrap()
    }

    fn exists(&self, rel: &str) -> bool {
        self.ws.join(rel).is_file()
    }

    fn dir_exists(&self, rel: &str) -> bool {
        self.ws.join(rel).is_dir()
    }

    /// Puts a file straight on disk, as a person or another tool would.
    fn stray(&self, rel: &str, content: &str) {
        let p = self.ws.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }
}

fn children_dir(page_path: &str) -> String {
    page_path.strip_suffix(".md").unwrap().to_string()
}

fn ids(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
    out.sort();
    out
}

// R1
#[test]
fn delete_leaves_files_that_are_not_pages_in_the_child_folder() {
    let mut w = W::new();
    let (parent, parent_path) = w.create(json!({ "title": "Doomed" }));
    let (child, child_path) = w.create(json!({ "title": "Child", "parent": parent }));
    let dir = children_dir(&parent_path);
    w.stray(&format!("{dir}/notes.txt"), "keep me");
    w.stray(&format!("{dir}/plain.md"), "# no front matter\n");
    // US-L1-11: a Markdown file without front matter is an adopted page, so it goes with its parent.
    let workspace = w.ok("workspace.info", json!({}))["workspace"].as_str().unwrap().to_string();
    let adopted = notecraft_engine::adopted_id(&workspace, &format!("{}/plain.md", dir.trim_start_matches("pages/"))).to_string();
    w.ok("page.trash", json!({ "page": parent }));
    let r = w.ok("page.delete", json!({ "page": parent }));
    let mut want = vec![parent.clone(), child, adopted];
    want.sort();
    assert_eq!(ids(&r["deleted"]), want, "only pages are listed");
    assert!(!w.exists(&parent_path) && !w.exists(&child_path));
    assert_eq!(w.read(&format!("{dir}/notes.txt")), "keep me");
    assert!(!w.exists(&format!("{dir}/plain.md")), "a Markdown file without front matter is a page, deleted with its parent");
}

// R1
#[test]
fn a_big_stray_file_does_not_block_emptying_the_trash() {
    let mut w = W::new();
    let (t, t_path) = w.create(json!({ "title": "Trash" }));
    let dir = children_dir(&t_path);
    w.stray(&format!("{dir}/dump.bin"), &"x".repeat(12 << 20));
    w.ok("page.trash", json!({ "page": t }));
    let r = w.ok("page.emptyTrash", json!({}));
    assert_eq!(r["deleted"], json!([t]));
    assert!(!w.exists(&t_path));
    assert!(w.exists(&format!("{dir}/dump.bin")));
}

// R2
#[test]
fn markdown_front_matter_keeps_only_title_and_icon_and_is_not_in_the_body() {
    let mut w = W::new();
    let given = "---\nid: 01JDX3Q5A0Z9V8K3F9X2AB0000\ntitle: From block\nicon: \"🎬\"\ntrashed: 2026-01-01T00:00:00Z\ntags: [a]\n---\n\n## Body\n";
    let (id, path) = w.create(json!({ "markdown": given }));
    let text = w.read(&path);
    assert!(!text.contains("01JDX3Q5A0Z9V8K3F9X2AB0000") && !text.contains("tags") && !text.contains("trashed"), "{text}");
    assert_eq!(text.matches("\n---\n").count() + usize::from(text.starts_with("---\n")), 2, "one front matter: {text}");
    assert!(text.contains(&format!("id: {id}")) && text.contains("title: From block") && text.contains("icon: "), "{text}");
    assert!(text.ends_with("## Body\n"), "{text}");

    // Explicit params win.
    let (_, path) = w.create(json!({ "title": "Explicit", "icon": "📄", "markdown": given }));
    let text = w.read(&path);
    assert!(text.contains("title: Explicit") && text.contains("📄") && !text.contains("From block") && !text.contains('🎬'), "{text}");
}

// R3
#[test]
fn the_child_folder_goes_when_its_last_file_does_and_pages_stays() {
    let mut w = W::new();
    let (parent, parent_path) = w.create(json!({ "title": "Parent" }));
    let (child, child_path) = w.create(json!({ "title": "Child", "parent": parent }));
    let (grand, _) = w.create(json!({ "title": "Grand", "parent": child }));
    let (child_dir, parent_dir) = (children_dir(&child_path), children_dir(&parent_path));
    assert!(w.dir_exists(&child_dir) && w.dir_exists(&parent_dir));
    w.ok("page.trash", json!({ "page": grand }));
    w.ok("page.delete", json!({ "page": grand }));
    assert!(!w.dir_exists(&child_dir), "the emptied folder of Child is removed");
    assert!(w.dir_exists(&parent_dir), "Parent still has Child");
    w.ok("page.trash", json!({ "page": child }));
    w.ok("page.emptyTrash", json!({}));
    assert!(!w.dir_exists(&parent_dir));
    assert!(w.exists(&parent_path) && w.dir_exists("pages"));
    // Undo of the delete brings the folders back; undo of the create removes them again.
    w.ok("edit.undo", json!({}));
    assert!(w.exists(&child_path) && w.dir_exists(&parent_dir));
    let (_, kid_path) = w.create(json!({ "title": "Kid", "parent": parent }));
    w.ok("edit.undo", json!({}));
    assert!(!w.exists(&kid_path) && w.dir_exists(&parent_dir), "Child is still there");
    w.ok("edit.undo", json!({}));
    w.ok("edit.undo", json!({}));
}

// R3
#[test]
fn undoing_the_create_of_a_first_child_removes_its_folder() {
    let mut w = W::new();
    let (parent, parent_path) = w.create(json!({ "title": "Parent" }));
    w.create(json!({ "title": "Kid", "parent": parent }));
    assert!(w.dir_exists(&children_dir(&parent_path)));
    w.ok("edit.undo", json!({}));
    assert!(!w.dir_exists(&children_dir(&parent_path)));
    assert!(w.exists(&parent_path));
}

// R3 + R1
#[test]
fn a_folder_holding_a_stray_file_stays() {
    let mut w = W::new();
    let (parent, parent_path) = w.create(json!({ "title": "Parent" }));
    let (kid, _) = w.create(json!({ "title": "Kid", "parent": parent }));
    let dir = children_dir(&parent_path);
    w.stray(&format!("{dir}/notes.txt"), "mine");
    w.ok("page.trash", json!({ "page": kid }));
    w.ok("page.delete", json!({ "page": kid }));
    assert!(w.dir_exists(&dir) && w.exists(&format!("{dir}/notes.txt")));
}
