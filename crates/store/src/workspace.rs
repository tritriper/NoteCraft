//! An open workspace folder: create, open, confined file access and the item count.

use std::fs;
use std::io::{self, BufRead, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use notecraft_md::frontmatter::Markers;
use notecraft_model::Workspace as Model;

use crate::count::{self, Counts};
use crate::error::{CorruptReason, ManifestError, PathError, StoreError, clip};
use crate::journal::{JOURNAL_DIR, JOURNALS_MAX, is_journal_name, is_reserved};
use crate::lock::{self, Holder, LockError, WriteLock};
use crate::manifest::{FormatCheck, MANIFEST_MAX_BYTES, Manifest};
use crate::path::RelPath;
use crate::project::{Project, is_workspace_dir};
use crate::sweep::{self, Swept};

/// The most `read` returns: a page file of 10 MiB (file-format §10) with a front matter of 64 KiB and room
/// for a hand edit. Bigger files are refused without being read.
pub const FILE_MAX_BYTES: u64 = 10 * 1024 * 1024 + 128 * 1024;

/// The manifest's file name.
pub const MANIFEST: &str = "workspace.json";

const GITIGNORE: &str = ".cache/\n.local/\n";
const GITATTRIBUTES: &str = "*.md text eol=lf\n*.json text eol=lf\n";
/// Folders `create` makes. Git keeps no empty folders, so `open` tolerates any of them missing.
const FOLDERS: [&str; 2] = ["pages", "attachments"];

/// What a folder entry is (`Workspace::list`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EntryKind {
    File,
    Dir,
    Other,
}

/// How to open a workspace.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpenMode {
    ReadWrite,
    ReadOnly,
}

/// Why a handle refuses writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReadOnlyReason {
    Requested,
    NewerFormat,
    /// Recovery of an interrupted commit was refused (ADR 0006 #6).
    Recovery,
    /// The file system gives no lock (or `.local/lock` cannot be made): ADR 0008 #10.
    NoLock,
}

impl ReadOnlyReason {
    pub fn as_str(self) -> &'static str {
        match self {
            ReadOnlyReason::Requested => "requested",
            ReadOnlyReason::NewerFormat => "newerFormat",
            ReadOnlyReason::Recovery => "recovery",
            ReadOnlyReason::NoLock => "noLock",
        }
    }
}

/// An open workspace folder: a path plus the parsed manifest. It holds no OS handle.
#[derive(Clone, Debug)]
pub struct Workspace {
    /// Canonical, resolved once.
    dir: PathBuf,
    /// The canonical project folder (as given, made absolute, when it cannot be resolved).
    project: PathBuf,
    /// The manifest's name, else the project's default name.
    name: String,
    manifest: Manifest,
    read_only: Option<ReadOnlyReason>,
}

