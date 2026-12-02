//! One invocation, in the order of ADR 0009 #4.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

use notecraft_engine::{CmdError, ErrorCode, Handler, Lifecycle, Process, Roots, Session};
use serde_json::{Value, json};

use crate::args::{self, APP_HELP, COMMANDS_HELP, MAIN_HELP, MCP_HELP, McpArgs, ParamsSource, Parsed, RUN_HELP, RunArgs, Topic, Usage};
use crate::output::{ascii_json, safe_text, write_error, write_stdout};
use crate::{Config, EXIT_FAILED, EXIT_OK, EXIT_USAGE, params};

/// How a `run` ended before printing.
enum Outcome {
    Done { result: Value, warnings: Vec<String> },
    Failed(Value),
    Usage(Usage),
}

pub fn invoke(config: Config, args: &[OsString], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    match args::parse(args) {
        Err(usage) => usage_exit(stderr, &usage),
        Ok(Parsed::Version) => print_text(stdout, stderr, &format!("notecraft {}\n", env!("CARGO_PKG_VERSION"))),
        Ok(Parsed::Help(topic)) => {
            let text = match topic {
                Topic::Main => MAIN_HELP,
                Topic::Commands => COMMANDS_HELP,
                Topic::Run => RUN_HELP,
                Topic::Mcp => MCP_HELP,
                Topic::App => APP_HELP,
            };
            print_text(stdout, stderr, text)
        }
        Ok(Parsed::Commands { json, query }) => list(&config, json, query.as_deref(), stdout, stderr),
        Ok(Parsed::App) => match notecraft_ui_egui::run_desktop() {
            Ok(()) => EXIT_OK,
            Err(e) => {
                write_error(stderr, &json!({ "code": "io", "message": e.message(), "details": { "reason": "window_start" } }));
                EXIT_FAILED
            }
        },
        Ok(Parsed::Control(control)) => {
            let mut fail = |message: &str, reason: &str| {
                write_error(stderr, &json!({ "code": "io", "message": message, "details": { "reason": reason, "port": control.port } }));
                EXIT_FAILED
            };
            let Some(token_dir) = notecraft_ui_egui::default_token_dir() else {
                return fail("the control token has no folder: set NOTECRAFT_CONTROL_DIR to an absolute folder", "control_start");
            };
            let options = notecraft_ui_egui::DesktopOptions {
                control: Some(notecraft_ui_egui::ControlConfig { port: control.port, token_dir }),
                write_root: control.write_root.clone(),
            };
            match notecraft_ui_egui::run_desktop_with(options) {
                Ok(()) => EXIT_OK,
                // The channel is bound before the window opens: a port in use never shows a window.
                Err(e) if e.is_control() => fail(e.message(), "control_start"),
                Err(e) => fail(e.message(), "window_start"),
            }
        }
        Ok(Parsed::Mcp(mcp)) => serve_mcp(config, &mcp, stdout, stderr),
        Ok(Parsed::Run(run)) => match execute(config, &run) {
            Outcome::Usage(usage) => usage_exit(stderr, &usage),
            Outcome::Failed(error) => {
                write_error(stderr, &error);
                EXIT_FAILED
            }
            Outcome::Done { result, warnings } => {
                let code = print_text(stdout, stderr, &format!("{}\n", ascii_json(&result)));
                if code == EXIT_OK {
                    for line in warnings {
                        let _ = writeln!(stderr, "notecraft: warning: {line}");
                    }
                    let _ = stderr.flush();
                }
                code
            }
        },
    }
}

