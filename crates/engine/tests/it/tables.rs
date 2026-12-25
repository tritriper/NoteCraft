//! Acceptance tests of US-L1-15, engine half: simple tables through `page.get`, `block.*`,
//! `select.set`, `text.*` and `table.*` (AT-L1-15-a to -c). Every check reads the file back.

use std::path::PathBuf;

use notecraft_engine::{Actor, CmdError, ErrorCode, Session};
use serde_json::{Value, json};

use crate::support::*;

struct W {
    _dir: TempDir,
    ws: PathBuf,
    s: Session,
    page: String,
    path: String,
    head: String,
}

impl W {
    /// A workspace with one page whose body is exactly `body`.
    fn new(body: &str) -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Session::new(registry());
        let made = s.run("workspace.create", &path_param(&project), &Actor::app()).unwrap();
        let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
        let r = s.run("page.create", &json!({ "title": "T", "markdown": "seed" }), &Actor::app()).unwrap();
        let (page, path) = (r["page"].as_str().unwrap().to_string(), r["path"].as_str().unwrap().to_string());
        let text = std::fs::read_to_string(ws.join(&path)).unwrap();
        let mut head = text.split("seed").next().unwrap().to_string();
        if body.contains("\r\n") {
            head = head.replace('\n', "\r\n");
        }
        std::fs::write(ws.join(&path), format!("{head}{body}")).unwrap();
        W { _dir: dir, ws, s, page, path, head }
    }

    fn run(&mut self, id: &str, mut params: Value) -> Result<Value, CmdError> {
        if id.starts_with("block.") || id.starts_with("table.") || id == "select.set" || id == "page.get" {
            params["page"] = json!(self.page);
        }
        self.s.run(id, &params, &Actor::app())
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.run(id, params.clone()).unwrap_or_else(|e| panic!("{id} {params} failed: {e} on {:?}", self.body()))
    }

    fn err(&mut self, id: &str, params: Value) -> CmdError {
        let before = self.body();
        let e = self.run(id, params).expect_err("the command should fail");
        assert_eq!(self.body(), before, "a refused command writes nothing");
        e
    }

    fn body(&self) -> String {
        let text = std::fs::read_to_string(self.ws.join(&self.path)).unwrap();
        text.strip_prefix(&self.head).unwrap_or_else(|| panic!("front matter changed: {text:?}")).to_string()
    }

    fn blocks(&mut self) -> Vec<Value> {
        self.ok("page.get", json!({ "format": "blocks" }))["blocks"].as_array().unwrap().clone()
    }

    fn id(&mut self, n: usize) -> String {
        self.blocks()[n]["block"].as_str().unwrap().to_string()
    }

    fn table(&mut self) -> Value {
        self.blocks().into_iter().find(|b| b["type"] == "table").unwrap_or_else(|| panic!("no table in {:?}", self.body()))
    }

    fn table_id(&mut self) -> String {
        self.table()["block"].as_str().unwrap().to_string()
    }

    /// The cell texts, row by row.
    fn cells(&mut self) -> Value {
        self.table()["rows"].clone()
    }

    fn on_table(&mut self, id: &str, mut params: Value) -> Result<Value, CmdError> {
        params["block"] = json!(self.table_id());
        self.run(id, params)
    }

    /// Puts the caret at the end of a cell and types.
    fn fill(&mut self, row: usize, column: usize, text: &str) {
        let at = self.cells()[row][column].as_str().unwrap().chars().count();
        self.on_table("select.set", json!({ "row": row, "column": column, "from": at, "to": at })).unwrap();
        for c in text.chars() {
            self.ok("text.insert", json!({ "text": c.to_string() }));
        }
    }

    fn undo(&mut self) {
        self.ok("edit.undo", json!({}));
    }
}

