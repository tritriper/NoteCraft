//! Gate 2.3 alignment (file-format §4.6, §9.2, §10; commands §1): `page.move` rewrites links to any
//! file, the folder depth limit and `pathTooLong`, only regular `*.md` files are pages and links are
//! never followed, and id parameters accept short ids. Every check reads the files back.

use std::collections::BTreeMap;
use std::path::PathBuf;

use notecraft_engine::{CmdError, Session};
use serde_json::{Value, json};

use crate::support::*;

fn hid(tail: &str) -> String {
    format!("01JDX3Q5A0Z9V8K3F9{}", tail.to_ascii_uppercase())
}

/// A hand-made page: file name (with `.md`), text.
fn hand(name: &str, id: &str, title: &str, order: &str, body: &str) -> (String, String) {
    let short = id[id.len() - 8..].to_ascii_lowercase();
    (format!("{name}-{short}.md"), format!("---\nid: {id}\ntitle: {title}\norder: {order}\ncreated: 2026-11-25T10:14:03Z\n---\n\n{body}"))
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
        let made = s.run("workspace.create", &path_param(&project), &notecraft_engine::Actor::app()).unwrap();
        let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
        W { _dir: dir, ws, s }
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.s.run(id, &params, &notecraft_engine::Actor::app()).unwrap_or_else(|e| panic!("{id} {params} failed: {e}"))
    }

    fn err(&mut self, id: &str, params: Value) -> CmdError {
        self.s.run(id, &params, &notecraft_engine::Actor::app()).expect_err("the command should fail")
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.ws.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// A hand-made page at `folder`/…; returns its path.
    fn page(&self, folder: &str, name: &str, id: &str, title: &str, order: &str, body: &str) -> String {
        let (file, text) = hand(name, id, title, order, body);
        let path = format!("{folder}/{file}");
        self.put(&path, &text);
        path
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.ws.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    fn exists(&self, rel: &str) -> bool {
        self.ws.join(rel).exists()
    }

    /// Every file and folder below `pages/`, links as their own entries.
    fn tree(&self) -> BTreeMap<String, Option<Vec<u8>>> {
        fn walk(root: &std::path::Path, cur: &std::path::Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
            let Ok(rd) = std::fs::read_dir(cur) else { return };
            for e in rd.flatten() {
                let p = e.path();
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                let meta = std::fs::symlink_metadata(&p).unwrap();
                if meta.file_type().is_symlink() {
                    out.insert(rel, Some(format!("-> {}", std::fs::read_link(&p).unwrap().display()).into_bytes()));
                } else if meta.is_dir() {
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

    fn list(&mut self, params: Value) -> Vec<String> {
        let r = self.ok("page.list", params);
        r["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect()
    }
}

fn code(e: &CmdError) -> &str {
    e.code.as_str()
}

fn reason(e: &CmdError) -> Option<&str> {
    e.details.get("reason").and_then(Value::as_str)
}

// ---------------------------------------------------------------------------------------------
// H1, H2: links to any file of the workspace

#[test]
fn a_move_rewrites_links_to_loose_files_images_and_definitions_keeping_the_fragment() {
    let w = &mut W::new();
    let (a, b) = (hid("AAAAAAA1"), hid("BBBBBBB1"));
    w.page(
        "pages",
        "a",
        &a,
        "A",
        "a",
        "Own [data](a-aaaaaaa1/budget.csv), stay [other](other.csv), page [c](c-ccccccc1.md), loose in C [n](c-ccccccc1/notes.txt#l2), \
         query [q](other.csv?x=1), auto <https://example.org/a-aaaaaaa1/budget.csv>.\n",
    );
    w.page("pages", "b", &b, "B", "b", "B.\n");
    w.page("pages", "c", &hid("CCCCCCC1"), "C", "c", "C.\n");
    w.put("pages/a-aaaaaaa1/budget.csv", "1,2\n");
    w.put("pages/a-aaaaaaa1/img/pic.png", "png");
    w.put("pages/other.csv", "x\n");
    w.put("pages/c-ccccccc1/notes.txt", "n\n");
    w.page(
        "pages/a-aaaaaaa1",
        "kid",
        &hid("KKKKKKK1"),
        "K",
        "a",
        "Up [o](../other.csv), sibling [d](budget.csv), image ![p](img/pic.png), ref [r][x].\n\n[x]: ../c-ccccccc1/notes.txt#top\n",
    );
    let x = w.page(
        "pages",
        "x",
        &hid("XXXXXXX1"),
        "X",
        "d",
        "Sheet [s](a-aaaaaaa1/budget.csv#sum \"title\"), pic ![p](a-aaaaaaa1/img/pic.png), ref [r][d], elsewhere [o](other.csv).\n\n[d]: a-aaaaaaa1/budget.csv#top\n",
    );
    let before = w.tree();
    let x_before = w.read(&x);

    let r = w.ok("page.move", json!({ "page": a, "parent": b }));
    assert_eq!(r["path"], json!("pages/b-bbbbbbb1/a-aaaaaaa1.md"));
    assert!(w.exists("pages/b-bbbbbbb1/a-aaaaaaa1/budget.csv") && !w.exists("pages/a-aaaaaaa1/budget.csv"), "the loose file moves with the page");

    // A staying page: only the destination bytes change.
    assert_eq!(
        w.read(&x),
        x_before
            .replace("(a-aaaaaaa1/budget.csv#sum \"title\")", "(b-bbbbbbb1/a-aaaaaaa1/budget.csv#sum \"title\")")
            .replace("(a-aaaaaaa1/img/pic.png)", "(b-bbbbbbb1/a-aaaaaaa1/img/pic.png)")
            .replace("[d]: a-aaaaaaa1/budget.csv#top", "[d]: b-bbbbbbb1/a-aaaaaaa1/budget.csv#top"),
    );
    // The moved page: links to files that stay now climb out; links inside its folder stay as written.
    let moved = w.read("pages/b-bbbbbbb1/a-aaaaaaa1.md");
    assert!(moved.contains("[data](a-aaaaaaa1/budget.csv)"), "{moved}");
    assert!(moved.contains("[other](../other.csv)"), "a loose file that stays: {moved}");
    assert!(moved.contains("[n](../c-ccccccc1/notes.txt#l2)"), "fragment kept: {moved}");
    assert!(moved.contains("[c](../c-ccccccc1.md)"), "{moved}");
    assert!(moved.contains("[q](other.csv?x=1)"), "a query is never rewritten: {moved}");
    assert!(moved.contains("<https://example.org/a-aaaaaaa1/budget.csv>"), "an autolink is never rewritten: {moved}");
    let kid = w.read("pages/b-bbbbbbb1/a-aaaaaaa1/kid-kkkkkkk1.md");
    assert!(kid.contains("[o](../../other.csv)") && kid.contains("[d](budget.csv)") && kid.contains("![p](img/pic.png)"), "{kid}");
    assert!(kid.contains("[x]: ../../c-ccccccc1/notes.txt#top"), "{kid}");

    // Only the query link of A is reported: it would need rewriting and cannot be.
    let notices = r["notices"].as_array().expect("the query link is reported");
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0]["code"], json!("links_not_rewritten"));
    assert_eq!(notices[0]["path"], json!("pages/b-bbbbbbb1/a-aaaaaaa1.md"));
    assert_eq!(notices[0]["count"], json!(1));

    w.ok("edit.undo", json!({}));
    assert_eq!(w.tree(), before, "one undo step restores every byte");
}

#[test]
fn the_moved_page_and_every_linking_file_hold_the_rewritten_destination_bytes() {
    // AT-L1-02-a: "the link path in each linking file is rewritten" (byte check of each file).
    let w = &mut W::new();
    let (a, b) = (hid("AAAAAAA1"), hid("BBBBBBB1"));
    let ap = w.page("pages", "a", &a, "A", "a", "Back to [C](c-ccccccc1.md).\n");
    w.page("pages", "b", &b, "B", "b", "");
    w.page("pages", "c", &hid("CCCCCCC1"), "C", "c", "To [A](a-aaaaaaa1.md#top).\n");
    let (a_before, c_before) = (w.read(&ap), w.read("pages/c-ccccccc1.md"));
    w.ok("page.move", json!({ "page": a, "parent": b }));
    // The move also gives A its `order` line: the rest of the file is what the rewrite changes.
    let body = |text: &str| text.split_once("\n---\n").map(|(_, b)| b.to_string()).unwrap();
    assert_eq!(body(&w.read("pages/b-bbbbbbb1/a-aaaaaaa1.md")), body(&a_before).replace("(c-ccccccc1.md)", "(../c-ccccccc1.md)"));
    assert_eq!(w.read("pages/c-ccccccc1.md"), c_before.replace("(a-aaaaaaa1.md#top)", "(b-bbbbbbb1/a-aaaaaaa1.md#top)"));
}

// ---------------------------------------------------------------------------------------------
// H3: folder depth and path length

/// Hand-made pages, each in the previous one's child folder, `count` of them from `folder`:
/// the first sits in `folder`, the last in `count - 1` folders below it. Returns the last id.
fn chain(w: &W, folder: &str, prefix: &str, base: usize, count: usize) -> String {
    let mut folder = folder.to_string();
    let mut last = String::new();
    for i in 0..count {
        let id = hid(&format!("{:08}", base + i));
        let path = w.page(&folder, &format!("{prefix}{i}"), &id, &format!("{prefix}{i}"), "a", "x\n");
        folder = path.strip_suffix(".md").unwrap().to_string();
        last = id;
    }
    last
}

#[test]
fn create_is_refused_below_32_folders_and_nothing_is_written() {
    let w = &mut W::new();
    // 33 pages: the 32nd sits in 31 folders, the 33rd in 32.
    chain(w, "pages", "d", 1, 33);
    let at_31 = hid(&format!("{:08}", 32));
    let at_32 = hid(&format!("{:08}", 33));
    let before = w.tree();
    // A child of the 33rd would sit in 33 folders.
    let e = w.err("page.create", json!({ "title": "Too deep", "parent": at_32 }));
    assert_eq!((code(&e), reason(&e)), ("invalid_params", Some("depth")), "{e}");
    assert_eq!(w.tree(), before);
    // Placing it after a page that is itself at the limit is fine: the new file is beside it.
    w.ok("page.create", json!({ "title": "Beside", "after": at_32 }));
    // A child of the 32nd sits in 32 folders: allowed.
    let r = w.ok("page.create", json!({ "title": "Just fits", "parent": at_31 }));
    assert_eq!(r["path"].as_str().unwrap().matches('/').count() - 1, 32);
}

#[test]
fn move_is_refused_when_any_moved_file_would_sit_below_32_folders_and_nothing_changes() {
    let w = &mut W::new();
    // The target is the 30th page of a chain: its child folder is the 30th folder.
    let end = chain(w, "pages", "c", 1, 30);
    // `p` has a loose file three folders below its own: it would sit in 30 + 3 = 33 folders.
    let p = hid("PPPPPPP1");
    w.page("pages", "p", &p, "P", "b", "");
    w.put("pages/p-ppppppp1/x/y/z.txt", "z\n");
    // `q` has a page two folders below: 30 + 2 = 32, which fits.
    let q = hid("QQQQQQQ1");
    w.page("pages", "q", &q, "Q", "c", "");
    w.page("pages/q-qqqqqqq1/m", "r", &hid("RRRRRRR1"), "R", "a", "");
    let before = w.tree();
    let e = w.err("page.move", json!({ "page": p, "parent": end }));
    assert_eq!((code(&e), reason(&e)), ("invalid_params", Some("depth")), "{e}");
    assert_eq!(w.tree(), before, "nothing was written");
    w.ok("page.move", json!({ "page": q, "parent": end }));
    assert_eq!(w.list(json!({ "parent": end })), vec![q.clone()]);
}

#[test]
fn a_reorder_in_a_tree_that_is_already_too_deep_and_a_move_up_are_not_refused() {
    let w = &mut W::new();
    let last = chain(w, "pages", "d", 1, 35);
    let top = hid("00000001");
    // Pages 34 and 35 are deeper than the limit: moving the last to the root only makes it shallower.
    w.ok("page.move", json!({ "page": last, "parent": null }));
    assert!(w.list(json!({})).contains(&last));
    // A reorder among roots changes no depth.
    w.ok("page.move", json!({ "page": top, "after": last }));
}

#[cfg(target_os = "linux")]
#[test]
fn a_path_the_os_refuses_as_too_long_is_io_path_too_long_and_nothing_changes() {
    let w = &mut W::new();
    // 16 nested pages with names near the 255-byte limit: every file exists and every folder lists, but a
    // file one level further down is past the 4096-byte path limit (a folder depth of 16 is allowed).
    let mut folder = "pages".to_string();
    let mut last = String::new();
    for i in 0..16usize {
        let stem_len = if i < 15 { 251 } else { 230 };
        let id = hid(&format!("{:08}", i + 1));
        let path = w.page(&folder, &"n".repeat(stem_len - 9), &id, "Long", "a", "x\n");
        folder = path.strip_suffix(".md").unwrap().to_string();
        last = id;
    }
    let before = w.tree();
    let e = w.err("page.create", json!({ "title": "t".repeat(100), "parent": last }));
    assert_eq!((code(&e), reason(&e)), ("io", Some("pathTooLong")), "{e}");
    assert_eq!(w.tree(), before);
}

// ---------------------------------------------------------------------------------------------
// H4: only regular `*.md` files are pages; links are never followed

#[test]
fn the_markdown_extension_is_matched_in_any_case_and_other_extensions_are_not_pages() {
    let w = &mut W::new();
    let (up, kid) = (hid("VVVVVVV1"), hid("KKKKKKK1"));
    let up_path = w.page("pages", "Upper", &up, "Upper", "a", "x\n").replace(".md", ".MD");
    std::fs::rename(w.ws.join("pages/Upper-vvvvvvv1.md"), w.ws.join(&up_path)).unwrap();
    let kid_path = w.page("pages/Upper-vvvvvvv1", "kid", &kid, "Kid", "a", "x\n").replace(".md", ".Md");
    std::fs::rename(w.ws.join("pages/Upper-vvvvvvv1/kid-kkkkkkk1.md"), w.ws.join(&kid_path)).unwrap();
    w.put("pages/note.mdx", "---\nid: 01JDX3Q5A0Z9V8K3F9NNNNNNN1\n---\n");
    w.put("pages/n.md.txt", "x\n");
    w.put("pages/folder/readme.markdown", "x\n");

    assert_eq!(w.list(json!({})), vec![up.clone()], "only the `.MD` file is a root page");
    assert_eq!(w.list(json!({ "parent": up })), vec![kid.clone()], "the `.Md` file is its child: the folder name has no extension");
    w.ok("page.rename", json!({ "page": up, "title": "Renamed" }));
    assert!(w.read(&up_path).contains("title: Renamed"));
    // Trash and delete take the subtree along.
    w.ok("page.trash", json!({ "page": up }));
    w.ok("page.delete", json!({ "page": up }));
    assert!(!w.exists(&up_path) && !w.exists(&kid_path));
    assert!(w.exists("pages/note.mdx") && w.exists("pages/n.md.txt"), "files that are not pages stay");
}

#[test]
fn moving_a_page_whose_file_ends_in_upper_case_md_moves_its_child_folder_too() {
    let w = &mut W::new();
    let (a, b, k) = (hid("AAAAAAA1"), hid("BBBBBBB1"), hid("KKKKKKK1"));
    let ap = w.page("pages", "a", &a, "A", "a", "");
    std::fs::rename(w.ws.join(&ap), w.ws.join("pages/a-aaaaaaa1.MD")).unwrap();
    w.page("pages/a-aaaaaaa1", "kid", &k, "K", "a", "");
    w.page("pages", "b", &b, "B", "b", "");
    let r = w.ok("page.move", json!({ "page": a, "parent": b }));
    assert_eq!(r["path"], json!("pages/b-bbbbbbb1/a-aaaaaaa1.MD"));
    assert!(w.exists("pages/b-bbbbbbb1/a-aaaaaaa1/kid-kkkkkkk1.md") && !w.exists("pages/a-aaaaaaa1"));
}

#[cfg(unix)]
mod links {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_link_to_a_page_file_is_not_a_page() {
        let w = &mut W::new();
        let real = hid("RRRRRRR1");
        w.page("pages", "real", &real, "Real", "a", "x\n");
        symlink(w.ws.join("pages/real-rrrrrrr1.md"), w.ws.join("pages/alias-rrrrrrr1.md")).unwrap();
        symlink(w.ws.join("nowhere.md"), w.ws.join("pages/dangling.md")).unwrap();
        assert_eq!(w.list(json!({})), vec![real.clone()]);
        let e = w.err("page.delete", json!({ "page": real, "path": "pages/alias-rrrrrrr1.md" }));
        assert!(matches!(code(&e), "invalid_params" | "disabled"), "{e}");
        assert!(w.exists("pages/real-rrrrrrr1.md"));
    }

    /// `pages/p-…/` is a link to `pages/store/`, which holds a real page.
    fn linked_child_folder(w: &W) -> (String, String) {
        let (p, q) = (hid("PPPPPPP1"), hid("QQQQQQQ1"));
        w.page("pages", "p", &p, "P", "a", "x\n");
        w.page("pages/store", "q", &q, "Q", "b", "x\n");
        symlink(w.ws.join("pages/store"), w.ws.join("pages/p-ppppppp1")).unwrap();
        (p, q)
    }

    #[test]
    fn a_linked_folder_is_not_followed_so_nothing_is_created_inside_it() {
        let w = &mut W::new();
        let (p, q) = linked_child_folder(w);
        assert_eq!(w.list(json!({ "parent": p })), Vec::<String>::new(), "the link's content is not the page's children");
        assert!(w.exists("pages/store/q-qqqqqqq1.md") && !q.is_empty());
        let before = w.tree();
        let e = w.err("page.create", json!({ "title": "Inside", "parent": p }));
        assert_eq!(code(&e), "io", "{e}");
        assert_eq!(w.tree(), before, "nothing was written through the link");
    }

    #[test]
    fn deleting_or_moving_a_page_never_touches_what_a_linked_folder_leads_to() {
        let w = &mut W::new();
        let (p, _q) = linked_child_folder(w);
        let t = hid("TTTTTTT1");
        w.page("pages", "t", &t, "T", "c", "");
        w.ok("page.move", json!({ "page": p, "parent": t }));
        assert!(w.exists("pages/store/q-qqqqqqq1.md"), "the linked folder's files stay");
        w.ok("page.trash", json!({ "page": p }));
        w.ok("page.delete", json!({ "page": p }));
        assert!(w.exists("pages/store/q-qqqqqqq1.md"), "{:?}", w.tree().keys().collect::<Vec<_>>());
        assert!(std::fs::symlink_metadata(w.ws.join("pages/p-ppppppp1")).is_ok(), "the link itself is left alone");
    }
}

// ---------------------------------------------------------------------------------------------
// H5: short ids as parameters

fn short(id: &str, n: usize) -> String {
    id[id.len() - n..].to_string()
}

#[test]
fn short_ids_of_8_to_26_characters_in_any_case_name_a_page_in_every_id_parameter() {
    let w = &mut W::new();
    let a = w.ok("page.create", json!({ "title": "A" }))["page"].as_str().unwrap().to_string();
    let b = w.ok("page.create", json!({ "title": "B" }))["page"].as_str().unwrap().to_string();
    let c = w.ok("page.create", json!({ "title": "C" }))["page"].as_str().unwrap().to_string();
    for n in [8, 10, 17, 25, 26] {
        let r = w.ok("page.rename", json!({ "page": short(&a, n).to_ascii_lowercase(), "title": format!("A{n}") }));
        assert_eq!(r["page"], json!(a), "{n}");
    }
    // The upper-case form of the same text works too.
    w.ok("page.rename", json!({ "page": short(&a, 8).to_ascii_uppercase(), "title": "Again" }));

    // `parent` and `after` of create, `parent` of list.
    let kid = w.ok("page.create", json!({ "title": "Kid", "parent": short(&b, 8) }))["page"].as_str().unwrap().to_string();
    let beside = w.ok("page.create", json!({ "title": "Beside", "after": short(&a, 8) }))["page"].as_str().unwrap().to_string();
    assert_eq!(w.list(json!({ "parent": short(&b, 8) })), vec![kid.clone()]);
    assert_eq!(w.list(json!({})), vec![a.clone(), beside.clone(), b.clone(), c.clone()]);

    // `page`, `parent`, `after` and `before` of move.
    w.ok("page.move", json!({ "page": short(&c, 8), "parent": short(&a, 8) }));
    w.ok("page.move", json!({ "page": short(&beside, 8), "parent": null, "before": short(&a, 8) }));
    w.ok("page.move", json!({ "page": short(&a, 9), "parent": null, "after": short(&b, 12) }));
    assert_eq!(w.list(json!({})), vec![beside.clone(), b.clone(), a.clone()]);
    assert_eq!(w.list(json!({ "parent": a })), vec![c.clone()]);

    // Trash, restore and delete.
    w.ok("page.trash", json!({ "page": short(&c, 8) }));
    w.ok("page.restore", json!({ "page": short(&c, 8) }));
    w.ok("page.trash", json!({ "page": short(&c, 8) }));
    let r = w.ok("page.delete", json!({ "page": short(&c, 8) }));
    assert_eq!(r["deleted"], json!([c]));
}

#[test]
fn a_short_id_that_two_pages_share_is_invalid_params_with_the_candidates_and_nothing_changes() {
    let w = &mut W::new();
    let (one, two) = ("01JDX3Q5A0Z9V8K3F9SHAREDX1".to_string(), "01JDX3Q5A0Z9V8K3G0SHAREDX1".to_string());
    w.page("pages", "one", &one, "One", "a", "");
    w.page("pages", "two", &two, "Two", "b", "");
    let before = w.tree();
    let e = w.err("page.rename", json!({ "page": "sharedx1", "title": "X" }));
    assert_eq!(code(&e), "invalid_params", "{e}");
    assert_eq!(e.details.get("field"), Some(&json!("page")));
    assert_eq!(e.details.get("candidates"), Some(&json!([one, two])), "full ids, in order");
    assert_eq!(w.tree(), before);
    // A longer suffix tells them apart.
    w.ok("page.rename", json!({ "page": "F9SHAREDX1", "title": "Only one" }));
    assert!(w.read("pages/one-sharedx1.md").contains("title: Only one"));
    // The same through every other id parameter.
    for (id, params) in [
        ("page.create", json!({ "parent": "SHAREDX1" })),
        ("page.list", json!({ "parent": "SHAREDX1" })),
        ("page.move", json!({ "page": one, "parent": "sharedx1" })),
        ("page.move", json!({ "page": one, "after": "sharedx1" })),
        ("page.move", json!({ "page": one, "before": "sharedx1" })),
    ] {
        let e = w.err(id, params.clone());
        assert_eq!((code(&e), e.details.contains_key("candidates")), ("invalid_params", true), "{id} {params}: {e}");
    }
}

#[test]
fn a_short_id_that_names_no_page_is_not_found_and_a_malformed_one_is_invalid_params() {
    let w = &mut W::new();
    let a = w.ok("page.create", json!({ "title": "A" }))["page"].as_str().unwrap().to_string();
    for text in ["ZZZZZZZZ", "0123456789ABCDEFGHJK"] {
        for (id, params) in [
            ("page.rename", json!({ "page": text, "title": "x" })),
            ("page.trash", json!({ "page": text })),
            ("page.create", json!({ "parent": text })),
            ("page.list", json!({ "parent": text })),
        ] {
            let e = w.err(id, params);
            assert_eq!(code(&e), "not_found", "{id} {text}");
        }
    }
    for bad in ["", "abcdefg", "abcdefgh!", "ILOUILOU", &format!("{}u", short(&a, 25)), "81JDX3Q5A0Z9V8K3F9X2AB0000"] {
        let e = w.err("page.rename", json!({ "page": bad, "title": "x" }));
        assert_eq!((code(&e), e.details.contains_key("candidates")), ("invalid_params", false), "{bad:?}");
    }
    // A short id of a trashed page still names it, so the trash rule applies as for a full id.
    w.ok("page.trash", json!({ "page": a }));
    assert_eq!(code(&w.err("page.rename", json!({ "page": short(&a, 8), "title": "x" }))), "not_found");
}
