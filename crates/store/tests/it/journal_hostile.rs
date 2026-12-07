//! Hostile-input sweep of the journal codec and of the leftover sweep (US-L0-10): every input
//! gives an error value or a valid result, never a panic or a hang, and messages stay short.

use std::sync::mpsc;
use std::time::Duration;

use notecraft_store::{CorruptReason, Journal, JournalError, OpKind, RelPath, Workspace, journal_path};

use crate::support::*;
use crate::sweep::{exists, put, workspace};

fn tag() -> String {
    format!("{}1", notecraft_store::JOURNAL_FAMILY)
}

const TXID: &str = "01KB0A1B2C3D4E5F6G7H8J9KMN";

fn doc(format: &str, txid: &str, command: &str, ops: &str) -> Vec<u8> {
    format!("{{\"format\": {format}, \"txid\": {txid}, \"command\": {command}, \"ops\": {ops}}}").into_bytes()
}

/// One operation with the given raw JSON for each member.
fn op(kind: &str, path: &str, temp: &str, before: &str, after: &str) -> String {
    format!("{{\"op\": {kind}, \"path\": {path}, \"temp\": {temp}, \"before\": {before}, \"after\": {after}}}")
}

const TEMP: &str = "\"pages/.a.md.1-1.craft_tmp\"";

fn cases() -> Vec<(String, Vec<u8>)> {
    let t = format!("\"{}\"", tag());
    let id = format!("\"{TXID}\"");
    let a64 = format!("\"{}\"", "a".repeat(64));
    let b64 = format!("\"{}\"", "b".repeat(64));
    let ops = format!("[{}]", op("\"write\"", "\"pages/a.md\"", TEMP, &a64, &b64));
    let one = |o: String| doc(&t, &id, "\"c\"", &format!("[{o}]"));
    let mut v: Vec<(String, Vec<u8>)> = Vec::new();
    let mut add = |label: &str, bytes: Vec<u8>| v.push((label.to_string(), bytes));

    add("empty", vec![]);
    add("bom only", vec![0xEF, 0xBB, 0xBF]);
    add("invalid utf8", vec![b'{', 0xFF, 0xFE, b'}']);
    add("null", b"null".to_vec());
    add("array", b"[]".to_vec());
    add("deep nesting", "[".repeat(100_000).into_bytes());
    let mut big = doc(&t, &id, "\"c\"", &ops);
    big.extend(std::iter::repeat_n(b' ', 4 * 1024 * 1024 + 1));
    add("over 4 MiB", big);

    add("format missing", format!("{{\"txid\": {id}, \"command\": \"c\", \"ops\": {ops}}}").into_bytes());
    for f in ["notecraft-journal0", "notecraft-journal1x", "notecraft-workspace1", "notecraft-journal"] {
        add(f, doc(&format!("\"{f}\""), &id, "\"c\"", &ops));
    }
    add("1 MiB tag", doc(&format!("\"notecraft-journal{}\"", "1".repeat(1 << 20)), &id, "\"c\"", &ops));
    add("txid number", doc(&t, "5", "\"c\"", &ops));
    add("txid 1 MiB", doc(&t, &format!("\"{}\"", "t".repeat(1 << 20)), "\"c\"", &ops));
    add("command number", doc(&t, &id, "5", &ops));
    add("command 1 MiB", doc(&t, &id, &format!("\"{}\"", "c".repeat(1 << 20)), &ops));
    add("ops object", doc(&t, &id, "\"c\"", "{}"));
    add("ops empty", doc(&t, &id, "\"c\"", "[]"));
    add("100001 ops", doc(&t, &id, "\"c\"", &format!("[{}]", vec!["0"; 100_001].join(","))));
    add("op not an object", doc(&t, &id, "\"c\"", "[1]"));
    for p in [
        "\"../x\"",
        "\"/x\"",
        "\".cache/journal/x.json\"",
        "\".CACHE/x\"",
        "\".local/lock\"",
        "\".LOCAL/journal/x.json\"",
        "\".local/journal/x.json\"",
        "\"con.md\"",
        "\"\"",
        "5",
        "null",
        "\"a\\u0000b\"",
    ] {
        add(&format!("path {p}"), one(op("\"write\"", p, TEMP, "null", &b64)));
    }
    // `temp` is the dangerous field: a planted journal must not rename a user's file over a target.
    for p in [
        "\"pages/b.md\"",
        "\"pages/a.md\"",
        "\"other/.a.md.1-1.craft_tmp\"",
        "\".a.md.1-1.craft_tmp\"",
        "\"pages/sub/.a.md.1-1.craft_tmp\"",
        "\"pages/.a.md.craft_tmp\"",
        "\"pages/.a.md.x-y.craft_tmp\"",
        "\"../.a.md.1-1.craft_tmp\"",
        "\".local/journal/.a.md.1-1.craft_tmp\"",
        "\".local/lock\"",
        "\"/etc/.a.md.1-1.craft_tmp\"",
        "\"\"",
        "5",
        "null",
        "\"pages/.a\\u0000.1-1.craft_tmp\"",
    ] {
        add(&format!("temp {p}"), one(op("\"write\"", "\"pages/a.md\"", p, "null", &b64)));
    }
    for k in ["\"move\"", "\"WRITE\"", "\"rename\"", "5", "null", "\"\"", "\"write\\u0000\""] {
        add(&format!("op {k}"), one(op(k, "\"pages/a.md\"", TEMP, "null", &b64)));
    }
    let dup = op("\"write\"", "\"x.md\"", "\".x.md.1-1.craft_tmp\"", "null", &b64);
    add("duplicate paths", doc(&t, &id, "\"c\"", &format!("[{dup}, {dup}]")));
    for (label, h) in
        [("63", "a".repeat(63)), ("65", "a".repeat(65)), ("upper", "A".repeat(64)), ("non-hex", "z".repeat(64)), ("1 MiB", "a".repeat(1 << 20))]
    {
        let bad = format!("\"{h}\"");
        add(&format!("before {label}"), one(op("\"write\"", "\"x.md\"", "\".x.md.1-1.craft_tmp\"", &bad, &b64)));
        add(&format!("after {label}"), one(op("\"write\"", "\"x.md\"", "\".x.md.1-1.craft_tmp\"", &a64, &bad)));
    }
    add("hash number", one(op("\"write\"", "\"x.md\"", "\".x.md.1-1.craft_tmp\"", "5", &b64)));
    add("write without after", one(op("\"write\"", "\"x.md\"", "\".x.md.1-1.craft_tmp\"", "null", "null")));
    add("delete without before", one(op("\"delete\"", "\"x.md\"", "null", "null", "null")));
    v
}

