//! US-L1-21: the limits of file-format §10 as the commands apply them, each at the limit and just
//! past it, through a real workspace.

use std::path::PathBuf;

use notecraft_engine::{Actor, CmdError, Session};
use serde_json::{Value, json};

use crate::support::*;

/// 10 MiB of Markdown with a whole front matter on top.
const PAGE_MAX: usize = (10 << 20) + (64 << 10);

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

    fn run(&mut self, id: &str, params: Value) -> Result<Value, CmdError> {
        self.s.run(id, &params, &Actor::app())
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.run(id, params).unwrap_or_else(|e| panic!("{id} failed: {e}"))
    }

    fn create(&mut self, title: &str) -> (String, String) {
        let r = self.ok("page.create", json!({ "title": title }));
        (r["page"].as_str().unwrap().to_string(), r["path"].as_str().unwrap().to_string())
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.ws.join(rel)).unwrap()
    }

    fn write(&self, rel: &str, text: &str) {
        std::fs::write(self.ws.join(rel), text).unwrap();
    }
}

fn reason(e: &CmdError) -> (&str, &str) {
    (e.code.as_str(), e.details.get("reason").and_then(Value::as_str).unwrap_or(""))
}

fn notices(v: &Value) -> Vec<&str> {
    v["notices"].as_array().into_iter().flatten().filter_map(|n| n["code"].as_str()).collect()
}

/// `text` with a front matter line added so that its closing fence starts `at` bytes in.
fn padded(text: &str, at: usize) -> String {
    let close = text.find("\n---\n").unwrap() + 1;
    let pad = at - close - "pad: \n".len();
    format!("{}pad: {}\n{}", &text[..close], "v".repeat(pad), &text[close..])
}

#[test]
fn a_command_that_would_write_over_64_kib_of_front_matter_is_refused() {
    let mut w = W::new();
    let (id, path) = w.create("A");
    let base = w.read(&path);
    let added = "icon: \u{1F4C4}\n".len();

    w.write(&path, &padded(&base, 65536 - added));
    w.ok("page.setIcon", json!({ "page": id, "icon": "\u{1F4C4}" }));

    let over = padded(&base, 65536 - added + 1);
    w.write(&path, &over);
    let e = w.run("page.setIcon", json!({ "page": id, "icon": "\u{1F4C4}" })).unwrap_err();
    assert_eq!(reason(&e), ("invalid_params", "frontMatterTooLarge"), "{e}");
    // The copy gets " (copy)" in its title: a full block has no room for it.
    w.write(&path, &padded(&base, 65536));
    let e = w.run("page.duplicate", json!({ "page": id })).unwrap_err();
    assert_eq!(reason(&e), ("invalid_params", "frontMatterTooLarge"), "{e}");
    w.write(&path, &over);

    let rev = w.ok("page.get", json!({ "page": id, "format": "source" }))["rev"].clone();
    let e = w.run("page.setMarkdown", json!({ "page": id, "text": padded(&base, 65537), "expectedRev": rev })).unwrap_err();
    assert_eq!(reason(&e), ("invalid_params", "frontMatterTooLarge"), "{e}");
    w.ok("page.setMarkdown", json!({ "page": id, "text": padded(&base, 65536), "expectedRev": rev }));
}

#[test]
fn a_page_over_10_mib_opens_read_only_with_a_notice_and_is_never_written() {
    let mut w = W::new();
    let (id, path) = w.create("Big");
    let base = w.read(&path);
    let body = |total: usize| {
        let mut text = format!("{base}\n");
        while text.len() < total {
            let n = (total - text.len()).min(100);
            text.push_str(&"w".repeat(n - 1));
            text.push('\n');
        }
        text
    };

    w.write(&path, &body(PAGE_MAX));
    let got = w.ok("page.get", json!({ "page": id }));
    assert!(got["readOnly"].is_null() && !notices(&got).contains(&"page_too_large"));
    w.ok("page.setIcon", json!({ "page": id, "icon": null }));

    // Just past the limit, and past what the store reads at all.
    for total in [PAGE_MAX + 1, PAGE_MAX + (1 << 20)] {
        let text = body(total);
        w.write(&path, &text);
        for format in ["markdown", "blocks", "source", "outline"] {
            let got = w.ok("page.get", json!({ "page": id, "format": format }));
            assert_eq!(got["readOnly"], json!(true), "{format}");
            assert_eq!(notices(&got), ["page_too_large"], "{format}");
        }
        for (command, params) in [
            ("page.rename", json!({ "page": id, "title": "Other" })),
            ("page.setIcon", json!({ "page": id, "icon": "\u{1F4C4}" })),
            ("block.insert", json!({ "page": id, "type": "paragraph", "markdown": "x" })),
            ("page.trash", json!({ "page": id })),
        ] {
            let e = w.run(command, params).unwrap_err();
            assert_eq!(reason(&e), ("read_only", "pageTooLarge"), "{command}: {e}");
        }
        assert_eq!(w.read(&path), text, "written at {total}");
    }
}