#[test]
fn at_l1_15_a_a_new_table_is_typed_in_grows_a_row_and_is_a_gfm_table_with_a_header() {
    let mut w = W::new("intro\n");
    let intro = w.id(0);
    w.ok("block.insert", json!({ "type": "table", "after": intro }));
    assert_eq!(w.body(), "intro\n\n|  |  |\n| --- | --- |\n|  |  |\n");
    w.fill(0, 0, "Shot list");
    w.fill(0, 1, "a|b");
    w.fill(1, 1, "last one ");
    // The space typed at the end is held, and the next letter does not join the word before it.
    assert_eq!(w.cells(), json!([["Shot list", "a|b"], ["", "last one "]]));
    w.ok("text.insert", json!({ "text": "x" }));
    // Tab at the last cell: the window adds a row after the last one.
    w.on_table("table.insertRow", json!({ "index": 2 })).unwrap();
    assert_eq!(w.body(), "intro\n\n| Shot list | a\\|b |\n| --- | --- |\n|  | last one x |\n|  |  |\n");
    w.fill(2, 0, "z");
    let read = notecraft_md::read_table(w.body().strip_prefix("intro\n\n").unwrap()).expect("a GFM table");
    assert_eq!((read.rows(), read.columns(), read.cell(2, 0).as_deref()), (3, 2, Some("z")));
}

const HAND: &str = "head  \n\n| a  |b|\n|:--|--:|\n|   c |  d  |\n| e | f | extra |\n\ntail  \n";

#[test]
fn at_l1_15_b_rows_and_columns_are_inserted_and_deleted_each_as_one_undo_step() {
    let mut w = W::new(HAND);
    let cases = [
        ("table.insertRow", 1, "| a  |b|\n|:--|--:|\n|  |  |\n|   c |  d  |\n| e | f | extra |\n"),
        ("table.insertColumn", 2, "| a  |b|  |\n|:--|--:| --- |\n|   c |  d  |  |\n| e | f |  | extra |\n"),
        ("table.deleteRow", 1, "| a  |b|\n|:--|--:|\n| e | f | extra |\n"),
        ("table.deleteColumn", 0, "|b|\n|--:|\n|  d  |\n| f | extra |\n"),
    ];
    for (command, index, table) in cases {
        w.on_table(command, json!({ "index": index })).unwrap_or_else(|e| panic!("{command}: {e}"));
        assert_eq!(w.body(), format!("head  \n\n{table}\ntail  \n"), "{command}");
        w.undo();
        assert_eq!(w.body(), HAND, "{command}: one undo step");
    }
    w.on_table("table.setCell", json!({ "row": 1, "column": 1, "markdown": "**x** | y" })).unwrap();
    assert_eq!(w.body(), HAND.replace("|  d  |", "|  **x** \\| y  |"));
    w.undo();
    assert_eq!(w.body(), HAND);
}

#[test]
fn at_l1_15_b_what_would_leave_no_table_is_refused() {
    let mut w = W::new("| a |\n|---|\n");
    for (command, params, reason) in [
        ("table.deleteRow", json!({ "index": 0 }), "lastRow"),
        ("table.deleteColumn", json!({ "index": 0 }), "lastColumn"),
        ("table.deleteRow", json!({ "index": 1 }), "outOfRange"),
        ("table.insertRow", json!({ "index": 2 }), "outOfRange"),
        ("table.insertColumn", json!({ "index": 2 }), "outOfRange"),
        ("table.setCell", json!({ "row": 1, "column": 0, "markdown": "x" }), "outOfRange"),
        ("table.setCell", json!({ "row": 0, "column": 1, "markdown": "x" }), "outOfRange"),
        ("table.setCell", json!({ "row": 0, "column": 0, "markdown": "a\nb" }), "line_break"),
        ("select.set", json!({ "row": 3, "column": 0, "from": 0, "to": 0 }), "outOfRange"),
        ("select.set", json!({ "from": 0, "to": 0 }), "no_cell"),
        ("block.turnInto", json!({ "type": "heading", "level": 1 }), "incompatible"),
        ("block.turnInto", json!({ "type": "table" }), "incompatible"),
    ] {
        w.table_id();
        let before = w.body();
        let e = w.on_table(command, params.clone()).expect_err(command);
        assert_eq!(e.code, ErrorCode::InvalidParams, "{command} {params}: {e}");
        assert_eq!(e.details["reason"], reason, "{command} {params}: {e}");
        assert_eq!(w.body(), before, "{command}");
    }
    assert_eq!(w.on_table("block.setText", json!({ "markdown": "x" })).unwrap_err().details["reason"], "no_text");
    let mut w = W::new("text\n");
    let text = w.id(0);
    for command in ["table.insertRow", "table.deleteColumn"] {
        assert_eq!(w.err(command, json!({ "block": text, "index": 0 })).details["reason"], "not_a_table");
    }
    assert_eq!(w.err("block.turnInto", json!({ "block": text, "type": "table" })).details["reason"], "incompatible");
    assert_eq!(w.err("block.insert", json!({ "type": "table", "markdown": "x" })).code, ErrorCode::InvalidParams);
}