/// `mcp`: both roots must be existing folders; then the server runs on the real stdin and the
/// given stdout until stdin closes.
fn serve_mcp(config: Config, mcp: &McpArgs, stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    for root in [&mcp.read_root, &mcp.write_root] {
        if !is_dir(root) {
            return usage_exit(stderr, &Usage(format!("{} is not an existing folder", safe_text(&root.to_string_lossy()))));
        }
    }
    let serve = notecraft_mcp::ServeConfig {
        registry: config.registry,
        lock_wait: config.lock_wait,
        read_root: mcp.read_root.clone(),
        write_root: mcp.write_root.clone(),
        workspace: mcp.workspace.clone(),
    };
    match notecraft_mcp::serve(serve, std::io::stdin().lock(), stdout) {
        Ok(()) => EXIT_OK,
        Err(notecraft_mcp::ServeError::Setup(e)) => {
            let mut error = e.to_json();
            clip_strings(&mut error);
            write_error(stderr, &error);
            EXIT_FAILED
        }
        Err(notecraft_mcp::ServeError::Io(e)) => {
            // A closed output means the client went away: a normal end.
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                return EXIT_OK;
            }
            let error = json!({
                "code": "io",
                "message": format!("the MCP connection failed: {}", safe_text(&e.to_string())),
                "details": { "reason": "stdio" },
            });
            write_error(stderr, &error);
            EXIT_FAILED
        }
    }
}

fn usage_exit(stderr: &mut dyn Write, usage: &Usage) -> u8 {
    let _ = stderr.write_all(args::render_usage(usage).as_bytes());
    let _ = stderr.flush();
    EXIT_USAGE
}

/// Prints `text` on stdout; a stdout failure other than a closed pipe is exit 1 with an error object.
fn print_text(stdout: &mut dyn Write, stderr: &mut dyn Write, text: &str) -> u8 {
    match write_stdout(stdout, text) {
        Ok(()) => EXIT_OK,
        Err(e) => {
            let error = json!({
                "code": "io",
                "message": format!("cannot write the result: {}", safe_text(&e.to_string())),
                "details": { "reason": "stdout" },
            });
            write_error(stderr, &error);
            EXIT_FAILED
        }
    }
}

fn list(config: &Config, as_json: bool, query: Option<&str>, stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let needle = query.map(str::to_lowercase).unwrap_or_default();
    let infos: Vec<_> = config
        .registry
        .list()
        .into_iter()
        .filter(|c| needle.is_empty() || c.id.to_lowercase().contains(&needle) || c.label.to_lowercase().contains(&needle))
        .collect();
    let text = if as_json {
        format!("{}\n", ascii_json(&Value::Array(infos.iter().map(|c| c.to_json()).collect())))
    } else {
        let mut text = String::new();
        for c in &infos {
            let kind = if c.mutates { "changes the workspace" } else { "read-only" };
            text.push_str(&format!("{}\t{}\t{}\n", c.id, safe_text(c.label), kind));
        }
        text
    };
    print_text(stdout, stderr, &text)
}

fn failed(e: &CmdError) -> Outcome {
    let mut error = e.to_json();
    clip_strings(&mut error);
    Outcome::Failed(error)
}

/// Longest string kept in an error object: a hostile path or id cannot make stderr huge.
const MAX_STRING: usize = 1000;

fn clip_strings(value: &mut Value) {
    match value {
        Value::String(s) if s.chars().count() > MAX_STRING => *s = s.chars().take(MAX_STRING).collect(),
        Value::Array(items) => items.iter_mut().for_each(clip_strings),
        Value::Object(map) => map.values_mut().for_each(clip_strings),
        _ => {}
    }
}

/// Two spellings of one workspace: equal text, equal canonical paths, or one is the other's
/// `notecraft/` folder (a project folder and its workspace folder name one workspace,
/// commands.md `workspace.open`).
fn same_folder(a: &str, b: &str) -> bool {
    a == b
        || match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x == y || x == y.join("notecraft") || y == x.join("notecraft"),
            _ => false,
        }
}

fn is_dir(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_dir())
}

