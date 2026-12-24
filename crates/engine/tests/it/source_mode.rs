//! Acceptance tests of US-L1-22, engine half: `page.setMarkdown` writes the whole file of a page
//! (AT-L1-22-a, -b and the 10 MiB limit). Every check reads the file back.

use std::path::PathBuf;

use notecraft_engine::{Actor, CmdError, Session};
use serde_json::{Value, json};

use crate::support::*;

const BODY: &str = "## Heading\n\nfirst paragraph\n\n<!-- a raw comment -->\n\n* odd   list\n\nlast paragraph";
const LIMIT: usize = 10 << 20;

struct W {
    _dir: TempDir,
    ws: PathBuf,
    s: Session,
    page: String,
    path: String,
}

impl W {
    fn new() -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Session::new(registry());
        let made = s.run("workspace.create", &path_param(&project), &Actor::app()).unwrap();
        let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
        let r = s.run("page.create", &json!({ "title": "T", "markdown": BODY }), &Actor::app()).unwrap();
        let (page, path) = (r["page"].as_str().unwrap().to_string(), r["path"].as_str().unwrap().to_string());
        W { _dir: dir, ws, s, page, path }
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.s.run(id, &params, &Actor::app()).unwrap_or_else(|e| panic!("{id} failed: {e}"))
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.ws.join(&self.path)).unwrap()
    }

    fn put(&self, text: &str) {
        std::fs::write(self.ws.join(&self.path), text).unwrap();
    }

    fn rev(&mut self) -> String {
        let page = self.page.clone();
        self.ok("page.get", json!({ "page": page }))["rev"].as_str().unwrap().to_string()
    }

    fn set(&mut self, text: &str, rev: &str) -> Result<Value, CmdError> {
        let params = json!({ "page": self.page, "text": text, "expectedRev": rev });
        self.s.run("page.setMarkdown", &params, &Actor::app())
    }

    /// The command fails and the file keeps its bytes.
    fn refused(&mut self, text: &str) -> CmdError {
        let rev = self.rev();
        let before = self.file();
        let e = self.set(text, &rev).expect_err("the command should fail");
        assert_eq!(self.file(), before, "nothing is written: {e}");
        e
    }
}

fn line_of(text: &str, needle: &str) -> u64 {
    text.lines().position(|l| l.contains(needle)).unwrap() as u64 + 1
}

#[test]
fn at_l1_22_a_one_edited_block_leaves_the_rest_of_the_file_byte_identical_and_is_one_undo_step() {
    let mut w = W::new();
    let before = w.file();
    let edited = before.replace("first paragraph", "first paragraph, edited");
    let rev = w.rev();
    let r = w.set(&edited, &rev).unwrap();
    assert_eq!(w.file(), edited);
    assert_eq!(r["conflicted"], json!(false));
    assert_eq!(r["rev"].as_str().unwrap(), w.rev());
    let page = w.page.clone();
    let blocks = w.ok("page.get", json!({ "page": page, "format": "blocks" }));
    assert!(blocks["blocks"].as_array().unwrap().iter().any(|b| b["markdown"] == json!("first paragraph, edited")), "{blocks}");
    w.ok("edit.undo", json!({}));
    assert_eq!(w.file(), before);
}

#[test]
fn at_l1_22_b_a_stale_revision_is_a_conflict_and_nothing_is_written() {
    let mut w = W::new();
    let rev = w.rev();
    let loaded = w.file();
    let outside = loaded.replace("last paragraph", "changed by another editor");
    w.put(&outside);
    let e = w.set(&loaded.replace("first", "mine"), &rev).unwrap_err();
    assert_eq!(code(&e), "conflict");
    assert_eq!(e.details["currentRev"].as_str().unwrap(), w.rev());
    assert_eq!(w.file(), outside);
}

#[test]
fn at_l1_22_b_a_front_matter_that_does_not_parse_is_refused_with_its_line() {
    let mut w = W::new();
    let file = w.file();
    let broken = file.replace("title: T\n", "title: T\nthis line is not yaml\n");
    let e = w.refused(&broken);
    assert_eq!(code(&e), "invalid_params");
    assert_eq!(e.details["line"], json!(line_of(&broken, "not yaml")), "{e}");
    // The closing fence removed, the whole block removed: the id is gone.
    for text in [file.replacen("\n---\n", "\n", 1), "just a body\n".to_string()] {
        let e = w.refused(&text);
        assert_eq!(code(&e), "invalid_params", "{e}");
        assert!(e.details["line"].as_u64().is_some_and(|n| n >= 1), "{e}");
    }
}

#[test]
fn at_l1_22_b_a_changed_or_removed_id_is_refused() {
    let mut w = W::new();
    let file = w.file();
    let id_line = format!("id: {}\n", w.page);
    for new in ["id: 01KB0A1B2C3D4E5F6G7H8J9KMN\n", "id: nonsense\n", ""] {
        let text = file.replace(&id_line, new);
        assert_ne!(text, file);
        let e = w.refused(&text);
        assert_eq!(code(&e), "invalid_params", "{new:?}: {e}");
        assert!(e.details["line"].as_u64().is_some(), "{e}");
    }
}

