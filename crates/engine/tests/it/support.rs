//! Fixtures: a temp dir, a `Files` over it, a failing variant and the test commands.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use notecraft_engine::{
    CmdError, CmdResult, CommandSpec, Ctx, DirEntry, EntryKind, ErrorCode, Field, FileError, Files, Handler, Kind, ParamsSchema, Registry, Session,
};
use serde_json::{Map, Value, json};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("notecraft-engine-it-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
    pub fn put(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }
    pub fn get(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.0.join(rel)).ok()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Sorted map of workspace-relative path to bytes.
pub fn snapshot(dir: &TempDir) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, cur: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(cur).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(root, &p, out);
            } else {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                let bytes = if is_lock_file(&rel) { Vec::new() } else { std::fs::read(&p).unwrap() };
                out.insert(rel, bytes);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir.path(), dir.path(), &mut out);
    out
}

pub struct DirFiles(pub PathBuf);

fn file_error(path: &str, e: &std::io::Error) -> FileError {
    FileError { path: path.to_string(), message: e.to_string() }
}

impl Files for DirFiles {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        match std::fs::read(self.0.join(path)) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(file_error(path, &e)),
        }
    }
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), FileError> {
        let p = self.0.join(path);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| file_error(path, &e))?;
        }
        std::fs::write(p, bytes).map_err(|e| file_error(path, &e))
    }
    fn remove(&mut self, path: &str) -> Result<(), FileError> {
        match std::fs::remove_file(self.0.join(path)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(file_error(path, &e)),
        }
    }
    fn list(&self, folder: &str) -> Result<Vec<DirEntry>, FileError> {
        let rd = match std::fs::read_dir(self.0.join(folder)) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(file_error(folder, &e)),
        };
        let mut out = Vec::new();
        for e in rd {
            let e = e.map_err(|e| file_error(folder, &e))?;
            let Ok(name) = e.file_name().into_string() else { continue };
            let t = e.file_type().map_err(|e| file_error(folder, &e))?;
            let kind = if t.is_file() {
                EntryKind::File
            } else if t.is_dir() {
                EntryKind::Dir
            } else {
                EntryKind::Other
            };
            out.push(DirEntry { name, kind });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }
}

/// Fails the `fail_write`-th call to `write` (1-based), counting every call.
pub struct FailingFiles {
    inner: DirFiles,
    fail_write: usize,
    writes: usize,
}

impl FailingFiles {
    pub fn new(dir: &Path, fail_write: usize) -> FailingFiles {
        FailingFiles { inner: DirFiles(dir.to_path_buf()), fail_write, writes: 0 }
    }
}

impl Files for FailingFiles {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        self.inner.read(path)
    }
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), FileError> {
        self.writes += 1;
        if self.writes == self.fail_write {
            return Err(FileError { path: path.to_string(), message: "simulated I/O error".into() });
        }
        self.inner.write(path, bytes)
    }
    fn remove(&mut self, path: &str) -> Result<(), FileError> {
        self.inner.remove(path)
    }
}

/// Panics in `read` once `armed`, and in the `panic_write`-th call to `write` (1-based).
pub struct PanickyFiles {
    inner: DirFiles,
    armed: Arc<AtomicBool>,
    panic_write: usize,
    writes: usize,
}

impl Files for PanickyFiles {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        if self.armed.load(Ordering::SeqCst) {
            panic!("deliberate panic in Files::read");
        }
        self.inner.read(path)
    }
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), FileError> {
        self.writes += 1;
        if self.writes == self.panic_write {
            panic!("deliberate panic in Files::write");
        }
        self.inner.write(path, bytes)
    }
    fn remove(&mut self, path: &str) -> Result<(), FileError> {
        self.inner.remove(path)
    }
}

/// A session over `PanickyFiles`; set the returned flag to make every `read` panic.
pub fn panicky_session(dir: &TempDir, panic_write: usize) -> (Session, Arc<AtomicBool>) {
    let armed = Arc::new(AtomicBool::new(false));
    let files = PanickyFiles { inner: DirFiles(dir.path().to_path_buf()), armed: Arc::clone(&armed), panic_write, writes: 0 };
    (Session::with_files(registry(), Box::new(files)), armed)
}

fn panicking_enabled(_: &Session) -> Option<&'static str> {
    panic!("deliberate panic in an enabled function");
}

/// A command whose `enabled` panics.
pub fn enabled_panics_spec(id: &'static str) -> CommandSpec {
    CommandSpec { enabled: panicking_enabled, ..spec(id) }
}

// ---- test commands ----

