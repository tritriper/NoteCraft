//! Alignment with spec gate 2.1 and 2.2: front matter detection (file-format §4.0), `trashed`
//! values (§4.1), links of images and reference definitions on a move (§4.6), the notice of
//! `page.create` (commands §0.9) and dot folders (§9.2). Every check reads the files back.

use std::collections::BTreeMap;
use std::path::PathBuf;

use notecraft_engine::{Session, adopted_id};
use serde_json::{Value, json};

use crate::support::*;

fn hid(tail: &str) -> String {
    format!("01JDX3Q5A0Z9V8K3F9{}", tail.to_ascii_uppercase())
}

/// A hand-made page: the file name and text, with `extra` front matter lines after the title.
fn hand(name: &str, tail: &str, extra: &str, body: &str) -> (String, String) {
    (
        format!("{name}-{}.md", tail.to_ascii_lowercase()),
        format!("---\nid: {}\ntitle: {name}\n{extra}created: 2026-11-25T10:14:03Z\n---\n\n{body}", hid(tail)),
    )
}

struct W {
    _dir: TempDir,
    project: PathBuf,
    ws: PathBuf,
    ws_id: String,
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
        let ws_id = made["workspace"].as_str().unwrap().to_string();
        W { _dir: dir, project, ws, ws_id, s }
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.s.run(id, &params, &notecraft_engine::Actor::app()).unwrap_or_else(|e| panic!("{id} {params} failed: {e}"))
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.ws.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.ws.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    fn id_of(&self, rel: &str) -> String {
        adopted_id(&self.ws_id, rel).to_string()
    }

    fn reopen(&mut self) -> Value {
        self.ok("workspace.close", json!({}));
        let mut s = Session::new(registry());
        let r = s.run("workspace.open", &path_param(&self.project), &notecraft_engine::Actor::app()).unwrap();
        self.s = s;
        r
    }

