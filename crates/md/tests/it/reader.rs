//! US-L1-11 behaviour 1: the bounded YAML-subset front matter reader, and its hostile inputs.

use notecraft_md::frontmatter::{self, Entry, FenceState, FrontMatterError, MAX_BYTES, Value};

fn entries(text: &str) -> Vec<Entry> {
    frontmatter::read_entries(text).expect("readable")
}

fn get<'a>(list: &'a [Entry], key: &str) -> Option<&'a Value> {
    list.iter().find(|e| e.key == key).map(|e| &e.value)
}

#[test]
fn scalars_quoted_strings_and_both_list_forms_are_read() {
    let t = "---\nplain: hello world\ndouble: \"a: b\\n\"\nsingle: 'it''s'\nflow: [a, \"b, c\", 'd']\nempty_flow: []\nblock:\n  - one\n  - \"two\"\nflush:\n- x\n- y\nnum: 42\n---\nbody\n";
    let e = entries(t);
    assert_eq!(get(&e, "plain"), Some(&Value::Scalar("hello world".into())));
    assert_eq!(get(&e, "double"), Some(&Value::Scalar("a: b\n".into())));
    assert_eq!(get(&e, "single"), Some(&Value::Scalar("it's".into())));
    assert_eq!(get(&e, "flow"), Some(&Value::List(vec!["a".into(), "b, c".into(), "d".into()])));
    assert_eq!(get(&e, "empty_flow"), Some(&Value::List(vec![])));
    assert_eq!(get(&e, "block"), Some(&Value::List(vec!["one".into(), "two".into()])));
    assert_eq!(get(&e, "flush"), Some(&Value::List(vec!["x".into(), "y".into()])));
    assert_eq!(get(&e, "num"), Some(&Value::Scalar("42".into())));
    let keys: Vec<&str> = e.iter().map(|e| e.key.as_str()).collect();
    assert_eq!(keys, ["plain", "double", "single", "flow", "empty_flow", "block", "flush", "num"], "source order");
}

#[test]
fn yaml_outside_the_subset_is_kept_as_an_unknown_key_not_an_error() {
    let t = "---\nmap: {a: 1}\nnested:\n  deep:\n    - x\nfolded: >\n  text\nlist_of_maps:\n  - a: 1\nnested_flow: [[1], 2]\nunclosed: \"abc\nafter: ok\n---\n";
    let e = entries(t);
    for key in ["map", "nested", "folded", "list_of_maps", "nested_flow", "unclosed"] {
        assert_eq!(get(&e, key), Some(&Value::Raw), "{key}");
    }
    assert_eq!(get(&e, "after"), Some(&Value::Scalar("ok".into())), "later keys still read");
}

#[test]
fn a_bom_crlf_and_comments_are_tolerated() {
    let e = entries("\u{feff}---\r\n# comment\r\ntitle: T  # c\r\ntags: [a, b]\r\n---\r\n");
    assert_eq!(get(&e, "title"), Some(&Value::Scalar("T".into())));
    assert_eq!(get(&e, "tags"), Some(&Value::List(vec!["a".into(), "b".into()])));
}

#[test]
fn limits_are_enforced() {
    // A list longer than the limit is kept raw, not read.
    let long = format!("---\nl: [{}]\n---\n", vec!["x"; 5_000].join(","));
    assert_eq!(get(&entries(&long), "l"), Some(&Value::Raw));
    let block = format!("---\nl:\n{}---\n", "  - x\n".repeat(5_000));
    assert_eq!(get(&entries(&block), "l"), Some(&Value::Raw));
    // Too many keys, or too many bytes: refused.
    let many = format!("---\n{}---\n", (0..5_000).map(|i| format!("k{i}: v\n")).collect::<String>());
    assert!(many.len() < MAX_BYTES, "the key count, not the size, is what is refused");
    assert!(frontmatter::read_entries(&many).is_err());
    let big = format!("---\n{}---\n", "k: v\n".repeat(20_000));
    assert_eq!(frontmatter::read_entries(&big), Err(FrontMatterError::TooLarge));
    // Deep flow nesting does not overflow anything.
    let deep = format!("---\nd: {}{}\n---\n", "[".repeat(30_000), "]".repeat(30_000));
    let _ = frontmatter::read_entries(&deep);
}

#[test]
fn the_fence_state_tells_unreadable_from_absent() {
    assert_eq!(frontmatter::fence_state("# Title\n\ntext\n"), FenceState::Absent);
    assert_eq!(frontmatter::fence_state(""), FenceState::Absent);
    assert_eq!(frontmatter::fence_state("--- not a fence\nx\n"), FenceState::Absent);
    assert_eq!(frontmatter::fence_state("---\nid: x\n---\nbody"), FenceState::Closed);
    assert_eq!(frontmatter::fence_state("\u{feff}---\r\nid: x\r\n---\r\n"), FenceState::Closed);
    assert_eq!(frontmatter::fence_state("---\nid: x\nnever closed\n"), FenceState::Unclosed);
    assert_eq!(frontmatter::fence_state("---\n"), FenceState::Unclosed);
    assert_eq!(frontmatter::fence_state(&format!("---\n{}---\n", "k: v\n".repeat(20_000))), FenceState::TooLarge);
}

/// Hostile front matter: nothing panics and nothing hangs, whatever the bytes.
#[test]
fn hostile_front_matter_never_panics() {
    let pieces = [
        "---\n", "---", "\n", "\r\n", "\r", ": ", ":", "- ", "-", "[", "]", ",", "\"", "'", "\\", "\\u12", "\\x", "{", "}", "|", ">", "&a", "*a",
        "!t", "#", " # c", "\t", "  ", "\u{feff}", "\0", "é", "日", "key", "k: ", "...", "? ",
    ];
    let mut seed = 0x1234_5678_9abc_def0_u64;
    for _ in 0..3_000 {
        let mut text = String::new();
        for _ in 0..(1 + seed % 40) {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            text.push_str(pieces[((seed >> 33) as usize) % pieces.len()]);
        }
        let _ = frontmatter::read_entries(&text);
        let _ = frontmatter::fence_state(&text);
        let _ = frontmatter::read_meta(&text);
    }
    for text in ["---\n- \n---\n", "---\n:\n---\n", "---\n\"\n---\n", "---\nk: [\n---\n", "---\nk: ['\n---\n", "---\nk: \"\\\n---\n"] {
        let _ = frontmatter::read_entries(text);
    }
}