#[test]
fn a_command_that_would_grow_a_page_past_10_mib_is_refused() {
    let mut w = W::new();
    let (id, path) = w.create("Full");
    let mut text = w.read(&path);
    text.push('\n');
    while text.len() < PAGE_MAX - 200 {
        text.push_str(&"w".repeat(99));
        text.push('\n');
    }
    w.write(&path, &text);
    let e = w.run("block.insert", json!({ "page": id, "type": "paragraph", "markdown": "y".repeat(1000) })).unwrap_err();
    assert_eq!(reason(&e), ("invalid_params", "pageTooLarge"), "{e}");
    assert_eq!(w.read(&path), text);
    w.ok("block.insert", json!({ "page": id, "type": "paragraph", "markdown": "y" }));
}

#[test]
fn a_title_over_1000_characters_is_refused_by_commands_and_truncated_when_read() {
    let mut w = W::new();
    let (id, path) = w.create(&"t".repeat(1000));
    let e = w.run("page.create", json!({ "title": "t".repeat(1001) })).unwrap_err();
    assert_eq!(e.code.as_str(), "invalid_params");

    let base = w.read(&path);
    let long = base.replace(&"t".repeat(1000), &"é".repeat(1500));
    let rev = w.ok("page.get", json!({ "page": id, "format": "source" }))["rev"].clone();
    let e = w.run("page.setMarkdown", json!({ "page": id, "text": long, "expectedRev": rev })).unwrap_err();
    assert_eq!(e.code.as_str(), "invalid_params", "{e}");

    // Written by another tool: shown cut, kept whole.
    w.write(&path, &long);
    let title = w.ok("page.get", json!({ "page": id }))["title"].as_str().unwrap().to_string();
    assert_eq!(title, "é".repeat(1000));
    let listed = w.ok("page.list", json!({}));
    assert_eq!(listed["items"][0]["title"].as_str().unwrap().chars().count(), 1000);
    assert_eq!(w.read(&path), long);
    // Source mode still edits the rest of such a page.
    let rev = w.ok("page.get", json!({ "page": id, "format": "source" }))["rev"].clone();
    w.ok("page.setMarkdown", json!({ "page": id, "text": format!("{long}more\n"), "expectedRev": rev }));
}

#[test]
fn pages_nest_32_folders_deep_and_no_deeper() {
    let mut w = W::new();
    let mut parent = w.create("p0").0;
    // The 33rd page sits in 32 folders below pages/.
    for n in 1..=32 {
        parent = w.ok("page.create", json!({ "title": format!("p{n}"), "parent": parent }))["page"].as_str().unwrap().to_string();
    }
    let e = w.run("page.create", json!({ "title": "deeper", "parent": parent })).unwrap_err();
    assert_eq!(reason(&e), ("invalid_params", "depth"), "{e}");
}

#[test]
fn undo_keeps_1000_steps_and_says_when_it_first_drops_one() {
    let mut w = W::new();
    let (id, _) = w.create("Steps");
    let icons = ["\u{1F4C4}", "\u{1F4DD}"];
    let set = |w: &mut W, n: usize| w.ok("page.setIcon", json!({ "page": id, "icon": icons[n % 2] }));
    for n in 1..1000 {
        assert!(notices(&set(&mut w, n)).is_empty(), "step {n}");
    }
    assert_eq!(w.s.history().len(), 1000);
    assert_eq!(notices(&set(&mut w, 1000)), ["undo_history_trimmed"]);
    assert_eq!(w.s.history().len(), 1000);
    assert!(notices(&set(&mut w, 1001)).is_empty(), "told once");
}

/// `n` bytes of short lines.
fn lines(n: usize) -> String {
    let mut out = String::with_capacity(n);
    while out.len() < n {
        let take = (n - out.len()).min(100);
        out.push_str(&"w".repeat(take - 1));
        out.push('\n');
    }
    out
}