#[test]
fn a_text_over_10_mib_is_refused_and_one_of_exactly_10_mib_is_written() {
    let mut w = W::new();
    let mut text = w.file();
    text.push_str(&"a".repeat(LIMIT - text.len()));
    let over = format!("{text}b");
    let e = w.refused(&over);
    assert_eq!(code(&e), "invalid_params");
    assert_eq!(e.details["limit"], json!(LIMIT));
    let rev = w.rev();
    w.set(&text, &rev).unwrap();
    assert_eq!(w.file().len(), LIMIT);
}

#[test]
fn a_page_with_an_unreadable_front_matter_is_fixed_and_keeps_its_body() {
    let mut w = W::new();
    let fixed = w.file();
    w.put(&fixed.replace("title: T\n", "title: T\nstray\n"));
    // Its id is derived from the path while the front matter cannot be read.
    let list = w.ok("page.list", json!({}));
    w.page = list["items"][0]["id"].as_str().unwrap().to_string();
    let rev = w.rev();
    let r = w.set(&fixed, &rev).unwrap();
    assert_eq!(w.file(), fixed, "the file keeps the id it had");
    assert_ne!(r["page"].as_str().unwrap(), w.page);
}

#[test]
fn an_adopted_file_gains_its_front_matter_on_top_of_the_text_given() {
    let mut w = W::new();
    let adopted = w.ws.join("pages/notes.md");
    std::fs::write(&adopted, "# Notes\n\nold\n").unwrap();
    let list = w.ok("page.list", json!({}));
    let item = list["items"].as_array().unwrap().iter().find(|i| i["title"] == json!("notes")).unwrap().clone();
    (w.page, w.path) = (item["id"].as_str().unwrap().to_string(), "pages/notes.md".to_string());
    let rev = w.rev();
    w.set("# Notes\n\nnew\n", &rev).unwrap();
    let file = w.file();
    assert!(file.starts_with("---\n") && file.ends_with("---\n# Notes\n\nnew\n"), "{file:?}");
    assert!(file.contains(&format!("id: {}", w.page)), "{file:?}");
}

#[test]
fn an_id_entry_that_the_scan_does_not_read_as_a_scalar_is_refused() {
    let mut w = W::new();
    let file = w.file();
    let id_line = format!("id: {}\n", w.page);
    let id = w.page.clone();
    for new in [format!("id: {id}\n  more\n"), format!("id: {id}\n- x\n"), format!("id: \"{id}\" junk\n")] {
        let text = file.replace(&id_line, &new);
        assert_ne!(text, file);
        let e = w.refused(&text);
        assert_eq!(code(&e), "invalid_params", "{new:?}: {e}");
        assert_eq!(e.details["line"], json!(line_of(&text, &id)), "{new:?}: {e}");
    }
}

#[test]
fn at_l1_22_c_page_get_source_returns_the_exact_file_and_a_rev_that_set_markdown_accepts() {
    let mut w = W::new();
    let good = w.file();
    // A healthy page (with a byte order mark and CRLF), then one whose front matter cannot be read.
    let windows = format!("\u{FEFF}{}", good.replace('\n', "\r\n"));
    for text in [windows, good.replace("title: T\n", "title: T\nstray\n")] {
        w.put(&text);
        let list = w.ok("page.list", json!({}));
        w.page = list["items"][0]["id"].as_str().unwrap().to_string();
        let got = w.ok("page.get", json!({ "page": w.page, "format": "source" }));
        assert_eq!(got["markdown"], json!(text));
        assert_eq!(got["path"], json!(w.path));
        w.set(&good, got["rev"].as_str().unwrap()).unwrap();
        assert_eq!(w.file(), good);
    }
}

#[test]
fn at_l1_22_c_page_get_source_reads_a_conflicted_page() {
    let mut w = W::new();
    let marked = format!("{}\n<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n", w.file());
    w.put(&marked);
    let got = w.ok("page.get", json!({ "page": w.page, "format": "source" }));
    assert_eq!(got["markdown"], json!(marked));
    // The rev is current: a text without markers and without the front matter is refused.
    let e = w.set("x", got["rev"].as_str().unwrap()).unwrap_err();
    assert_eq!(code(&e), "invalid_params", "{e}");
    assert_eq!(w.file(), marked);
}

#[test]
fn conflict_markers_are_written_by_set_markdown_and_a_stale_rev_is_still_refused() {
    let mut w = W::new();
    let file = w.file();
    let marked = format!("{file}<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n");
    let rev = w.rev();
    assert_eq!(w.set(&marked, &rev).unwrap()["conflicted"], json!(true));
    assert_eq!(w.file(), marked);
    // The page is conflicted now: reading it says so, and a stale revision writes nothing.
    let read = w.s.run("page.get", &json!({ "page": w.page }), &Actor::app()).unwrap_err();
    assert_eq!(code(&read), "conflict");
    let e = w.set(&file, &rev).unwrap_err();
    assert_eq!(code(&e), "conflict");
    assert_eq!(w.file(), marked);
}
