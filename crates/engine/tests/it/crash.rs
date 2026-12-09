//! US-L0-10 fixtures: a crashing port, a flaky port, a workspace with a move to run, and hashes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use notecraft_engine::{CmdResult, CommandSpec, Ctx, DirEntry, Field, FileError, Files, Handler, Kind, ParamsSchema, Session};
use notecraft_store::{JOURNAL_DIR, digest};
use serde_json::{Map, Value, json};

use crate::support::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Read,
    Write,
    Remove,
    /// A new temporary beside the target; the logged path is the target's.
    Stage,
    /// A temporary renamed over its target; the logged path is the target's.
    Rename,
}

pub type OpLog = Arc<Mutex<Vec<(Op, String)>>>;

fn record(log: &OpLog, op: Op, path: &str) {
    log.lock().unwrap().push((op, path.to_string()));
}

/// Whether `path` is a journal file of the intent journal (`.local/journal/<txid>.json`).
pub fn is_journal(path: &str) -> bool {
    path.starts_with(&format!("{JOURNAL_DIR}/")) && path.ends_with(".json")
}

/// Writes, removes, stages and renames of a log, in order.
pub fn mutating(log: &[(Op, String)]) -> Vec<(Op, String)> {
    log.iter().filter(|(op, _)| *op != Op::Read).cloned().collect()
}

/// The 1-based position of the `nth` (0-based) mutating op `op` on a journal file.
pub fn journal_position(log: &[(Op, String)], op: Op, nth: usize) -> Option<usize> {
    mutating(log).iter().enumerate().filter(|(_, (o, p))| *o == op && is_journal(p)).nth(nth).map(|(i, _)| i + 1)
}

/// Shared handle on a `CrashFiles`: the counters, the crash point and the op log.
#[derive(Clone)]
pub struct Ctl {
    pub done: Arc<AtomicUsize>,
    pub limit: Arc<AtomicUsize>,
    /// Mutating attempts so far, failed ones included.
    pub attempts: Arc<AtomicUsize>,
    /// The mutating attempt (1-based) that fails once without crashing the disk; 0: none.
    pub fail_at: Arc<AtomicUsize>,
    pub log: OpLog,
}

impl Ctl {
    pub fn new(limit: usize) -> Ctl {
        Ctl {
            done: Arc::new(AtomicUsize::new(0)),
            limit: Arc::new(AtomicUsize::new(limit)),
            attempts: Arc::new(AtomicUsize::new(0)),
            fail_at: Arc::new(AtomicUsize::new(0)),
            log: Arc::new(Mutex::new(Vec::new())),
        }
    }
    pub fn ops(&self) -> Vec<(Op, String)> {
        self.log.lock().unwrap().clone()
    }
    /// Crash after `k` more mutating ops have succeeded.
    pub fn crash_after_more(&self, k: usize) {
        self.limit.store(self.done.load(Ordering::SeqCst).saturating_add(k), Ordering::SeqCst);
    }
    /// The disk works again (a crash that was only a stall).
    pub fn heal(&self) {
        self.limit.store(usize::MAX, Ordering::SeqCst);
    }
    fn crashed(&self) -> bool {
        self.done.load(Ordering::SeqCst) >= self.limit.load(Ordering::SeqCst)
    }
    /// The gate of every mutating call: a crashed disk and the one failing attempt refuse.
    fn gate(&self, path: &str) -> Result<(), FileError> {
        let n = self.attempts.fetch_add(1, Ordering::SeqCst) + 1;
        if self.crashed() {
            return Err(crash_error(path));
        }
        if self.fail_at.load(Ordering::SeqCst) == n {
            return Err(FileError { path: path.to_string(), message: "simulated I/O error".into() });
        }
        Ok(())
    }
}

fn crash_error(path: &str) -> FileError {
    FileError { path: path.to_string(), message: "simulated crash".into() }
}

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

/// `<folder>/.<name>.<pid>-<n>.craft_tmp`: the name craft-atomic gives a temporary, beside the target.
fn temp_beside(path: &str) -> String {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let (folder, name) = path.rsplit_once('/').map_or(("", path), |(f, n)| (f, n));
    let temp = format!(".{name}.{}-{n}.craft_tmp", std::process::id());
    if folder.is_empty() { temp } else { format!("{folder}/{temp}") }
}

fn fs_error(path: &str, e: &std::io::Error) -> FileError {
    FileError { path: path.to_string(), message: e.to_string() }
}

