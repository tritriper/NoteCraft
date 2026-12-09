//! US-L0-10: the intent-journal codec (`.local/journal/<txid>.json`), `digest`, `is_reserved` and
//! `journal_path` (ADR 0008 #7).

use notecraft_store::{
    Actor, CorruptReason, JOURNAL_DIR, JOURNAL_FAMILY, Journal, JournalError, JournalOp, ManifestError, OpKind, RelPath, digest, is_reserved,
    journal_path,
};

fn rel(s: &str) -> RelPath {
    RelPath::parse(s).unwrap()
}

fn hash(c: char) -> String {
    c.to_string().repeat(64)
}

const TXID: &str = "01KB0A1B2C3D4E5F6G7H8J9KMN";

fn tag() -> String {
    format!("{JOURNAL_FAMILY}1")
}

fn q(h: &str) -> String {
    format!("\"{h}\"")
}

fn raw(format: &str, txid: &str, command: &str, ops: &str) -> Vec<u8> {
    format!("{{\"format\": \"{format}\", \"txid\": {txid}, \"command\": \"{command}\", \"ops\": {ops}}}").into_bytes()
}

fn write_op(path: &str, temp: &str, before: &str, after: &str) -> String {
    format!("{{\"op\": \"write\", \"path\": \"{path}\", \"temp\": \"{temp}\", \"before\": {before}, \"after\": {after}}}")
}

fn delete_op(path: &str, before: &str) -> String {
    format!("{{\"op\": \"delete\", \"path\": \"{path}\", \"before\": {before}, \"after\": null}}")
}

/// A document with one valid write operation, except for what the test replaces.
fn one(op: &str) -> Vec<u8> {
    raw(&tag(), &q(TXID), "c", &format!("[{op}]"))
}

fn good_write() -> String {
    write_op("pages/a.md", "pages/.a.md.123-4.craft_tmp", "null", &q(&hash('a')))
}

fn corrupt(bytes: &[u8]) -> ManifestError {
    match Journal::parse(bytes) {
        Err(JournalError::Corrupt(e)) => e,
        other => panic!("expected Corrupt, got {other:?}"),
    }
}

fn sample() -> Journal {
    Journal {
        txid: TXID.to_string(),
        command: "page.move".to_string(),
        actor: None,
        ops: vec![
            JournalOp { path: rel("pages/a.md"), kind: OpKind::Delete, before: Some(digest(b"a")), after: None },
            JournalOp {
                path: rel("pages/b/a.md"),
                kind: OpKind::Write { temp: rel("pages/b/.a.md.1-1.craft_tmp") },
                before: None,
                after: Some(digest(b"a")),
            },
            JournalOp {
                path: rel("pages/c.md"),
                kind: OpKind::Write { temp: rel("pages/.c.md.1-2.craft_tmp") },
                before: Some(digest(b"c")),
                after: Some(digest(b"c2")),
            },
        ],
    }
}

