//! Acceptance tests of US-L1-16: `page.setIcon` (AT-L1-16-a) and `page.duplicate` (AT-L1-16-b).
//! Every check reads the files back.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use notecraft_engine::{Actor, CmdError, Session};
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

    fn create(&mut self, params: Value) -> (String, String) {
        let r = self.ok("page.create", params);
        (r["page"].as_str().unwrap().to_string(), r["path"].as_str().unwrap().to_string())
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
        fn walk(root: &Path, cur: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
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

    fn items(&mut self, parent: Option<&str>) -> Vec<Value> {
        let params = parent.map(|p| json!({ "parent": p })).unwrap_or(json!({}));
        self.ok("page.list", params)["items"].as_array().unwrap().clone()
    }

    fn ids(&mut self, parent: Option<&str>) -> Vec<String> {
        self.items(parent).iter().map(|i| i["id"].as_str().unwrap().to_string()).collect()
    }

    /// The path of the file whose front matter carries `id`.
    fn path_of(&self, id: &str) -> String {
        let line = format!("id: {id}\n");
        let found: Vec<String> =
            self.tree().into_iter().filter(|(_, b)| b.as_ref().is_some_and(|b| String::from_utf8_lossy(b).contains(&line))).map(|(p, _)| p).collect();
        assert_eq!(found.len(), 1, "one file carries {id}: {found:?}");
        found[0].clone()
    }
}

fn line<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().skip(1).take_while(|l| *l != "---").find_map(|l| l.strip_prefix(&format!("{key}: ")))
}

/// The text without the front matter lines of `keys`.
fn without(text: &str, keys: &[&str]) -> String {
    text.split_inclusive('\n').filter(|l| !keys.iter().any(|k| l.starts_with(&format!("{k}: ")))).collect()
}

const HAND: &str =
    "---\nid: 01JDX3Q5A0Z9V8K3F9AAAAAAAA\ntitle: Brief\norder: a1\ncreated: 2026-11-25T10:14:03Z\nzzz: kept # note\n---\n\n*odd*   body\n\n\n";

// AT-L1-16-a
#[test]
fn at_l1_16_a_setting_an_icon_adds_only_the_icon_line_and_null_removes_it() {
    let mut w = W::new();
    w.put("pages/brief-aaaaaaaa.md", HAND);
    let r = w.ok("page.setIcon", json!({ "page": "aaaaaaaa", "icon": "🎬" }));
    assert_eq!(r["page"], json!("01JDX3Q5A0Z9V8K3F9AAAAAAAA"));
    let text = w.read("pages/brief-aaaaaaaa.md");
    // In the canonical place (after `order`), and nothing else changed.
    assert!(text.contains("order: a1\nicon: 🎬\ncreated: "), "{text}");
    assert_eq!(without(&text, &["icon"]), HAND);
    assert_eq!(w.items(None)[0]["icon"], json!("🎬"));
    assert_eq!(w.ok("page.get", json!({ "page": "aaaaaaaa" }))["rev"], r["rev"]);

    w.ok("page.setIcon", json!({ "page": "aaaaaaaa", "icon": null }));
    assert_eq!(w.read("pages/brief-aaaaaaaa.md"), HAND);
    assert!(w.items(None)[0].get("icon").is_none());
    // Each was one undo step.
    w.ok("edit.undo", json!({}));
    assert_eq!(w.read("pages/brief-aaaaaaaa.md"), text);
    w.ok("edit.undo", json!({}));
    assert_eq!(w.read("pages/brief-aaaaaaaa.md"), HAND);
}

#[test]
fn a_stale_expected_rev_refuses_the_icon() {
    let mut w = W::new();
    let (id, path) = w.create(json!({ "title": "A" }));
    let before = w.read(&path);
    let e = w.err("page.setIcon", json!({ "page": id, "icon": "🎬", "expectedRev": "0000000000" }));
    assert_eq!(e.code.as_str(), "conflict");
    assert_eq!(w.read(&path), before);
}