fn shown(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// The operating system's "file name too long" (`ENAMETOOLONG`, `ERROR_FILENAME_EXCED_RANGE`).
const NAME_TOO_LONG: Option<i32> = if cfg!(any(target_os = "linux", target_os = "android")) {
    Some(36)
} else if cfg!(any(target_vendor = "apple", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "dragonfly")) {
    Some(63)
} else if cfg!(windows) {
    Some(206)
} else {
    None
};

fn io_error(path: &Path, e: &io::Error) -> StoreError {
    if NAME_TOO_LONG.is_some() && e.raw_os_error() == NAME_TOO_LONG {
        return StoreError::PathTooLong { path: shown(path) };
    }
    StoreError::Io { path: shown(path), message: clip(&e.to_string()) }
}

/// The folder or one of its parents does not exist (or a parent is a file).
fn is_absent(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

/// The canonical project folder, else the folder as given made absolute.
fn resolved_project(project: &Project) -> PathBuf {
    fs::canonicalize(project.dir()).unwrap_or_else(|_| std::path::absolute(project.dir()).unwrap_or_else(|_| project.dir().to_path_buf()))
}

fn refused(path: &Path, reason: &'static str) -> StoreError {
    StoreError::Refused { path: shown(path), reason }
}

impl Workspace {
    /// Creates `<project>/notecraft/` all or nothing: the tree is built in a hidden staging
    /// folder of the project, then renamed. Nothing existing is overwritten (ADR 0005 #4).
    pub fn create(project: &Project, workspace: Model) -> Result<Workspace, StoreError> {
        let dir = project.dir();
        match fs::metadata(dir) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(StoreError::NotFound { path: shown(dir) }),
            Err(e) if is_absent(&e) => return Err(StoreError::NotFound { path: shown(dir) }),
            Err(e) => return Err(io_error(dir, &e)),
        }
        if is_workspace_dir(dir) {
            return Err(refused(dir, "workspace_exists"));
        }
        let target = project.workspace_dir();
        let replace_empty = check_target(&target)?;
        let mut workspace = workspace;
        if workspace.name.is_none() {
            workspace.name = Some(project.default_name());
        }
        let manifest = Manifest::new(workspace);
        sweep::remove_staging(dir);
        let staging = dir.join(format!(".notecraft-new.{}.craft_tmp", manifest.workspace.id));
        fs::create_dir(&staging).map_err(|e| io_error(&staging, &e))?;
        let built = build(&staging, &manifest).and_then(|()| {
            if replace_empty {
                fs::remove_dir(&target).map_err(|e| io_error(&target, &e))?;
            }
            fs::rename(&staging, &target).map_err(|e| io_error(&target, &e))
        });
        if let Err(e) = built {
            let _ = fs::remove_dir_all(&staging);
            return Err(e);
        }
        // Best effort: flush the project folder so the new entry survives a crash.
        let _ = craft_atomic::AtomicFs::sync_dir(&craft_atomic::RealFs, dir);
        let canonical = fs::canonicalize(&target).map_err(|e| io_error(&target, &e))?;
        let name = manifest.workspace.name.clone().unwrap_or_else(|| project.default_name());
        Ok(Workspace { dir: canonical, project: resolved_project(project), name, manifest, read_only: None })
    }

    /// Opens an existing workspace. Writes nothing and creates no folder (AT-L0-03-d).
    pub fn open(project: &Project, mode: OpenMode) -> Result<Workspace, StoreError> {
        let target = project.workspace_dir();
        if project.dir().as_os_str().is_empty() {
            return Err(StoreError::NotFound { path: shown(&target) });
        }
        match fs::metadata(&target) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(StoreError::NotFound { path: shown(&target) }),
            Err(e) if is_absent(&e) => return Err(StoreError::NotFound { path: shown(&target) }),
            Err(e) => return Err(io_error(&target, &e)),
        }
        let manifest = read_manifest(&target.join(MANIFEST))?;
        let dir = fs::canonicalize(&target).map_err(|e| io_error(&target, &e))?;
        let read_only = if manifest.check == FormatCheck::Newer {
            Some(ReadOnlyReason::NewerFormat)
        } else if mode == OpenMode::ReadOnly {
            Some(ReadOnlyReason::Requested)
        } else {
            None
        };
        let name = manifest.workspace.name.clone().unwrap_or_else(|| project.default_name());
        Ok(Workspace { dir, project: resolved_project(project), name, manifest, read_only })
    }

    /// The canonical workspace folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The canonical project folder (as given, made absolute, when it cannot be resolved).
    pub fn project_dir(&self) -> &Path {
        &self.project
    }

    /// The manifest's name, else the project's default name (computed once, at open/create).
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn read_only(&self) -> Option<ReadOnlyReason> {
        self.read_only
    }

    /// The same workspace, refusing writes for `reason`.
    pub fn with_read_only(self, reason: ReadOnlyReason) -> Workspace {
        Workspace { read_only: Some(reason), ..self }
    }

    /// Removes crash leftovers (ADR 0006 #10). Best effort: a failure on one entry is skipped.
    pub fn sweep(&self) -> Result<Swept, StoreError> {
        self.sweep_in(true)
    }

    /// Like [`Workspace::sweep`], but touches only the workspace folder, never the project
    /// folder around it. For a caller whose write root ends at the workspace folder (rule 18).
    pub fn sweep_workspace(&self) -> Result<Swept, StoreError> {
        self.sweep_in(false)
    }

    fn sweep_in(&self, project: bool) -> Result<Swept, StoreError> {
        if self.read_only.is_some() {
            return Err(StoreError::ReadOnly { path: shown(&self.dir) });
        }
        Ok(sweep::sweep(&self.dir, project.then_some(self.project.as_path())))
    }

    /// The bytes of a file, or `None` when it does not exist.
    pub fn read(&self, path: &RelPath) -> Result<Option<Vec<u8>>, StoreError> {
        let full = self.confined(path)?;
        self.refuse_links(path)?;
        match fs::metadata(&full) {
            Ok(m) if m.is_file() => {
                if m.len() > FILE_MAX_BYTES {
                    return Err(StoreError::Io { path: path.as_str().to_string(), message: "file too large".to_string() });
                }
                let mut bytes = Vec::new();
                let file = fs::File::open(&full).map_err(|e| io_error(&full, &e))?;
                file.take(FILE_MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| io_error(&full, &e))?;
                if bytes.len() as u64 > FILE_MAX_BYTES {
                    return Err(StoreError::Io { path: path.as_str().to_string(), message: "file too large".to_string() });
                }
                Ok(Some(bytes))
            }
            Ok(_) => Err(StoreError::Io { path: path.as_str().to_string(), message: "not a regular file".to_string() }),
            Err(e) if is_absent(&e) => Ok(None),
            Err(e) => Err(io_error(&full, &e)),
        }
    }

    /// Whether a regular file holds Git conflict markers (file-format §11), read in pieces, so
    /// that a file too big for [`Workspace::read`] is still told apart.
    pub fn has_conflict_markers(&self, path: &RelPath) -> Result<bool, StoreError> {
        let full = self.confined(path)?;
        self.refuse_links(path)?;
        match fs::metadata(&full) {
            Ok(m) if m.is_file() => {}
            Ok(_) => return Ok(false),
            Err(e) if is_absent(&e) => return Ok(false),
            Err(e) => return Err(io_error(&full, &e)),
        }
        let file = fs::File::open(&full).map_err(|e| io_error(&full, &e))?;
        let mut reader = io::BufReader::new(file);
        let mut markers = Markers::default();
        // The start of the line being read, a byte order mark included: no more is needed.
        let mut start = Vec::with_capacity(16);
        let mut first = true;
        loop {
            let chunk = reader.fill_buf().map_err(|e| io_error(&full, &e))?;
            let end = chunk.iter().position(|b| *b == b'\n');
            let take = end.map_or(chunk.len(), |i| i + 1);
            let room = 10usize.saturating_sub(start.len());
            start.extend(chunk.iter().take(take.min(room)));
            let done = take == 0;
            reader.consume(take);
            if end.is_some() || done {
                let line = if first { start.strip_prefix("\u{FEFF}".as_bytes()).unwrap_or(&start) } else { &start };
                if markers.line(line) {
                    return Ok(true);
                }
                first = false;
                start.clear();
            }
            if done {
                return Ok(false);
            }
        }
    }

    /// The first `max` bytes of a regular file, or `None` when it does not exist.
    pub fn read_head(&self, path: &RelPath, max: usize) -> Result<Option<Vec<u8>>, StoreError> {
        let full = self.confined(path)?;
        self.refuse_links(path)?;
        match fs::metadata(&full) {
            Ok(m) if m.is_file() => {
                let mut bytes = Vec::new();
                let file = fs::File::open(&full).map_err(|e| io_error(&full, &e))?;
                file.take(u64::try_from(max).unwrap_or(u64::MAX)).read_to_end(&mut bytes).map_err(|e| io_error(&full, &e))?;
                Ok(Some(bytes))
            }
            Ok(_) => Err(StoreError::Io { path: path.as_str().to_string(), message: "not a regular file".to_string() }),
            Err(e) if is_absent(&e) => Ok(None),
            Err(e) => Err(io_error(&full, &e)),
        }
    }

    /// The size and modification time of a regular file, as text that changes when either does;
    /// `None` when there is no such file. Reads no content.
    pub fn stamp(&self, path: &RelPath) -> Result<Option<String>, StoreError> {
        let full = self.confined(path)?;
        self.refuse_links(path)?;
        match fs::metadata(&full) {
            Ok(m) if m.is_file() => {
                let modified = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
                Ok(Some(format!("{}:{}", m.len(), modified.map_or(0, |d| d.as_nanos()))))
            }
            Ok(_) => Ok(None),
            Err(e) if is_absent(&e) => Ok(None),
            Err(e) => Err(io_error(&full, &e)),
        }
    }

    /// The entries of a folder, in name order: files, folders, and everything else (links,
    /// devices) as `Other`; links are never followed. An absent folder is empty. Names that are
    /// not UTF-8 are left out. At most 100,000 entries, else an error.
    pub fn list(&self, folder: &RelPath) -> Result<Vec<(String, EntryKind)>, StoreError> {
        const MAX_ENTRIES: usize = 100_000;
        let full = self.confined(folder)?;
        // A link is never followed: a folder that is one (or lies behind one) holds nothing.
        if self.refuse_links(folder).is_err() {
            return Ok(Vec::new());
        }
        let rd = match fs::read_dir(&full) {
            Ok(rd) => rd,
            Err(e) if is_absent(&e) => return Ok(Vec::new()),
            Err(e) => return Err(io_error(&full, &e)),
        };
        let mut out = Vec::new();
        for entry in rd {
            let entry = entry.map_err(|e| io_error(&full, &e))?;
            if out.len() >= MAX_ENTRIES {
                return Err(StoreError::Io { path: clip(folder.as_str()), message: "too many entries in a folder".to_string() });
            }
            let Ok(name) = entry.file_name().into_string() else { continue };
            let kind = match entry.file_type() {
                Ok(t) if t.is_file() => EntryKind::File,
                Ok(t) if t.is_dir() => EntryKind::Dir,
                _ => EntryKind::Other,
            };
            out.push((name, kind));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    /// Creates or replaces a file atomically, creating the parent folders it needs.
    pub fn write(&self, path: &RelPath, bytes: &[u8]) -> Result<(), StoreError> {
        self.writable(path)?;
        let full = self.confined(path)?;
        self.refuse_links(path)?;
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).map_err(|e| io_error(parent, &e))?;
        }
        craft_atomic::atomic_write(&full, bytes).map_err(|e| io_error(&full, &e))
    }

    /// Removes a file; an absent file is not an error.
    pub fn remove(&self, path: &RelPath) -> Result<(), StoreError> {
        self.writable(path)?;
        let full = self.confined(path)?;
        self.refuse_links(path)?;
        match fs::remove_file(&full) {
            Ok(()) => {
                // Best effort: flush the folder so the removal survives a power cut (ADR 0006 #11).
                if let Some(parent) = full.parent() {
                    let _ = craft_atomic::AtomicFs::sync_dir(&craft_atomic::RealFs, parent);
                }
                Ok(())
            }
            Err(e) if is_absent(&e) => Ok(()),
            Err(e) => Err(io_error(&full, &e)),
        }
    }

    /// Removes the folders above `path` that are empty, nearest first, and stops at the first
    /// one that is not, or at `floor` (which is never removed). Best effort: a folder that
    /// cannot be removed ends the walk without an error.
    pub fn prune_empty_dirs(&self, path: &RelPath, floor: &RelPath) {
        if self.writable(path).is_err() {
            return;
        }
        let floor_prefix = format!("{}/", floor.as_str());
        let mut at = path.as_str();
        while let Some((parent, _)) = at.rsplit_once('/') {
            if !parent.starts_with(&floor_prefix) {
                return;
            }
            let Ok(rel) = RelPath::parse(parent) else { return };
            let Ok(full) = self.confined(&rel) else { return };
            if fs::remove_dir(&full).is_err() {
                return;
            }
            if let Some(up) = full.parent() {
                let _ = craft_atomic::AtomicFs::sync_dir(&craft_atomic::RealFs, up);
            }
            at = parent;
        }
    }

    /// Writes `bytes` to a new temporary file beside `path` (the parent folders are created),
    /// flushes it and returns its path. The target is not touched: `rename` puts the temporary
    /// over it. A target that is a link is refused (a staged save would replace the link, not
    /// the file it names), and so is a reserved path. A failure leaves no temporary.
    pub fn stage(&self, path: &RelPath, bytes: &[u8]) -> Result<RelPath, StoreError> {
        self.writable(path)?;
        refuse_reserved(path)?;
        let full = self.confined(path)?;
        self.refuse_links(path)?;
        refuse_link(&full, path)?;
        let (Some(parent), Some(name)) = (full.parent(), full.file_name().and_then(|n| n.to_str())) else {
            return Err(StoreError::Io { path: path.as_str().to_string(), message: "not a file path".to_string() });
        };
        fs::create_dir_all(parent).map_err(|e| io_error(parent, &e))?;
        let temp_name = craft_atomic::temp_name(name);
        let temp_full = parent.join(&temp_name);
        let temp_rel = match path.as_str().rsplit_once('/') {
            Some((folder, _)) => format!("{folder}/{temp_name}"),
            None => temp_name.clone(),
        };
        let temp = RelPath::parse(&temp_rel).map_err(|e| StoreError::Io { path: clip(path.as_str()), message: format!("no temporary name: {e}") })?;
        let written = (|| -> io::Result<()> {
            use std::io::Write;
            // An existing regular target: stage privately, then give the temporary the target's
            // permissions (and group where possible) so the rename keeps them, as `atomic_write`
            // does. A new file gets the normal creation permissions.
            let existing = fs::metadata(&full).ok().filter(|m| m.is_file());
            let creation = if existing.is_some() { craft_atomic::NewFilePermissions::Private } else { craft_atomic::NewFilePermissions::default() };
            let mut file = craft_atomic::AtomicFs::create_new_keeping(&craft_atomic::RealFs, &temp_full, creation, existing.as_ref())?;
            file.write_all(bytes)?;
            #[cfg(unix)]
            if let Some(meta) = &existing {
                keep_unix_permissions(&file, meta)?;
            }
            craft_atomic::sync_file(&file)
        })();
        if let Err(e) = written {
            let _ = fs::remove_file(&temp_full);
            return Err(io_error(&temp_full, &e));
        }
        Ok(temp)
    }

    /// Renames the file `from` over `to` (replacing it), then flushes the folder. Both ends stay
    /// inside the workspace; `from` must be a regular file and `to` neither a link nor reserved.
    pub fn rename(&self, from: &RelPath, to: &RelPath) -> Result<(), StoreError> {
        self.writable(to)?;
        refuse_reserved(from)?;
        refuse_reserved(to)?;
        let (src, dst) = (self.confined(from)?, self.confined(to)?);
        self.refuse_links(from)?;
        self.refuse_links(to)?;
        refuse_link(&dst, to)?;
        match fs::symlink_metadata(&src) {
            Ok(m) if m.file_type().is_file() => {}
            Ok(_) => return Err(StoreError::Io { path: from.as_str().to_string(), message: "not a regular file".to_string() }),
            Err(e) => return Err(io_error(&src, &e)),
        }
        #[cfg(unix)]
        if fs::metadata(&dst).is_ok_and(|m| m.is_file()) {
            // As `atomic_write` does: a rename would replace a file the user cannot write.
            fs::OpenOptions::new().write(true).open(&dst).map_err(|e| io_error(&dst, &e))?;
        }
        craft_atomic::retry_rename(craft_atomic::RenameRetry::platform(), || fs::rename(&src, &dst)).map_err(|e| io_error(&dst, &e))?;
        // Best effort: the rename is done, a failed flush cannot undo it.
        for dir in [dst.parent(), src.parent().filter(|p| Some(*p) != dst.parent())].into_iter().flatten() {
            let _ = craft_atomic::AtomicFs::sync_dir(&craft_atomic::RealFs, dir);
        }
        Ok(())
    }

    /// The journals in `.local/journal/`: regular files named `<26-character id>.json`, in name
    /// order, at most 1,000 (the oldest). Other entries are ignored. Writes nothing.
    pub fn journals(&self) -> Result<Vec<RelPath>, StoreError> {
        const SCAN_MAX: usize = 100_000;
        let local = self.dir.join(crate::journal::LOCAL_DIR);
        let folder = self.dir.join(JOURNAL_DIR);
        let real_dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir());
        if !real_dir(&local) || !real_dir(&folder) {
            return Ok(Vec::new());
        }
        let entries = fs::read_dir(&folder).map_err(|e| io_error(&folder, &e))?;
        let mut names: Vec<String> = Vec::new();
        for entry in entries.take(SCAN_MAX).flatten() {
            let name = entry.file_name();
            if let Some(name) = name.to_str()
                && is_journal_name(name)
                && entry.file_type().is_ok_and(|t| t.is_file())
            {
                names.push(name.to_string());
            }
        }
        names.sort_unstable();
        names.truncate(JOURNALS_MAX);
        Ok(names.iter().filter_map(|n| RelPath::parse(&format!("{JOURNAL_DIR}/{n}")).ok()).collect())
    }

    /// Takes the write lock, waiting at most `wait` (`Duration::ZERO`: one try). `me` is written
    /// as the record. A read-only handle gives `LockError::ReadOnly`.
    pub fn lock(&self, me: &Holder, wait: Duration) -> Result<WriteLock, LockError> {
        lock::acquire(self, me, wait)
    }

    /// The current record, read without the lock (for messages). `None` when there is no
    /// regular file at `LOCK_RECORD`. Never fails, writes nothing.
    pub fn holder(&self) -> Option<Holder> {
        lock::read_record(self)
    }

    /// Counts pages, databases and rows below `pages/`, trashed items and their descendants
    /// excluded (ADR 0005 #13). `None` when a bound is hit or a folder cannot be read. Symlinks
    /// are not followed.
    pub fn count_items(&self) -> Option<Counts> {
        count::count(&self.dir)
    }

    /// `InvalidPath` (`Link`) when `path`, or any folder above it inside the workspace, is a symbolic
    /// link: a link is never followed, read, written, removed or renamed (file-format §9.2). Names
    /// that do not exist yet end the walk.
    fn refuse_links(&self, path: &RelPath) -> Result<(), StoreError> {
        let mut at = self.dir.clone();
        for part in path.as_str().split('/') {
            at.push(part);
            match fs::symlink_metadata(&at) {
                Ok(m) if m.file_type().is_symlink() => {
                    return Err(StoreError::InvalidPath { path: path.as_str().to_string(), error: PathError::Link });
                }
                Ok(_) => {}
                Err(e) if is_absent(&e) => return Ok(()),
                Err(e) => return Err(io_error(&at, &e)),
            }
        }
        Ok(())
    }

    fn writable(&self, path: &RelPath) -> Result<(), StoreError> {
        match self.read_only {
            Some(_) => Err(StoreError::ReadOnly { path: path.as_str().to_string() }),
            None => Ok(()),
        }
    }

    /// The full path of `path`, after checking that it stays inside the workspace even through
    /// symlinks: the deepest part that exists, resolved, must lie under the workspace folder. A
    /// symlink that cannot be resolved (dangling) is refused too, because a write through it
    /// would create its target.
    pub(crate) fn confined(&self, path: &RelPath) -> Result<PathBuf, StoreError> {
        let full = self.dir.join(path.as_str());
        let outside = || StoreError::InvalidPath { path: path.as_str().to_string(), error: PathError::Absolute };
        let mut probe = full.clone();
        loop {
            match fs::canonicalize(&probe) {
                Ok(resolved) => return if resolved.starts_with(&self.dir) { Ok(full) } else { Err(outside()) },
                Err(e) if is_absent(&e) => {
                    if fs::symlink_metadata(&probe).is_ok() {
                        return Err(outside());
                    }
                    if !probe.pop() || probe.as_os_str().is_empty() {
                        return Err(outside());
                    }
                }
                Err(e) => return Err(io_error(&full, &e)),
            }
        }
    }
}