// Store codec (S27)
#[test]
fn journal_round_trip_and_bounds() {
    let j = sample();
    let bytes = j.to_bytes();
    assert_eq!(Journal::parse(&bytes).unwrap(), j);

    // Canonical text: LF only, a final newline, keys in the documented order.
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(text.ends_with('\n') && !text.contains('\r'));
    let at = |k: &str| text.find(&format!("\"{k}\"")).unwrap_or_else(|| panic!("no key {k}"));
    assert!(at("format") < at("txid") && at("txid") < at("command") && at("command") < at("ops"));
    assert!(text.contains(&tag()));

    // A BOM is accepted, unknown keys are tolerated.
    let mut with_bom = vec![0xEF, 0xBB, 0xBF];
    with_bom.extend_from_slice(&bytes);
    assert_eq!(Journal::parse(&with_bom).unwrap(), j);
    let extra = format!("{{\"format\": \"{}\", \"x-extra\": 1, \"txid\": \"{TXID}\", \"command\": \"c\", \"ops\": [{}]}}", tag(), good_write());
    assert_eq!(Journal::parse(extra.as_bytes()).unwrap().ops.len(), 1);

    // The command is at most 256 bytes.
    let ok = raw(&tag(), &q(TXID), &"c".repeat(256), &format!("[{}]", good_write()));
    assert!(Journal::parse(&ok).is_ok());
    let long = raw(&tag(), &q(TXID), &"c".repeat(257), &format!("[{}]", good_write()));
    assert_eq!(corrupt(&long).field, Some("command"));

    // Many operations parse, up to the size cap; 100,001 never do (the 4 MiB cap is reached
    // first with real digests, so the count bound is checked on short items below).
    let many = |n: usize| {
        let ops: Vec<String> = (0..n).map(|i| delete_op(&format!("p/{i}.md"), &q(&hash('b')))).collect();
        raw(&tag(), &q(TXID), "c", &format!("[{}]", ops.join(",")))
    };
    assert_eq!(Journal::parse(&many(10_000)).map(|j| j.ops.len()), Ok(10_000));
    corrupt(&many(100_001));
    let short = raw(&tag(), &q(TXID), "c", &format!("[{}]", vec!["0"; 100_001].join(",")));
    assert_eq!(corrupt(&short).field, Some("ops"));

    // A newer number is not an error of ours: the journal belongs to a newer build.
    match Journal::parse(&raw("notecraft-journal2", &q(TXID), "c", &format!("[{}]", good_write()))) {
        Err(JournalError::Newer { notice }) => assert!(!notice.is_empty() && notice.len() < 500),
        other => panic!("{other:?}"),
    }
}

