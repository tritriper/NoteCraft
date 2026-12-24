//! Acceptance tests of US-L0-08: the hostile-parameter sweep. It walks the registry it is given,
//! so a command registered later is covered without touching this file.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use notecraft_engine::{CmdResult, CommandInfo, CommandSpec, Handler, ParamsSchema, Registry, Roots, Session};
use serde_json::{Map, Value, json};

use crate::support::*;

const CODES: [&str; 13] = [
    "unknown_command",
    "invalid_params",
    "not_found",
    "disabled",
    "conflict",
    "already_claimed",
    "not_claimant",
    "would_create_cycle",
    "read_only",
    "outside_roots",
    "corrupt",
    "unsupported",
    "io",
];

/// Test commands that are hostile on purpose (one blocks for up to a minute, one panics).
const SKIPPED: [&str; 2] = ["test.hold", "test.panics"];

const DEPTH: usize = 10_000;

/// A live page and a trashed page with ids, in the sample workspace (US-L1-01).
const SAMPLE_PAGE: &str = "01KB0A1B2C3D4E5F6G7H8J9KMP";
const SAMPLE_TRASHED: &str = "01KB0A1B2C3D4E5F6G7H8J9KMQ";

fn deep_array() -> Value {
    let mut v = json!(0);
    for _ in 0..DEPTH {
        v = Value::Array(vec![v]);
    }
    v
}

fn deep_object() -> Value {
    let mut v = json!(0);
    for _ in 0..DEPTH {
        let mut m = Map::new();
        m.insert("a".to_string(), v);
        v = Value::Object(m);
    }
    v
}

/// Drops a deep value without recursing.
fn dispose(v: Value) {
    let mut stack = vec![v];
    while let Some(v) = stack.pop() {
        match v {
            Value::Array(a) => stack.extend(a),
            Value::Object(o) => stack.extend(o.into_iter().map(|(_, v)| v)),
            _ => {}
        }
    }
}