/// A staged write or rename never targets `.cache/` or `.local/` (ADR 0008 #2).
fn refuse_reserved(path: &RelPath) -> Result<(), StoreError> {
    if is_reserved(path.as_str()) {
        return Err(StoreError::Io { path: clip(path.as_str()), message: "the folder is reserved".to_string() });
    }
    Ok(())
}

/// A link is never replaced by a staged save.
fn refuse_link(full: &Path, path: &RelPath) -> Result<(), StoreError> {
    match fs::symlink_metadata(full) {
        Ok(m) if m.file_type().is_symlink() => {
            Err(StoreError::Io { path: clip(path.as_str()), message: "a link cannot be replaced by a staged save".to_string() })
        }
        Ok(_) => Ok(()),
        Err(e) if is_absent(&e) => Ok(()),
        Err(e) => Err(io_error(full, &e)),
    }
}

/// What stands where `notecraft/` goes: `Ok(true)` for an empty folder to replace, `Ok(false)`
/// for nothing, a refusal otherwise.
fn check_target(target: &Path) -> Result<bool, StoreError> {
    match fs::symlink_metadata(target) {
        Err(e) if is_absent(&e) => Ok(false),
        Err(e) => Err(io_error(target, &e)),
        Ok(m) if m.file_type().is_dir() => {
            let mut entries = fs::read_dir(target).map_err(|e| io_error(target, &e))?;
            if entries.next().is_none() {
                Ok(true)
            } else if fs::symlink_metadata(target.join(MANIFEST)).is_ok() {
                Err(refused(target, "workspace_exists"))
            } else {
                Err(refused(target, "folder_not_empty"))
            }
        }
        Ok(_) => Err(refused(target, "not_a_folder")),
    }
}

