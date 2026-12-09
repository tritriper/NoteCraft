//! Fixtures: scratch folders, the built binary and the library entry point, the test-only
//! commands, a tree snapshot, and the child process that re-runs this test binary.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use notecraft_cli::Config;
use notecraft_engine::{CmdResult, CommandSpec, Ctx, Field, Handler, Kind, ParamsSchema, Registry, Session};
use serde_json::{Map, Value, json};

/// The upper guard for anything that must finish: never a timing assertion.
pub const LONG: Duration = Duration::from_secs(60);

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A fresh folder under the temp dir, removed on drop.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> Scratch {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("notecraft-cli-it-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
    /// Makes and returns the folder `name` below the scratch folder.
    pub fn dir(&self, name: &str) -> PathBuf {
        let p = self.0.join(name);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap()
}

pub fn path_str(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Params text for `--params`, always through serde_json (Windows backslashes stay valid).
pub fn params_text(v: &Value) -> String {
    serde_json::to_string(v).unwrap()
}

pub fn os(items: &[&dyn AsRef<OsStr>]) -> Vec<OsString> {
    items.iter().map(|i| (**i).as_ref().to_os_string()).collect()
}

/// `run <id> --params <json> --workspace <ws>`.
pub fn run_args(id: &str, params: &Value, ws: &Path) -> Vec<OsString> {
    os(&[&"run", &id, &"--params", &params_text(params), &"--workspace", &ws])
}

// ---- results ----

pub struct Out {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Out {
    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    /// Exit 0 contract: stdout is exactly one compact ASCII JSON value and one newline.
    pub fn json(&self) -> Value {
        assert_eq!(self.code, 0, "stderr: {}", self.stderr_text());
        assert!(self.stdout.is_ascii(), "stdout is not ASCII");
        let body = self.stdout.strip_suffix(b"\n").expect("stdout ends with a newline");
        assert!(!body.contains(&b'\n') && !body.contains(&b'\r'), "stdout is more than one line");
        serde_json::from_slice(body).expect("stdout is one JSON value")
    }

    /// Exit 1 contract: stdout empty, stderr exactly one line holding the error object.
    pub fn error(&self) -> Value {
        assert_eq!(self.code, 1, "stderr: {}", self.stderr_text());
        assert!(self.stdout.is_empty(), "stdout must stay empty on failure");
        assert!(self.stderr.is_ascii(), "the error object is ASCII");
        let body = self.stderr.strip_suffix(b"\n").expect("stderr ends with a newline");
        assert!(!body.contains(&b'\n') && !body.contains(&b'\r'), "stderr is more than one line: {}", self.stderr_text());
        let v: Value = serde_json::from_slice(body).expect("stderr is one JSON value");
        assert!(v["code"].is_string() && v["message"].is_string() && v["details"].is_object(), "{v}");
        v
    }

    pub fn error_code(&self) -> String {
        self.error()["code"].as_str().unwrap().to_string()
    }
}

fn read_all(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = r.read_to_end(&mut buf);
        buf
    })
}

/// Runs the built `notecraft` binary; killed and failed after `LONG`.
pub fn bin_in(args: &[OsString], cwd: Option<&Path>) -> Out {
    bin_full(args, cwd, &[])
}

/// [`bin_in`] with extra environment variables.
pub fn bin_full(args: &[OsString], cwd: Option<&Path>, env: &[(&str, &Path)]) -> Out {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_notecraft"));
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (key, value) in env {
        cmd.env(key, value);
    }
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let mut child = cmd.spawn().unwrap();
    let out = read_all(child.stdout.take().unwrap());
    let err = read_all(child.stderr.take().unwrap());
    let deadline = Instant::now() + LONG;
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("notecraft {args:?} did not finish");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    // `None` is a signal on unix: a crash, which no test accepts.
    let code = status.code().expect("the binary ended by a signal");
    Out { code, stdout: out.join().unwrap(), stderr: err.join().unwrap() }
}

pub fn bin(args: &[OsString]) -> Out {
    bin_in(args, None)
}

/// Runs the library entry point in this process, with the given config.
pub fn lib_with(config: Config, args: &[OsString]) -> Out {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = notecraft_cli::run(config, args, &mut stdout, &mut stderr);
    Out { code: i32::from(code), stdout, stderr }
}

pub fn lib(args: &[OsString]) -> Out {
    lib_with(Config::builtin(), args)
}

pub fn fixtures_config(lock_wait: Duration) -> Config {
    Config { registry: fixtures(), lock_wait }
}

// ---- test-only commands (never reach the shipped binary) ----

fn enabled(_: &Session) -> Option<&'static str> {
    None
}

static WRITE_FIELDS: [Field; 2] = [
    Field { name: "path", kind: Kind::String { max_len: 256 }, required: true, description: "workspace path" },
    Field { name: "text", kind: Kind::String { max_len: 4096 }, required: true, description: "content" },
];
static APPEND_FIELDS: [Field; 2] = [
    Field { name: "path", kind: Kind::String { max_len: 256 }, required: true, description: "workspace path" },
    Field { name: "line", kind: Kind::String { max_len: 256 }, required: true, description: "line to append" },
];
static HOLD_FIELDS: [Field; 3] = [
    Field { name: "ready", kind: Kind::String { max_len: 4096 }, required: true, description: "marker file made inside the handler" },
    Field { name: "ms", kind: Kind::Integer { min: 0, max: 600_000 }, required: true, description: "how long to hold" },
    Field { name: "line", kind: Kind::String { max_len: 256 }, required: true, description: "line appended to pages/log.md at the end" },
];

fn text(p: &Map<String, Value>, key: &str) -> String {
    p.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

pub fn write_result(path: &str, text: &str) -> Value {
    json!({ "path": path, "bytes": text.len() })
}

fn write_handler(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let (path, body) = (text(p, "path"), text(p, "text"));
    ctx.write(&path, body.as_bytes());
    Ok(write_result(&path, &body))
}

fn append(ctx: &mut Ctx<'_>, path: &str, line: &str) -> CmdResult {
    let mut bytes = ctx.read(path)?.unwrap_or_default();
    bytes.extend_from_slice(line.as_bytes());
    bytes.push(b'\n');
    ctx.write(path, &bytes);
    Ok(json!({}))
}

fn append_handler(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    append(ctx, &text(p, "path"), &text(p, "line"))
}

/// Makes `ready`, holds the lock for `ms`, then appends its line (a read-change-write that loses
/// an update when the writers are not serialised).
fn hold_handler(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    std::fs::write(text(p, "ready"), "ready").unwrap();
    std::thread::sleep(Duration::from_millis(p.get("ms").and_then(Value::as_u64).unwrap_or(0)));
    append(ctx, "pages/log.md", &text(p, "line"))
}

/// The actor of the call, as the handler sees it.
fn whoami(ctx: &mut Ctx<'_>, _p: &Map<String, Value>) -> CmdResult {
    Ok(ctx.actor().to_json())
}

fn fixture(id: &'static str, fields: &'static [Field], run: Handler) -> CommandSpec {
    CommandSpec { id, label: "Test fixture", location: "Test › Fixture", shortcut: None, params: ParamsSchema(fields), mutates: true, enabled, run }
}

/// The builtin registry plus `test.write`, `test.appendLine`, `test.hold` and `test.whoami`.
pub fn fixtures() -> Registry {
    let mut r = Registry::builtin();
    r.register(fixture("test.write", &WRITE_FIELDS, Handler::Apply(write_handler))).unwrap();
    r.register(fixture("test.appendLine", &APPEND_FIELDS, Handler::Apply(append_handler))).unwrap();
    r.register(fixture("test.hold", &HOLD_FIELDS, Handler::Apply(hold_handler))).unwrap();
    r.register(CommandSpec { mutates: false, ..fixture("test.whoami", &[], Handler::Apply(whoami)) }).unwrap();
    r
}

// ---- workspaces ----

/// A project folder `name` below the scratch folder with a workspace in it (made by the engine).
pub fn workspace(s: &Scratch, name: &str) -> PathBuf {
    let p = s.dir(name);
    Session::new(Registry::builtin()).run("workspace.create", &json!({ "path": path_str(&p) }), &notecraft_engine::Actor::app()).unwrap();
    p
}

pub const DEAD: &str = "{\"process\": \"cli\", \"pid\": 4242, \"host\": null, \"since\": \"2026-11-27T10:00:00Z\"}\n";

/// A workspace that a killed writer left behind: an empty lock file and a holder record. An open
/// that happens clears the record, so "still there" proves nothing opened the workspace.
pub fn stale_workspace(s: &Scratch, name: &str) -> PathBuf {
    let p = workspace(s, name);
    let local = p.join("notecraft/.local");
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("lock"), "").unwrap();
    std::fs::write(local.join("lock.json"), DEAD).unwrap();
    p
}

pub fn record_left(project: &Path) -> bool {
    std::fs::symlink_metadata(project.join("notecraft/.local/lock.json")).is_ok()
}

pub const FIXTURE_ID: &str = "01KB0A1B2C3D4E5F6G7H8J9KMN";

/// A hand-written manifest with a fixed id and name.
pub fn valid_manifest(format_tag: &str) -> String {
    format!("{{\n  \"format\": \"{format_tag}\",\n  \"id\": \"{FIXTURE_ID}\",\n  \"name\": \"Fixture\"\n}}\n")
}

pub fn put_manifest(project: &Path, bytes: &[u8]) {
    let dir = project.join("notecraft");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("workspace.json"), bytes).unwrap();
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Dir,
    File { bytes: Vec<u8>, mtime: std::time::SystemTime },
    Link(PathBuf),
}