fn bad_paths() -> Vec<String> {
    let mut v: Vec<String> = [
        "..",
        "../x",
        "a/../../x",
        "pages/../../x",
        "/etc/passwd",
        "/",
        "C:\\Windows",
        "\\\\server\\share",
        "\\\\?\\C:\\x",
        "a\0b",
        "\0",
        ".cache/x",
        ".local/lock",
        ".local",
        ".cache",
        "notecraft/.local/lock",
        "a//b",
        "pages/",
        ".",
        "./a",
        " ",
        "pages/a.md\n",
        "con",
        "a:b",
        "é/𝄞",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    v.push("a/".repeat(20_000));
    v.push("x".repeat(40_000));
    v
}

fn bad_ids() -> Vec<String> {
    let mut v: Vec<String> = [
        "",
        "0",
        "01KB0A1B2C3D4E5F6G7H8J9KM",
        "01KB0A1B2C3D4E5F6G7H8J9KMNN",
        "01KB0A1B2C3D4E5F6G7H8J9KMU",
        "01kb0a1b2c3d4e5f6g7h8j9kmn",
        "ILOU0000000000000000000000",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    v.push("é".repeat(26));
    v.push("0".repeat(26));
    v.push("Z".repeat(26));
    v
}

/// Values that do not depend on the field's declared type.
fn generic_values() -> Vec<Value> {
    vec![
        Value::Null,
        json!(true),
        json!(false),
        json!(0),
        json!(-1),
        json!(i64::MIN),
        json!(i64::MAX),
        json!(u64::MAX),
        json!(1.5),
        json!(-0.0),
        json!(f64::MAX),
        json!(f64::MIN),
        json!(5e-324),
        json!(1e308),
        // JSON has no NaN or infinity: serde_json turns them into null.
        json!(f64::NAN),
        json!(f64::INFINITY),
        json!(""),
        json!(" "),
        json!([]),
        json!({}),
        json!([null]),
        json!({"a": null}),
        json!("\u{0}"),
        json!("\u{202e}rtl\u{200b}"),
        deep_array(),
        deep_object(),
    ]
}

/// A valid value for a schema.
fn valid_value(schema: &Value, path_base: &str) -> Value {
    match schema["type"].as_str() {
        // An id parameter (`pattern`): the sample's live page, so the sweep reaches the handlers.
        Some("string") if schema["pattern"].is_string() => json!(SAMPLE_PAGE),
        Some("string") => match schema["enum"].as_array().and_then(|e| e.first()) {
            Some(first) => first.clone(),
            None => json!(path_base),
        },
        Some("integer") | Some("number") => schema["minimum"].clone(),
        Some("boolean") => json!(false),
        Some("array") => json!([]),
        Some("object") => base_params(schema, path_base),
        _ => Value::Null,
    }
}

fn base_params(schema: &Value, path_base: &str) -> Value {
    let mut o = Map::new();
    if let (Some(props), Some(req)) = (schema["properties"].as_object(), schema["required"].as_array()) {
        for r in req.iter().filter_map(Value::as_str) {
            if let Some(p) = props.get(r) {
                o.insert(r.to_string(), valid_value(p, path_base));
            }
        }
    }
    Value::Object(o)
}

/// Strings that look like emoji: whole, broken, and endless.
fn emoji_shaped() -> Vec<String> {
    let mut v: Vec<String> = ["🎬", "🎬🎭", "🎬\u{200D}", "\u{200D}🎬", "\u{1F3FD}", "\u{1F1EB}", "\u{1F3F4}\u{E007F}", "#\u{20E3}", "\u{FE0F}"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    v.push("🎬\u{200D}".repeat(10_000));
    v.push(format!("\u{1F3F4}{}", "\u{E0067}".repeat(10_000)));
    v
}

/// Values chosen for one declared field.
fn field_values(schema: &Value) -> Vec<Value> {
    let mut out = generic_values();
    // A nullable string (`["string","null"]`) is swept as a string too.
    let nullable = schema["type"].as_array().is_some_and(|t| t.iter().any(|t| t == "string"));
    match schema["type"].as_str().or(nullable.then_some("string")) {
        Some("string") => {
            out.extend(emoji_shaped().into_iter().map(Value::String));
            let max = schema["maxLength"].as_u64().unwrap_or(1 << 20).min(1 << 20) as usize;
            out.push(json!("a".repeat(max + 1)));
            out.push(json!("é".repeat(max + 1)));
            out.push(json!("𝄞".repeat(max + 1)));
            out.push(json!("é".repeat(max))); // at the limit, twice the bytes
            out.push(json!("a".repeat((1 << 20) + 1)));
            out.extend(bad_paths().into_iter().map(Value::String));
            out.extend(bad_ids().into_iter().map(Value::String));
            if let Some(options) = schema["enum"].as_array() {
                out.push(json!(format!("{}x", options.first().and_then(Value::as_str).unwrap_or(""))));
            }
        }
        Some("integer") | Some("number") => {
            out.push(schema["maximum"].clone());
            out.push(schema["minimum"].clone());
            out.push(json!("1"));
        }
        Some("array") => {
            let max = schema["maxItems"].as_u64().unwrap_or(10_000).min(10_000) as usize;
            out.push(Value::Array(vec![Value::Null; max + 1]));
            out.push(Value::Array(vec![json!({}); max.min(64)]));
            out.push(json!([[[[[[]]]]]]));
        }
        Some("object") => {
            out.push(json!({"zz": 1}));
        }
        _ => {}
    }
    out
}

fn with(base: &Value, key: &str, v: Value) -> Value {
    let mut p = base.clone();
    if let Some(o) = p.as_object_mut() {
        o.insert(key.to_string(), v);
    }
    p
}

/// Every hostile parameter value for `schema` as (label, params) pairs.
fn cases(schema: &Value, path_base: &str) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = Vec::new();
    for (i, v) in generic_values().into_iter().enumerate() {
        out.push((format!("whole params #{i}"), v));
    }
    out.push(("whole params: array of objects".into(), json!([{}])));
    out.push(("whole params: long string".into(), json!("x".repeat(1 << 20))));
    let base = base_params(schema, path_base);
    out.push(("valid base".into(), base.clone()));
    out.push(("empty object".into(), json!({})));
    out.push(("unknown field".into(), with(&base, "zzUnknown", json!(1))));
    out.push(("odd field names".into(), with(&with(&base, "", json!("x")), "__proto__", json!({}))));
    let Some(props) = schema["properties"].as_object() else { return out };
    for (name, fs) in props {
        let mut m = base.clone();
        if let Some(o) = m.as_object_mut() {
            o.remove(name);
        }
        out.push((format!("{name} missing"), m));
        for (i, v) in field_values(fs).into_iter().enumerate() {
            out.push((format!("{name} hostile #{i}"), with(&base, name, v)));
        }
        // The fields of an array's object items.
        let Some(items) = fs.get("items").filter(|i| i["type"] == "object") else { continue };
        let Some(ip) = items["properties"].as_object() else { continue };
        for (iname, ifs) in ip {
            for (i, v) in field_values(ifs).into_iter().enumerate() {
                let item = with(&base_params(items, path_base), iname, v);
                out.push((format!("{name}[0].{iname} hostile #{i}"), with(&base, name, Value::Array(vec![item]))));
            }
        }
    }
    out
}

/// Every file of the sample below `project`, without `.cache/` and `.local/`.
fn hash_tree(project: &std::path::Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![project.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&cur) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(rel) = p.strip_prefix(project) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if rel == "notecraft/.cache" || rel == "notecraft/.local" {
                continue;
            }
            match std::fs::symlink_metadata(&p) {
                Ok(m) if m.is_dir() => stack.push(p),
                Ok(_) => {
                    out.insert(rel, std::fs::read(&p).unwrap_or_default());
                }
                Err(_) => {}
            }
        }
    }
    out
}