// Store codec (S26): each bound names its field.
#[test]
fn journal_fields_are_checked_and_named() {
    let a = q(&hash('a'));
    let ops = |op: &str| format!("[{op}]");

    let command_number = format!("{{\"format\": \"{}\", \"txid\": \"{TXID}\", \"command\": 5, \"ops\": {}}}", tag(), ops(&good_write()));
    assert_eq!(corrupt(command_number.as_bytes()).field, Some("command"));
    for txid in ["5", "null", "[]"] {
        assert_eq!(corrupt(&raw(&tag(), txid, "c", &ops(&good_write()))).field, Some("txid"), "txid {txid}");
    }
    let no_txid = format!("{{\"format\": \"{}\", \"command\": \"c\", \"ops\": {}}}", tag(), ops(&good_write()));
    assert_eq!(corrupt(no_txid.as_bytes()).field, Some("txid"));
    for list in ["{}", "[]", "5", "null"] {
        assert_eq!(corrupt(&raw(&tag(), &q(TXID), "c", list)).field, Some("ops"), "ops {list}");
    }

    // The target path: valid, outside the reserved folders, unique.
    for path in ["../x", "/x", ".cache/journal/x.json", ".CACHE/x", ".cache", ".local/lock", ".LOCAL/journal/x.json", "con.md", ""] {
        let e = corrupt(&one(&write_op(path, "pages/.a.md.1-1.craft_tmp", "null", &a)));
        assert_eq!(e.field, Some("path"), "path {path:?}");
        let e = corrupt(&one(&delete_op(path, &a)));
        assert_eq!(e.field, Some("path"), "delete path {path:?}");
    }
    let number_path = format!("{{\"op\": \"delete\", \"path\": 5, \"before\": {a}, \"after\": null}}");
    assert_eq!(corrupt(&one(&number_path)).field, Some("path"));

    // The operation kind.
    for op in ["\"move\"", "\"Write\"", "5", "null", "\"\""] {
        let doc = format!("{{\"op\": {op}, \"path\": \"a.md\", \"before\": {a}, \"after\": null}}");
        assert_eq!(corrupt(&one(&doc)).field, Some("op"), "op {op}");
    }
    let no_op = format!("{{\"path\": \"a.md\", \"before\": {a}, \"after\": null}}");
    assert_eq!(corrupt(&one(&no_op)).field, Some("op"));

    // `temp`: a sibling of the target, with a craft-atomic temporary name. Anything else would
    // let a planted journal rename an arbitrary file over a target.
    for temp in [
        "pages/b.md",                // a user's file, not a temporary
        "pages/a.md",                // the target itself
        "other/.a.md.1-1.craft_tmp", // another folder
        ".a.md.1-1.craft_tmp",       // another folder (the root)
        "pages/sub/.a.md.1-1.craft_tmp",
        "pages/a.craft_tmp",     // not the craft-atomic shape
        "pages/.a.md.craft_tmp", // no pid-counter
        "pages/.a.md.x-y.craft_tmp",
        "pages/.a.md.1-1.tmp",
        "../.a.md.1-1.craft_tmp",
        "",
    ] {
        let e = corrupt(&one(&write_op("pages/a.md", temp, "null", &a)));
        assert_eq!(e.field, Some("temp"), "temp {temp:?}");
    }
    let temp_missing = format!("{{\"op\": \"write\", \"path\": \"a.md\", \"before\": null, \"after\": {a}}}");
    assert_eq!(corrupt(&one(&temp_missing)).field, Some("temp"));
    let temp_number = format!("{{\"op\": \"write\", \"path\": \"a.md\", \"temp\": 5, \"before\": null, \"after\": {a}}}");
    assert_eq!(corrupt(&one(&temp_number)).field, Some("temp"));
    // A temporary in the reserved folders is refused as well.
    let e = corrupt(&one(&write_op(".local/x.md", ".local/.x.md.1-1.craft_tmp", "null", &a)));
    assert!(e.field == Some("path") || e.field == Some("temp"));

    // Digests: 64 lower-case hex characters or null; a write needs `after`, a delete needs `before`.
    for bad in [hash('a')[..63].to_string(), format!("{}a", hash('a')), hash('A'), "g".repeat(64), String::new()] {
        let b = q(&bad);
        let w = |before: &str, after: &str| one(&write_op("pages/a.md", "pages/.a.md.1-1.craft_tmp", before, after));
        assert_eq!(corrupt(&w(&b, &a)).field, Some("before"), "before {bad:?}");
        assert_eq!(corrupt(&w("null", &b)).field, Some("after"), "after {bad:?}");
        assert_eq!(corrupt(&one(&delete_op("pages/a.md", &b))).field, Some("before"), "delete before {bad:?}");
    }
    let w = |before: &str, after: &str| one(&write_op("pages/a.md", "pages/.a.md.1-1.craft_tmp", before, after));
    assert_eq!(corrupt(&w("7", &a)).field, Some("before"));
    assert_eq!(corrupt(&w("null", "null")).field, Some("after"), "a write must say what it leaves");
    assert_eq!(corrupt(&one(&delete_op("pages/a.md", "null"))).field, Some("before"), "a delete must say what it removes");
    let delete_with_after = format!("{{\"op\": \"delete\", \"path\": \"a.md\", \"before\": {a}, \"after\": {a}}}");
    corrupt(&one(&delete_with_after));

    let dup = format!("[{}, {}]", write_op("a.md", ".a.md.1-1.craft_tmp", "null", &a), delete_op("a.md", &a));
    assert_eq!(corrupt(&raw(&tag(), &q(TXID), "c", &dup)).field, Some("path"));
    corrupt(&raw(&tag(), &q(TXID), "c", "[5]"));
}

// Store codec (S28): the tag.
#[test]
fn journal_tag_is_checked() {
    let ops = format!("[{}]", good_write());
    for t in ["notecraft-journal0", "notecraft-journal1x", "notecraft-workspace1", "", "journal1"] {
        assert!(matches!(Journal::parse(&raw(t, &q(TXID), "c", &ops)), Err(JournalError::Corrupt(_))), "tag {t:?}");
    }
    let missing = format!("{{\"txid\": \"{TXID}\", \"command\": \"c\", \"ops\": {ops}}}");
    corrupt(missing.as_bytes());
    assert_eq!(corrupt(&vec![b' '; 4 * 1024 * 1024 + 1]).reason, CorruptReason::TooLarge);
}