#[test]
fn every_kind_of_single_emoji_is_accepted() {
    let mut w = W::new();
    let (id, _) = w.create(json!({ "title": "A" }));
    // A plain one, a ZWJ family, a skin tone, a flag, a tag flag, keycaps, a text-style heart
    // made an emoji, a ZWJ sequence with a selector.
    for icon in [
        "🎬",
        "👨\u{200D}👩\u{200D}👧\u{200D}👦",
        "👍🏽",
        "🇫🇷",
        "🏴\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
        "1\u{FE0F}\u{20E3}",
        "#\u{FE0F}\u{20E3}",
        "❤\u{FE0F}",
        "🗑\u{FE0F}",
        "☝🏽",
        "🏳\u{FE0F}\u{200D}🌈",
        "✅",
        "⭐",
    ] {
        w.ok("page.setIcon", json!({ "page": id, "icon": icon }));
        assert_eq!(w.items(None)[0]["icon"], json!(icon), "{icon:?}");
    }
}

// file-format §4.1: a symbol that can show as text or emoji is written with the emoji selector.
#[test]
fn a_text_or_emoji_symbol_is_accepted_and_written_with_the_emoji_selector() {
    let mut w = W::new();
    let (id, path) = w.create(json!({ "title": "A" }));
    for symbol in ["❤", "☎", "©", "\u{1F5D1}"] {
        let want = format!("{symbol}\u{FE0F}");
        w.ok("page.setIcon", json!({ "page": id, "icon": symbol }));
        assert_eq!(line(&w.read(&path), "icon"), Some(want.as_str()), "setIcon");
        for params in [json!({ "title": "B", "icon": symbol }), json!({ "markdown": format!("---\ntitle: C\nicon: {symbol}\n---\nx\n") })] {
            let r = w.ok("page.create", params);
            assert!(r.get("notices").map_or(true, |n| !n.to_string().contains("not one emoji")), "{r}");
            assert_eq!(line(&w.read(r["path"].as_str().unwrap()), "icon"), Some(want.as_str()), "create");
        }
    }
    // One written by hand is shown as the emoji, and the file stays as it is.
    let text = "---\nid: 01JDX3Q5A0Z9V8K3F9AAAAAAAA\ntitle: Hand\nicon: ❤\norder: a1\n---\n";
    w.put("pages/hand-aaaaaaaa.md", text);
    let listed = w.items(None).into_iter().find(|i| i["title"] == "Hand").unwrap();
    assert_eq!(listed["icon"], json!("❤\u{FE0F}"));
    assert_eq!(w.ok("page.get", json!({ "page": "aaaaaaaa" }))["icon"], listed["icon"]);
    assert_eq!(w.read("pages/hand-aaaaaaaa.md"), text);
}

// US-L1-16 errors
#[test]
fn an_icon_that_is_not_a_single_emoji_is_invalid_params_and_writes_nothing() {
    let mut w = W::new();
    let (id, _) = w.create(json!({ "title": "A" }));
    let before = w.tree();
    let big = "🎬".repeat(2_560);
    assert_eq!(big.len(), 10 * 1024);
    let bad = [
        "🎬🎭",
        "a",
        "",
        "\u{301}",
        &big,
        "1",
        "#",
        "*",
        "🎬 ",
        " ",
        "🇫",
        "🇫🇷🇩",
        "👍🏽🏽",
        "🎬\u{301}",
        "\u{200D}",
        "🎬\u{200D}",
        "\u{FE0F}",
        "a\u{FE0F}\u{20E3}",
        "🎬🏽",
        "text",
        // A keycap without U+FE0F, and a sequence that lacks it inside.
        "#\u{20E3}",
        "1\u{20E3}",
        "\u{1F3F3}\u{200D}🌈",
        // A skin tone on its own.
        "\u{1F3FD}",
        "\u{1F3FD}\u{FE0F}",
        // Regional indicators that spell no flag.
        "\u{1F1FD}\u{1F1FD}",
        "\u{1F1E6}\u{1F1E6}",
    ];
    for icon in bad {
        let e = w.err("page.setIcon", json!({ "page": id, "icon": icon }));
        assert_eq!(e.code.as_str(), "invalid_params", "{icon:.40?}");
        let e = w.err("page.create", json!({ "title": "B", "icon": icon }));
        assert_eq!(e.code.as_str(), "invalid_params", "create {icon:.40?}");
    }
    for params in [json!({ "page": id }), json!({ "page": id, "icon": 5 }), json!({ "page": id, "icon": ["🎬"] })] {
        assert_eq!(w.err("page.setIcon", params).code.as_str(), "invalid_params");
    }
    assert_eq!(w.tree(), before);
}