fn changed(a: &BTreeMap<String, Vec<u8>>, b: &BTreeMap<String, Vec<u8>>) -> BTreeSet<String> {
    a.keys().chain(b.keys()).filter(|k| a.get(*k) != b.get(*k)).cloned().collect()
}

struct Sample {
    _dir: TempDir,
    root: PathBuf,
    project: PathBuf,
}

fn sample() -> Sample {
    let dir = TempDir::new();
    let root = dir.path().canonicalize().unwrap();
    let project = root.join("sample");
    std::fs::create_dir_all(&project).unwrap();
    let mut s = Session::new(registry());
    s.run("workspace.create", &json!({ "path": project.to_str().unwrap() }), &notecraft_engine::Actor::app()).unwrap();
    let live = format!("---\nid: {SAMPLE_PAGE}\ntitle: Live\norder: V\n---\nhello\n");
    let trashed = format!("---\nid: {SAMPLE_TRASHED}\ntitle: Gone\norder: l\ntrashed: 2026-12-01T00:00:00Z\n---\n");
    write_ok(
        &mut s,
        &[
            ("pages/a.md", "---\ntitle: A\n---\nhello\n"),
            ("pages/b.md", "---\ntrashed: true\n---\n"),
            ("pages/db/rows/r.md", "row\n"),
            // Foreign files (US-L1-17): a BOM, CRLF, nothing, a lone divider.
            ("pages/bom.md", "\u{feff}text\n"),
            ("pages/crlf.md", "one\r\ntwo\r\n"),
            ("pages/empty.md", ""),
            ("pages/dashes.md", "---"),
            ("pages/live-xxxxxxx1.md", &live),
            ("pages/gone-xxxxxxx2.md", &trashed),
        ],
    );
    drop(s);
    Sample { _dir: dir, root, project }
}

fn fresh_session(registry: &Registry, sample: &Sample) -> Session {
    let mut s = Session::new(registry.clone());
    s.set_roots(Some(Roots::new(&sample.root, &sample.root).unwrap()));
    s.run("workspace.open", &json!({ "path": sample.project.to_str().unwrap() }), &notecraft_engine::Actor::app()).unwrap();
    s
}

/// The outcome of a sweep.
#[derive(Default)]
struct Report {
    visited: BTreeSet<String>,
    calls: usize,
    ok: usize,
}