#[test]
fn a_conflicted_page_over_the_limit_is_listed_and_never_written_from_its_shown_part() {
    let mut w = W::new();
    let (id, path) = w.create("Both");
    let base = w.read(&path);
    // Just over the limit, and two sides whose closing marker lies past what is read.
    let small = format!("{base}<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n{}", lines(PAGE_MAX));
    let large = format!("{base}<<<<<<< ours\n{}=======\n{}>>>>>>> theirs\n", lines(6 << 20), lines(6 << 20));
    for text in [small, large] {
        w.write(&path, &text);
        let listed = w.ok("conflict.list", json!({}));
        assert_eq!(listed["conflicts"][0]["path"], json!(path), "{}", text.len());
        let e = w.run("page.get", json!({ "page": id, "format": "blocks" })).unwrap_err();
        assert_eq!(reason(&e), ("conflict", "conflicted"), "{}: {e}", text.len());
        let shown = w.ok("page.get", json!({ "page": id, "format": "source" }));
        assert_eq!(shown["truncated"], json!(true));
        let rev = shown["rev"].clone();
        let e = w.run("page.setMarkdown", json!({ "page": id, "text": base, "expectedRev": rev })).unwrap_err();
        assert_eq!(reason(&e), ("read_only", "pageTooLarge"), "{e}");
        assert_eq!(w.read(&path), text);
    }
}

#[test]
fn the_largest_page_a_command_makes_can_be_moved_copied_searched_linked_and_edited() {
    let mut w = W::new();
    let (target, _) = w.create("Target");
    let target_path = w.ok("page.get", json!({ "page": target }))["path"].as_str().unwrap().to_string();
    let link = format!("[Target]({})", target_path.strip_prefix("pages/").unwrap());
    // The word and the link stand at the very end, past 10 MiB of the file.
    let head = "# h\n\nzebra\n\n# tail\n\n";
    let tail = format!("\n{link}\n\nokapi\n");
    let body = format!("{head}{}{tail}", lines((10 << 20) - head.len() - tail.len()));
    let r = w.ok("page.create", json!({ "title": "Full", "markdown": body }));
    let (id, path) = (r["page"].as_str().unwrap().to_string(), r["path"].as_str().unwrap().to_string());
    assert!(w.read(&path).len() > 10 << 20);

    let source = w.ok("page.get", json!({ "page": id, "format": "source" }));
    let text = source["markdown"].as_str().unwrap().replacen("zebra", "Zebra", 1);
    w.ok("page.setMarkdown", json!({ "page": id, "text": text, "expectedRev": source["rev"] }));
    w.ok("section.replace", json!({ "page": id, "heading": "h", "markdown": "# h\n\nchanged\n" }));
    let found = w.ok("search.query", json!({ "text": "okapi" }));
    assert_eq!(found["results"].as_array().map(Vec::len), Some(1), "{found}");
    let back = w.ok("link.backlinks", json!({ "page": target }));
    assert!(back.to_string().contains(&id), "{back}");
    let renamed = w.ok("page.renameFile", json!({ "page": target }));
    assert!(renamed.get("notices").is_none(), "{renamed}");
    w.ok("page.duplicate", json!({ "page": id }));
    let parent = w.create("Parent").0;
    w.ok("page.move", json!({ "page": id, "parent": parent }));
}

#[test]
fn a_linking_page_too_big_to_rewrite_is_reported() {
    let mut w = W::new();
    let (target, target_path) = w.create("Target");
    let (big, path) = w.create("Huge");
    let name = target_path.strip_prefix("pages/").unwrap();
    // The link lies past what is read.
    let text = format!("{}\n{}[Target]({name})\n", w.read(&path), lines(PAGE_MAX + 1000));
    w.write(&path, &text);
    let parent = w.create("Parent").0;
    let moved = w.ok("page.move", json!({ "page": target, "parent": parent }));
    let said = moved["notices"].as_array().unwrap();
    assert!(said.iter().any(|n| n["code"] == json!("links_not_rewritten") && n["path"] == json!(path)), "{moved}");
    assert_eq!(w.read(&path), text, "{big}");
}

#[test]
fn a_rename_compares_mentions_with_the_whole_of_a_long_title() {
    let mut w = W::new();
    let (id, path) = w.create("Long");
    let long = "n".repeat(1200);
    let text = w.read(&path).replace("title: Long", &format!("title: {long}"));
    w.write(&path, &text);
    let (_, other) = w.create("Other");
    let name = path.strip_prefix("pages/").unwrap();
    let mention = format!("{}\n[{long}]({name})\n", w.read(&other));
    w.write(&other, &mention);
    w.ok("page.rename", json!({ "page": id, "title": "Short" }));
    assert!(w.read(&other).contains(&format!("[Short]({name})")));
}

