//! US-L0-05: the command line surface, on the built binary unless a test says it is in process.

use std::collections::BTreeSet;
use std::ffi::OsString;

use notecraft_engine::Registry;
use serde_json::{Value, json};

use crate::support::*;

fn ids(listing: &Value) -> BTreeSet<String> {
    listing.as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect()
}

// AT-L0-05-a (L0 form: workspace.create / workspace.info; US-L1-01 re-runs it with page.create)
#[test]
fn at_l0_05_a_run_creates_a_workspace_and_prints_only_its_result() {
    let s = Scratch::new();
    let p = s.dir("proj");
    // No params: params.path defaults to --workspace (spec gate-1.6).
    let made = bin(&os(&[&"run", &"workspace.create", &"--workspace", &p]));
    assert_eq!(made.code, 0, "{}", made.stderr_text());
    assert!(made.stderr.is_empty(), "a clean run says nothing on stderr: {}", made.stderr_text());
    let made = made.json();
    assert_eq!(made["workspace"].as_str().unwrap().len(), 26);
    assert_eq!(canon(std::path::Path::new(made["path"].as_str().unwrap())), canon(&p));
    assert!(p.join("notecraft/workspace.json").is_file());

    let info = bin(&os(&[&"run", &"workspace.info", &"--workspace", &p]));
    assert_eq!(info.code, 0, "{}", info.stderr_text());
    let info = info.json();
    assert_eq!(info["workspace"], made["workspace"]);
    assert_eq!(canon(std::path::Path::new(info["path"].as_str().unwrap())), canon(&p));
}

// gate-1.6: --workspace is required by every run, create and open included.
#[test]
fn workspace_is_required_for_every_run_including_create_and_open() {
    let s = Scratch::new();
    let p = s.dir("proj");
    let before = tree(s.path());
    for id in ["workspace.create", "workspace.open", "workspace.info"] {
        let out = bin(&os(&[&"run", &id, &"--params", &params_text(&json!({ "path": path_str(&p) }))]));
        assert_eq!(out.code, 2, "{id}");
        assert!(out.stdout.is_empty(), "{id}");
        assert!(!out.stderr_text().is_empty(), "{id}");
        assert_eq!(tree(s.path()), before, "{id}");
    }
}

// gate-1.6: for create and open, params.path defaults to --workspace.
#[test]
fn workspace_open_defaults_its_path_to_workspace() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let out = bin(&os(&[&"run", &"workspace.open", &"--workspace", &p]));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    assert_eq!(canon(std::path::Path::new(out.json()["path"].as_str().unwrap())), canon(&p));
}

// gate-1.6: params.path and --workspace naming different folders is a usage error.
#[test]
fn a_params_path_that_differs_from_workspace_is_a_usage_error_and_touches_nothing() {
    let s = Scratch::new();
    let (p, q) = (s.dir("proj"), s.dir("other"));
    let before = tree(s.path());
    for id in ["workspace.create", "workspace.open"] {
        let out = bin(&run_args(id, &json!({ "path": path_str(&q) }), &p));
        assert_eq!(out.code, 2, "{id}");
        assert!(out.stdout.is_empty(), "{id}");
        assert!(serde_json::from_slice::<Value>(&out.stderr).is_err(), "{id}: readable text");
        assert_eq!(tree(s.path()), before, "{id}");
    }
    // The same folder spelled differently is the same folder.
    let dotted = p.join("sub/..");
    s.dir("proj/sub");
    let out = bin(&run_args("workspace.create", &json!({ "path": path_str(&p) }), &dotted));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
}

// AT-L0-05-a (the route a writing command takes; in process because no shipped command writes yet)
#[test]
fn at_l0_05_a_a_command_run_from_the_cli_writes_its_file_and_prints_its_result() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let text = "hello\nworld";
    let out = lib_with(fixtures_config(LONG), &run_args("test.write", &json!({ "path": "pages/x.md", "text": text }), &p));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    assert_eq!(std::fs::read_to_string(p.join("notecraft/pages/x.md")).unwrap(), text);
    assert_eq!(out.json(), write_result("pages/x.md", text));
    assert!(out.stderr.is_empty(), "{}", out.stderr_text());
}

