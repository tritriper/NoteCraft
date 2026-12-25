//! US-L1-06, engine half: `attachment.add`, the image and file blocks it makes, and the
//! attachments that go with the last page that names them.

use std::path::PathBuf;

use craft_image_codecs::{EncodeOptions, encode_png_rgba8};
use notecraft_engine::{Actor, CmdError, Registry, Roots, Session, Unreadable, read_picture};
use serde_json::{Value, json};

use crate::support::{TempDir, snapshot};

struct W {
    dir: TempDir,
    ws: PathBuf,
    s: Session,
}

impl W {
    fn new() -> W {
        let dir = TempDir::new();
        let project = dir.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Session::new(Registry::builtin());
        let made = s.run("workspace.create", &json!({ "path": project.to_str().unwrap() }), &Actor::app()).unwrap();
        W { ws: PathBuf::from(made["path"].as_str().unwrap()).join("notecraft"), dir, s }
    }

    fn run(&mut self, id: &str, params: Value) -> Result<Value, CmdError> {
        self.s.run(id, &params, &Actor::app())
    }

    fn ok(&mut self, id: &str, params: Value) -> Value {
        self.run(id, params).unwrap_or_else(|e| panic!("{id}: {e:?}"))
    }

    fn page(&mut self, title: &str, markdown: &str) -> (String, String) {
        let r = self.ok("page.create", json!({ "title": title, "markdown": markdown }));
        (r["page"].as_str().unwrap().to_owned(), r["path"].as_str().unwrap().to_owned())
    }

    fn text(&self, path: &str) -> String {
        std::fs::read_to_string(self.ws.join(path)).unwrap()
    }

    fn blocks(&mut self, page: &str) -> Vec<Value> {
        self.ok("page.get", json!({ "page": page, "format": "blocks" }))["blocks"].as_array().unwrap().clone()
    }