fn check_outcome(id: &str, label: &str, r: &CmdResult) {
    match r {
        Ok(v) => assert!(v.is_object(), "{id} {label}: result is not an object"),
        Err(e) => {
            assert!(CODES.contains(&e.code.as_str()), "{id} {label}: bad code {}", e.code.as_str());
            assert!(!e.message.is_empty() && e.message.len() < 2_000, "{id} {label}: message of {} bytes", e.message.len());
        }
    }
}

/// Calls every command of `registry` with every hostile value, each on a fresh session. Each command
/// has a sample workspace of its own, so what one creates does not slow the next ones down, and the
/// commands are shared out among a few threads.
fn sweep(registry: &Registry) -> Report {
    let commands = registry.list();
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(2, 8);
    let mut report = std::thread::scope(|scope| {
        let work = || {
            let mut mine = Report::default();
            while let Some(info) = commands.get(next.fetch_add(1, Ordering::Relaxed)) {
                sweep_command(registry, info, &mut mine);
            }
            mine
        };
        let running: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        let mut all = Report::default();
        for r in running {
            let mine = r.join().expect("a command failed the sweep, see above");
            all.visited.extend(mine.visited);
            all.calls += mine.calls;
            all.ok += mine.ok;
        }
        all
    });
    // Unknown and malformed command ids.
    let sample = sample();
    let before = hash_tree(&sample.project);
    let mut s = fresh_session(registry, &sample);
    let mut ids: Vec<String> = ["", ".", "a", "a.", ".b", "edit", "edit.", "edit.Undo", "ui.nothing", "x.y", "edit.undo\0", "edit.undo ", "é.é"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    ids.push("a".repeat(100_000));
    ids.push(format!("{}.{}", "a".repeat(50_000), "b".repeat(50_000)));
    for id in ids {
        let Ok(r) = catch_unwind(AssertUnwindSafe(|| s.run(&id, &json!({}), &notecraft_engine::Actor::app()))) else {
            panic!("a hostile command id panicked")
        };
        check_outcome("<id>", "hostile command id", &r);
        report.calls += 1;
    }
    assert_eq!(changed(&before, &hash_tree(&sample.project)), BTreeSet::new(), "a hostile command id changed files");
    report
}

fn sweep_command(registry: &Registry, info: &CommandInfo, report: &mut Report) {
    let id = info.id;
    report.visited.insert(id.to_string());
    if SKIPPED.contains(&id) {
        return;
    }
    let sample = sample();
    let before_all = hash_tree(&sample.project);
    // Paths changed by calls that returned Ok.
    let mut changed_by_ok: BTreeSet<String> = BTreeSet::new();
    let mut create_n = 0usize;
    let path_base = if id.starts_with("workspace.") { sample.project.to_string_lossy().into_owned() } else { "pages/a.md".to_string() };
    for (label, mut params) in cases(&info.params, &path_base) {
        // `workspace.create` needs an empty folder to be able to succeed.
        if id == "workspace.create" && params.get("path").and_then(Value::as_str) == Some(path_base.as_str()) {
            create_n += 1;
            let fresh = sample.root.join(format!("created-{create_n}"));
            let _ = std::fs::create_dir_all(&fresh);
            if let Some(o) = params.as_object_mut() {
                o.insert("path".into(), json!(fresh.to_string_lossy()));
            }
        }
        let mut s = fresh_session(registry, &sample);
        let before = hash_tree(&sample.project);
        let Ok(r) = catch_unwind(AssertUnwindSafe(|| s.run(id, &params, &notecraft_engine::Actor::app()))) else {
            panic!("{id} panicked on {label}")
        };
        check_outcome(id, &label, &r);
        // The session still answers.
        let Ok(again) = catch_unwind(AssertUnwindSafe(|| s.run("workspace.info", &json!({}), &notecraft_engine::Actor::app()))) else {
            panic!("{id} {label}: the session panicked afterwards")
        };
        check_outcome("workspace.info", "after a hostile call", &again);
        report.calls += 1;
        if r.is_ok() {
            report.ok += 1;
        }
        let diff = changed(&before, &hash_tree(&sample.project));
        if !diff.is_empty() {
            assert!(r.is_ok(), "{id} {label}: failed but changed {diff:?}");
            assert!(info.mutates, "{id} {label}: a read-only command changed {diff:?}");
            changed_by_ok.extend(diff);
        }
        drop(s);
        dispose(params);
    }
    // The command as a whole changed nothing but what its Ok calls changed.
    let diff = changed(&before_all, &hash_tree(&sample.project));
    assert!(diff.is_subset(&changed_by_ok), "{id}: unexplained changes: {:?}", diff.difference(&changed_by_ok).collect::<Vec<_>>());
}

// AT-L0-08-a and AT-L0-08-b
#[test]
fn at_l0_08_a_b_every_command_survives_every_hostile_value_and_files_only_change_by_ok_calls() {
    let registry = registry();
    let report = sweep(&registry);
    for info in registry.list() {
        assert!(report.visited.contains(info.id), "{} was not visited", info.id);
    }
    assert!(report.calls > 500, "only {} calls", report.calls);
    assert!(report.ok > 0, "no call succeeded: the sweep is not reaching the handlers");
}

fn dummy_enabled(_: &Session) -> Option<&'static str> {
    None
}