#[test]
fn a_front_matter_over_64_kib_is_not_part_of_the_body() {
    let mut w = W::new();
    let (id, path) = w.create("Fat");
    let base = w.read(&path);
    w.write(&path, &format!("{}body\n", padded(&base, 70_000)));
    // Its own id cannot be read: it goes by the one the list gives.
    let listed = w.ok("page.list", json!({}))["items"][0]["id"].clone();
    assert_ne!(listed, json!(id));
    let got = w.ok("page.get", json!({ "page": listed }));
    let markdown = got["markdown"].as_str().unwrap();
    assert!(!markdown.contains("pad:") && markdown.ends_with("body\n"), "{}", markdown.len());
}

#[test]
fn no_command_writes_a_second_front_matter_over_one_too_long_to_read() {
    let mut w = W::new();
    let (_, path) = w.create("Fat");
    let base = w.read(&path);
    // Short lines, so that what the scan reads ends inside one, before its colon.
    for extra in 0..28 {
        let head = base.split_once("\n---\n").unwrap().0;
        let text = format!("{head}\n{}{}---\nbody\n", "p".repeat(extra) + ": x\n", "description_of_item_0001: x\n".repeat(3000));
        w.write(&path, &text);
        let listed = w.ok("page.list", json!({}))["items"][0]["id"].as_str().unwrap().to_string();
        for (command, params) in [
            ("page.setIcon", json!({ "page": listed, "icon": "\u{1F4C4}" })),
            ("page.rename", json!({ "page": listed, "title": "Other" })),
            ("page.trash", json!({ "page": listed })),
            ("block.insert", json!({ "page": listed, "type": "paragraph", "markdown": "x" })),
            ("page.duplicate", json!({ "page": listed })),
        ] {
            let e = w.run(command, params).unwrap_err();
            assert_eq!(reason(&e), ("read_only", "oversized"), "{extra} {command}: {e}");
        }
        assert_eq!(w.read(&path), text);
    }
}

#[test]
fn link_list_says_that_a_page_over_the_limit_is_not_all_listed() {
    let mut w = W::new();
    let (_, path) = w.create("Huge");
    let text = format!("{}\n{}", w.read(&path), lines(PAGE_MAX + 100));
    w.write(&path, &text);
    let listed = w.ok("link.list", json!({}));
    assert_eq!(notices(&listed), ["links_not_listed"], "{listed}");
}

#[test]
fn a_mention_written_with_the_cut_title_follows_a_rename_too() {
    let mut w = W::new();
    let (id, path) = w.create("Long");
    let long = "n".repeat(1200);
    let text = w.read(&path).replace("title: Long", &format!("title: {long}"));
    w.write(&path, &text);
    let (_, other) = w.create("Other");
    let name = path.strip_prefix("pages/").unwrap();
    // As the picker writes it: with the title the window shows.
    let mention = format!("{}\n[{}]({name})\n", w.read(&other), "n".repeat(1000));
    w.write(&other, &mention);
    w.ok("page.rename", json!({ "page": id, "title": "Short" }));
    assert!(w.read(&other).contains(&format!("[Short]({name})")));
}

#[test]
fn a_section_that_would_grow_a_page_past_the_limit_says_why() {
    let mut w = W::new();
    let body = format!("# h\n\nx\n\n# tail\n\n{}", lines((10 << 20) - 30));
    let id = w.ok("page.create", json!({ "title": "Full", "markdown": body }))["page"].as_str().unwrap().to_string();
    let e = w.run("section.replace", json!({ "page": id, "heading": "h", "markdown": lines(100 << 10) })).unwrap_err();
    assert_eq!(reason(&e), ("invalid_params", "pageTooLarge"), "{e}");
}

#[test]
fn a_rescan_names_a_file_that_appeared_and_is_not_opened() {
    let mut w = W::new();
    w.create("A");
    assert!(notices(&w.ok("workspace.rescan", json!({}))).is_empty());
    w.write("pages/CON.md", "x\n");
    let found = w.ok("workspace.rescan", json!({}));
    assert_eq!(notices(&found), ["file_skipped"], "{found}");
    assert!(notices(&w.ok("workspace.rescan", json!({}))).is_empty(), "said once");
}

#[test]
fn a_file_over_the_read_limit_is_not_read_again_while_it_stays_the_same() {
    let mut w = W::new();
    let (_, path) = w.create("Huge");
    let text = format!("{}\n{}", w.read(&path), lines(PAGE_MAX + (1 << 20)));
    w.write(&path, &text);
    let file = std::fs::File::options().write(true).open(w.ws.join(&path)).unwrap();
    file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60)).unwrap();
    w.ok("conflict.list", json!({}));
    w.ok("workspace.rescan", json!({}));
    w.ok("conflict.list", json!({}));
    assert_eq!(w.s.page_reads(), 0);
}