// Hostile input: Journal::parse (S29).
#[test]
fn journal_parse_survives_hostile_bytes() {
    for (label, bytes) in cases() {
        match Journal::parse(&bytes) {
            Ok(j) => panic!("{label}: accepted {j:?}"),
            Err(JournalError::Corrupt(e)) => assert!(e.to_string().len() < 500 && e.message.len() < 500, "{label}: {} bytes", e.message.len()),
            Err(JournalError::Newer { notice }) => assert!(notice.len() < 500, "{label}"),
        }
    }
    match Journal::parse(&vec![b' '; 4 * 1024 * 1024 + 1]) {
        Err(JournalError::Corrupt(e)) => assert_eq!(e.reason, CorruptReason::TooLarge),
        other => panic!("{other:?}"),
    }
    // A control that the cases above would also refuse by accident: a good document is accepted,
    // and a delete does not need `temp`.
    let t = format!("\"{}\"", tag());
    let good = doc(
        &t,
        &format!("\"{TXID}\""),
        "\"c\"",
        &format!(
            "[{}, {}]",
            op("\"write\"", "\"pages/a.md\"", TEMP, "null", &format!("\"{}\"", "b".repeat(64))),
            "{\"op\": \"delete\", \"path\": \"pages/z.md\", \"before\": \"".to_string() + &"c".repeat(64) + "\", \"after\": null}"
        ),
    );
    let j = Journal::parse(&good).unwrap();
    assert!(matches!(j.ops[0].kind, OpKind::Write { .. }) && matches!(j.ops[1].kind, OpKind::Delete));
}