/// Writes the whole tree into the staging folder; no file is ever replaced.
fn build(staging: &Path, manifest: &Manifest) -> Result<(), StoreError> {
    let files: [(&str, Vec<u8>); 3] =
        [(MANIFEST, manifest.to_bytes()), (".gitignore", GITIGNORE.as_bytes().to_vec()), (".gitattributes", GITATTRIBUTES.as_bytes().to_vec())];
    for (name, bytes) in files {
        let path = staging.join(name);
        craft_atomic::write_new(&path, &bytes).map_err(|e| io_error(&path, &e))?;
    }
    for name in FOLDERS {
        let path = staging.join(name);
        fs::create_dir(&path).map_err(|e| io_error(&path, &e))?;
    }
    // The persistent, empty lock file (ADR 0007 #4): created once, never deleted.
    let local = staging.join(".local");
    fs::create_dir(&local).map_err(|e| io_error(&local, &e))?;
    let lock = local.join("lock");
    craft_atomic::write_new(&lock, &[]).map_err(|e| io_error(&lock, &e))?;
    Ok(())
}

/// Reads and parses a manifest: a regular file of at most 4 MiB, never a FIFO or a device.
fn read_manifest(path: &Path) -> Result<Manifest, StoreError> {
    let corrupt = |reason: CorruptReason, message: &str| StoreError::Corrupt { path: shown(path), error: ManifestError::new(reason, message) };
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if is_absent(&e) => return Err(StoreError::NotFound { path: shown(path) }),
        Err(e) => return Err(io_error(path, &e)),
    };
    if !meta.file_type().is_file() {
        return Err(corrupt(CorruptReason::NotAFile, "the manifest is not a regular file"));
    }
    if meta.len() > MANIFEST_MAX_BYTES {
        return Err(corrupt(CorruptReason::TooLarge, "the manifest is larger than 4 MiB"));
    }
    let file = fs::File::open(path).map_err(|_| corrupt(CorruptReason::Unreadable, "the manifest cannot be read"))?;
    let mut bytes = Vec::new();
    file.take(MANIFEST_MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|_| corrupt(CorruptReason::Unreadable, "the manifest cannot be read"))?;
    Manifest::parse(&bytes).map_err(|error| StoreError::Corrupt { path: shown(path), error })
}

/// Gives the staged `file` the mode of the replaced file `meta`; the group too when the file can
/// join it, otherwise the group bits are dropped so they never open the file to another group.
#[cfg(unix)]
fn keep_unix_permissions(file: &fs::File, meta: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let mut perms = meta.permissions();
    let staged = file.metadata()?;
    if staged.mode() & 0o7777 == meta.mode() & 0o7777 {
        return Ok(());
    }
    if perms.mode() & 0o070 != 0 && staged.gid() != meta.gid() && craft_atomic::AtomicFs::set_group(&craft_atomic::RealFs, file, meta.gid()).is_err()
    {
        perms.set_mode(perms.mode() & !0o070);
    }
    craft_atomic::AtomicFs::set_permissions(&craft_atomic::RealFs, file, perms)
}
