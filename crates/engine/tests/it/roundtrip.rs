//! Acceptance tests of US-L1-11 (lossless Markdown round trip) at the engine: hand-edited files
//! survive open and close untouched (AT-b), a Markdown file without front matter is a page at its
//! folder's place and stays unchanged until a command writes it (AT-d), the first write adds a
//! front matter on top of the unchanged body, and unreadable front matter is kept and reported.

use std::collections::BTreeMap;
use std::path::PathBuf;

use notecraft_engine::{CmdError, Session, adopted_id};
use notecraft_model::Id;
use notecraft_store::digest;
use serde_json::{Value, json};

use crate::support::*;

struct W {
    dir: TempDir,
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
        W { dir, ws, ws_id, s }
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.s.run(id, &params, &notecraft_engine::Actor::app()).unwrap_or_else(|e| panic!("{id} failed: {e}"))
    }

    fn err(&mut self, id: &str, params: Value) -> CmdError {
        self.s.run(id, &params, &notecraft_engine::Actor::app()).expect_err("the command should fail")
    }

    fn put(&self, rel: &str, bytes: &[u8]) {
        let p = self.ws.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    fn bytes(&self, rel: &str) -> Vec<u8> {
        std::fs::read(self.ws.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    fn text(&self, rel: &str) -> String {
        String::from_utf8(self.bytes(rel)).unwrap()
    }

    /// The derived id of the file `rel` (relative to `pages/`).
    fn id_of(&self, rel: &str) -> String {
        adopted_id(&self.ws_id, rel).to_string()
    }

    /// Closes the session and opens the workspace again in a fresh one.
    fn reopen(&mut self) -> Value {
        self.ok("workspace.close", json!({}));
        let mut s = Session::new(registry());
        let r = s.run("workspace.open", &path_param(self.ws.parent().unwrap()), &notecraft_engine::Actor::app()).unwrap();
        self.s = s;
        r
    }

    /// Every file and folder of the project except `.cache/` and `.local/`: path to bytes (`None`
    /// for a folder).
    fn tree_hash(&self) -> BTreeMap<String, Option<Vec<u8>>> {
        tree(self.dir.path())
            .into_iter()
            .filter(|(p, _)| !p.contains("/.cache") && !p.contains("/.local"))
            .map(|(p, e)| {
                let v = match e {
                    Entry::File { bytes, .. } => Some(bytes),
                    Entry::Link(t) => Some(t.to_string_lossy().into_owned().into_bytes()),
                    Entry::Dir => None,
                };
                (p, v)
            })
            .collect()
    }
}

/// Hand-edited files with constructs NoteCraft does not map (AT-L1-11-a), some with a front
/// matter of their own, some without.
const HAND_FILES: &[(&str, &[u8])] = &[
    ("pages/footnotes.md", b"Text[^1].\n\n[^1]: The note.\n"),
    ("pages/html-and-math.md", b"<div class=\"x\">\n  raw\n</div>\n\n$$\nx^2\n$$\n\n[ref]: https://example.com \"T\"\n"),
    ("pages/setext-and-lists.md", b"Title\n=====\n\n+ odd\n+ markers\n\n7) seven   \n8) eight\n"),
    ("pages/crlf-bom-trailing.md", "\u{feff}# Heading  \r\n\r\ntrailing   \r\nspaces  \r\n\r\nno final newline".as_bytes()),
    (
        "pages/with-front-matter-01JDX3Q5A0Z9V8K3F9X2AB.md",
        b"---\nid: 01JDX3Q5A0Z9V8K3F9X2AB\ntitle:   Odd   spacing\nunknown: {a: [1, 2]}\ntags: [x,   y]\n---\n\n*  star\n\n[^f]: note\n",
    ),
    ("pages/sub/deeper.md", b"deeper page\n"),
    ("pages/no-newline.md", b"x"),
    ("pages/empty.md", b""),
];

// AT-L1-11-b
#[test]
fn at_l1_11_b_open_and_close_leave_every_file_outside_cache_and_local_unchanged() {
    let mut w = W::new();
    for (path, bytes) in HAND_FILES {
        w.put(path, bytes);
    }
    // A stray file of another kind and a front matter that cannot be read.
    w.put("pages/notes.txt", b"not markdown\n");
    w.put("pages/broken.md", b"---\ntitle: bad\nstray line\n---\nbody\n");
    let before = w.tree_hash();
    assert!(before.len() > HAND_FILES.len(), "the tree holds the fixtures: {before:?}");

    let opened = w.reopen();
    assert_eq!(opened["readOnly"], json!(false));
    w.ok("workspace.info", json!({}));
    // Commands that scan the tree without changing the files these pages are.
    let created = w.ok("page.create", json!({ "title": "Fresh" }));
    w.ok("page.trash", json!({ "page": created["page"] }));
    w.ok("page.delete", json!({ "page": created["page"], "path": created["path"] }));
    w.ok("workspace.close", json!({}));

    assert_eq!(w.tree_hash(), before);
}

// AT-L1-11-d
#[test]
fn at_l1_11_d_a_markdown_file_without_front_matter_is_a_page_at_its_folders_place_and_stays_unchanged() {
    let mut w = W::new();
    let proj = w.ok("page.create", json!({ "title": "Project" }));
    let (proj_id, proj_path) = (proj["page"].as_str().unwrap().to_string(), proj["path"].as_str().unwrap().to_string());
    let folder = proj_path.trim_end_matches(".md").trim_start_matches("pages/").to_string();
    let (root_rel, child_rel) = ("notes.md".to_string(), format!("{folder}/ideas.md"));
    w.put(&format!("pages/{root_rel}"), b"# Notes\nplain text\n");
    w.put(&format!("pages/{child_rel}"), b"idea one\n");
    let before = w.tree_hash();

    w.reopen();
    let (notes, ideas) = (w.id_of(&root_rel), w.id_of(&child_rel));
    assert!(Id::parse(&notes).is_ok() && notes != ideas);

    // The root file is a root page: a child created under it goes into its folder.
    let child = w.ok("page.create", json!({ "title": "Under notes", "parent": notes }));
    assert!(child["path"].as_str().unwrap().starts_with("pages/notes/"), "{child}");

    // The file in the page's folder sits below that page: it disappears with it and comes back.
    w.ok("page.trash", json!({ "page": proj_id }));
    let hidden = w.err("page.rename", json!({ "page": ideas, "title": "x" }));
    assert_eq!(hidden.code.as_str(), "not_found", "a child of a trashed page is hidden");
    w.ok("page.restore", json!({ "page": proj_id }));

    w.ok("workspace.close", json!({}));
    let after = w.tree_hash();
    for rel in [format!("notecraft/pages/{root_rel}"), format!("notecraft/pages/{child_rel}")] {
        let key = format!("proj/{rel}");
        assert_eq!(after.get(&key), before.get(&key), "{rel} was never written");
    }
}

// AT-L1-11-d, the first write
#[test]
fn the_first_write_puts_a_front_matter_on_top_of_the_unchanged_body() {
    let mut w = W::new();
    let body = "# Notes\r\n\r\nplain   text  \r\nno final newline";
    w.put("pages/notes.md", body.as_bytes());
    w.put("pages/bom.md", format!("\u{feff}{body}").as_bytes());
    w.reopen();

    let id = w.id_of("notes.md");
    let r = w.ok("page.rename", json!({ "page": id, "title": "My notes" }));
    assert_eq!(r["page"], json!(id));
    let text = w.text("pages/notes.md");
    assert!(text.starts_with("---\r\n"), "a CRLF file gets a CRLF front matter: {text:?}");
    assert!(text.ends_with(body), "the body bytes are unchanged: {text:?}");
    let head = &text[..text.len() - body.len()];
    assert!(head.contains(&format!("id: {id}\r\n")) && head.contains("title: My notes\r\n"), "{head:?}");
    let created = head.lines().find_map(|l| l.strip_prefix("created: ")).expect("created");
    assert!(created.len() == 20 && created.ends_with('Z'), "{created}");
    assert!(head.ends_with("---\r\n"));
    assert_eq!(r["rev"].as_str(), Some(&digest(text.as_bytes())[..10]));

    // From then on the file is an ordinary page: the id in the file is the derived one.
    w.reopen();
    w.ok("page.trash", json!({ "page": id }));
    w.ok("page.restore", json!({ "page": id }));
    assert!(w.text("pages/notes.md").ends_with(body));

    // A byte order mark stays first; the front matter goes after it.
    let bom_id = w.id_of("bom.md");
    w.ok("page.trash", json!({ "page": bom_id }));
    let bom = w.text("pages/bom.md");
    assert!(bom.starts_with("\u{feff}---\r\n") && bom.contains("trashed: ") && bom.ends_with(body), "{bom:?}");
}

#[test]
fn a_file_with_front_matter_but_no_id_keeps_its_keys_when_first_written() {
    let mut w = W::new();
    let original = "---\r\ntitle:   Mine\r\ntags: [a,   b]\r\nnotes: |\r\n  keep\r\n  me\r\n---\r\nbody  \r\n";
    w.put("pages/mine.md", original.as_bytes());
    w.reopen();
    let id = w.id_of("mine.md");
    w.ok("page.trash", json!({ "page": id }));
    let text = w.text("pages/mine.md");
    for kept in ["title:   Mine\r\n", "tags: [a,   b]\r\n", "notes: |\r\n  keep\r\n  me\r\n", "---\r\nbody  \r\n"] {
        assert!(text.contains(kept), "{kept:?} lost: {text:?}");
    }
    assert!(text.contains(&format!("id: {id}\r\n")) && text.contains("created: ") && text.contains("trashed: "), "{text:?}");
    // The id comes first and the page now carries it: the same page is found after a reopen.
    assert!(text.starts_with(&format!("---\r\nid: {id}\r\n")), "{text:?}");
    w.reopen();
    w.ok("page.restore", json!({ "page": id }));
    assert!(!w.text("pages/mine.md").contains("trashed"));
}

#[test]
fn adopted_names_do_not_get_in_the_way_of_new_pages() {
    let mut w = W::new();
    for name in ["notes-k3f9x2ab.md", "a-b-c-d-e-f-g-h.md", "x.md"] {
        w.put(&format!("pages/{name}"), b"hand made\n");
    }
    w.reopen();
    let a = w.ok("page.create", json!({ "title": "One" }));
    let b = w.ok("page.create", json!({ "title": "One" }));
    assert_ne!(a["path"], b["path"]);
}

// Behaviour 3
#[test]
fn unreadable_front_matter_is_kept_listed_and_reported() {
    let mut w = W::new();
    let unclosed = "---\ntitle: bad\nstray line\n---\nbody\n";
    let oversized = format!("---\n{}---\nbody\n", "k: v\n".repeat(20_000));
    w.put("pages/unclosed.md", unclosed.as_bytes());
    w.put("pages/big.md", oversized.as_bytes());
    w.put("pages/fine.md", b"fine\n");
    let opened = w.reopen();

    let notices = opened["notices"].as_array().expect("notices on open");
    let mut paths: Vec<&str> = notices.iter().map(|n| n["path"].as_str().unwrap()).collect();
    paths.sort();
    assert_eq!(paths, ["pages/big.md", "pages/unclosed.md"]);
    for n in notices {
        assert_eq!(n["code"], json!("front_matter_unreadable"));
        let (path, message) = (n["path"].as_str().unwrap(), n["message"].as_str().unwrap());
        let reason = if path == "pages/big.md" { "oversized" } else { "unreadable" };
        assert!(message.starts_with("The metadata of this page could not be read"), "{message}");
        assert!(message.contains(reason) && message.contains(path), "the reason and the path are in the message: {message}");
    }

    let (id, big) = (w.id_of("unclosed.md"), w.id_of("big.md"));
    for page in [&id, &big] {
        for (cmd, params) in [
            ("page.rename", json!({ "page": page, "title": "New" })),
            ("page.trash", json!({ "page": page })),
            ("page.restore", json!({ "page": page })),
        ] {
            let e = w.err(cmd, params);
            if cmd == "page.restore" {
                assert_eq!(e.code.as_str(), "not_found", "not in the trash, so nothing to restore");
                continue;
            }
            assert_eq!(e.code.as_str(), "read_only", "{cmd}");
            let want = if *page == big { "oversized" } else { "unreadable" };
            assert_eq!(e.details.get("reason").and_then(Value::as_str), Some(want), "{cmd}");
        }
    }
    // It is a page like another: a child can be created below it, and nothing is rewritten.
    w.ok("page.create", json!({ "title": "Child", "parent": id }));
    assert_eq!(w.text("pages/unclosed.md"), unclosed);
    assert_eq!(w.text("pages/big.md"), oversized);

    // A workspace without such pages says nothing.
    let clean = W::new();
    let mut s = Session::new(registry());
    let r = s.run("workspace.open", &path_param(clean.ws.parent().unwrap()), &notecraft_engine::Actor::app()).unwrap();
    assert!(r.get("notices").is_none(), "{r}");
}

// SPEC 5.1.11: a front matter over the key limit cannot be parsed within limits
#[test]
fn a_front_matter_over_the_key_limit_is_oversized() {
    let mut w = W::new();
    let many = format!("---\n{}---\nbody\n", (0..1_500).map(|i| format!("k{i}: v\n")).collect::<String>());
    assert!(many.len() < 64 * 1024);
    w.put("pages/many.md", many.as_bytes());
    let opened = w.reopen();
    let notices = opened["notices"].as_array().expect("notices on open");
    assert!(notices.iter().any(|n| n["code"] == json!("front_matter_unreadable") && n["path"] == json!("pages/many.md")), "{opened}");
    let e = w.err("page.rename", json!({ "page": w.id_of("many.md"), "title": "New" }));
    assert_eq!(e.code.as_str(), "read_only");
    assert_eq!(e.details.get("reason").and_then(Value::as_str), Some("oversized"));
    assert_eq!(w.text("pages/many.md"), many);
}

// file-format §4.0 (gate 2.1, replaces ADR 0015 #4): an invalid id is never replaced silently
#[test]
fn an_invalid_id_value_makes_the_front_matter_unreadable_and_is_never_replaced() {
    let mut w = W::new();
    let text = "---\nid: not-an-id\ntags: [a, b]\n---\nbody\n";
    w.put("pages/odd.md", text.as_bytes());
    let opened = w.reopen();
    let notices = opened["notices"].as_array().expect("notices on open");
    assert!(notices.iter().any(|n| n["code"] == json!("front_matter_unreadable") && n["path"] == json!("pages/odd.md")), "{opened}");
    let id = w.id_of("odd.md");
    let e = w.err("page.trash", json!({ "page": id }));
    assert_eq!(e.code.as_str(), "read_only");
    assert_eq!(e.details.get("reason").and_then(Value::as_str), Some("unreadable"));
    assert_eq!(w.text("pages/odd.md"), text, "the file is never rewritten");
}

// Rule 15: dropped notices are counted
#[test]
fn notices_over_the_cap_end_with_a_count_of_the_dropped() {
    let mut w = W::new();
    for i in 0..230 {
        w.put(&format!("pages/u{i:03}.md"), b"---\ntitle: bad\nstray line\n---\n");
    }
    let opened = w.reopen();
    let notices = opened["notices"].as_array().expect("notices");
    let last = notices.last().expect("a last notice");
    assert_eq!(last["code"], json!("notices_truncated"));
    let dropped = last["count"].as_u64().expect("count");
    assert!(dropped > 0 && (notices.len() as u64 - 1) + dropped == 230, "{last}");
    assert!(last["message"].is_string());
}

// file-format 2.1: the derived id
#[test]
fn the_derived_id_is_a_version_8_uuid_from_the_first_bits_of_the_hash() {
    let ws = "01JDX3PA00TQ4W8E2R6Y0ZK1MN";
    let id = adopted_id(ws, "notes.md");
    let bytes = id.to_bytes();
    assert_eq!(bytes[6] >> 4, 8, "version 8");
    assert_eq!(bytes[8] >> 6, 0b10, "variant 10");
    assert_eq!(Id::parse(&id.to_string()), Ok(id));

    // The 122 free bits are the first 122 bits of SHA-256(workspace id + "/" + path).
    let hash = u128::from_str_radix(&digest(format!("{ws}/notes.md").as_bytes())[..32], 16).unwrap();
    let value = u128::from_be_bytes(bytes);
    assert_eq!(value >> 80, hash >> 80, "first 48 bits");
    assert_eq!((value >> 64) & 0xFFF, (hash >> 68) & 0xFFF, "next 12 bits, after the version");
    assert_eq!(value & ((1 << 62) - 1), (hash >> 6) & ((1 << 62) - 1), "last 62 bits, after the variant");

    assert_eq!(adopted_id(ws, "notes.md"), id, "deterministic");
    assert_ne!(adopted_id(ws, "other.md"), id);
    assert_ne!(adopted_id("01JDX3PA00TQ4W8E2R6Y0ZK1MP", "notes.md"), id);
    assert_eq!(adopted_id(ws, "caf\u{e9}.md"), adopted_id(ws, "cafe\u{301}.md"), "paths are NFC-normalised");
}

// Hostile input: bytes that are not text, and a front matter that is nothing but fences.
#[test]
fn hostile_adopted_files_are_refused_not_crashed_on() {
    let mut w = W::new();
    w.put("pages/binary.md", &[0xFF, 0xFE, 0x00, b'-', b'-', b'-', 0x80, b'\n']);
    w.put("pages/fences.md", b"---\n---\n---\n---\n");
    w.put("pages/deep.md", format!("---\nk: {}\n---\n", "[".repeat(50_000)).as_bytes());
    w.reopen();
    let binary = w.id_of("binary.md");
    assert_eq!(w.err("page.rename", json!({ "page": binary, "title": "x" })).code.as_str(), "corrupt", "not UTF-8 text");
    assert_eq!(w.bytes("pages/binary.md"), [0xFF, 0xFE, 0x00, b'-', b'-', b'-', 0x80, b'\n']);
    let fences = w.id_of("fences.md");
    w.ok("page.trash", json!({ "page": fences }));
    assert!(w.text("pages/fences.md").contains("trashed: "));
    let deep = w.id_of("deep.md");
    w.ok("page.trash", json!({ "page": deep }));
    assert!(w.text("pages/deep.md").contains(&format!("id: {deep}")));
}

#[test]
fn the_workspace_id_counts_as_written_in_the_manifest() {
    let mut w = W::new();
    let manifest = std::fs::read_to_string(w.ws.join("workspace.json")).unwrap();
    let lower = manifest.replace(&w.ws_id, &w.ws_id.to_lowercase());
    std::fs::write(w.ws.join("workspace.json"), lower).unwrap();
    w.put("pages/notes.md", b"x\n");
    w.reopen();
    let written = adopted_id(&w.ws_id.to_lowercase(), "notes.md").to_string();
    w.ok("page.trash", json!({ "page": written }));
    assert!(w.text("pages/notes.md").contains(&format!("id: {written}")));
}