/// The regular files named like journals in `.local/journal/` of `root`, in name order.
fn list_journals(root: &Path) -> Result<Vec<String>, FileError> {
    let Ok(entries) = std::fs::read_dir(root.join(JOURNAL_DIR)) else { return Ok(Vec::new()) };
    let mut out: Vec<String> = entries
        .map(|e| e.unwrap())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| format!("{JOURNAL_DIR}/{}", e.file_name().to_string_lossy()))
        .filter(|p| p.ends_with(".json"))
        .collect();
    out.sort();
    Ok(out)
}

fn rename_on_disk(root: &Path, from: &str, to: &str) -> Result<(), FileError> {
    let target = root.join(to);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| fs_error(to, &e))?;
    }
    std::fs::rename(root.join(from), target).map_err(|e| fs_error(to, &e))
}

/// A journaled `DirFiles` that models a kill: once `limit` mutating ops have succeeded, every
/// later call fails, reads included, and nothing more reaches the disk. One attempt can also be
/// made to fail on its own (`Ctl::fail_at`).
pub struct CrashFiles {
    inner: DirFiles,
    ctl: Ctl,
}

impl CrashFiles {
    fn mutate(&mut self, op: Op, path: &str, run: impl FnOnce(&mut DirFiles) -> Result<(), FileError>) -> Result<(), FileError> {
        record(&self.ctl.log, op, path);
        self.ctl.gate(path)?;
        run(&mut self.inner)?;
        self.ctl.done.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

impl Files for CrashFiles {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        record(&self.ctl.log, Op::Read, path);
        if self.ctl.crashed() {
            return Err(crash_error(path));
        }
        self.inner.read(path)
    }
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), FileError> {
        self.mutate(Op::Write, path, |f| f.write(path, bytes))
    }
    fn remove(&mut self, path: &str) -> Result<(), FileError> {
        self.mutate(Op::Remove, path, |f| f.remove(path))
    }
    fn stage(&mut self, path: &str, bytes: &[u8]) -> Result<String, FileError> {
        let temp = temp_beside(path);
        self.mutate(Op::Stage, path, |f| f.write(&temp, bytes))?;
        Ok(temp)
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), FileError> {
        let root = self.inner.0.clone();
        self.mutate(Op::Rename, to, |_| rename_on_disk(&root, from, to))
    }
    fn list(&self, folder: &str) -> Result<Vec<DirEntry>, FileError> {
        if self.ctl.crashed() {
            return Err(crash_error(folder));
        }
        self.inner.list(folder)
    }
    fn journals(&self) -> Result<Vec<String>, FileError> {
        if self.ctl.crashed() {
            return Err(crash_error(JOURNAL_DIR));
        }
        list_journals(&self.inner.0)
    }
    fn journaled(&self) -> bool {
        true
    }
}

/// A `DirFiles` where the listed mutating ops (1-based, counting every attempt) fail with a
/// transient error and everything else works, so a compensation can run.
pub struct FlakyFiles {
    inner: DirFiles,
    fail: Vec<usize>,
    attempts: usize,
    journaled: bool,
    log: OpLog,
}

impl FlakyFiles {
    fn gate(&mut self, op: Op, path: &str) -> Result<(), FileError> {
        record(&self.log, op, path);
        self.attempts += 1;
        if self.fail.contains(&self.attempts) {
            return Err(FileError { path: path.to_string(), message: "simulated I/O error".into() });
        }
        Ok(())
    }
}

impl Files for FlakyFiles {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        record(&self.log, Op::Read, path);
        self.inner.read(path)
    }
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), FileError> {
        self.gate(Op::Write, path)?;
        self.inner.write(path, bytes)
    }
    fn remove(&mut self, path: &str) -> Result<(), FileError> {
        self.gate(Op::Remove, path)?;
        self.inner.remove(path)
    }
    fn stage(&mut self, path: &str, bytes: &[u8]) -> Result<String, FileError> {
        self.gate(Op::Stage, path)?;
        let temp = temp_beside(path);
        self.inner.write(&temp, bytes)?;
        Ok(temp)
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), FileError> {
        self.gate(Op::Rename, to)?;
        rename_on_disk(&self.inner.0, from, to)
    }
    fn journals(&self) -> Result<Vec<String>, FileError> {
        list_journals(&self.inner.0)
    }
    fn journaled(&self) -> bool {
        self.journaled
    }
}