    fn attachments(&self) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(self.ws.join("attachments")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    /// A file outside the workspace.
    fn put(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path.to_str().unwrap().to_owned()
    }
}

fn png() -> Vec<u8> {
    encode_png_rgba8(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255], &EncodeOptions::default()).unwrap()
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for part in bytes.chunks(3) {
        let n = part.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - part.len()));
        for i in 0..=part.len() {
            out.push(LETTERS[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
        out.push_str(&"=".repeat(3 - part.len()));
    }
    out
}

#[test]
fn at_l1_06_a_an_image_is_copied_into_attachments_and_named_by_a_relative_path() {
    let mut w = W::new();
    let (page, path) = w.page("Trip", "one\n\ntwo\n");
    let first = w.blocks(&page)[0]["block"].clone();
    let r = w.ok("attachment.add", json!({ "page": page, "after": first, "data": base64(&png()), "name": "Été à Rome.PNG" }));
    let attachment = r["attachment"].as_str().unwrap().to_owned();
    assert!(attachment.starts_with("attachments/") && attachment.ends_with("-ete-a-rome.png"), "{attachment}");
    assert_eq!(std::fs::read(w.ws.join(&attachment)).unwrap(), png());
    assert!(r.get("notices").is_none(), "{r}");
    assert!(w.text(&path).ends_with(&format!("one\n\n![Été à Rome.PNG](../{attachment})\n\ntwo\n")), "{}", w.text(&path));
    let block = w.blocks(&page)[1].clone();
    assert_eq!((block["type"].as_str(), &block["block"], &block["attachment"]), (Some("image"), &r["block"], &r["attachment"]), "{block}");
    // A page further down reaches it from its own folder; a file that is no image is a file block.
    let below = w.ok("page.create", json!({ "title": "Day", "parent": page, "markdown": "" }));
    let source = w.put("Notes de frais.pdf", b"%PDF-1.7");
    let r = w.ok("attachment.add", json!({ "page": below["page"], "path": source }));
    let text = w.text(below["path"].as_str().unwrap());
    assert!(text.ends_with(&format!("[Notes de frais.pdf](../../{})\n", r["attachment"].as_str().unwrap())), "{text}");
    let block = w.blocks(below["page"].as_str().unwrap()).pop().unwrap();
    assert_eq!((block["type"].as_str(), block["name"].as_str()), (Some("file"), Some("Notes de frais.pdf")), "{block}");
}

#[test]
fn at_l1_06_c_an_image_that_cannot_be_decoded_is_added_and_the_result_says_so() {
    let mut w = W::new();
    let (page, path) = w.page("P", "a\n");
    let mut cut = png();
    cut.truncate(40);
    for (bytes, name, why) in [(cut, "cut.png", "damaged"), (b"not an image".to_vec(), "fake.jpg", "unsupported format")] {
        let r = w.ok("attachment.add", json!({ "page": page, "data": base64(&bytes), "name": name }));
        assert_eq!(r["notices"][0]["code"], "image_unreadable", "{r}");
        assert!(r["notices"][0]["message"].as_str().unwrap().contains(why), "{r}");
        assert_eq!(std::fs::read(w.ws.join(r["attachment"].as_str().unwrap())).unwrap(), bytes);
        assert!(w.text(&path).contains(&format!("![{name}](")));
    }
}

#[test]
fn at_l1_06_d_undo_takes_the_block_and_the_file_away_and_redo_brings_both_back() {
    let mut w = W::new();
    let (page, _) = w.page("P", "a\n");
    let before = snapshot(&w.dir);
    let r = w.ok("attachment.add", json!({ "page": page, "data": base64(&png()) }));
    let after = snapshot(&w.dir);
    w.ok("edit.undo", json!({}));
    assert_eq!((snapshot(&w.dir), w.attachments().len()), (before, 0));
    w.ok("edit.redo", json!({}));
    assert_eq!(snapshot(&w.dir), after);
    assert_eq!(w.blocks(&page)[1]["attachment"], r["attachment"]);
}

#[test]
fn what_cannot_be_added_is_refused_and_nothing_is_written() {
    let mut w = W::new();
    let (page, _) = w.page("P", "a\n");
    let inside = w.put("in/a.txt", b"a");
    let outside = w.put("out/b.txt", b"b");
    w.put("in/sub/x", b"");
    let folder = w.dir.path().join("in");
    let roots = Roots::new(&folder, w.dir.path()).unwrap();
    w.s.set_roots(Some(roots));
    let before = snapshot(&w.dir);
    let up = folder.join("../out/b.txt").to_str().unwrap().to_owned();
    let sub = folder.join("sub").to_str().unwrap().to_owned();
    let none = folder.join("none").to_str().unwrap().to_owned();
    let cases = vec![
        (json!({ "path": outside }), "outside_roots", None),
        (json!({ "path": up }), "outside_roots", None),
        (json!({ "path": none }), "not_found", None),
        (json!({ "path": sub }), "invalid_params", Some("notAFile")),
        (json!({}), "invalid_params", None),
        (json!({ "path": inside, "data": "YQ==" }), "invalid_params", None),
        (json!({ "data": "a b" }), "invalid_params", Some("base64")),
        (json!({ "data": "A".repeat((25 << 20) / 3 * 4 + 8) }), "invalid_params", Some("tooLarge")),
        (json!({ "path": inside, "expectedRev": "x" }), "conflict", None),
    ];
    for (mut params, code, reason) in cases {
        params["page"] = json!(page);
        let e = w.run("attachment.add", params).unwrap_err();
        assert_eq!((e.code.as_str(), e.details.get("reason").and_then(Value::as_str)), (code, reason), "{e:?}");
    }
    // A link out of the root is not followed.
    #[cfg(unix)]
    {
        let link = folder.join("link.txt");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let e = w.run("attachment.add", json!({ "page": page, "path": link.to_str().unwrap() })).unwrap_err();
        assert_eq!(e.code.as_str(), "outside_roots", "{e:?}");
        std::fs::remove_file(link).unwrap();
    }
    assert_eq!(snapshot(&w.dir), before);
    w.ok("attachment.add", json!({ "page": page, "path": inside }));
}

#[test]
fn a_name_becomes_a_safe_file_name_and_the_words_stay() {
    let mut w = W::new();
    let (page, path) = w.page("P", "a\n");
    for (name, ends) in [
        ("../../etc/passwd", "-passwd"),
        ("CON", "-con"),
        ("a]b(c)*d*.txt", "-a-b-c-d.txt"),
        (".hidden", "-hidden"),
        ("日本.png", "-untitled.png"),
        ("x.tar.gz ", "-x-tar.gz"),
        ("no\u{202E}gpj.exe", "-no-gpj.exe"),
        ("e.verylongextension", "-e-verylongextension"),
    ] {
        let r = w.ok("attachment.add", json!({ "page": page, "data": "YQ==", "name": name, "kind": "file" }));
        let attachment = r["attachment"].as_str().unwrap();
        assert!(attachment.ends_with(ends), "{name}: {attachment}");
        assert_eq!(attachment.matches('/').count(), 1, "{attachment}");
        let last = w.blocks(&page).pop().unwrap();
        assert_eq!((last["type"].as_str(), &last["block"]), (Some("file"), &r["block"]), "{name}: {last} in {}", w.text(&path));
    }
    assert_eq!(w.blocks(&page).len(), 9);
}

#[test]
fn an_image_block_keeps_its_bytes_takes_a_caption_and_moves_as_any_block() {
    let mut w = W::new();
    let (page, path) =
        w.page("P", "a\n\n![x *y*](<pic one.png> 'old')\n\nb\n\n![far](https://example.org/x.png)\n\n![d](data:image/png;base64,AA)\n");
    let blocks = w.blocks(&page);
    let types: Vec<&str> = blocks.iter().map(|b| b["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["paragraph", "image", "paragraph", "raw", "raw"], "what is on the web is never an image block");
    assert_eq!(
        (blocks[1]["alt"].as_str(), blocks[1]["caption"].as_str(), blocks[1]["attachment"].as_str()),
        (Some("x y"), Some("old"), Some("pages/pic one.png"))
    );
    let image = blocks[1]["block"].clone();
    w.ok("block.setText", json!({ "page": page, "block": blocks[0]["block"], "markdown": "A" }));
    assert!(w.text(&path).contains("A\n\n![x *y*](<pic one.png> 'old')\n\nb\n"), "its bytes stay: {}", w.text(&path));
    w.ok("block.move", json!({ "page": page, "block": image, "delta": 1 }));
    assert!(w.text(&path).contains("A\n\nb\n\n![x *y*](<pic one.png> 'old')\n\n"), "{}", w.text(&path));
    w.ok("block.setProps", json!({ "page": page, "block": image, "props": { "caption": "The \"new\" [one]" } }));
    let block = w.blocks(&page)[2].clone();
    assert_eq!(
        (block["caption"].as_str(), block["attachment"].as_str()),
        (Some("The \"new\" [one]"), Some("pages/pic one.png")),
        "{}",
        w.text(&path)
    );
    for (command, params) in [
        ("block.setText", json!({ "markdown": "x" })),
        ("block.turnInto", json!({ "type": "heading", "level": 1 })),
        ("block.setProps", json!({ "props": { "level": 1 } })),
    ] {
        let mut params = params;
        params["page"] = json!(page);
        params["block"] = image.clone();
        assert_eq!(w.run(command, params).unwrap_err().code.as_str(), "invalid_params", "{command}");
    }
}

#[test]
fn an_image_under_a_quote_without_text_or_in_a_list_reads_back_as_it_was_put() {
    let mut w = W::new();
    let (page, path) = w.page("P", "> [!NOTE]\n\n- item\n\nlast\n");
    for n in [0, 1] {
        let holder = w.blocks(&page).into_iter().filter(|b| b.get("parent").is_none()).nth(n).unwrap()["block"].clone();
        let r = w.ok("attachment.add", json!({ "page": page, "after": holder, "data": base64(&png()), "name": "i.png" }));
        w.ok("block.move", json!({ "page": page, "block": r["block"], "parent": holder }));
        let block = w.blocks(&page).into_iter().find(|b| b["block"] == r["block"]).unwrap();
        assert_eq!((block["type"].as_str(), &block["parent"]), (Some("image"), &holder), "{}", w.text(&path));
    }
}

#[test]
fn an_attachment_goes_with_the_last_page_that_names_it_and_comes_back_with_undo() {
    let mut w = W::new();
    let (a, _) = w.page("A", "");
    let only = w.ok("attachment.add", json!({ "page": a, "data": "YQ==", "name": "only.txt" }))["attachment"].clone();
    let both = w.ok("attachment.add", json!({ "page": a, "data": "Yg==", "name": "both.txt" }))["attachment"].as_str().unwrap().to_owned();
    // B, in the trash too, names one of them; a file no page names is nobody's to remove.
    let (b, _) = w.page("B", &format!("see [it](../{both})\n"));
    w.ok("page.trash", json!({ "page": b }));
    std::fs::write(w.ws.join("attachments/loose.txt"), "x").unwrap();
    w.ok("page.trash", json!({ "page": a }));
    let before = snapshot(&w.dir);
    let r = w.ok("page.delete", json!({ "page": a }));
    assert_eq!(r["removedAttachments"], json!([only]));
    assert!(w.attachments().len() == 2 && w.ws.join(&both).exists() && w.ws.join("attachments/loose.txt").exists(), "{:?}", w.attachments());
    w.ok("edit.undo", json!({}));
    assert_eq!(snapshot(&w.dir), before);
    let r = w.ok("page.emptyTrash", json!({}));
    assert_eq!(r["removedAttachments"].as_array().unwrap().len(), 2, "{r}");
    assert_eq!(w.attachments(), ["loose.txt"]);
}

#[test]
fn hostile_images_are_refused_in_bounded_time_and_memory() {
    // A PNG that claims 100,000 by 100,000 pixels in a few bytes.
    let mut bomb = png();
    bomb[16..24].copy_from_slice(&[0, 1, 0x86, 0xA0, 0, 1, 0x86, 0xA0]);
    assert!(read_picture(&bomb).is_err());
    let big = encode_png_rgba8(9_000, 8_000, &vec![0; 9_000 * 8_000 * 4], &EncodeOptions::default()).unwrap();
    assert!(big.len() < 1 << 20);
    assert_eq!(read_picture(&big), Err(Unreadable::TooLarge));
    assert_eq!(read_picture(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), Err(Unreadable::Unsupported));
    let good = png();
    for cut in 0..good.len() {
        let _ = read_picture(&good[..cut]);
    }
    for at in 0..good.len() {
        let mut bad = good.clone();
        bad[at] ^= 0x55;
        let _ = read_picture(&bad);
    }
    assert_eq!(read_picture(&good).map(|p| (p.width, p.height, p.rgba)), Ok((2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255])));
}