// AT-L0-05-b
#[test]
fn at_l0_05_b_an_unknown_command_exits_2_with_a_readable_message_and_touches_nothing() {
    let s = Scratch::new();
    let p = stale_workspace(&s, "proj");
    let before = tree(s.path());
    for id in ["nosuch.command", "workspace", "Workspace.Info"] {
        let out = bin(&run_args(id, &json!({}), &p));
        assert_eq!(out.code, 2, "{id}");
        assert!(out.stdout.is_empty(), "{id}");
        assert!(!out.stderr.is_empty(), "{id}");
        assert!(serde_json::from_slice::<Value>(&out.stderr).is_err(), "{id}: readable text, not an error object");
        assert!(out.stderr_text().contains(id), "{id}: the message names the command: {}", out.stderr_text());
        assert_eq!(tree(s.path()), before, "{id}: nothing was opened");
    }
    assert!(record_left(&p));
}

// Errors: malformed params JSON -> exit 2, before anything is opened
#[test]
fn malformed_params_json_is_a_usage_error_and_touches_nothing() {
    let s = Scratch::new();
    let p = stale_workspace(&s, "proj");
    let nested = "[".repeat(200_000);
    let files: [(&str, Vec<u8>); 3] =
        [("nested.json", nested.into_bytes()), ("binary.json", vec![0xFF, 0xFE, 0x00, b'{']), ("empty.json", Vec::new())];
    let mut cases: Vec<Vec<OsString>> = Vec::new();
    for text in ["", "{", "{\"a\":1} {}", "nul", "1e400"] {
        cases.push(os(&[&"run", &"workspace.info", &"--params", &text, &"--workspace", &p]));
    }
    let side = s.dir("files");
    for (name, bytes) in &files {
        let f = side.join(name);
        std::fs::write(&f, bytes).unwrap();
        cases.push(os(&[&"run", &"workspace.info", &"--params-file", &f, &"--workspace", &p]));
    }
    let after_files = tree(s.path());
    for args in cases {
        let out = bin(&args);
        assert_eq!(out.code, 2, "{args:?}: {}", out.stderr_text());
        assert!(out.stdout.is_empty(), "{args:?}");
        assert!(!out.stderr.is_empty(), "{args:?}");
        assert_eq!(tree(s.path()), after_files, "{args:?}");
    }
    assert!(record_left(&p), "no malformed input opened the workspace");
}

// AT-L0-05-c
#[test]
fn at_l0_05_c_a_failing_command_exits_1_with_the_error_object_on_stderr() {
    let s = Scratch::new();
    // edit.undo: the open runs (and clears the stale record), then there is nothing to undo.
    let p = stale_workspace(&s, "undo");
    let out = bin(&run_args("edit.undo", &json!({}), &p));
    assert_eq!(out.error_code(), "disabled");

    // workspace.create on an existing workspace.
    let p = stale_workspace(&s, "again");
    let out = bin(&run_args("workspace.create", &json!({ "path": path_str(&p) }), &p));
    assert_eq!(out.error_code(), "invalid_params");

    // Invalid params are refused before the workspace is opened.
    let p = stale_workspace(&s, "invalid");
    let before = tree(s.path());
    let out = bin(&run_args("workspace.info", &json!({ "x": 1 }), &p));
    assert_eq!(out.error_code(), "invalid_params");
    assert_eq!(tree(s.path()), before);
    assert!(record_left(&p), "validation comes before the implicit open");
}

// AT-L0-05-d
#[test]
fn at_l0_05_d_commands_json_lists_every_command_with_its_schema() {
    let out = bin(&os(&[&"commands", &"--json"]));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    let listing = out.json();
    let registry = Registry::builtin();
    assert_eq!(ids(&listing), registry.list().iter().map(|c| c.id.to_string()).collect::<BTreeSet<_>>());
    for info in registry.list() {
        let item = listing.as_array().unwrap().iter().find(|e| e["id"] == json!(info.id)).unwrap();
        assert_eq!(item["params"], info.params, "{}", info.id);
        assert_eq!(item["mutates"], json!(info.mutates), "{}", info.id);
        assert_eq!(item["params"]["type"], json!("object"), "{}", info.id);
        for key in ["label", "location", "shortcut"] {
            assert!(item.get(key).is_some(), "{} lacks {key}", info.id);
        }
    }
}

#[test]
fn commands_without_json_lists_every_id_as_text() {
    let out = bin(&os(&[&"commands"]));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    let text = String::from_utf8(out.stdout).unwrap();
    for info in Registry::builtin().list() {
        assert!(text.contains(info.id), "{} is not listed", info.id);
    }
}