// AT-L1-16-b
#[test]
fn at_l1_16_b_copies_with_new_ids_sit_right_after_the_original_and_links_still_point_to_the_originals() {
    let mut w = W::new();
    let (a, _) = w.create(json!({ "title": "Alpha" }));
    let (root, root_path) = w.create(json!({ "title": "Film", "icon": "🎬" }));
    let (z, _) = w.create(json!({ "title": "Zulu" }));
    let (child, child_path) = w.create(json!({ "title": "Script", "parent": root }));
    let (second, _) = w.create(json!({ "title": "Shots", "parent": root }));
    let (grand, grand_path) = w.create(json!({ "title": "Scene", "parent": child }));
    // Links from the root to a child and from a grandchild up to the root and a sibling of it.
    let dir = root_path.strip_suffix(".md").unwrap().rsplit('/').next().unwrap().to_string();
    let child_name = child_path.rsplit('/').next().unwrap().to_string();
    let root_name = root_path.rsplit('/').next().unwrap().to_string();
    for (path, body) in [
        (&root_path, format!("See [Script]({dir}/{child_name}).\n")),
        (&grand_path, format!("Back to [Film](../../{root_name}) and [Script](../{child_name}).\n")),
    ] {
        let text = w.read(path) + "\n" + &body;
        w.put(path, &text);
    }
    let originals: BTreeMap<String, Option<Vec<u8>>> = w.tree();

    let r = w.ok("page.duplicate", json!({ "page": root, "withChildren": true }));
    let copy = r["page"].as_str().unwrap().to_string();
    let created: BTreeSet<String> = r["created"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    let old: BTreeSet<String> = [&a, &root, &z, &child, &second, &grand].into_iter().cloned().collect();
    assert_eq!(created.len(), 4);
    assert!(created.contains(&copy) && created.is_disjoint(&old));

    assert_eq!(w.ids(None), [a, root.clone(), copy.clone(), z]);
    // The originals are untouched.
    let now = w.tree();
    for (path, bytes) in &originals {
        assert_eq!(now.get(path), Some(bytes), "{path}");
    }

    let copy_path = w.path_of(&copy);
    assert_ne!(copy_path, root_path);
    let copy_text = w.read(&copy_path);
    assert_eq!(line(&copy_text, "title"), Some("Film (copy)"));
    assert_eq!(line(&copy_text, "icon"), Some("🎬"));
    assert_eq!(without(&copy_text, &["id", "title", "order", "created"]), without(&w.read(&root_path), &["id", "title", "order", "created"]));
    assert_eq!(r["rev"], w.ok("page.get", json!({ "page": copy }))["rev"]);

    // The subtree: same shape and titles, the same order, new files.
    let kids = w.items(Some(&copy));
    assert_eq!(kids.iter().map(|i| i["title"].as_str().unwrap()).collect::<Vec<_>>(), ["Script", "Shots"]);
    let child_copy = kids[0]["id"].as_str().unwrap().to_string();
    let grand_copy = w.ids(Some(&child_copy)).remove(0);
    assert!(created.contains(&child_copy) && created.contains(&grand_copy));
    let grand_copy_text = w.read(&w.path_of(&grand_copy));
    // Every link still reaches its original: the one up to a sibling of the folder is rewritten
    // for the copy's place, the one that already did keeps its bytes.
    let rewritten = without(&w.read(&grand_path), &["id", "created"]).replace(&format!("(../{child_name})"), &format!("(../../{dir}/{child_name})"));
    assert_eq!(without(&grand_copy_text, &["id", "created"]), rewritten);
    assert_eq!(r["path"], json!(copy_path));
    assert!(copy_text.contains(&format!("[Script]({dir}/{child_name})")));
    assert!(r.get("notices").is_none(), "{r}");

    // One undo step removes every copy, folders included.
    w.ok("edit.undo", json!({}));
    assert_eq!(w.tree(), originals);
    w.ok("edit.redo", json!({}));
    assert_eq!(w.ids(None).len(), 4);
}

#[test]
fn without_with_children_only_the_page_is_copied() {
    let mut w = W::new();
    let (root, _) = w.create(json!({ "title": "Root" }));
    w.create(json!({ "title": "Kid", "parent": root }));
    for params in [json!({ "page": root }), json!({ "page": root, "withChildren": false })] {
        let r = w.ok("page.duplicate", params);
        assert_eq!(r["created"].as_array().unwrap().len(), 1);
        assert!(w.ids(r["page"].as_str()).is_empty());
    }
}

#[test]
fn a_deep_subtree_of_32_folders_is_copied_and_undone_exactly() {
    let mut w = W::new();
    let (root, _) = w.create(json!({ "title": "d0" }));
    let mut parent = root.clone();
    for i in 1..=32 {
        parent = w.create(json!({ "title": format!("d{i}"), "parent": parent })).0;
    }
    let before = w.tree();
    let r = w.ok("page.duplicate", json!({ "page": root, "withChildren": true }));
    assert_eq!(r["created"].as_array().unwrap().len(), 33);
    let files = |t: &BTreeMap<String, Option<Vec<u8>>>| t.values().filter(|v| v.is_some()).count();
    assert_eq!(files(&w.tree()), 2 * files(&before));
    let mut at = r["page"].as_str().unwrap().to_string();
    for i in 1..=32 {
        let kids = w.items(Some(&at));
        assert_eq!(kids.len(), 1, "level {i}");
        assert_eq!(kids[0]["title"], json!(format!("d{i}")));
        at = kids[0]["id"].as_str().unwrap().to_string();
    }
    w.ok("edit.undo", json!({}));
    assert_eq!(w.tree(), before);
}

#[test]
fn a_long_title_is_cut_so_the_copy_stays_within_the_limit() {
    let mut w = W::new();
    let (root, _) = w.create(json!({ "title": "é".repeat(1_000) }));
    let r = w.ok("page.duplicate", json!({ "page": root }));
    let title = w.ok("page.get", json!({ "page": r["page"] }))["title"].as_str().unwrap().to_string();
    assert!(title.chars().count() <= 1_000 && title.ends_with(" (copy)"), "{}", title.chars().count());
}

#[test]
fn trashed_children_are_not_copied_and_a_trashed_page_cannot_be_duplicated() {
    let mut w = W::new();
    let (root, _) = w.create(json!({ "title": "Root" }));
    let (gone, _) = w.create(json!({ "title": "Gone", "parent": root }));
    w.create(json!({ "title": "Under", "parent": gone }));
    w.create(json!({ "title": "Kept", "parent": root }));
    w.ok("page.trash", json!({ "page": gone }));
    let r = w.ok("page.duplicate", json!({ "page": root, "withChildren": true }));
    assert_eq!(r["created"].as_array().unwrap().len(), 2);
    assert_eq!(w.items(r["page"].as_str())[0]["title"], json!("Kept"));
    assert_eq!(w.err("page.duplicate", json!({ "page": gone })).code.as_str(), "not_found");
    assert_eq!(w.err("page.duplicate", json!({ "page": "zzzzzzzz" })).code.as_str(), "not_found");
}

#[test]
fn an_adopted_child_gets_an_id_of_its_own_in_the_copy() {
    let mut w = W::new();
    let (root, path) = w.create(json!({ "title": "Root" }));
    let dir = path.strip_suffix(".md").unwrap();
    w.put(&format!("{dir}/notes.md"), "plain text\n");
    let original = w.ids(Some(&root)).remove(0);
    let r = w.ok("page.duplicate", json!({ "page": root, "withChildren": true }));
    let kid = w.items(r["page"].as_str()).remove(0);
    assert_ne!(kid["id"], json!(original));
    assert_eq!(kid["title"], json!("notes"));
    let text = w.read(&w.path_of(kid["id"].as_str().unwrap()));
    assert!(text.ends_with("plain text\n"), "{text}");
    assert_eq!(w.read(&format!("{dir}/notes.md")), "plain text\n");
}

/// The path written in the link labelled `label`.
fn link<'a>(text: &'a str, label: &str) -> &'a str {
    text.split_once(&format!("[{label}](")).and_then(|(_, t)| t.split_once(')')).unwrap().0
}

