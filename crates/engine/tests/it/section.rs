//! `section.replace` and the sections of `page.get` (US-L1-12): what the MCP tests do not reach,
//! the edges of the splice. Every check reads the file back.

use std::path::PathBuf;

use notecraft_engine::{Actor, CmdError, Session};
use serde_json::{Value, json};

use crate::support::*;

struct W {
    _dir: TempDir,
    s: Session,
    page: String,
    file: PathBuf,
}

impl W {
    /// A workspace with one page whose file is replaced by `front matter + body`.
    fn new(body: &str) -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Session::new(registry());
        let made = s.run("workspace.create", &path_param(&project), &Actor::app()).unwrap();
        let r = s.run("page.create", &json!({ "title": "T" }), &Actor::app()).unwrap();
        let file = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft").join(r["path"].as_str().unwrap());
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str(body);
        std::fs::write(&file, text).unwrap();
        W { _dir: dir, s, page: r["page"].as_str().unwrap().to_string(), file }
    }

    fn disk(&self) -> String {
        std::fs::read_to_string(&self.file).unwrap()
    }

    fn replace(&mut self, mut params: Value) -> Result<Value, CmdError> {
        params["page"] = json!(self.page);
        self.s.run("section.replace", &params, &Actor::app())
    }
}

/// `body` after replacing the section `heading` with `markdown` is `want`; all else untouched.
fn check(body: &str, heading: &str, markdown: &str, want: &str) {
    let mut w = W::new(body);
    let before = w.disk();
    w.replace(json!({ "heading": heading, "markdown": markdown })).unwrap_or_else(|e| panic!("{body:?} {markdown:?}: {e}"));
    let head = before.strip_suffix(body).unwrap();
    assert_eq!(w.disk(), format!("{head}{want}"), "{body:?} {heading} {markdown:?}");
}

#[test]
fn the_splice_keeps_the_blank_lines_and_line_endings_around_the_section() {
    check("## A\n## B\n", "A", "x", "## A\n\nx\n## B\n");
    check("## A\n\n\n## B\n", "A", "x", "## A\n\nx\n\n\n## B\n");
    check("## A", "A", "x", "## A\n\nx");
    check("## A\ntext", "A", "x", "## A\nx");
    check("## A\n\nold\n\n\n## B\n", "A", "\n\nnew\n\n", "## A\n\nnew\n\n\n## B\n");
    check("## A\n\nold\n\n## B\n", "A", "", "## A\n\n## B\n");
    check("## A\r\n\r\nold\r\n\r\n## B\r\n", "A", "one\ntwo", "## A\r\n\r\none\r\ntwo\r\n\r\n## B\r\n");
    // A replacement that ends in a paragraph must not join a setext heading that follows at once.
    check("## A\n\n```\nold\n```\nB\n---\nb\n", "A", "new", "## A\n\nnew\n\nB\n---\nb\n");
    // A setext heading in the replacement must not take the paragraph above into its text.
    check("intro\n## A\nold\n", "A", "Alpha\n---", "intro\n\nAlpha\n---\n");
    // A lower heading belongs to the section; a higher one ends it.
    check("## A\n\n### a\n\n# Top\n", "A", "x", "## A\n\nx\n\n# Top\n");
    // A heading of another level is content: the section's heading stays.
    check("## A\n\nold\n", "A", "### sub", "## A\n\n### sub\n");
}

#[test]
fn markdown_that_would_change_the_rest_of_the_page_is_refused() {
    for markdown in ["```\nnever closed", "<!-- never closed"] {
        let mut w = W::new("## A\n\nold\n\n## B\n\nkept\n");
        let before = w.disk();
        let e = w.replace(json!({ "heading": "A", "markdown": markdown })).unwrap_err();
        assert_eq!(e.code.as_str(), "invalid_params", "{e}");
        assert_eq!(w.disk(), before, "{markdown}");
    }
}

#[test]
fn a_heading_is_named_once_by_its_exact_text_or_its_index() {
    let mut w = W::new("## Alpha\n\nx\n");
    let before = w.disk();
    let cases = [
        (json!({ "markdown": "y" }), "invalid_params"),
        (json!({ "heading": "Alpha", "headingIndex": 0, "markdown": "y" }), "invalid_params"),
        (json!({ "heading": "alpha", "markdown": "y" }), "not_found"),
        (json!({ "heading": "## Alpha", "markdown": "y" }), "not_found"),
        (json!({ "headingIndex": 1, "markdown": "y" }), "not_found"),
    ];
    for (params, code) in cases {
        let e = w.replace(params.clone()).unwrap_err();
        assert_eq!(e.code.as_str(), code, "{params}: {e}");
    }
    assert_eq!(w.disk(), before);
}