    fn listed(&mut self) -> Vec<String> {
        let r = self.ok("page.list", json!({}));
        r["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect()
    }

    /// Every file and folder of the workspace folder, `.cache` and `.local` left out.
    fn files(&self) -> BTreeMap<String, Option<Vec<u8>>> {
        tree(&self.ws)
            .into_iter()
            .filter(|(p, _)| !p.starts_with(".cache") && !p.starts_with(".local"))
            .map(|(p, e)| (p, if let Entry::File { bytes, .. } = e { Some(bytes) } else { None }))
            .collect()
    }
}

// ---- G1: a divider is body, not front matter ----

#[test]
fn a_first_divider_without_a_mapping_is_body_the_page_is_adopted_and_can_be_renamed() {
    for (name, text) in [("lone", "---\n\nHello\n"), ("scalar", "---\nIntro\n---\nThe rest.\n"), ("list", "---\n- one\n- two\n---\nThe rest.\n")] {
        let mut w = W::new();
        w.put(&format!("pages/{name}.md"), text);
        let opened = w.reopen();
        assert!(opened.get("notices").is_none(), "{name}: not unreadable: {opened}");
        let id = w.id_of(&format!("{name}.md"));
        assert_eq!(w.listed(), vec![id.clone()], "{name}");
        w.ok("page.rename", json!({ "page": id, "title": "Renamed" }));
        let after = w.read(&format!("pages/{name}.md"));
        assert!(after.starts_with(&format!("---\nid: {id}\n")) && after.contains("title: Renamed"), "{name}: {after:?}");
        assert!(after.ends_with(&format!("---\n{text}")), "{name}: the body is kept byte for byte: {after:?}");
        w.reopen();
        assert_eq!(w.listed(), vec![id], "{name}: still the same page after the first write");
    }
}

#[test]
fn a_front_matter_closed_by_three_dots_is_read() {
    let mut w = W::new();
    let id = hid("DDDDDD01");
    w.put("pages/dots.md", &format!("---\nid: {id}\ntitle: Dotted\n...\nbody\n"));
    let opened = w.reopen();
    assert!(opened.get("notices").is_none(), "{opened}");
    assert_eq!(w.listed(), vec![id.clone()], "the page keeps its own id");
    let r = w.ok("page.list", json!({}));
    assert_eq!(r["items"][0]["title"], json!("Dotted"));
}

// ---- G4: `trashed` values ----

#[test]
fn a_false_null_or_empty_trashed_value_means_not_trashed_and_restore_is_a_no_op() {
    let mut w = W::new();
    let live = [("FA000001", "false"), ("NN000001", "null"), ("TT000001", "~"), ("EM000001", ""), ("QQ000001", "Null")];
    let trashed = [("TR000001", "true"), ("DA000001", "2026-12-01T00:00:00Z"), ("YE000001", "yes")];
    for (tail, value) in live.iter().chain(trashed.iter()) {
        let (file, text) = hand("p", tail, &format!("trashed: {value}\n"), "x\n");
        w.put(&format!("pages/{file}"), &text);
    }
    w.reopen();
    let shown = w.listed();
    for (tail, value) in live {
        assert!(shown.contains(&hid(tail)), "trashed: {value:?} is not in the trash");
    }
    for (tail, value) in trashed {
        assert!(!shown.contains(&hid(tail)), "trashed: {value:?} is in the trash");
    }
    let path = "pages/p-fa000001.md";
    let before = w.read(path);
    let r = w.ok("page.restore", json!({ "page": hid("FA000001") }));
    assert_eq!(r["restoredAncestors"], json!([]));
    assert_eq!(w.read(path), before, "nothing is written");
    // A really trashed page is restored.
    w.ok("page.restore", json!({ "page": hid("TR000001") }));
    assert!(w.listed().contains(&hid("TR000001")));
}

// ---- G5: images and reference definitions move with their page ----

fn tree_with_attachments(w: &W) {
    w.put("attachments/p.png", "png");
    w.put("attachments/q.png", "png");
    w.put("attachments/d.pdf", "pdf");
    let (a, text) = hand(
        "a",
        "AAAAAAA1",
        "",
        "![pic](../attachments/p.png) [doc](../attachments/d.pdf#page=2) ![ref image][r]\n\n[r]: ../attachments/q.png \"the title\"\n",
    );
    w.put(&format!("pages/{a}"), &text);
    let (b, text) = hand("b", "BBBBBBB1", "", "Empty.\n");
    w.put(&format!("pages/{b}"), &text);
    let (x, text) = hand("x", "XXXXXXX1", "", "![i](a-aaaaaaa1.md) and [r][t] and ![j](a-aaaaaaa1.md#sec)\n\n[t]: a-aaaaaaa1.md#top\n");
    w.put(&format!("pages/{x}"), &text);
}

#[test]
fn images_and_reference_definitions_that_point_to_workspace_files_are_rewritten_on_a_move() {
    let mut w = W::new();
    tree_with_attachments(&w);
    w.reopen();
    let r = w.ok("page.move", json!({ "page": hid("AAAAAAA1"), "parent": hid("BBBBBBB1") }));
    assert!(r.get("notices").is_none(), "everything could be rewritten: {r}");

    let moved = w.read("pages/b-bbbbbbb1/a-aaaaaaa1.md");
    assert!(moved.contains("![pic](../../attachments/p.png)"), "an image into attachments/: {moved}");
    assert!(moved.contains("[doc](../../attachments/d.pdf#page=2)"), "the fragment is kept: {moved}");
    assert!(moved.contains("[r]: ../../attachments/q.png \"the title\""), "a definition and its title: {moved}");

    let x = w.read("pages/x-xxxxxxx1.md");
    assert!(x.contains("![i](b-bbbbbbb1/a-aaaaaaa1.md)") && x.contains("![j](b-bbbbbbb1/a-aaaaaaa1.md#sec)"), "images to a moved page: {x}");
    assert!(x.contains("[t]: b-bbbbbbb1/a-aaaaaaa1.md#top"), "a definition to a moved page: {x}");
    let ids: Vec<&str> = r["updatedLinks"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert!(ids.contains(&hid("AAAAAAA1").as_str()) && ids.contains(&hid("XXXXXXX1").as_str()), "{ids:?}");

    // One undo step puts everything back.
    w.ok("edit.undo", json!({}));
    assert!(w.read("pages/a-aaaaaaa1.md").contains("![pic](../attachments/p.png)"));
    assert!(w.read("pages/x-xxxxxxx1.md").contains("![i](a-aaaaaaa1.md)"));
}

#[test]
fn only_what_cannot_be_rewritten_is_reported_in_the_notice() {
    let mut w = W::new();
    tree_with_attachments(&w);
    let (c, text) = hand(
        "c",
        "CCCCCCC1",
        "",
        "![q](../attachments/p.png?x=1) ![ok](../attachments/p.png) <https://example.org/a.png> [web](https://example.org/p.png) ![v](a-aaaaaaa1.md?v=2)\n",
    );
    w.put(&format!("pages/{c}"), &text);
    w.reopen();
    // C moves under B: its own query links need a new relative path, the rewritable ones get it.
    let r = w.ok("page.move", json!({ "page": hid("CCCCCCC1"), "parent": hid("BBBBBBB1") }));
    let notices = r["notices"].as_array().expect("a notice for the query targets");
    assert!(notices.iter().all(|n| n["code"] == json!("links_not_rewritten")), "{notices:?}");
    assert_eq!(notices.len(), 1, "one per page: {notices:?}");
    assert_eq!(notices[0]["path"], json!("pages/b-bbbbbbb1/c-ccccccc1.md"));
    assert_eq!(notices[0]["count"], json!(2), "the two query targets, nothing else: {notices:?}");
    let moved = w.read("pages/b-bbbbbbb1/c-ccccccc1.md");
    assert!(moved.contains("![ok](../../attachments/p.png)"), "{moved}");
    assert!(moved.contains("![q](../attachments/p.png?x=1)"), "a query target is left as it is: {moved}");
    assert!(moved.contains("<https://example.org/a.png>") && moved.contains("(https://example.org/p.png)"), "{moved}");
}

// ---- G6: page.create tells that a front matter was dropped ----

#[test]
fn page_create_reports_a_dropped_front_matter_and_only_then() {
    let mut w = W::new();
    let r = w.ok("page.create", json!({ "markdown": "---\ntitle: From the block\nowner: me\n---\nbody\n" }));
    let notices = r["notices"].as_array().expect("a notice");
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0]["code"], json!("front_matter_ignored"));
    assert!(notices[0]["message"].is_string());
    let text = w.read(r["path"].as_str().unwrap());
    assert!(text.contains("title: From the block") && !text.contains("owner"), "{text}");