fn never_disabled(_: &Session) -> Option<&'static str> {
    None
}

static FILE_ITEM_FIELDS: [Field; 3] = [
    Field { name: "path", kind: Kind::String { max_len: 256 }, required: true, description: "workspace path" },
    Field { name: "content", kind: Kind::String { max_len: 65536 }, required: false, description: "new content" },
    Field { name: "remove", kind: Kind::Bool, required: false, description: "remove the file" },
];

static WRITE_FILES_FIELDS: [Field; 2] = [
    Field {
        name: "files",
        kind: Kind::Array { items: &Kind::Object(&FILE_ITEM_FIELDS), max_items: 16 },
        required: true,
        description: "files to write",
    },
    Field { name: "failAfterStaging", kind: Kind::Bool, required: false, description: "fail after staging" },
];

static READ_FILE_FIELDS: [Field; 1] = [Field { name: "path", kind: Kind::String { max_len: 256 }, required: true, description: "path" }];

fn write_files(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let files = p.get("files").and_then(Value::as_array).cloned().unwrap_or_default();
    for f in &files {
        let path = f["path"].as_str().unwrap();
        if f.get("remove").and_then(Value::as_bool) == Some(true) {
            ctx.remove(path);
        } else {
            let content = f.get("content").and_then(Value::as_str).unwrap_or("");
            ctx.write(path, content.as_bytes());
        }
    }
    if p.get("failAfterStaging").and_then(Value::as_bool) == Some(true) {
        return Err(CmdError::new(ErrorCode::Corrupt, "failed after staging"));
    }
    Ok(json!({ "written": files.len() }))
}

fn read_file(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let path = p.get("path").and_then(Value::as_str).unwrap_or("");
    let bytes = ctx.read(path)?;
    Ok(json!({ "content": bytes.map(|b| String::from_utf8_lossy(&b).into_owned()) }))
}

/// The actor of the call, as the handler sees it.
fn whoami(ctx: &mut Ctx<'_>, _p: &Map<String, Value>) -> CmdResult {
    Ok(ctx.actor().to_json())
}

fn panics(ctx: &mut Ctx<'_>, _p: &Map<String, Value>) -> CmdResult {
    ctx.write("panicked.md", b"half");
    panic!("deliberate panic in a test command");
}

// ---- US-L0-11: commands that hold the lock or do a read-change-write ----

static HOLD_FIELDS: [Field; 4] = [
    Field { name: "ready", kind: Kind::String { max_len: 4096 }, required: true, description: "marker file created once the handler runs" },
    Field { name: "go", kind: Kind::String { max_len: 4096 }, required: true, description: "marker file to wait for" },
    Field { name: "path", kind: Kind::String { max_len: 256 }, required: true, description: "workspace path to write" },
    Field { name: "text", kind: Kind::String { max_len: 4096 }, required: true, description: "content to write" },
];

static APPEND_LINE_FIELDS: [Field; 2] = [
    Field { name: "path", kind: Kind::String { max_len: 256 }, required: true, description: "path" },
    Field { name: "line", kind: Kind::String { max_len: 256 }, required: true, description: "line to append" },
];

/// Creates `ready` (a path outside the workspace), polls for `go` (at most 60 s), then stages
/// `path = text`. The lock is held for as long as this handler runs.
fn hold_handler(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let get = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    std::fs::write(get("ready"), "ready").unwrap();
    let go = get("go");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !Path::new(&go).exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    ctx.write(&get("path"), get("text").as_bytes());
    Ok(json!({}))
}

/// Reads the file, appends `line` and a newline, stages it: a read-change-write that loses
/// updates when two writers are not serialised. (Not `test.append`, which `crash.rs` owns.)
fn append_line(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let path = p.get("path").and_then(Value::as_str).unwrap_or("");
    let line = p.get("line").and_then(Value::as_str).unwrap_or("");
    let mut bytes = ctx.read(path)?.unwrap_or_default();
    bytes.extend_from_slice(line.as_bytes());
    bytes.push(b'\n');
    ctx.write(path, &bytes);
    Ok(json!({}))
}

pub fn spec(id: &'static str) -> CommandSpec {
    CommandSpec {
        id,
        label: "Test",
        location: "Test › Test",
        shortcut: None,
        params: ParamsSchema::NONE,
        mutates: false,
        enabled: never_disabled,
        run: Handler::Apply(read_file),
    }
}

