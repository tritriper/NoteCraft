//! The file-system port the session commits through (ADR 0003 #8).

use std::fmt;

/// An I/O failure on one workspace path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileError {
    pub path: String,
    pub message: String,
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

impl std::error::Error for FileError {}

/// What a folder entry is. Links and other special files are `Other` and never followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Other,
}

/// One entry of a folder: its name (not a path) and kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub kind: EntryKind,
}

/// Workspace files. Paths are workspace-relative and `/`-separated. The implementation decides
/// what a path may name and must refuse hostile ones.
pub trait Files {
    /// The bytes of a file, or `None` when it does not exist.
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError>;
    /// The first `max` bytes of a file, or `None` when it does not exist. The default reads the
    /// whole file.
    fn read_head(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, FileError> {
        Ok(self.read(path)?.map(|mut b| {
            b.truncate(max);
            b
        }))
    }
    /// Whether a file holds Git conflict markers, whatever its size. The default reads the whole
    /// file.
    fn marked(&self, path: &str) -> Result<bool, FileError> {
        Ok(self.read(path)?.is_some_and(|b| crate::conflicts::marked(&b)))
    }
    /// The size and modification time of a file, as an opaque text that changes when either
    /// does; `None` when it does not exist or the port does not know. The default does not.
    fn stamp(&self, _path: &str) -> Result<Option<String>, FileError> {
        Ok(None)
    }
    /// The size of a file in bytes, or `None` when it does not exist. The default reads it.
    fn size(&self, path: &str) -> Result<Option<u64>, FileError> {
        Ok(self.read(path)?.map(|b| b.len() as u64))
    }
    /// The entries of a folder, in name order; an absent folder is empty. The default has none,
    /// so a port that cannot list shows an empty tree.
    fn list(&self, _folder: &str) -> Result<Vec<DirEntry>, FileError> {
        Ok(Vec::new())
    }
    /// When a file was last modified, in milliseconds since the Unix epoch, when the port knows.
    fn modified(&self, _path: &str) -> Option<u64> {
        None
    }
    /// Creates or replaces a file.
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), FileError>;
    /// Removes a file; removing an absent file is not an error.
    fn remove(&mut self, path: &str) -> Result<(), FileError>;
    /// Writes `bytes` to a new temporary file beside `path` and returns the temporary's path;
    /// `path` itself is not touched (ADR 0008 #5). The default writes a sibling with `write`.
    fn stage(&mut self, path: &str, bytes: &[u8]) -> Result<String, FileError> {
        let temp = temp_beside(path);
        self.write(&temp, bytes)?;
        Ok(temp)
    }
    /// Renames the file `from` over `to`. The default copies and removes, which is not atomic.
    fn rename(&mut self, from: &str, to: &str) -> Result<(), FileError> {
        let bytes = self.read(from)?.ok_or_else(|| FileError { path: clipped(from), message: "no such file".to_string() })?;
        self.write(to, &bytes)?;
        self.remove(from)
    }
    /// The workspace paths of the journals (`.local/journal/<txid>.json`), in name order, at
    /// most 1,000. The default has none.
    fn journals(&self) -> Result<Vec<String>, FileError> {
        Ok(Vec::new())
    }
    /// Whether multi-file commits through this port keep an intent journal under
    /// `.local/journal/` (ADR 0008 #5). Default `false`: rolled back in memory, not crash-safe.
    fn journaled(&self) -> bool {
        false
    }
}

/// `<folder>/.<name>.<pid>-<n>.craft_tmp`: a sibling temporary name for the default `stage`.
fn temp_beside(path: &str) -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (folder, name) = path.rsplit_once('/').map_or(("", path), |(f, n)| (f, n));
    let temp = format!(".{name}.{}-{n}.craft_tmp", std::process::id());
    if folder.is_empty() { temp } else { format!("{folder}/{temp}") }
}

/// `Files` over an open store workspace (ADR 0005 #2). Every path goes through `RelPath::parse`
/// and the store's confinement; a refused path becomes a `FileError`.
pub(crate) struct DiskFiles(pub(crate) notecraft_store::Workspace);

fn clipped(path: &str) -> String {
    path.chars().take(200).collect()
}

/// The message of a [`FileError`] for a path the file system refuses as too long; the command error
/// made from it says `io` with `details.reason = "pathTooLong"` (file-format §10).
pub(crate) const PATH_TOO_LONG: &str = "the path is too long for the file system";