    let r = w.ok("page.create", json!({ "title": "T", "markdown": "---\n\nA divider, then text\n" }));
    assert!(r.get("notices").is_none(), "a divider is body, not a front matter: {r}");
    let r = w.ok("page.create", json!({ "title": "T2", "markdown": "just text\n" }));
    assert!(r.get("notices").is_none(), "{r}");
}

// ---- G7: dot folders are never touched ----

fn dot_files(w: &W) -> BTreeMap<String, Option<Vec<u8>>> {
    w.files().into_iter().filter(|(p, _)| p.split('/').any(|s| s.starts_with('.') && s != ".gitignore" && s != ".gitattributes")).collect()
}

#[test]
fn dot_folders_are_not_listed_written_moved_or_removed() {
    let mut w = W::new();
    let (a, text) = hand("a", "AAAAAAA1", "trashed: 2026-12-01T00:00:00Z\n", "gone\n");
    w.put(&format!("pages/{a}"), &text);
    w.put("pages/a-aaaaaaa1/kid-kkkkkkk1.md", "---\ntitle: kid\n---\n");
    for dot in [".sync", ".tools", ".obsidian"] {
        w.put(&format!("pages/a-aaaaaaa1/{dot}/note.md"), "keep me\n");
    }
    w.put("pages/a-aaaaaaa1/db-ddddddd1/database.md", "---\nkind: database\n---\n");
    w.put("pages/a-aaaaaaa1/db-ddddddd1/rows/r-rrrrrrr1.md", "---\ntitle: row\n---\n");
    w.put("pages/a-aaaaaaa1/db-ddddddd1/.sync/row.md", "keep me too\n");
    w.put("pages/a-aaaaaaa1/db-ddddddd1/rows/.tools/x.md", "and me\n");
    w.put("pages/.sync/top.md", "keep\n");
    w.put("pages/.obsidian/top.md", "keep\n");
    w.put(".sync/ws.md", "keep\n");
    let (m, text) = hand("m", "MMMMMMM1", "", "mover\n");
    w.put(&format!("pages/{m}"), &text);
    w.put("pages/m-mmmmmmm1/mkid-nnnnnnn1.md", "---\ntitle: mkid\n---\n");
    w.put("pages/m-mmmmmmm1/.sync/moved.md", "stay where you are\n");
    let (t, text) = hand("t", "TTTTTTT1", "", "target\n");
    w.put(&format!("pages/{t}"), &text);

    let before = dot_files(&w);
    assert!(before.len() >= 9, "{before:?}");
    let opened = w.reopen();
    assert!(opened.get("notices").is_none(), "{opened}");
    let ids = w.listed();
    assert!(ids.contains(&hid("MMMMMMM1")) && ids.contains(&hid("TTTTTTT1")), "{ids:?}");

    w.ok("page.emptyTrash", json!({}));
    assert!(!w.ws.join("pages/a-aaaaaaa1.md").exists() && !w.ws.join("pages/a-aaaaaaa1/kid-kkkkkkk1.md").exists(), "the trashed page went");
    assert!(!w.ws.join("pages/a-aaaaaaa1/db-ddddddd1/database.md").exists(), "the database went");
    assert_eq!(dot_files(&w), before, "after emptying the trash");
    assert!(w.ws.join("pages/a-aaaaaaa1").is_dir(), "the folder stays with them");

    w.ok("page.move", json!({ "page": hid("MMMMMMM1"), "parent": hid("TTTTTTT1") }));
    assert!(w.ws.join("pages/t-ttttttt1/m-mmmmmmm1.md").exists() && w.ws.join("pages/t-ttttttt1/m-mmmmmmm1/mkid-nnnnnnn1.md").exists());
    assert_eq!(dot_files(&w), before, "after the move: the dot folder stays, nothing arrives in the new place");
    assert!(!w.ws.join("pages/t-ttttttt1/m-mmmmmmm1/.sync").exists());
}