fn execute(config: Config, run: &RunArgs) -> Outcome {
    // (b) the params, before anything else is looked at.
    let parsed = match &run.params {
        ParamsSource::None => params::inline(None),
        ParamsSource::Inline(text) => params::inline(Some(text)),
        ParamsSource::File(path) => params::from_file(path),
    };
    let params = match parsed {
        Ok(p) => p,
        Err(message) => return Outcome::Usage(Usage(message)),
    };
    // (c) the command must exist; the engine says how it is unknown.
    let Some(spec) = config.registry.get(&run.id).copied() else {
        return match Session::new(config.registry.clone()).run(&run.id, &params) {
            Err(e) if e.code == ErrorCode::UnknownCommand => Outcome::Usage(Usage(e.message)),
            Err(e) => failed(&e),
            Ok(_) => Outcome::Failed(CmdError::new(ErrorCode::Io, "internal error: the command lookup disagrees").to_json()),
        };
    };
    // (c2) create and open: params.path defaults to --workspace.
    let mut params = params;
    let lifecycle = matches!(spec.run, Handler::Lifecycle(Lifecycle::Create | Lifecycle::Open));
    if lifecycle
        && let Some(map) = params.as_object_mut()
        && !map.contains_key("path")
    {
        map.insert("path".to_string(), Value::String(run.workspace.clone()));
    }
    // (d) valid params.
    if let Err(e) = spec.params.validate(&params) {
        return failed(&e);
    }
    // (d2) when both are given, params.path and --workspace must name one folder.
    if lifecycle
        && let Some(given) = params.get("path").and_then(Value::as_str)
        && !same_folder(given, &run.workspace)
    {
        return Outcome::Usage(Usage(format!(
            "params.path ({}) and --workspace ({}) name different folders",
            safe_text(given),
            safe_text(&run.workspace)
        )));
    }
    // (e) the roots.
    for root in [&run.read_root, &run.write_root].into_iter().flatten() {
        if !is_dir(root) {
            return Outcome::Usage(Usage(format!("{} is not an existing folder", safe_text(&root.to_string_lossy()))));
        }
    }
    let workspace = PathBuf::from(&run.workspace);
    let defaulted = run.read_root.is_none() || run.write_root.is_none();
    if defaulted && let Err(e) = std::fs::metadata(&workspace) {
        use std::io::ErrorKind::{NotADirectory, NotFound};
        if matches!(e.kind(), NotFound | NotADirectory) {
            let error = CmdError::new(ErrorCode::NotFound, format!("{}: no such folder", safe_text(&run.workspace)))
                .with_detail("path", safe_text(&run.workspace));
            return failed(&error);
        }
    }
    let read = run.read_root.as_deref().unwrap_or(&workspace);
    let write = run.write_root.as_deref().unwrap_or(&workspace);
    let roots = match Roots::new(read, write) {
        Ok(r) => r,
        Err(e) => return failed(&e),
    };
    // (f) the session.
    let mut session = Session::new(config.registry.clone());
    session.set_roots(Some(roots));
    session.set_process(Process::Cli);
    session.set_lock_wait(config.lock_wait);
    // (g) the implicit open.
    let mut warnings = Vec::new();
    if !matches!(spec.run, Handler::Lifecycle(Lifecycle::Create | Lifecycle::Open)) {
        match session.run("workspace.open", &json!({ "path": run.workspace })) {
            Ok(opened) => warnings = open_warnings(&opened),
            Err(e) => return failed(&e),
        }
    }
    // (h) the command.
    match session.run(&run.id, &params) {
        Ok(result) => Outcome::Done { result, warnings },
        Err(e) => failed(&e),
    }
}

/// What the open said that the user should know, one line each (ADR 0009 #6).
fn open_warnings(opened: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(reason) = opened.get("readOnlyReason").and_then(Value::as_str) {
        lines.push(format!("the workspace is open read-only ({})", safe_text(reason)));
    }
    if let Some(recovery) = opened.get("recovery") {
        let count = |key: &str| match recovery.get(key) {
            Some(Value::Array(a)) => a.len() as u64,
            Some(v) => v.as_u64().unwrap_or(0),
            None => 0,
        };
        lines.push(format!(
            "an interrupted change was found: {} replayed, {} rolled back, {} not applied",
            count("replayed"),
            count("rolledBack"),
            count("failed")
        ));
    }
    if opened.get("staleLock").and_then(Value::as_bool) == Some(true) {
        lines.push("a lock left by a stopped process was cleared".to_string());
    }
    if let Some(notice) = opened.get("notice").and_then(Value::as_str) {
        lines.push(format!("notice: {}", safe_text(notice)));
    }
    lines
}