/// The workspace path that `rel` names from the file at `from`.
fn reached(from: &str, rel: &str) -> String {
    let mut at: Vec<&str> = from.split('/').collect();
    at.pop();
    for part in rel.split('/') {
        match part {
            ".." => {
                at.pop();
            }
            p => at.push(p),
        }
    }
    at.join("/")
}

#[test]
fn a_link_from_a_copy_to_a_file_that_is_not_copied_is_rewritten_to_reach_it() {
    let mut w = W::new();
    let (root, _) = w.create(json!({ "title": "Root" }));
    let (_, child_path) = w.create(json!({ "title": "Kid", "parent": root }));
    let dir = child_path.rsplit_once('/').unwrap().0.to_string();
    w.put(&format!("{dir}/budget.csv"), "a,b\n");
    let text = w.read(&child_path) + "\n[Budget](budget.csv#top)\n![Plan](<budget.csv>)\n[Kept](https://example.org/a.md)\n";
    w.put(&child_path, &text);
    let r = w.ok("page.duplicate", json!({ "page": root, "withChildren": true }));
    assert!(r.get("notices").is_none(), "{r}");
    let kid = w.ids(r["page"].as_str()).remove(0);
    let copy_path = w.path_of(&kid);
    let copy = w.read(&copy_path);
    let budget = link(&copy, "Budget");
    assert_eq!(reached(&copy_path, budget.strip_suffix("#top").unwrap()), format!("{dir}/budget.csv"), "{copy}");
    assert!(!copy.contains("(<budget.csv>)"), "{copy}");
    assert_eq!(link(&copy, "Kept"), "https://example.org/a.md");
    assert_eq!(w.read(&child_path), text, "the original is as it was");
}