#[test]
fn commands_query_keeps_only_matching_commands() {
    let all = bin(&os(&[&"commands", &"--json"])).json();
    let hits = bin(&os(&[&"commands", &"--json", &"--query", &"WORKSPACE"])).json();
    let again = bin(&os(&[&"commands", &"--query=workspace", &"--json"])).json();
    assert_eq!(ids(&hits), ids(&again), "case does not matter, and --name=VALUE works");
    assert!(!hits.as_array().unwrap().is_empty());
    assert!(ids(&hits).is_subset(&ids(&all)));
    assert!(ids(&hits).len() < ids(&all).len(), "edit.* does not match");
    for c in hits.as_array().unwrap() {
        let (id, label) = (c["id"].as_str().unwrap().to_lowercase(), c["label"].as_str().unwrap().to_lowercase());
        assert!(id.contains("workspace") || label.contains("workspace"), "{c}");
    }
    for c in all.as_array().unwrap() {
        let (id, label) = (c["id"].as_str().unwrap().to_lowercase(), c["label"].as_str().unwrap().to_lowercase());
        assert_eq!(id.contains("workspace") || label.contains("workspace"), ids(&hits).contains(c["id"].as_str().unwrap()), "{c}");
    }
    let none = bin(&os(&[&"commands", &"--json", &"--query", &"zzz-none"]));
    assert_eq!(none.json(), json!([]));
}

// AT-L0-05-e
#[test]
fn at_l0_05_e_create_outside_the_write_root_is_outside_roots_and_writes_nothing() {
    let s = Scratch::new();
    let (p, w) = (s.dir("proj"), s.dir("w"));
    let before = tree(s.path());
    let args = os(&[
        &"run",
        &"workspace.create",
        &"--params",
        &params_text(&json!({ "path": path_str(&p) })),
        &"--workspace",
        &p,
        &"--automation-write-root",
        &w,
    ]);
    let out = bin(&args);
    assert_eq!(out.error_code(), "outside_roots");
    assert_eq!(tree(s.path()), before, "no notecraft/ folder, no staging folder");
}

#[test]
fn at_l0_05_e_without_root_options_run_is_confined_to_the_workspace_folder() {
    let s = Scratch::new();
    let (p, q) = (s.dir("proj"), s.dir("other"));
    let before = tree(s.path());
    // gate-1.6: another folder than --workspace is refused up front (exit 2), nothing written.
    for id in ["workspace.create", "workspace.open"] {
        let out = bin(&run_args(id, &json!({ "path": path_str(&q) }), &p));
        assert_eq!(out.code, 2, "{id}");
        assert_eq!(tree(s.path()), before, "{id}");
    }
    // Reads and writes of the workspace itself work.
    let out = bin(&os(&[&"run", &"workspace.create", &"--workspace", &p]));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    assert!(p.join("notecraft/workspace.json").is_file());
}

// The default root is the canonical `--workspace` folder.
#[cfg(unix)]
#[test]
fn a_symlinked_workspace_folder_confines_the_run_to_its_target() {
    let s = Scratch::new();
    let (p, q) = (s.dir("proj"), s.dir("other"));
    let link = s.path().join("link");
    std::os::unix::fs::symlink(&q, &link).unwrap();
    let out = bin(&run_args("workspace.create", &json!({ "path": path_str(&q) }), &link));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    let before = tree(&p);
    let out = bin(&run_args("workspace.create", &json!({ "path": path_str(&p) }), &link));
    assert_eq!(out.code, 2, "gate-1.6: a different folder than --workspace is a usage error");
    assert_eq!(tree(&p), before);
}

// A project folder and its `notecraft/` folder name one workspace (commands.md `workspace.open`).
#[test]
fn the_workspace_folder_and_its_project_folder_are_not_a_mismatch() {
    let s = Scratch::new();
    let p = s.dir("proj");
    let out = bin(&run_args("workspace.create", &json!({}), &p));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    let out = bin(&run_args("workspace.open", &json!({ "path": path_str(&p.join("notecraft")) }), &p));
    assert_eq!(out.code, 0, "params.path P/notecraft with --workspace P: {}", out.stderr_text());
    let out = bin(&run_args("workspace.open", &json!({ "path": path_str(&p) }), &p.join("notecraft")));
    assert_eq!(out.code, 0, "params.path P with --workspace P/notecraft: {}", out.stderr_text());
}