/// Runs `f` in a thread and fails the test when it does not return, instead of hanging.
fn bounded<T: Send + 'static>(label: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| panic!("{label}: did not return"))
}

// Hostile input: the sweep never follows a link loop.
#[cfg(unix)]
#[test]
fn sweep_survives_a_symlink_loop_and_a_link_out() {
    let dir = TempDir::new();
    let ws = workspace(&dir);
    let w = ws.dir().to_path_buf();
    put(&w, "pages/.a.md.1-1.craft_tmp", b"half");
    std::os::unix::fs::symlink("..", w.join("pages/up")).unwrap();
    std::os::unix::fs::symlink(".", w.join("pages/self")).unwrap();
    let outside = dir.path().join("outside");
    put(&outside, ".z.1-2.craft_tmp", b"not ours");
    std::os::unix::fs::symlink(&outside, w.join("pages/out")).unwrap();

    let swept: notecraft_store::Swept = bounded("loop", move || ws.sweep().unwrap());
    assert!(swept.removed >= 1);
    assert!(!exists(&w, "pages/.a.md.1-1.craft_tmp"));
    assert!(exists(&outside, ".z.1-2.craft_tmp"), "a link out of the workspace is never followed");
    assert!(std::fs::symlink_metadata(w.join("pages/up")).unwrap().file_type().is_symlink());
}

// Hostile input: a folder deeper than the bound.
#[test]
fn sweep_survives_a_folder_70_levels_deep() {
    let dir = TempDir::new();
    let ws = workspace(&dir);
    let w = ws.dir().to_path_buf();
    let mut deep = w.join("pages");
    for _ in 0..70 {
        deep.push("d");
    }
    std::fs::create_dir_all(&deep).unwrap();
    put(&w, "pages/.shallow.1-1.craft_tmp", b"half");
    let swept = bounded("deep", move || ws.sweep().unwrap());
    assert!(!swept.complete, "a bound was hit, and the result says so");
    assert!(!exists(&w, "pages/.shallow.1-1.craft_tmp"), "what is within the bound is still swept");
}

// Hostile input: a temp-named folder is not a regular file.
#[test]
fn sweep_keeps_a_temp_named_folder() {
    let dir = TempDir::new();
    let ws = workspace(&dir);
    let w = ws.dir().to_path_buf();
    put(&w, "pages/.d.1-2.craft_tmp/inner.md", b"user data");
    ws.sweep().unwrap();
    assert!(exists(&w, "pages/.d.1-2.craft_tmp/inner.md"));
}

// Hostile input: a folder that cannot be read.
#[cfg(unix)]
#[test]
fn sweep_survives_an_unreadable_folder() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new();
    let ws = workspace(&dir);
    let w = ws.dir().to_path_buf();
    put(&w, "pages/locked/x.md", b"x");
    put(&w, "pages/.a.md.1-1.craft_tmp", b"half");
    let locked = w.join("pages/locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable = std::fs::read_dir(&locked).is_ok();
    let result = ws.sweep();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    if readable {
        return; // running as root: the folder is readable anyway
    }
    assert!(result.is_ok(), "an unreadable folder is skipped, not an error: {result:?}");
    assert!(!exists(&w, "pages/.a.md.1-1.craft_tmp"));
}

// Hostile input: a journal that is a folder, a name that is not a journal, 1,001 journals. The
// listing is bounded, takes regular files named `<id>.json` only, and never hangs.
#[test]
fn journals_lists_only_regular_files_named_like_journals_and_is_bounded() {
    let dir = TempDir::new();
    let ws = workspace(&dir);
    let w = ws.dir().to_path_buf();
    assert!(ws.journals().unwrap().is_empty(), "a fresh workspace has no journal");
    let good = journal_path(TXID);
    put(&w, &good, b"{}");
    for name in ["x.json", ".json", "x.txt", "head.json.bak", "0.before", "01KB0A1B2C3D4E5F6G7H8J9KMP.json.tmp"] {
        put(&w, &format!(".local/journal/{name}"), b"{}");
    }
    std::fs::create_dir_all(w.join(journal_path("01KB0A1B2C3D4E5F6G7H8J9KMQ"))).unwrap();
    let listed: Vec<String> = ws.journals().unwrap().iter().map(|p| p.as_str().to_string()).collect();
    assert_eq!(listed, vec![good.clone()], "only the regular file named like a journal is listed");

    for i in 0..1001 {
        put(&w, &format!(".local/journal/01H{i:023}.json"), b"{}");
    }
    let ws2 = ws.clone();
    let many: Result<Vec<RelPath>, _> = bounded("1,001 journals", move || ws2.journals());
    if let Ok(list) = many {
        assert!(list.len() <= 1000, "{} journals listed", list.len());
        let names: Vec<&str> = list.iter().map(RelPath::as_str).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted, "journals come in name order (ids sort by time)");
    }
}