fn dummy_run(_: &mut notecraft_engine::Ctx<'_>, _: &Map<String, Value>) -> CmdResult {
    Ok(json!({}))
}

// AT-L0-08-c
#[test]
fn at_l0_08_c_a_newly_registered_command_is_swept_without_changing_the_sweep() {
    let mut registry = registry();
    registry
        .register(CommandSpec {
            id: "zzdummy.added",
            label: "Added",
            location: "Test",
            shortcut: None,
            params: ParamsSchema::NONE,
            mutates: false,
            enabled: dummy_enabled,
            run: Handler::Apply(dummy_run),
        })
        .unwrap();
    let report = sweep(&registry);
    assert!(report.visited.contains("zzdummy.added"));
    assert_eq!(report.visited.len(), registry.list().len());
}

/// A page file of the deep sample: `n` is the tail of its id and part of its name.
fn deep_page(folder: &str, n: usize) -> (String, String) {
    let text = format!("---\nid: 01KB0A1B2C3D4E5F6G7H{n:06}\ntitle: N{n}\norder: a\n---\nx\n");
    (format!("{folder}/n{n}.md"), text)
}

// US-L1-02 review R1: a move that would put pages below the depth the scan reads is an `io` error
// with nothing written, not a tree that can no longer be listed.
#[test]
fn a_move_below_the_scan_depth_is_refused_before_anything_is_written() {
    let dir = TempDir::new();
    let project = dir.path().join("deep");
    std::fs::create_dir_all(&project).unwrap();
    let mut s = Session::new(registry());
    s.run("workspace.create", &json!({ "path": project.to_str().unwrap() }), &notecraft_engine::Actor::app()).unwrap();
    let mut files: Vec<(String, String)> = Vec::new();
    let mut chain = |first: usize, count: usize, start: &str| {
        let mut folder = start.to_string();
        for n in first..first + count {
            let (path, text) = deep_page(&folder, n);
            folder = path.strip_suffix(".md").unwrap_or(&path).to_string();
            files.push((path, text));
        }
    };
    chain(1, 60, "pages");
    chain(100, 9, "pages");
    for (path, text) in &files {
        let at = project.join("notecraft").join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }
    let before = hash_tree(&project);
    let e = s
        .run("page.move", &json!({ "page": "01KB0A1B2C3D4E5F6G7H000100", "parent": "01KB0A1B2C3D4E5F6G7H000060" }), &notecraft_engine::Actor::app())
        .expect_err("a subtree 8 deep does not fit below a chain 60 deep");
    // Gate 2.3 (file-format §10): more than 32 folders is `invalid_params`, reason `depth`.
    assert_eq!(e.code.as_str(), "invalid_params");
    assert_eq!(e.details.get("reason").and_then(Value::as_str), Some("depth"));
    assert!(changed(&before, &hash_tree(&project)).is_empty(), "nothing was written");
    assert!(s.run("page.list", &json!({}), &notecraft_engine::Actor::app()).is_ok(), "the tree can still be listed");
}