#[test]
fn at_l1_15_c_a_full_table_is_not_grown_and_the_hint_names_a_database() {
    let row = "| x |\n";
    let mut w = W::new(&format!("| h |\n|---|\n{}", row.repeat(98)));
    w.on_table("table.insertRow", json!({ "index": 99 })).unwrap();
    let e = w.on_table("table.insertRow", json!({ "index": 100 })).unwrap_err();
    assert_eq!(e.details["reason"], "tableLimit", "{e}");
    assert!(e.to_string().contains("database"), "{e}");
    for column in 1..20 {
        w.on_table("table.insertColumn", json!({ "index": column })).unwrap();
    }
    let e = w.on_table("table.insertColumn", json!({ "index": 0 })).unwrap_err();
    assert!(e.details["reason"] == "tableLimit" && e.to_string().contains("database"), "{e}");

    // A larger table written by hand is shown and kept: it can be edited and shrunk, not grown.
    let big = format!("| h |\n|---|\n{}", row.repeat(150));
    let mut w = W::new(&big);
    assert_eq!(w.cells().as_array().unwrap().len(), 151);
    assert_eq!(w.on_table("table.insertRow", json!({ "index": 1 })).unwrap_err().details["reason"], "tableLimit");
    w.fill(150, 0, "y");
    assert_eq!(w.body(), format!("| h |\n|---|\n{}| xy |\n", row.repeat(149)));
    w.on_table("table.deleteRow", json!({ "index": 1 })).unwrap();
    assert_eq!(w.body(), format!("| h |\n|---|\n{}| xy |\n", row.repeat(148)));
}

#[test]
fn a_cell_takes_the_inline_editor_and_enter_moves_down_then_out() {
    let mut w = W::new("| h |\n|---|\n| one |\n");
    w.on_table("select.set", json!({ "row": 1, "column": 0, "from": 0, "to": 3 })).unwrap();
    w.ok("text.toggleMark", json!({ "mark": "bold" }));
    assert_eq!(w.body(), "| h |\n|---|\n| **one** |\n");
    w.on_table("select.set", json!({ "row": 0, "column": 0, "from": 0, "to": 1 })).unwrap();
    w.ok("text.setLink", json!({ "url": "https://example.org/a|b" }));
    assert_eq!(w.cells()[0][0], "[h](https://example.org/a|b)");
    // At the ends of a cell nothing is joined or removed.
    w.on_table("select.set", json!({ "row": 1, "column": 0, "from": 0, "to": 0 })).unwrap();
    let before = w.body();
    w.ok("text.delete", json!({ "direction": "backward" }));
    w.on_table("select.set", json!({ "row": 0, "column": 0, "from": 0, "to": 0 })).unwrap();
    // Enter goes to the cell below; from the last row, to a new paragraph after the table.
    w.ok("text.splitBlock", json!({}));
    assert_eq!(w.body(), before);
    w.ok("text.insert", json!({ "text": "2" }));
    assert_eq!(w.cells()[1][0].as_str().unwrap(), "**one**2");
    w.ok("text.splitBlock", json!({}));
    w.ok("text.insert", json!({ "text": "out" }));
    assert!(w.body().ends_with("| **one**2 |\n\nout\n"), "{:?}", w.body());
    // Back in an empty line after the table, Backspace takes the line and goes to the last cell.
    for _ in 0..4 {
        w.ok("text.delete", json!({ "direction": "backward" }));
    }
    assert!(w.body().ends_with("| **one**2 |\n"), "{:?}", w.body());
    w.ok("text.insert", json!({ "text": "!" }));
    assert!(w.body().ends_with("| **one**2! |\n"), "{:?}", w.body());
}