#[test]
fn a_link_that_cannot_be_rewritten_is_reported_only_when_it_stops_working() {
    let mut w = W::new();
    let (root, root_path) = w.create(json!({ "title": "Root" }));
    let (_, child_path) = w.create(json!({ "title": "Kid", "parent": root }));
    let dir = child_path.rsplit_once('/').unwrap().0.to_string();
    w.put(&format!("{dir}/budget.csv"), "a,b\n");
    let kid = w.read(&child_path) + "\n[Budget](budget.csv?v=2)\n";
    w.put(&child_path, &kid);
    // From the root's own folder, which its copy shares, the same kind of link keeps working.
    let folder = dir.rsplit('/').next().unwrap();
    let text = w.read(&root_path) + &format!("\n[Budget]({folder}/budget.csv?v=2)\n");
    w.put(&root_path, &text);
    let r = w.ok("page.duplicate", json!({ "page": root, "withChildren": true }));
    let notices = r["notices"].as_array().unwrap();
    assert_eq!(notices.len(), 1, "{r}");
    assert_eq!((&notices[0]["code"], &notices[0]["count"]), (&json!("links_not_rewritten"), &json!(1)));
}

#[test]
fn a_conflicted_page_to_copy_is_conflict_and_nothing_is_written() {
    for bad in [
        "---\nid: 01JDX3Q5A0Z9V8K3F9AAAAAAAA\ntitle: Bad\n---\n<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n",
        "---\nid: 01JDX3Q5A0Z9V8K3F9AAAAAAAA\n<<<<<<< a\ntitle: A\n=======\ntitle: B\n>>>>>>> b\n---\n",
    ] {
        let mut w = W::new();
        let (root, path) = w.create(json!({ "title": "Root" }));
        let dir = path.strip_suffix(".md").unwrap().to_string();
        w.put(&format!("{dir}/bad-aaaaaaaa.md"), bad);
        let before = w.tree();
        let e = w.err("page.duplicate", json!({ "page": root, "withChildren": true }));
        assert_eq!(e.code.as_str(), "conflict", "{e}");
        assert_eq!(w.tree(), before);
    }
}

#[test]
fn a_subtree_that_holds_a_database_or_unreadable_metadata_is_refused_whole() {
    let mut w = W::new();
    let (root, path) = w.create(json!({ "title": "Root" }));
    let dir = path.strip_suffix(".md").unwrap().to_string();
    w.put(&format!("{dir}/shots-aaaaaaaa/database.md"), "---\nid: 01JDX3Q5A0Z9V8K3F9AAAAAAAA\ntitle: Shots\n---\n");
    let before = w.tree();
    let e = w.err("page.duplicate", json!({ "page": root, "withChildren": true }));
    assert_eq!(e.code.as_str(), "unsupported");
    assert_eq!(w.tree(), before);
    // Without the children the database is not concerned.
    w.ok("page.duplicate", json!({ "page": root }));

    let mut w = W::new();
    let (root, path) = w.create(json!({ "title": "Root" }));
    let dir = path.strip_suffix(".md").unwrap().to_string();
    w.put(&format!("{dir}/bad.md"), "---\nid: nope\ntitle: Bad\n---\n");
    let before = w.tree();
    let e = w.err("page.duplicate", json!({ "page": root, "withChildren": true }));
    assert_eq!(e.code.as_str(), "read_only");
    assert_eq!(w.tree(), before);
}