/// `.local/lock` is recorded as present with no bytes: its content means nothing, and Windows
/// refuses to read a file another handle has locked (OS error 33).
fn is_lock_file(rel: &str) -> bool {
    rel == ".local/lock" || rel.ends_with("/.local/lock")
}

/// Every entry below `dir`, without following symlinks. Equal trees mean byte-identical files
/// with the same modification times.
pub fn tree(dir: &Path) -> BTreeMap<String, Entry> {
    fn walk(root: &Path, cur: &Path, out: &mut BTreeMap<String, Entry>) {
        for e in std::fs::read_dir(cur).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            let meta = std::fs::symlink_metadata(&p).unwrap();
            if meta.file_type().is_symlink() {
                out.insert(rel, Entry::Link(std::fs::read_link(&p).unwrap()));
            } else if meta.is_dir() {
                out.insert(rel, Entry::Dir);
                walk(root, &p, out);
            } else {
                let bytes = if is_lock_file(&rel) { Vec::new() } else { std::fs::read(&p).unwrap() };
                out.insert(rel, Entry::File { bytes, mtime: meta.modified().unwrap() });
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// `tree` without the holder record, which a live holder rewrites.
pub fn tree_without_record(dir: &Path) -> BTreeMap<String, Entry> {
    let mut t = tree(dir);
    t.retain(|k, _| !k.ends_with(".local/lock.json"));
    t
}

// ---- the child process ----

const ARGS_ENV: &str = "NOTECRAFT_IT_CLI_ARGS";
const WAIT_ENV: &str = "NOTECRAFT_IT_CLI_WAIT_MS";
const OUT_ENV: &str = "NOTECRAFT_IT_CLI_OUT";
const ERR_ENV: &str = "NOTECRAFT_IT_CLI_ERR";

/// Not a test on its own: a parent runs this binary again with the environment set, and this
/// function then runs each listed invocation through `notecraft_cli::run` with the fixture
/// registry (the same code as the binary, plus the test commands) and exits with the highest
/// exit code. Streams go to files because libtest prints on stdout.
#[test]
fn child_process_entry() {
    let Some(args) = std::env::var_os(ARGS_ENV) else { return };
    let runs: Vec<Vec<String>> = serde_json::from_str(args.to_str().unwrap()).unwrap();
    let wait: u64 = std::env::var(WAIT_ENV).unwrap().parse().unwrap();
    let (mut out, mut err, mut worst) = (Vec::new(), Vec::new(), 0u8);
    for run in &runs {
        let argv: Vec<OsString> = run.iter().map(OsString::from).collect();
        let config = fixtures_config(Duration::from_millis(wait));
        worst = worst.max(notecraft_cli::run(config, &argv, &mut out, &mut err));
    }
    std::fs::write(std::env::var(OUT_ENV).unwrap(), out).unwrap();
    std::fs::write(std::env::var(ERR_ENV).unwrap(), err).unwrap();
    std::process::exit(i32::from(worst));
}

/// Kills and reaps the child on drop, so a failed assertion leaves no orphan holding a lock.
pub struct ChildGuard {
    child: Child,
    err: PathBuf,
}

impl ChildGuard {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn running(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    /// Waits for the exit (at most `LONG`) and returns the code.
    pub fn wait(&mut self) -> i32 {
        let deadline = Instant::now() + LONG;
        loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                return s.code().expect("the child ended by a signal");
            }
            assert!(Instant::now() < deadline, "the child did not finish");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn stderr_text(&self) -> String {
        std::fs::read_to_string(&self.err).unwrap_or_default()
    }

    /// Waits for a marker file; fails when the child dies first or after `LONG`.
    pub fn wait_for(&mut self, marker: &Path) {
        let deadline = Instant::now() + LONG;
        while !marker.exists() {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(marker.exists(), "the child exited ({status}) before creating the marker: {}", self.stderr_text());
            }
            assert!(Instant::now() < deadline, "timed out waiting for {}", marker.display());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

/// One `run <id> --params <json> --workspace <ws>` invocation, as strings for a child.
pub fn invoke(id: &str, params: &Value, ws: &Path) -> Vec<String> {
    ["run", id, "--params", &params_text(params), "--workspace", path_str(ws)].iter().map(|s| s.to_string()).collect()
}

/// Re-runs this test binary as a child that performs `runs` in order, each with `lock_wait`.
pub fn spawn_child(s: &Scratch, tag: &str, runs: &[Vec<String>], lock_wait: Duration) -> ChildGuard {
    spawn_child_env(s, tag, runs, lock_wait, &[])
}

/// [`spawn_child`] with extra environment variables for the child.
pub fn spawn_child_env(s: &Scratch, tag: &str, runs: &[Vec<String>], lock_wait: Duration, env: &[(&str, &str)]) -> ChildGuard {
    let out = s.path().join(format!("{tag}.out"));
    let err = s.path().join(format!("{tag}.err"));
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "support::child_process_entry", "--nocapture", "--test-threads=1"])
        .env(ARGS_ENV, serde_json::to_string(runs).unwrap())
        .env(WAIT_ENV, lock_wait.as_millis().to_string())
        .env(OUT_ENV, &out)
        .env(ERR_ENV, &err)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    ChildGuard { child, err }
}

/// The stdout a child of [`spawn_child`] with this `tag` wrote, once it has exited.
pub fn child_stdout(s: &Scratch, tag: &str) -> String {
    std::fs::read_to_string(s.path().join(format!("{tag}.out"))).unwrap_or_default()
}