#[test]
fn links_mentions_search_and_backlinks_see_the_cells() {
    let mut w = W::new("seed\n");
    let other = w.ok("page.create", json!({ "title": "Harbour", "markdown": "x" }));
    let (id, path) = (other["page"].as_str().unwrap().to_string(), other["path"].as_str().unwrap().to_string());
    let file = path.strip_prefix("pages/").unwrap().to_string();
    let body = format!("> | where |\n> |---|\n> | [Harbour]({file}) lighthouse |\n");
    std::fs::write(w.ws.join(&w.path), format!("{}{body}", w.head)).unwrap();
    let back = w.ok("link.backlinks", json!({ "page": id }));
    assert!(back.to_string().contains(&w.page), "{back}");
    let found = w.ok("search.query", json!({ "text": "lighthouse" }));
    assert!(found.to_string().contains(&w.page), "{found}");
    // A new title with a pipe stays one cell.
    w.ok("page.rename", json!({ "page": id, "title": "North | South" }));
    assert_eq!(w.cells(), json!([["where"], [format!("[North | South]({file}) lighthouse")]]));
    assert!(w.body().contains("North \\| South"), "{}", w.body());
    // A link written by a command into a cell is found too.
    w.on_table("table.setCell", json!({ "row": 0, "column": 0, "markdown": format!("[N]({file})") })).unwrap();
    let list = w.ok("link.list", json!({ "page": w.page }));
    assert_eq!(list["total"], 2, "{list}");
}

/// A page with a table in every place that can hold one, and lines that no command concerns.
const RICH: &str = "head  \n\n|a|b|\n|-|-|\n|c \\| d|e|\n\n> | q |\n> |:-:|\n> | r |\n\n> [!TIP]\n> t\n>\n> s | u\n> --|--\n> v\n\n<details>\n<summary>T</summary>\n\n| in |\n|----|\n\n</details>\n\n- item\n\n  | li | w |\n  | -- | - |\n  | 1  |\n\ntail  \n";

/// Every table command on every table, and the block commands around them: each works or says why,
/// the lines it does not concern keep their bytes, and one undo gives the page back.
#[test]
fn every_table_command_on_every_table_keeps_the_other_lines_and_undoes_in_one_step() {
    for (eol, final_newline) in [("\n", true), ("\r\n", true), ("\n", false), ("\r\n", false)] {
        let mut body = RICH.replace('\n', eol);
        if !final_newline {
            body.truncate(body.len() - eol.len());
        }
        let mut w = W::new(&body);
        let blocks = w.blocks();
        let tables: Vec<usize> = (0..blocks.len()).filter(|n| blocks[*n]["type"] == "table").collect();
        assert_eq!(tables.len(), 5, "{blocks:#?}");
        for n in tables {
            let rows = blocks[n]["rows"].as_array().unwrap().len();
            let columns = blocks[n]["rows"][0].as_array().unwrap().len();
            let mut actions = vec![("block.delete", json!({})), ("block.indent", json!({})), ("block.outdent", json!({}))];
            for index in [0, rows - 1, rows] {
                actions.push(("table.insertRow", json!({ "index": index })));
                actions.push(("table.deleteRow", json!({ "index": index })));
            }
            for index in [0, columns] {
                actions.push(("table.insertColumn", json!({ "index": index })));
                actions.push(("table.deleteColumn", json!({ "index": index })));
            }
            for text in ["", "z", "a|b", " ", "# h", "- i"] {
                actions.push(("table.setCell", json!({ "row": 0, "column": 0, "markdown": text })));
                actions.push(("table.setCell", json!({ "row": rows - 1, "column": columns - 1, "markdown": text })));
            }
            for (command, mut params) in actions {
                params["block"] = json!(w.id(n));
                let what = format!("{command} {params} on {n} {eol:?}");
                match w.run(command, params) {
                    Err(e) => {
                        assert_eq!(w.body(), body, "{what}: a refusal writes nothing");
                        assert!(e.details.get("reason").is_none_or(|r| r != "unrepresentable"), "{what}: {e}");
                    }
                    Ok(v) if v["changed"] == false || w.body() == body => {}
                    Ok(_) => {
                        let written = w.body();
                        assert!(eol == "\n" || !written.replace("\r\n", "").contains(['\r', '\n']), "{what}: {written:?}");
                        assert!(written.starts_with(&format!("head  {eol}")), "{what}: {written:?}");
                        assert!(written.trim_end_matches(['\r', '\n']).ends_with(&format!("{eol}tail  ")), "{what}: {written:?}");
                        // Each of the other tables is as it was.
                        let now = w.blocks();
                        let others = |list: &[Value]| list.iter().filter(|b| b["type"] == "table").map(|b| b["markdown"].clone()).collect::<Vec<_>>();
                        let (was, is) = (others(&blocks), others(&now));
                        let gone = was.iter().filter(|t| !is.contains(t)).count();
                        assert!(gone <= 1, "{what}: {written:?}");
                        w.undo();
                        assert_eq!(w.body(), body, "{what}: undo");
                    }
                }
            }
        }
    }
}