fn file_error(path: &str, e: &notecraft_store::StoreError) -> FileError {
    use notecraft_store::{PathError, StoreError};
    let message = match e {
        StoreError::PathTooLong { .. } | StoreError::InvalidPath { error: PathError::TooLong, .. } => PATH_TOO_LONG.to_string(),
        StoreError::InvalidPath { error, .. } => error.to_string(),
        StoreError::Io { message, .. } => message.clone(),
        StoreError::ReadOnly { .. } => "the workspace is read-only".to_string(),
        other => other.to_string(),
    };
    FileError { path: clipped(path), message }
}

fn rel(path: &str) -> Result<notecraft_store::RelPath, FileError> {
    notecraft_store::RelPath::parse(path).map_err(|e| {
        let message = if e == notecraft_store::PathError::TooLong { PATH_TOO_LONG.to_string() } else { e.to_string() };
        FileError { path: clipped(path), message }
    })
}

/// The most entries of the workspace folder itself that are listed.
const ROOT_MAX: usize = 100_000;

/// The entries of the workspace folder itself, which the store does not list: names and kinds, no
/// link followed.
fn root_entries(dir: &std::path::Path, folder: &str) -> Result<Vec<DirEntry>, FileError> {
    let fail = |e: std::io::Error| FileError { path: folder.to_string(), message: e.to_string() };
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(fail)?.take(ROOT_MAX) {
        let entry = entry.map_err(fail)?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        let kind = match entry.file_type() {
            Ok(t) if t.is_file() => EntryKind::File,
            Ok(t) if t.is_dir() => EntryKind::Dir,
            _ => EntryKind::Other,
        };
        out.push(DirEntry { name, kind });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

impl Files for DiskFiles {
    fn read(&self, path: &str) -> Result<Option<Vec<u8>>, FileError> {
        self.0.read(&rel(path)?).map_err(|e| file_error(path, &e))
    }

    fn read_head(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, FileError> {
        self.0.read_head(&rel(path)?, max).map_err(|e| file_error(path, &e))
    }

    fn marked(&self, path: &str) -> Result<bool, FileError> {
        self.0.has_conflict_markers(&rel(path)?).map_err(|e| file_error(path, &e))
    }

    fn size(&self, path: &str) -> Result<Option<u64>, FileError> {
        let target = rel(path)?;
        match std::fs::symlink_metadata(self.0.dir().join(target.as_str())) {
            Ok(m) if m.is_file() => Ok(Some(m.len())),
            Ok(_) => Ok(None),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => Ok(None),
            Err(e) => Err(FileError { path: clipped(path), message: e.to_string() }),
        }
    }

    fn stamp(&self, path: &str) -> Result<Option<String>, FileError> {
        self.0.stamp(&rel(path)?).map_err(|e| file_error(path, &e))
    }

    fn list(&self, folder: &str) -> Result<Vec<DirEntry>, FileError> {
        if folder.is_empty() {
            return root_entries(self.0.dir(), folder);
        }
        let entries = self.0.list(&rel(folder)?).map_err(|e| file_error(folder, &e))?;
        Ok(entries
            .into_iter()
            .map(|(name, kind)| DirEntry {
                name,
                kind: match kind {
                    notecraft_store::EntryKind::File => EntryKind::File,
                    notecraft_store::EntryKind::Dir => EntryKind::Dir,
                    notecraft_store::EntryKind::Other => EntryKind::Other,
                },
            })
            .collect())
    }

    fn modified(&self, path: &str) -> Option<u64> {
        let target = rel(path).ok()?;
        let at = std::fs::symlink_metadata(self.0.dir().join(target.as_str())).ok()?.modified().ok()?;
        u64::try_from(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis()).ok()
    }

    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), FileError> {
        self.0.write(&rel(path)?, bytes).map_err(|e| file_error(path, &e))
    }

    fn remove(&mut self, path: &str) -> Result<(), FileError> {
        let target = rel(path)?;
        self.0.remove(&target).map_err(|e| file_error(path, &e))?;
        // A child folder is removed when it becomes empty (file-format §2.0); `pages/` stays.
        if let Ok(floor) = notecraft_store::RelPath::parse(crate::pages::ROOT) {
            self.0.prune_empty_dirs(&target, &floor);
        }
        Ok(())
    }

    fn stage(&mut self, path: &str, bytes: &[u8]) -> Result<String, FileError> {
        let temp = self.0.stage(&rel(path)?, bytes).map_err(|e| file_error(path, &e))?;
        Ok(temp.as_str().to_string())
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), FileError> {
        self.0.rename(&rel(from)?, &rel(to)?).map_err(|e| file_error(to, &e))
    }

    fn journals(&self) -> Result<Vec<String>, FileError> {
        let list = self.0.journals().map_err(|e| file_error(notecraft_store::JOURNAL_DIR, &e))?;
        Ok(list.iter().map(|p| p.as_str().to_string()).collect())
    }

    fn journaled(&self) -> bool {
        true
    }
}
