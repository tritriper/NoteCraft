//! The hostile-input sweep of the CLI (US-L0-08 takes this list). Every case: the exit code is
//! 0, 1 or 2 (never 101, never a signal), stdout is empty unless the exit is 0, stderr is one
//! error object iff the exit is 1 and readable text without raw control characters iff 2, no
//! case hangs (60 s guard in `bin_in`), and nothing changes on disk unless the case is a
//! legitimate success. Arguments over the OS limit are passed to the library in process.

use std::ffi::OsString;
use std::path::Path;

use serde_json::{Value, json};

use crate::support::*;

/// Whether the case may succeed (and then change the disk).
#[derive(Clone, Copy, PartialEq)]
enum Disk {
    Unchanged,
    MayChange,
}

fn assert_sane(label: &str, out: &Out) {
    assert!((0..=2).contains(&out.code), "{label}: exit {}", out.code);
    match out.code {
        0 => {
            out.json();
        }
        1 => {
            out.error();
        }
        _ => {
            assert!(out.stdout.is_empty(), "{label}");
            assert!(!out.stderr.is_empty(), "{label}");
            let text = String::from_utf8(out.stderr.clone()).unwrap_or_else(|_| panic!("{label}: stderr is not UTF-8"));
            assert!(
                !text.chars().any(|c| matches!(c, '\u{1b}' | '\r' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')),
                "{label}: raw control in {text:?}"
            );
            assert!(text.len() < 8 * 1024, "{label}: {} bytes of stderr", text.len());
        }
    }
    assert!(out.stderr.len() < 8 * 1024 || out.code == 0, "{label}: stderr is huge");
}

fn sweep(label: &str, s: &Scratch, args: &[OsString], disk: Disk) -> Out {
    let before = tree(s.path());
    let out = bin(args);
    assert_sane(label, &out);
    if disk == Disk::Unchanged || out.code != 0 {
        assert_eq!(tree(s.path()), before, "{label}: the disk changed");
    }
    out
}

fn sweep_lib(label: &str, s: &Scratch, args: &[OsString]) -> Out {
    let before = tree(s.path());
    let out = lib(args);
    assert_sane(label, &out);
    assert_eq!(tree(s.path()), before, "{label}: the disk changed");
    out
}

#[test]
fn argv_shapes_are_usage_errors_and_touch_nothing() {
    let s = Scratch::new();
    let p = stale_workspace(&s, "proj");
    let ws = path_str(&p);
    let cases: Vec<Vec<OsString>> = vec![
        os(&[]),
        os(&[&""]),
        os(&[&"nosuch"]),
        os(&[&"run"]),
        os(&[&"run", &"a.b", &"c.d"]),
        os(&[&"run", &""]),
        os(&[&"run", &"--workspace"]),
        os(&[&"run", &"x.y", &"--params"]),
        os(&[&"run", &"workspace.info", &"--workspace="]),
        os(&[&"run", &"workspace.info"]),
        os(&[&"run", &"workspace.info", &"--workspace", &ws, &"--workspace", &ws]),
        os(&[&"run", &"workspace.info", &"--workspace", &ws, &"--params", &"{}", &"--params", &"{}"]),
        os(&[&"run", &"workspace.info", &"--workspace", &ws, &"--params-file", &"a", &"--params-file", &"a"]),
        os(&[&"run", &"workspace.info", &"--workspace", &ws, &"--automation-read-root", &ws, &"--automation-read-root", &ws]),
        os(&[&"run", &"workspace.info", &"--workspace", &ws, &"--automation-write-root", &ws, &"--automation-write-root", &ws]),
        os(&[&"commands", &"--json", &"--json"]),
        os(&[&"commands", &"--query", &"a", &"--query", &"b"]),
        os(&[&"run", &"workspace.info", &"--workspace", &ws, &"--json"]),
        os(&[&"commands", &"--params", &"{}"]),
        os(&[&"commands", &"extra"]),
        os(&[&"-"]),
        os(&[&"--"]),
        os(&[&"run", &"--"]),
        os(&[&"run", &"workspace.info", &"--workspace", &ws, &"--Params", &"{}"]),
        os(&[&"run", &"workspace.info", &"--workspace", &ws, &"--params", &"--help"]),
        os(&[&"run", &"workspace.info", &"--workspace", &ws, &"--no-such-option"]),
    ];
    for args in cases {
        let label = format!("{args:?}");
        let out = sweep(&label, &s, &args, Disk::Unchanged);
        assert_eq!(out.code, 2, "{label}: {}", out.stderr_text());
    }
    // `--version` takes nothing after it: usage error or the version, never a crash.
    sweep("--version extra", &s, &os(&[&"--version", &"extra"]), Disk::Unchanged);
    assert!(record_left(&p));
}

#[test]
fn hostile_command_ids_are_refused_without_forging_stderr() {
    let s = Scratch::new();
    let p = stale_workspace(&s, "proj");
    let dots = ".".repeat(200);
    let ids = [
        "\u{1b}[31mred\u{1b}[0m.x".to_string(),
        "a.b\r\nnotecraft: error: forged".to_string(),
        "a.\u{202E}b".to_string(),
        "a.b\u{2066}".to_string(),
        "ui.".to_string(),
        "ui.\u{1b}[2J".to_string(),
        ".x".to_string(),
        "a..b".to_string(),
        dots,
    ];
    for id in ids {
        let args = os(&[&"run", &id, &"--workspace", &p]);
        let out = sweep(&format!("{id:?}"), &s, &args, Disk::Unchanged);
        assert!(out.code == 1 || out.code == 2, "{id:?}: exit {}", out.code);
        assert!(!out.stderr.contains(&0x1b) && !out.stderr.contains(&b'\r'), "{id:?}");
    }
    assert!(record_left(&p));
}

#[test]
fn a_one_megabyte_command_id_is_refused_in_process() {
    let s = Scratch::new();
    let p = stale_workspace(&s, "proj");
    let id = "a".repeat(1 << 20);
    let out = sweep_lib("1 MiB id", &s, &os(&[&"run", &id, &"--workspace", &p]));
    assert_eq!(out.code, 2);
}

#[test]
fn hostile_params_are_refused_and_touch_nothing() {
    let s = Scratch::new();
    let p = stale_workspace(&s, "proj");
    // Valid JSON that is not an object, or not valid for the command: invalid_params, exit 1.
    for text in ["null", "[]", "\"x\"", "1", "-0", "1e308", "{\"path\": null}", "{\"path\": 1e308}"] {
        let args = os(&[&"run", &"workspace.create", &"--params", &text, &"--workspace", &p]);
        let out = sweep(text, &s, &args, Disk::Unchanged);
        assert_eq!(out.error_code(), "invalid_params", "{text}");
    }
    // Big and deep params go through a file.
    let side = s.dir("files");
    let big_string = format!("{{\"path\": \"{}\"}}", "a".repeat(2 << 20));
    let many_keys = format!("{{{}}}", (0..10_000).map(|i| format!("\"k{i}\": {i}")).collect::<Vec<_>>().join(","));
    let cases: [(&str, String, i32); 3] = [("big.json", big_string, 1), ("keys.json", many_keys, 1), ("deep.json", "[".repeat(200_000), 2)];
    for (name, body, code) in cases {
        let f = side.join(name);
        std::fs::write(&f, body).unwrap();
        let args = os(&[&"run", &"workspace.create", &"--params-file", &f, &"--workspace", &p]);
        let out = sweep(name, &s, &args, Disk::Unchanged);
        assert_eq!(out.code, code, "{name}: {}", out.stderr_text());
    }
    // Over the 16 MiB bound: a usage error, not an out-of-memory.
    let huge = side.join("huge.json");
    std::fs::write(&huge, vec![b' '; 32 << 20]).unwrap();
    let args = os(&[&"run", &"workspace.info", &"--params-file", &huge, &"--workspace", &p]);
    assert_eq!(sweep("32 MiB", &s, &args, Disk::Unchanged).code, 2);
    // A folder where a file is expected.
    let args = os(&[&"run", &"workspace.info", &"--params-file", &side, &"--workspace", &p]);
    let out = sweep("folder", &s, &args, Disk::Unchanged);
    assert!(out.code == 1 || out.code == 2);
    assert!(record_left(&p));
}

#[cfg(unix)]
#[test]
fn unix_device_files_as_params_are_bounded() {
    let s = Scratch::new();
    let p = stale_workspace(&s, "proj");
    for (dev, code) in [("/dev/null", 2), ("/dev/zero", 2)] {
        let args = os(&[&"run", &"workspace.info", &"--params-file", &dev, &"--workspace", &p]);
        assert_eq!(sweep(dev, &s, &args, Disk::Unchanged).code, code, "{dev}");
    }
}

#[test]
fn hostile_workspace_paths_never_crash() {
    let s = Scratch::new();
    let good = workspace(&s, "good");
    let file = s.path().join("a-file");
    std::fs::write(&file, "x").unwrap();
    let up = s.path().join("good/../..");
    let cases: Vec<(String, OsString)> = vec![("file".into(), file.clone().into()), ("dotdot".into(), up.into())];
    #[cfg(unix)]
    let cases = {
        let mut cases = cases;
        let dangling = s.path().join("dangling");
        std::os::unix::fs::symlink(s.path().join("nowhere"), &dangling).unwrap();
        cases.push(("dangling".into(), dangling.into()));
        cases.push(("newline".into(), s.path().join("new\nline").into()));
        cases
    };
    for (label, ws) in &cases {
        let args = os(&[&"run", &"workspace.info", &"--workspace", ws]);
        let out = sweep(label, &s, &args, Disk::Unchanged);
        assert!(out.code == 1 || out.code == 2, "{label}: {}", out.code);
    }
    // A relative path resolves against the working folder.
    let out = bin_in(&os(&[&"run", &"workspace.info", &"--workspace", &"good"]), Some(s.path()));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    assert_eq!(canon(Path::new(out.json()["path"].as_str().unwrap())), canon(&good));
    // 40 000 characters are over the Windows limit, and over what a command line may carry.
    let long = s.path().join("d".repeat(40_000));
    let out = sweep_lib("40 000 characters", &s, &os(&[&"run", &"workspace.info", &"--workspace", &long]));
    assert!(out.code == 1 || out.code == 2);
}

#[test]
fn bad_root_options_are_usage_errors_and_the_filesystem_root_is_allowed() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let file = s.path().join("a-file");
    std::fs::write(&file, "x").unwrap();
    let missing = s.path().join("missing");
    for option in ["--automation-read-root", "--automation-write-root"] {
        for bad in [&file, &missing] {
            let args = os(&[&"run", &"workspace.info", &"--workspace", &p, &option, bad]);
            let out = sweep(&format!("{option} {bad:?}"), &s, &args, Disk::Unchanged);
            assert_eq!(out.code, 2, "{option} {bad:?}");
        }
    }
    #[cfg(unix)]
    {
        let args = os(&[&"run", &"workspace.info", &"--workspace", &p, &"--automation-read-root", &"/", &"--automation-write-root", &"/"]);
        let out = sweep("root /", &s, &args, Disk::MayChange);
        assert_eq!(out.code, 0, "{}", out.stderr_text());
    }
}

#[cfg(unix)]
#[test]
fn non_unicode_arguments_are_refused_or_handled_as_paths() {
    use std::os::unix::ffi::OsStrExt;
    let s = Scratch::new();
    let p = stale_workspace(&s, "proj");
    let bad = std::ffi::OsStr::from_bytes(b"\xff");
    let named = [
        ("id", os(&[&"run", &bad, &"--workspace", &p])),
        ("--params", os(&[&"run", &"workspace.info", &"--params", &bad, &"--workspace", &p])),
        ("--workspace", os(&[&"run", &"workspace.info", &"--workspace", &bad])),
    ];
    for (what, args) in named {
        let out = sweep(what, &s, &args, Disk::Unchanged);
        assert_eq!(out.code, 2, "{what}");
        if what != "id" {
            assert!(out.stderr_text().contains(what), "{what} is named: {}", out.stderr_text());
        }
    }
    // Paths: any bytes are a path, so these are a missing file or folder, never a crash.
    let args = os(&[&"run", &"workspace.info", &"--params-file", &bad, &"--workspace", &p]);
    sweep("--params-file", &s, &args, Disk::Unchanged);
    let args = os(&[&"run", &"workspace.info", &"--workspace", &p, &"--automation-read-root", &bad]);
    assert_eq!(sweep("root", &s, &args, Disk::Unchanged).code, 2);
}

#[cfg(windows)]
#[test]
fn windows_path_forms_never_crash() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let forward = path_str(&p).replace('\\', "/");
    let verbatim = format!(r"\\?\{}", path_str(&p));
    for ws in [forward, verbatim, "NUL".to_string(), "CON".to_string()] {
        let args = os(&[&"run", &"workspace.info", &"--workspace", &ws]);
        let out = sweep(&ws, &s, &args, Disk::MayChange);
        assert!((0..=2).contains(&out.code), "{ws}");
    }
}

#[test]
fn unknown_param_keys_are_invalid_params_and_touch_nothing() {
    let s = Scratch::new();
    let p = stale_workspace(&s, "proj");
    let body: Value = json!({ "path": path_str(&p), "extra": ["workspace.close"] });
    let out = sweep("extra key", &s, &run_args("workspace.create", &body, &p), Disk::Unchanged);
    assert_eq!(out.error_code(), "invalid_params");
}