#[test]
fn one_root_option_leaves_the_other_at_the_workspace_folder() {
    let s = Scratch::new();
    let p = s.dir("proj");
    let other = s.dir("other");
    let args = os(&[
        &"run",
        &"workspace.create",
        &"--params",
        &params_text(&json!({ "path": path_str(&p) })),
        &"--workspace",
        &p,
        &"--automation-read-root",
        &s.path(),
    ]);
    let out = bin(&args);
    assert_eq!(out.code, 0, "the write root is still the workspace folder: {}", out.stderr_text());
    let args = os(&[
        &"run",
        &"workspace.create",
        &"--params",
        &params_text(&json!({ "path": path_str(&other) })),
        &"--workspace",
        &p,
        &"--automation-read-root",
        &s.path(),
    ]);
    assert_eq!(bin(&args).code, 2, "gate-1.6: a different folder than --workspace is a usage error");
    assert!(!other.join("notecraft").exists());
}

#[test]
fn a_missing_or_empty_workspace_folder_fails_with_not_found() {
    let s = Scratch::new();
    let empty = s.dir("empty");
    let before = tree(s.path());
    let missing = s.path().join("missing");
    for ws in [&missing, &empty] {
        let out = bin(&run_args("workspace.info", &json!({}), ws));
        assert_eq!(out.error_code(), "not_found", "{ws:?}");
        assert_eq!(tree(s.path()), before, "{ws:?}: nothing is created");
    }
}

#[test]
fn read_only_workspaces_refuse_mutations_with_their_reason() {
    let s = Scratch::new();
    let newer = s.dir("newer");
    put_manifest(&newer, valid_manifest("notecraft-workspace2").as_bytes());
    let no_lock = workspace(&s, "nolock");
    let local = no_lock.join("notecraft/.local");
    std::fs::remove_dir_all(&local).unwrap();
    std::fs::write(&local, "not a folder").unwrap();
    for (project, reason) in [(&newer, "newerFormat"), (&no_lock, "noLock")] {
        let before = tree(project);
        let out = bin(&run_args("edit.undo", &json!({}), project));
        let err = out.error();
        assert_eq!(err["code"], json!("read_only"), "{reason}");
        assert_eq!(err["details"]["reason"], json!(reason));
        assert_eq!(tree(project), before, "{reason}");

        let info = bin(&run_args("workspace.info", &json!({}), project));
        assert_eq!(info.code, 0, "{reason}: {}", info.stderr_text());
        assert_eq!(info.json()["readOnly"], json!(true), "{reason}");
        assert!(info.stderr_text().lines().any(|l| l.starts_with("notecraft: warning:")), "{reason}: rule 15, say it: {}", info.stderr_text());
        assert_eq!(tree(project), before, "{reason}");
    }
}

#[test]
fn a_stale_lock_cleared_by_the_implicit_open_is_reported_on_stderr() {
    let s = Scratch::new();
    let p = stale_workspace(&s, "proj");
    let out = bin(&run_args("workspace.info", &json!({}), &p));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    out.json();
    assert!(!out.stderr.is_empty());
    assert!(out.stderr_text().lines().all(|l| l.starts_with("notecraft: warning:")), "{}", out.stderr_text());
    assert!(!record_left(&p), "the open cleared the stale record");
}

#[test]
fn ui_commands_are_disabled_without_the_window() {
    let s = Scratch::new();
    let p = stale_workspace(&s, "proj");
    let before = tree(s.path());
    let out = bin(&run_args("ui.screenshot", &json!({}), &p));
    let err = out.error();
    assert_eq!(err["code"], json!("disabled"));
    assert_eq!(err["details"]["reason"], json!("headless"));
    assert_eq!(tree(s.path()), before);
}

#[test]
fn json_output_is_ascii_and_keeps_the_value() {
    let s = Scratch::new();
    let p = s.dir("proj");
    let name = "Café 日本 😀 \u{202E}";
    let made = bin(&run_args("workspace.create", &json!({ "path": path_str(&p), "name": name }), &p));
    assert_eq!(made.code, 0, "{}", made.stderr_text());
    assert!(made.stdout.is_ascii());
    let info = bin(&run_args("workspace.info", &json!({}), &p));
    assert!(info.stdout.is_ascii(), "every stdout byte is below 0x80");
    assert_eq!(info.json()["name"], json!(name.trim()));

    // An error object that quotes a non-ASCII path is ASCII too.
    let odd = s.path().join("ünï 日本");
    let out = bin(&run_args("workspace.info", &json!({}), &odd));
    assert_eq!(out.error_code(), "not_found");
    assert!(out.stderr.is_ascii());
}

