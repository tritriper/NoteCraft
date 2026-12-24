//! The pathological corpus of US-L1-21: hostile page files made by code, never committed as files.
//! `cargo xtask fuzz` mutates them, and the test below opens every one through a real workspace.

/// One hostile page: its file name under `pages/` and its bytes.
pub struct Sample {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// How big the repeating parts are: the corpus of the workspace test is full size, the fuzzer's
/// seeds are small so that mutating them is cheap.
#[derive(Clone, Copy)]
pub struct Size {
    pub count: usize,
    pub huge: usize,
}

/// The sizes of file-format §10: 100,000 of everything, and a page just past 10 MiB.
pub const FULL: Size = Size { count: 100_000, huge: (10 << 20) + (64 << 10) + 1 };
pub const SEED: Size = Size { count: 40, huge: 4096 };

fn id_of(n: usize) -> String {
    format!("01KB0A1B2C3D4E5F6G7H8J{n:04}")
}

/// A front matter with an id of its own and `extra` lines.
fn head(n: usize, extra: &str) -> String {
    format!("---\nid: {}\ntitle: t{n}\n{extra}---\n", id_of(n))
}

fn filled(prefix: &str, unit: &str, total: usize) -> String {
    let mut out = prefix.to_string();
    out.reserve(total.saturating_sub(out.len()));
    while out.len() < total {
        out.push_str(unit);
    }
    out
}

/// The corpus, in a fixed order.
pub fn corpus(size: Size) -> Vec<Sample> {
    let n = size.count;
    let deep = n.min(10_000);
    let mut out: Vec<Sample> = Vec::new();
    let mut add = |name: &str, bytes: Vec<u8>| out.push(Sample { name: name.to_string(), bytes });
    let mut page = |name: &str, extra: &str, body: &str| add(name, format!("{}{body}", head(out_len(name), extra)).into_bytes());

    page("huge.md", "", &filled("", "a line of a very large page\n\n", size.huge));
    page("long-line.md", "", &filled("", "word ", (1 << 20).min(size.huge) + 16));
    page("deep-quotes.md", "", &format!("{} x\n", ">".repeat(deep)));
    page("deep-list.md", "", &(0..deep.min(1_000)).map(|d| format!("{}- x\n", "  ".repeat(d))).collect::<String>());
    page("deep-toggles.md", "", &"<details>\n\n".repeat(deep));
    page("links.md", "", &"[a](b.md) ".repeat(n));
    page("wiki-links.md", "", &"[[a]] ".repeat(n));
    page("definitions.md", "", &(0..n).map(|i| format!("[{i}]: a.md\n")).collect::<String>());
    page("stars.md", "", &"*".repeat(n));
    page("emphasis.md", "", &"*a **b _c ~~d `".repeat(n / 8));
    page("brackets.md", "", &"[".repeat(n));
    page("closed-brackets.md", "", &format!("{}{}", "[".repeat(n / 2), "](".repeat(n / 2)));
    page("angles.md", "", &"<a ".repeat(n / 2));
    page("headings.md", "", &"# h\n".repeat(n / 4));
    page("table.md", "", &format!("{}|\n{}|\n", "|a".repeat(n / 10), "|-".repeat(n / 10)));
    page("fence.md", "", &filled("```\n", "never closed\n", 4096));
    page("ticks.md", "", &(1..200).map(|i| format!("{} a ", "`".repeat(i))).collect::<String>());
    page("html.md", "", "<!-- never closed\n<div>\n<script>\n");
    page("mixed-endings.md", "", "one\r\ntwo\nthree\rfour\r\n\r\n- a\r- b\n");
    page("nul.md", "", "a\0b\n\n# \0\n- \0\n```\0\n\0\n");
    page("bom-inside.md", "", "\u{feff}one\n\u{feff}# two\n\u{feff}---\n");
    page("conflict.md", "", "a\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> x\n");
    page("conflict-in-fence.md", "", "```\n<<<<<<< a\n=======\n>>>>>>> b\n```\n");
    page("conflict-unclosed.md", "", "<<<<<<< a\nb\n=======\n");
    page("conflict-nested.md", "", &format!("{}b\n{}", "<<<<<<< a\n".repeat(50), "=======\nc\n>>>>>>> b\n".repeat(50)));
    page("yaml-deep.md", &format!("k: {}{}\n", "[".repeat(deep), "]".repeat(deep)), "x\n");
    page("yaml-deep-maps.md", &(0..deep.min(300)).map(|d| format!("{}k:\n", "  ".repeat(d))).collect::<String>(), "x\n");
    page("yaml-aliases.md", "a: &a [x, x]\nb: &b [*a, *a]\nc: &c [*b, *b]\nd: [*c, *c]\n", "x\n");
    page("yaml-duplicates.md", "title: one\ntitle: two\nid: nonsense\n", "x\n");
    page("yaml-long-list.md", &format!("k: [{}]\n", "a,".repeat(n.min(20_000))), "x\n");
    page("yaml-many-keys.md", &(0..n.min(5_000)).map(|i| format!("k{i}: 1\n")).collect::<String>(), "x\n");
    page("yaml-oversized.md", &filled("", "k: vvvvvvvvvvvvvvvv\n", (64 << 10).min(size.huge) + 32), "x\n");
    page("yaml-broken.md", "title: \"never closed\n  : :\n- [\n", "x\n");

    add("no-front-matter.md", b"just text\n".to_vec());
    add("empty.md", Vec::new());
    add("only-fence.md", b"---\n".to_vec());
    add("open-front-matter.md", b"---\nid: x\ntitle: never closed\n".to_vec());
    add("bom-twice.md", "\u{feff}\u{feff}---\ntitle: x\n---\n".as_bytes().to_vec());
    add("bom-conflict.md", "\u{feff}<<<<<<< a\n=======\n>>>>>>> b\n".as_bytes().to_vec());
    add("invalid-utf8.md", [b"---\ntitle: x\n---\n".as_slice(), &[0xFF, 0xFE, 0x80, b'\n', 0xC3]].concat());
    add("invalid-utf8-head.md", vec![0x80; 300]);
    add("utf16.md", vec![0xFF, 0xFE, b'#', 0, b' ', 0, b'x', 0]);
    add("zeroes.md", vec![0; 4096]);
    // Odd names: the last three are names NoteCraft does not open.
    add("with space.md", b"x\n".to_vec());
    add("\u{202e}rtl \u{1f600}.md", b"x\n".to_vec());
    add(&format!("{}.md", "long".repeat(50)), b"x\n".to_vec());
    add("UPPER.MD", b"x\n".to_vec());
    #[cfg(unix)]
    {
        add("co:lon.md", b"x\n".to_vec());
        add("CON.md", b"x\n".to_vec());
        add("tab\there.md", b"x\n".to_vec());
    }
    out
}

/// A number that differs from name to name, so that every page has an id of its own.
fn out_len(name: &str) -> usize {
    name.bytes().fold(7usize, |a, b| a.wrapping_mul(31).wrapping_add(usize::from(b))) % 10_000
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};
    use std::path::{Path, PathBuf};