// N18: hostile staged writes and renames stay inside the workspace and never hang.
#[test]
fn stage_and_rename_survive_hostile_targets() {
    let dir = TempDir::new();
    let ws: Workspace = workspace(&dir);
    let w = ws.dir().to_path_buf();
    let outside = dir.path().join("outside");
    put(&outside, "precious.md", b"not ours");
    let outside_before = tree(&outside);
    let rel = |s: &str| RelPath::parse(s).unwrap();

    // A target that is a folder: the rename cannot replace it, and nothing inside it changes.
    put(&w, "pages/folder/inner.md", b"inner");
    let attempt = ws.stage(&rel("pages/folder"), b"x").and_then(|temp| ws.rename(&temp, &rel("pages/folder")));
    assert!(attempt.is_err(), "a file must not replace a folder");
    assert!(w.join("pages/folder").is_dir());
    assert_eq!(std::fs::read(w.join("pages/folder/inner.md")).unwrap(), b"inner");

    // A name at the length bound: the temporary's name is longer still.
    let long = format!("pages/{}.md", "n".repeat(250));
    if let Ok(path) = RelPath::parse(&long) {
        let attempt = ws.stage(&path, b"x").and_then(|temp| ws.rename(&temp, &path));
        if attempt.is_err() {
            let names: Vec<String> =
                std::fs::read_dir(w.join("pages")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            assert!(names.iter().all(|n| !(n.contains("craft_tmp") && n.contains("nnnnnnnn"))), "a failed stage leaves no temporary: {names:?}");
        }
    }

    // A path through a link out of the workspace.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, w.join("pages/out")).unwrap();
        assert!(ws.stage(&rel("pages/out/precious.md"), b"x").is_err(), "a stage through a link out must be refused");
        assert!(ws.stage(&rel("pages/out/new.md"), b"x").is_err(), "so must a new file there");
        std::os::unix::fs::symlink(outside.join("precious.md"), w.join("pages/file-out.md")).unwrap();
        let attempt = ws.stage(&rel("pages/file-out.md"), b"x").and_then(|temp| ws.rename(&temp, &rel("pages/file-out.md")));
        assert!(attempt.is_err(), "a save through a link to a file outside must be refused");
        // A rename out of the workspace, through a link, is refused at either end.
        let staged = ws.stage(&rel("pages/in.md"), b"x").unwrap();
        assert!(ws.rename(&staged, &rel("pages/out/new.md")).is_err());
        assert!(ws.rename(&rel("pages/out/precious.md"), &rel("pages/in.md")).is_err());
    }
    assert_eq!(tree(&outside), outside_before, "nothing outside the workspace changed");

    // A FIFO where the target is: the call returns (never blocks) with a value or an error.
    #[cfg(unix)]
    {
        let fifo = w.join("pages/fifo.md");
        if std::process::Command::new("mkfifo").arg(&fifo).status().is_ok_and(|s| s.success()) {
            let ws2 = ws.clone();
            let p = rel("pages/fifo.md");
            let _ = bounded("fifo", move || ws2.stage(&p, b"x").and_then(|temp| ws2.rename(&temp, &p)));
        }
    }

    // Reserved and read-only: a staged write never lands in `.local/` or through a read-only handle.
    let ro = ws.clone().with_read_only(notecraft_store::ReadOnlyReason::Requested);
    assert!(ro.stage(&rel("pages/n.md"), b"x").is_err());
    assert!(ro.rename(&rel("pages/in.md"), &rel("pages/m.md")).is_err());
}