#[test]
fn siblings_with_equal_keys_still_get_the_copy_right_after_the_original() {
    let mut w = W::new();
    for (tail, title) in [("aaaaaaaa", "A"), ("bbbbbbbb", "B"), ("cccccccc", "C")] {
        w.put(&format!("pages/x-{tail}.md"), &format!("---\nid: 01JDX3Q5A0Z9V8K3F9{}\ntitle: {title}\norder: a1\n---\n", tail.to_uppercase()));
    }
    let before = w.ids(None);
    let r = w.ok("page.duplicate", json!({ "page": before[0] }));
    let after = w.ids(None);
    assert_eq!(after.len(), 4);
    assert_eq!(after[0], before[0]);
    assert_eq!(json!(after[1]), r["page"]);
    assert_eq!(&after[2..], &before[1..]);
}

// Review R3: the notice does not claim to have kept an icon it dropped.
#[test]
fn the_notice_says_when_the_icon_of_the_front_matter_was_dropped() {
    let mut w = W::new();
    let message = |w: &mut W, params: Value| w.ok("page.create", params)["notices"][0]["message"].as_str().unwrap().to_string();
    let kept = message(&mut w, json!({ "markdown": "---\ntitle: A\nicon: 🎬\n---\nx\n" }));
    let dropped = message(&mut w, json!({ "markdown": "---\ntitle: B\nicon: #\n---\nx\n" }));
    assert!(!kept.contains("not one emoji"), "{kept}");
    assert!(dropped.contains("icon is not one emoji and was not kept"), "{dropped}");
    assert!(w.items(None)[1].get("icon").is_none());
}

// Review R4: the cap on notices is said.
#[test]
fn notices_over_the_cap_end_with_how_many_were_left_out() {
    let mut w = W::new();
    let (root, path) = w.create(json!({ "title": "Root" }));
    let dir = path.strip_suffix(".md").unwrap().to_string();
    w.put(&format!("{dir}/loose.txt"), "x");
    for n in 0..205 {
        w.put(&format!("{dir}/n{n}.md"), &format!("---\nid: 01KB0A1B2C3D4E5F6G7H{n:06}\ntitle: N{n}\n---\n[f](loose.txt?v=1)\n"));
    }
    let r = w.ok("page.duplicate", json!({ "page": root, "withChildren": true }));
    let notices = r["notices"].as_array().unwrap();
    let (last, listed) = notices.split_last().unwrap();
    assert_eq!(last["code"], json!("notices_truncated"));
    assert_eq!(listed.len() as u64 + last["count"].as_u64().unwrap(), 205);
    assert!(listed.iter().all(|n| n["code"] == json!("links_not_rewritten")));
}

// Review R6: an original without an order key gets one, and the result says which pages changed.
#[test]
fn an_original_without_an_order_key_is_keyed_and_reported() {
    let mut w = W::new();
    for (tail, title) in [("aaaaaaaa", "A"), ("bbbbbbbb", "B"), ("cccccccc", "C")] {
        w.put(&format!("pages/x-{tail}.md"), &format!("---\nid: 01JDX3Q5A0Z9V8K3F9{}\ntitle: {title}\n---\nbody\n", tail.to_uppercase()));
    }
    let before = w.ids(None);
    let files = w.tree();
    let r = w.ok("page.duplicate", json!({ "page": before[1] }));
    let copy = r["page"].as_str().unwrap().to_string();
    assert_eq!(w.ids(None), [before[0].clone(), before[1].clone(), copy, before[2].clone()]);
    let updated: Vec<&str> = r["updatedOrder"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert!(updated.contains(&before[1].as_str()), "{r}");
    for id in &before {
        let path = w.path_of(id);
        let changed = w.tree().get(&path) != files.get(&path);
        assert_eq!(changed, updated.contains(&id.as_str()), "{path}");
        assert!(!changed || line(&w.read(&path), "order").is_some(), "{path}");
    }
    w.ok("edit.undo", json!({}));
    assert_eq!(w.tree(), files);
}