    use notecraft_engine::{Actor, Registry, Session};
    use serde_json::{Value, json};

    use super::*;

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap())
            .filter(|e| e.path().is_file())
            .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap()))
            .collect()
    }

    /// Every file of the corpus is opened, or refused with an error or a notice that says why, and
    /// none is changed by reading it.
    #[test]
    fn at_l1_21_b_every_pathological_file_opens_or_is_refused_with_a_notice() {
        let project = Folder(std::env::temp_dir().join(format!("notecraft-pathological-{}", std::process::id())));
        std::fs::create_dir_all(&project.0).unwrap();
        let mut session = Session::new(Registry::builtin());
        let mut run = |id: &str, params: Value| session.run(id, &params, &Actor::app());
        let path = json!({ "path": project.0 });
        run("workspace.create", path.clone()).unwrap();
        let pages = project.0.join("notecraft/pages");
        let corpus = corpus(FULL);
        let mut ids = HashSet::new();
        for s in &corpus {
            assert!(ids.insert(out_len(&s.name)), "two samples share an id: {}", s.name);
            std::fs::write(pages.join(&s.name), &s.bytes).unwrap();
        }
        let before = files(&pages);
        run("workspace.close", json!({})).unwrap();
        let opened = run("workspace.open", path).unwrap();
        let noticed: HashSet<String> =
            opened["notices"].as_array().into_iter().flatten().filter_map(|n| Some(n["path"].as_str()?.to_string())).collect();

        let listed = run("page.list", json!({})).unwrap();
        let mut by_path = BTreeMap::new();
        for item in listed["items"].as_array().unwrap() {
            let id = item["page"].as_str().unwrap().to_string();
            // A page whose id cannot be read is opened by the id the list gives it.
            let got = run("page.get", json!({ "page": id, "format": "source" }));
            let at = match &got {
                Ok(page) => page["path"].as_str().unwrap().to_string(),
                Err(e) => e.details.get("path").and_then(Value::as_str).unwrap_or_default().to_string(),
            };
            for format in ["markdown", "blocks", "outline", "source"] {
                if let Err(e) = run("page.get", json!({ "page": id, "format": format })) {
                    assert_ne!(e.details.get("reason").and_then(Value::as_str), Some("internal"), "{at} {format}: {e}");
                    assert!(!e.message.is_empty(), "{at} {format}");
                }
            }
            by_path.insert(at, id);
        }
        for s in &corpus {
            let at = format!("pages/{}", s.name);
            assert!(by_path.contains_key(&at) || noticed.contains(&at), "{} was neither opened nor noticed", s.name);
        }
        assert_eq!(files(&pages), before, "reading changed a file");
    }
}