#[test]
fn params_file_equals_inline_params() {
    let s = Scratch::new();
    let (p1, p2) = (s.dir("one"), s.dir("two"));
    let inline = bin(&run_args("workspace.create", &json!({ "path": path_str(&p1) }), &p1));
    let file = s.path().join("params.json");
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(b"{\n  \"path\": ");
    bytes.extend_from_slice(serde_json::to_string(path_str(&p2)).unwrap().as_bytes());
    bytes.extend_from_slice(b"\n}\n");
    std::fs::write(&file, bytes).unwrap();
    let from_file = bin(&os(&[&"run", &"workspace.create", &"--params-file", &file, &"--workspace", &p2]));
    assert_eq!((from_file.code, from_file.stderr.is_empty()), (inline.code, inline.stderr.is_empty()), "{}", from_file.stderr_text());
    assert_eq!(from_file.code, 0);
    assert!(p2.join("notecraft/workspace.json").is_file());
    let keys = |v: Value| v.as_object().unwrap().keys().cloned().collect::<BTreeSet<_>>();
    assert_eq!(keys(from_file.json()), keys(inline.json()));

    let before = tree(s.path());
    let both = bin(&os(&[&"run", &"workspace.info", &"--params", &"{}", &"--params-file", &file, &"--workspace", &p2]));
    assert_eq!(both.code, 2);
    let gone = s.path().join("nope.json");
    let missing = bin(&os(&[&"run", &"workspace.info", &"--params-file", &gone, &"--workspace", &p2]));
    assert_eq!(missing.code, 2);
    assert!(missing.stdout.is_empty() && both.stdout.is_empty());
    assert_eq!(tree(s.path()), before);
}

#[test]
fn version_and_help_print_on_stdout_and_exit_0() {
    for flag in ["--version", "-V"] {
        let out = bin(&os(&[&flag]));
        assert_eq!(out.code, 0);
        assert!(String::from_utf8(out.stdout).unwrap().contains(env!("CARGO_PKG_VERSION")));
    }
    for args in [os(&[&"--help"]), os(&[&"-h"]), os(&[&"run", &"--help"]), os(&[&"commands", &"-h"])] {
        let out = bin(&args);
        assert_eq!(out.code, 0, "{args:?}");
        assert!(!out.stdout.is_empty() && out.stderr.is_empty(), "{args:?}");
    }
}

// Rule 15: what is not built yet says so and never succeeds.
#[test]
fn parts_that_are_not_built_yet_exit_2_instead_of_pretending() {
    let s = Scratch::new();
    let p = stale_workspace(&s, "proj");
    let before = tree(s.path());
    let script = s.path().join("script.txt");
    let cases = [os(&[&"run", &"--script", &script, &"--workspace", &p]), os(&[&"mcp"]), os(&[])];
    for args in cases {
        let out = bin(&args);
        assert_eq!(out.code, 2, "{args:?}");
        assert!(out.stdout.is_empty() && !out.stderr.is_empty(), "{args:?}");
    }
    assert_eq!(tree(s.path()), before);
}

// US-L0-09: `--control PORT` with the port taken exits 1 naming it, before any window opens, and
// no other port is tried. A malformed port is a usage error.
#[test]
fn control_with_a_port_in_use_exits_1_naming_the_port() {
    let held = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = held.local_addr().unwrap().port();
    let s = Scratch::new();
    let dir = s.dir("tokens");
    let out = bin_full(&os(&[&"--control", &port.to_string()]), None, &[("NOTECRAFT_CONTROL_DIR", dir.as_path())]);
    let err = out.error();
    assert!(err["message"].as_str().unwrap().contains(&port.to_string()), "{err}");
    assert_eq!(err["details"]["reason"], json!("control_start"));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "no token file");
    for bad in ["0", "99999", "abc"] {
        assert_eq!(bin(&os(&[&"--control", &bad])).code, 2, "{bad}");
    }
}