// ---- fixtures over a real workspace folder ----

/// A project folder in a temp dir with a workspace in `notecraft/` (canonical path).
pub struct Fixture {
    pub dir: TempDir,
    pub project: PathBuf,
    pub ws: PathBuf,
}

pub fn page_body(i: usize) -> String {
    format!("# Page {i}\n\nBody of page {i}.\n")
}

pub fn link_body(i: usize, moved: bool) -> String {
    let folder = if moved { "new" } else { "old" };
    format!("# Links {i}\n\nSee [p0]({folder}/p0.md) and [p1]({folder}/p1.md).\n")
}

/// A workspace with `pages/old/p0..p4.md` and the linking pages `pages/l0.md`, `pages/l1.md`.
/// The pages are written straight to disk so the fixture does not depend on the commit path.
pub fn move_fixture() -> Fixture {
    let dir = TempDir::new();
    let project = dir.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let made = bare_session().run("workspace.create", &path_param(&project), &notecraft_engine::Actor::app()).unwrap();
    let ws = PathBuf::from(made["path"].as_str().unwrap()).join("notecraft");
    for i in 0..5 {
        dir.put(&format!("proj/notecraft/pages/old/p{i}.md"), &page_body(i));
    }
    for i in 0..2 {
        dir.put(&format!("proj/notecraft/pages/l{i}.md"), &link_body(i, false));
    }
    Fixture { dir, project, ws }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let meta = std::fs::symlink_metadata(&src).unwrap();
        if meta.is_dir() {
            copy_dir(&src, &dst);
        } else if meta.is_file() {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

/// A byte-identical copy of the fixture in a new temp dir.
pub fn clone_fixture(fx: &Fixture) -> Fixture {
    let dir = TempDir::new();
    let project = dir.path().join("proj");
    copy_dir(&fx.project, &project);
    let ws = project.join("notecraft").canonicalize().unwrap();
    Fixture { dir, project, ws }
}

/// `.local/lock` is recorded as present with no bytes: its content means nothing, and Windows
/// refuses to read a file another handle has locked (OS error 33).
fn is_lock_file(rel: &str) -> bool {
    rel == ".local/lock" || rel.ends_with("/.local/lock")
}

/// `.cache/` (rebuildable) and `.local/` (machine-local state) are outside the tree hash and the
/// content (US-L0-10 definitions).
fn is_machine_folder(rel: &str) -> bool {
    rel == ".cache" || rel == ".local"
}

fn regular_files(root: &Path, cur: &Path, with_machine: bool, out: &mut BTreeMap<String, Vec<u8>>) {
    for e in std::fs::read_dir(cur).unwrap() {
        let p = e.unwrap().path();
        let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        let meta = std::fs::symlink_metadata(&p).unwrap();
        if meta.is_dir() {
            if with_machine || !is_machine_folder(&rel) {
                regular_files(root, &p, with_machine, out);
            }
        } else if meta.is_file() {
            let bytes = if is_lock_file(&rel) { Vec::new() } else { std::fs::read(&p).unwrap() };
            out.insert(rel, bytes);
        }
    }
}

/// Every regular file of the workspace folder except `.cache/` and `.local/`: path to bytes.
pub fn content(ws: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    regular_files(ws, ws, false, &mut out);
    out
}

/// SHA-256 over the sorted (path, bytes) of every regular file except `.cache/` and `.local/`
/// (the US-L0-10 definition). Folders are ignored, as Git ignores them. Journals are compared
/// through `local_files`.
pub fn tree_hash(ws: &Path) -> String {
    let all = content(ws);
    let mut buf = Vec::new();
    for (p, b) in &all {
        buf.extend_from_slice(p.as_bytes());
        buf.push(0);
        buf.extend_from_slice(b.len().to_string().as_bytes());
        buf.push(0);
        buf.extend_from_slice(b);
    }
    digest(&buf)
}

/// The bytes of every regular file under `.local/` except the lock file: path to bytes.
pub fn local_files(ws: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut all = BTreeMap::new();
    regular_files(ws, ws, true, &mut all);
    all.into_iter().filter(|(k, _)| k.starts_with(".local/") && !is_lock_file(k)).collect()
}

/// Everything a "nothing was written" check must cover: the tree hash plus every file of
/// `.local/` (journals, records), the lock file counted as present and empty. This is the old
/// "tree hash with `.cache/`" moved to where the journal now lives.
pub fn full_state(ws: &Path) -> (String, BTreeMap<String, Vec<u8>>) {
    let mut all = BTreeMap::new();
    regular_files(ws, ws, true, &mut all);
    (tree_hash(ws), all.into_iter().filter(|(k, _)| k.starts_with(".local/")).collect())
}

/// Regular files under `.local/journal/`.
pub fn journal_files(ws: &Path) -> Vec<String> {
    local_files(ws).into_keys().filter(|k| k.starts_with(".local/journal/")).collect()
}

/// Every path in the workspace (files or folders) whose name contains `craft_tmp`.
pub fn leftovers(ws: &Path) -> Vec<String> {
    fn walk(root: &Path, cur: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(cur).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if rel.contains("craft_tmp") {
                out.push(rel.clone());
            }
            if std::fs::symlink_metadata(&p).unwrap().is_dir() {
                walk(root, &p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(ws, ws, &mut out);
    out
}

/// `test.writeFiles` params that simulate a page move: remove `pages/old/p{i}.md` and write
/// `pages/new/p{i}.md` with the same bytes, for `i < n`, then rewrite the two linking pages.
pub fn move_params(n: usize) -> Value {
    let mut items = Vec::new();
    for i in 0..n {
        items.push(json!({"path": format!("pages/old/p{i}.md"), "remove": true}));
        items.push(json!({"path": format!("pages/new/p{i}.md"), "content": page_body(i)}));
    }
    for i in 0..2 {
        items.push(json!({"path": format!("pages/l{i}.md"), "content": link_body(i, true)}));
    }
    json!({ "files": items })
}

/// A session over a `CrashFiles` for the fixture's workspace folder.
pub fn crash_session(fx: &Fixture, limit: usize) -> (Session, Ctl) {
    let ctl = Ctl::new(limit);
    let files = CrashFiles { inner: DirFiles(fx.ws.clone()), ctl: ctl.clone() };
    (Session::with_files(registry(), Box::new(files)), ctl)
}

/// A session over a `FlakyFiles`: the listed mutating ops fail.
pub fn flaky_session(fx: &Fixture, fail: &[usize], journaled: bool) -> (Session, OpLog) {
    let log: OpLog = Arc::new(Mutex::new(Vec::new()));
    let files = FlakyFiles { inner: DirFiles(fx.ws.clone()), fail: fail.to_vec(), attempts: 0, journaled, log: Arc::clone(&log) };
    (Session::with_files(registry(), Box::new(files)), log)
}

/// `workspace.open` of the fixture in a new bare session.
pub fn reopen(fx: &Fixture) -> (Session, Value) {
    let mut s = bare_session();
    let r = s.run("workspace.open", &path_param(&fx.project), &notecraft_engine::Actor::app()).unwrap();
    (s, r)
}

/// What a move does when nothing fails, recorded once: the states and the op sequence.
pub struct Reference {
    pub base: Fixture,
    pub before: BTreeMap<String, Vec<u8>>,
    pub after: BTreeMap<String, Vec<u8>>,
    pub log: Vec<(Op, String)>,
    /// 1-based position, among the mutating ops, of the write of the journal.
    pub h: usize,
    /// The commit point: the same op (a crash at or after it recovers forward).
    pub c: usize,
    /// The first op that applies a target (the rename or remove after the journal write).
    pub a: usize,
    /// The removal of the journal.
    pub r: usize,
    /// Number of mutating ops of the whole commit.
    pub n: usize,
    /// How many targets the commit applies: the ops between the journal's write and its removal.
    pub apply: usize,
}

pub fn reference() -> Reference {
    let base = move_fixture();
    let before = content(&base.ws);
    let fx = clone_fixture(&base);
    let (mut s, ctl) = crash_session(&fx, usize::MAX);
    s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()).unwrap();
    let after = content(&fx.ws);
    let log = ctl.ops();
    let h = journal_position(&log, Op::Write, 0).expect("a 12-file commit through a journaled port writes a journal");
    let r = journal_position(&log, Op::Remove, 0).expect("the commit removes its journal");
    let n = mutating(&log).len();
    assert!(h < r && r == n, "h={h} r={r} n={n}: the journal is removed last");
    assert_ne!(before, after);
    let apply = r - h - 1;
    assert_eq!(apply, move_params(5)["files"].as_array().unwrap().len(), "one apply op for each target");
    Reference { base, before, after, log, h, c: h, a: h + 1, r, n, apply }
}

/// Runs the move on a copy of the base through a `CrashFiles` that dies after `k` mutating ops.
pub fn crash_run(r: &Reference, k: usize) -> (Fixture, CmdResult) {
    let fx = clone_fixture(&r.base);
    let result = {
        let (mut s, _ctl) = crash_session(&fx, k);
        s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app())
    };
    (fx, result)
}

pub fn crashed(r: &Reference, k: usize) -> Fixture {
    crash_run(r, k).0
}

// ---- review round 1: a read-modify-write command ----

static APPEND_FIELDS: [Field; 1] = [Field { name: "path", kind: Kind::String { max_len: 256 }, required: true, description: "path" }];

fn never_disabled(_: &Session) -> Option<&'static str> {
    None
}

pub const SUFFIX: &str = "APPENDED\n";

/// Reads the file, then stages its bytes plus a suffix: the shape of every later edit.
fn append(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let path = p.get("path").and_then(Value::as_str).unwrap_or("");
    let mut bytes = ctx.read(path)?.unwrap_or_default();
    bytes.extend_from_slice(SUFFIX.as_bytes());
    ctx.write(path, &bytes);
    Ok(json!({}))
}

/// The test registry plus `test.append`.
pub fn append_registry() -> notecraft_engine::Registry {
    let mut r = registry();
    r.register(CommandSpec {
        id: "test.append",
        label: "Append",
        location: "Test > Append",
        shortcut: None,
        params: ParamsSchema(&APPEND_FIELDS),
        mutates: true,
        enabled: never_disabled,
        run: Handler::Apply(append),
    })
    .unwrap();
    r
}

/// Like `crash_session`, with `test.append` registered.
pub fn crash_append_session(fx: &Fixture, limit: usize) -> (Session, Ctl) {
    let ctl = Ctl::new(limit);
    let files = CrashFiles { inner: DirFiles(fx.ws.clone()), ctl: ctl.clone() };
    (Session::with_files(append_registry(), Box::new(files)), ctl)
}

/// A session with `test.append` and no files until a workspace is opened.
pub fn append_bare_session() -> Session {
    Session::new(append_registry())
}

// ---- reading and planting journals ----

/// The workspace paths of the journal files (`.local/journal/<txid>.json`), in name order.
pub fn journal_paths(ws: &Path) -> Vec<String> {
    journal_files(ws).into_iter().filter(|p| is_journal(p)).collect()
}

/// The one journal of a crashed workspace, as JSON (`txid`, `command`, `ops`).
pub fn the_journal(ws: &Path) -> (String, Value) {
    let paths = journal_paths(ws);
    assert_eq!(paths.len(), 1, "exactly one journal expected: {paths:?}");
    let value = serde_json::from_slice(&std::fs::read(ws.join(&paths[0])).unwrap()).unwrap();
    (paths[0].clone(), value)
}

/// The `temp` of the operation on `target`, when it is a write.
pub fn temp_of(journal: &Value, target: &str) -> Option<String> {
    let op = journal["ops"].as_array().unwrap().iter().find(|o| o["path"] == json!(target))?;
    op.get("temp").and_then(Value::as_str).map(str::to_string)
}

/// Writes `value` as the journal at `path` (a workspace path).
pub fn plant_journal(ws: &Path, path: &str, value: &Value) {
    plant_file(ws, path, &serde_json::to_vec_pretty(value).unwrap());
}

pub fn plant_file(ws: &Path, path: &str, bytes: &[u8]) {
    let p = ws.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

/// Makes the workspace folder of `to` hold exactly the files of `from` (temporaries included)
/// and the same journals: the state of a crash appearing under an open session.
pub fn copy_state(from: &Fixture, to: &Fixture) {
    let (src, dst) = (content(&from.ws), content(&to.ws));
    for path in dst.keys().filter(|p| !src.contains_key(*p)) {
        std::fs::remove_file(to.ws.join(path)).unwrap();
    }
    for (path, bytes) in &src {
        plant_file(&to.ws, path, bytes);
    }
    for path in journal_files(&to.ws) {
        std::fs::remove_file(to.ws.join(path)).unwrap();
    }
    for (path, bytes) in local_files(&from.ws).into_iter().filter(|(p, _)| p.starts_with(".local/journal/")) {
        plant_file(&to.ws, &path, &bytes);
    }
}