pub fn registry() -> Registry {
    let mut r = Registry::builtin();
    r.register(CommandSpec {
        id: "test.writeFiles",
        label: "Write files",
        location: "Test › Write files",
        shortcut: None,
        params: ParamsSchema(&WRITE_FILES_FIELDS),
        mutates: true,
        enabled: never_disabled,
        run: Handler::Apply(write_files),
    })
    .unwrap();
    r.register(CommandSpec {
        id: "test.readFile",
        label: "Read file",
        location: "Test › Read file",
        shortcut: None,
        params: ParamsSchema(&READ_FILE_FIELDS),
        mutates: false,
        enabled: never_disabled,
        run: Handler::Apply(read_file),
    })
    .unwrap();
    r.register(CommandSpec {
        id: "test.hold",
        label: "Hold",
        location: "Test › Hold",
        shortcut: None,
        params: ParamsSchema(&HOLD_FIELDS),
        mutates: true,
        enabled: never_disabled,
        run: Handler::Apply(hold_handler),
    })
    .unwrap();
    r.register(CommandSpec {
        id: "test.appendLine",
        label: "Append line",
        location: "Test › Append line",
        shortcut: None,
        params: ParamsSchema(&APPEND_LINE_FIELDS),
        mutates: true,
        enabled: never_disabled,
        run: Handler::Apply(append_line),
    })
    .unwrap();
    r.register(CommandSpec {
        id: "test.whoami",
        label: "Who am I",
        location: "Test › Who am I",
        shortcut: None,
        params: ParamsSchema::NONE,
        mutates: false,
        enabled: never_disabled,
        run: Handler::Apply(whoami),
    })
    .unwrap();
    r.register(CommandSpec {
        id: "test.panics",
        label: "Panics",
        location: "Test › Panics",
        shortcut: None,
        params: ParamsSchema::NONE,
        mutates: true,
        enabled: never_disabled,
        run: Handler::Apply(panics),
    })
    .unwrap();
    r
}

pub fn session(dir: &TempDir) -> Session {
    Session::with_files(registry(), Box::new(DirFiles(dir.path().to_path_buf())))
}

pub fn failing_session(dir: &TempDir, fail_write: usize) -> Session {
    Session::with_files(registry(), Box::new(FailingFiles::new(dir.path(), fail_write)))
}

/// Params for `test.writeFiles` from (path, content) pairs.
pub fn writes(files: &[(&str, &str)]) -> Value {
    let items: Vec<Value> = files.iter().map(|(p, c)| json!({"path": p, "content": c})).collect();
    json!({ "files": items })
}

/// Runs `test.writeFiles` and expects success.
pub fn write_ok(s: &mut Session, files: &[(&str, &str)]) {
    s.run("test.writeFiles", &writes(files), &notecraft_engine::Actor::app()).unwrap();
}

pub fn code(e: &CmdError) -> &'static str {
    e.code.as_str()
}

pub fn detail<'a>(e: &'a CmdError, key: &str) -> Option<&'a str> {
    e.details.get(key).and_then(Value::as_str)
}

pub fn read_via_command(s: &mut Session, path: &str) -> Value {
    s.run("test.readFile", &json!({ "path": path }), &notecraft_engine::Actor::app()).unwrap()["content"].clone()
}

// ---- US-L0-03: workspace fixtures ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Dir,
    File { bytes: Vec<u8>, mtime: std::time::SystemTime },
    Link(PathBuf),
}

/// Every entry below `dir`, recursively, without following symlinks. Equal trees mean
/// byte-identical files with the same modification times.
/// `.local/lock` is recorded as present with no bytes: its content means nothing, and Windows
/// refuses to read a file another handle has locked (OS error 33).
fn is_lock_file(rel: &str) -> bool {
    rel == ".local/lock" || rel.ends_with("/.local/lock")
}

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

/// Makes `notecraft/` in the project and writes `workspace.json` with exactly these bytes.
pub fn put_manifest(project: &Path, bytes: &[u8]) {
    let dir = project.join("notecraft");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("workspace.json"), bytes).unwrap();
}

pub const FIXTURE_ID: &str = "01KB0A1B2C3D4E5F6G7H8J9KMN";

/// A hand-written manifest with a fixed id and name and an unknown key `"x-extra": 1`.
pub fn valid_manifest(format_tag: &str) -> String {
    format!("{{\n  \"format\": \"{format_tag}\",\n  \"id\": \"{FIXTURE_ID}\",\n  \"name\": \"Fixture\",\n  \"x-extra\": 1\n}}\n")
}

/// A session with the test commands and no files until a workspace is opened.
pub fn bare_session() -> Session {
    Session::new(registry())
}

pub fn path_param(p: &Path) -> Value {
    json!({ "path": p.to_str().unwrap() })
}