// Store codec: `digest`.
#[test]
fn digest_tells_bytes_apart() {
    let d = digest(b"one");
    assert_eq!(d.len(), 64);
    assert!(d.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
    assert_eq!(d, digest(b"one"));
    assert_ne!(d, digest(b"two"));
    assert_ne!(digest(b""), digest(b"\0"));
}

// ADR 0006 #8, ADR 0008 #2: the reservation is on the first segment, in any case.
#[test]
fn is_reserved_covers_the_first_segment_in_any_case() {
    for p in [
        ".cache",
        ".cache/",
        ".cache/x",
        ".Cache/x",
        ".CACHE/journal/head.json",
        ".cAcHe",
        ".local",
        ".local/",
        ".local/x",
        ".LOCAL/x",
        ".LoCaL",
        ".local/lock",
        JOURNAL_DIR,
    ] {
        assert!(is_reserved(p), "{p}");
    }
    let id = journal_path(TXID);
    assert!(is_reserved(&id), "{id}");
    for p in [
        "a/.cache/x",
        "pages/.cache",
        ".cachex",
        ".caches/x",
        "cache/x",
        "x/.CACHE",
        "a/.local/x",
        "pages/.local",
        ".localx",
        ".locals/x",
        "local/x",
        "x/.LOCAL",
        "pages/a.md",
        "",
    ] {
        assert!(!is_reserved(p), "{p}");
    }
}

// S25
#[test]
fn journal_paths_are_reserved_valid_and_distinct() {
    let ids = ["01KB0A1B2C3D4E5F6G7H8J9KMN", "01KB0A1B2C3D4E5F6G7H8J9KMP", "01KB0A1B2C3D4E5F6G7H8J9KMQ"];
    let paths: Vec<String> = ids.iter().map(|i| journal_path(i)).collect();
    let mut sorted = paths.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), paths.len());
    for (id, p) in ids.iter().zip(&paths) {
        assert!(p.starts_with(&format!("{JOURNAL_DIR}/")) && is_reserved(p), "{p}");
        assert!(p.ends_with(".json") && p.contains(id), "the file is named after the transaction: {p}");
        assert!(RelPath::parse(p).is_ok(), "{p}");
    }
    // Ids sort by time, so file names sort in transaction order (recovery relies on it).
    assert!(paths[0] < paths[1] && paths[1] < paths[2]);
}

// AT-L0-10-d (store part): the journal records who made the call; replay never needs it.
#[test]
fn journal_keeps_the_actor_and_old_journals_still_parse() {
    let mut j = sample();
    j.actor = Some(Actor::cli(Some("bot")));
    let bytes = j.to_bytes();
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(text.contains("\"actor\"") && text.contains("\"bot\""), "{text}");
    assert_eq!(Journal::parse(&bytes).unwrap(), j);

    // Without an actor the key is absent, and a journal without the key parses with `None`.
    let plain = sample().to_bytes();
    assert!(!String::from_utf8(plain.clone()).unwrap().contains("actor"));
    assert_eq!(Journal::parse(&plain).unwrap().actor, None);

    // A damaged actor never makes the journal unreadable: recovery must still replay it.
    for bad in ["1", "\"cli\"", "{\"kind\": \"robot\"}", "{\"kind\": \"cli\", \"name\": 7}", "{}"] {
        let text = format!("{{\"format\": \"{}\", \"txid\": \"{TXID}\", \"command\": \"c\", \"actor\": {bad}, \"ops\": [{}]}}", tag(), good_write());
        let parsed = Journal::parse(text.as_bytes()).unwrap();
        assert_eq!(parsed.actor, None, "{bad}");
        assert_eq!(parsed.ops.len(), 1);
    }
}

#[test]
fn actor_json_shape_name_is_optional_clean_and_bounded() {
    assert_eq!(Actor::cli(Some("bot")).to_json(), serde_json::json!({ "kind": "cli", "name": "bot" }));
    assert_eq!(Actor::app().to_json(), serde_json::json!({ "kind": "app" }));
    let hostile = format!("a\u{0}b\u{1b}[31m\n{}", "é".repeat(400));
    let name = Actor::mcp(Some(&hostile)).name().map(str::to_string).unwrap();
    assert!(name.len() <= 256 && !name.chars().any(char::is_control));
    assert_eq!(Actor::mcp(Some("")).name(), None);
}
