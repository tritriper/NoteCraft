//! The lifecycle commands, run by the session (ADR 0005 #3, #4, #8): each builds the new state in
//! full, then the session swaps it in. A failure leaves the previous workspace as it was.

use std::path::{Path, PathBuf};
use std::time::Duration;

use notecraft_model::{GenError, Settings, Workspace as Model};
use notecraft_store::{
    CorruptReason, JOURNAL_DIR, Journal, LockError, OpenMode, Project, ReadOnlyReason, StoreError, Swept, Workspace, format_created,
};
use serde_json::{Map, Value, json};

use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::files::DiskFiles;
use crate::journal::recover;
use crate::lock::me;
use crate::registry::Lifecycle;
use crate::rescan;
use crate::roots::{Roots, confine};
use crate::session::Session;

/// A workspace ready to become the session's.
pub(crate) struct Opened {
    pub workspace: Workspace,
    /// Whether it lies inside the write root (always true without roots).
    pub writable: bool,
}

pub(crate) fn run(session: &mut Session, which: Lifecycle, params: &Map<String, Value>) -> CmdResult {
    match which {
        Lifecycle::Create => create(session, params),
        Lifecycle::Sample => crate::sample::open(session, params, create),
        Lifecycle::Open => open(session, params),
        Lifecycle::Close => {
            if session.is_open() {
                session.install(None);
            }
            Ok(json!({}))
        }
    }
}

fn lossy(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn invalid(field: &str, message: &str) -> CmdError {
    CmdError::new(ErrorCode::InvalidParams, message).with_detail("field", field)
}

/// The project folder from `path`: not empty, no NUL, made absolute (no file-system access).
fn project_dir(params: &Map<String, Value>) -> Result<PathBuf, CmdError> {
    let text = params.get("path").and_then(Value::as_str).unwrap_or_default();
    if text.is_empty() {
        return Err(invalid("path", "path: the project folder is empty"));
    }
    if text.contains('\0') {
        return Err(invalid("path", "path: the project folder contains a NUL character"));
    }
    std::path::absolute(text).map_err(|e| CmdError::new(ErrorCode::Io, format!("cannot resolve the path: {e}")).with_detail("path", "path"))
}

/// Roots check, before any existence check: the workspace folder must lie inside the read root
/// and, for `create`, the write root.
fn check_roots(session: &Session, project: &Project, create: bool) -> Result<(), CmdError> {
    let Some(roots) = session.roots() else { return Ok(()) };
    let folder = project.workspace_dir();
    confine(&folder, roots.read())?;
    if create {
        // `create` also writes in the project folder (staging folder, rename).
        confine(project.dir(), roots.write())?;
        confine(&folder, roots.write())?;
    }
    Ok(())
}

/// Whether the roots let a workspace be made in the folder `path` names.
pub(crate) fn may_create(session: &Session, params: &Map<String, Value>) -> Result<(), CmdError> {
    check_roots(session, &Project::new(project_dir(params)?), true)
}

fn writable(session: &Session, dir: &Path) -> bool {
    session.roots().is_none_or(|r| confine(dir, r.write()).is_ok())
}

fn id_error(e: GenError) -> CmdError {
    let reason = match e {
        GenError::Clock => "clock",
        GenError::Entropy => "entropy",
    };
    CmdError::new(ErrorCode::Io, e.to_string()).with_detail("reason", reason)
}

fn create(session: &mut Session, params: &Map<String, Value>) -> CmdResult {
    let dir = project_dir(params)?;
    // A blank name is an absent one; any other is stored trimmed (AT-L0-03-h).
    let name = match params.get("name").and_then(Value::as_str) {
        Some(n) if n.trim().is_empty() => None,
        Some(n) => Some(n.trim().to_string()),
        None => None,
    };
    let project = Project::new(dir);
    check_roots(session, &project, true)?;
    let id = session.next_id().map_err(id_error)?;
    let model = Model { id, name, created: format_created(id.timestamp_ms()), settings: Settings::default() };
    let workspace = Workspace::create(&project, model).map_err(store_error)?;
    let writable = writable(session, workspace.dir());
    let path = lossy(workspace.project_dir());
    session.install(Some(Opened { workspace, writable }));
    Ok(json!({ "workspace": id.to_string(), "path": path }))
}

fn open(session: &mut Session, params: &Map<String, Value>) -> CmdResult {
    let given = project_dir(params)?;
    // The read root decides which candidates may be looked at (rule 18); a refusal of all is
    // `outside_roots`.
    let may_read = |p: &Path| session.roots().is_none_or(|r| confine(p, r.read()).is_ok());
    let Some(project) = Project::locate(&given, may_read) else {
        return Err(CmdError::new(
            ErrorCode::OutsideRoots,
            format!("{}: outside the allowed folders", lossy(&given).chars().take(200).collect::<String>()),
        )
        .with_detail("path", lossy(&given)));
    };
    check_roots(session, &project, false)?;
    let mode = if params.get("readOnly").and_then(Value::as_bool) == Some(true) { OpenMode::ReadOnly } else { OpenMode::ReadWrite };
    let mut workspace = Workspace::open(&project, mode).map_err(store_error)?;
    let writable = writable(session, workspace.dir());
    let mut recovery: Option<Value> = None;
    let mut stale_lock = false;
    let mut busy = false;
    if workspace.read_only().is_none() && writable {
        // One try, no wait (ADR 0008 #10). The lock comes first: recovery and the sweep run only
        // while it is held (ADR 0007 #7). A busy lock means a live writer whose journal is its
        // own: the workspace opens read-write and the next command recovers under the lock.
        match workspace.lock(&me(session.process()), Duration::ZERO) {
            Ok(guard) => {
                stale_lock = guard.stale().is_some();
                // Replay an interrupted multi-file command forward before anything else
                // (ADR 0008 #6), then sweep what no journal names.
                let mut files = DiskFiles(workspace.clone());
                let found = recover(&mut files);
                if found.failed.is_empty() {
                    let rolled_back = sweep(session.roots(), &workspace).map_or(0, |s| s.temporaries);
                    if found.journals > 0 {
                        recovery = Some(json!({ "replayed": found.replayed, "rolledBack": rolled_back, "failed": [] }));
                    }
                } else {
                    recovery = Some(json!({ "replayed": found.replayed, "rolledBack": 0, "failed": found.failed }));
                    workspace = workspace.with_read_only(ReadOnlyReason::Recovery);
                }
                drop(guard);
            }
            Err(LockError::Held { .. }) => busy = true,
            // No locks, or no lock file can be made: read-only, nothing written (AT-L0-11-d).
            Err(_) => workspace = workspace.with_read_only(ReadOnlyReason::NoLock),
        }
    }
    let mut notice = workspace.manifest().notice.clone();
    if recovery.is_none()
        && !busy
        && (workspace.read_only().is_some() || !writable)
        && let Some(targets) = unapplied(&workspace)
    {
        // A handle that may not write never replays (ADR 0008 #11): say what was not applied.
        recovery = Some(json!({ "replayed": 0, "rolledBack": 0, "failed": targets }));
        let text = "An interrupted change was not applied: this workspace is open read-only, so its files may be half changed.";
        notice = Some(notice.map_or_else(|| text.to_string(), |n| format!("{n} {text}")));
    }
    let manifest = workspace.manifest();
    let reason = workspace.read_only().map(|r| r.as_str());
    let mut result = json!({
        "workspace": manifest.workspace.id.to_string(),
        "name": workspace.name(),
        "path": lossy(workspace.project_dir()),
        "readOnly": reason.is_some(),
        "notice": notice,
        "format": manifest.format,
        "staleLock": stale_lock,
    });
    if let Some(map) = result.as_object_mut() {
        if let Some(reason) = reason {
            map.insert("readOnlyReason".to_string(), json!(reason));
        }
        if let Some(recovery) = recovery {
            map.insert("recovery".to_string(), recovery);
        }
    }
    session.install(Some(Opened { workspace, writable }));
    let (conflicts, notices) = session.found_at_open();
    if let Some(map) = result.as_object_mut() {
        map.insert("conflicts".to_string(), json!(conflicts));
        if !notices.is_empty() {
            map.insert("notices".to_string(), Value::Array(notices));
        }
    }
    Ok(result)
}

/// The most notices one open reports.
const NOTICES_MAX: usize = 200;

/// What the user should know about pages (G2-55): a page whose front matter cannot be read. A
/// tree too large to scan gives a `scan_incomplete` notice, and notices over the cap end with a
/// `notices_truncated` notice that counts the dropped ones.
pub(crate) fn notices_of<'a>(unreadable: Result<impl Iterator<Item = (&'a str, &'static str)>, CmdError>) -> Vec<Value> {
    let Ok(unreadable) = unreadable else {
        return vec![
            json!({ "code": "scan_incomplete", "message": "The page tree is too large to scan, so pages with unreadable metadata may not be listed" }),
        ];
    };
    let mut all: Vec<Value> = unreadable
        .map(|(path, reason)| {
            if reason == rescan::BAD_NAME {
                let message = format!("This is not opened because of its name (a colon, a device name or a trailing dot): {path}");
                return json!({ "code": "file_skipped", "message": message, "path": path });
            }
            let message = format!("The metadata of this page could not be read ({reason}): {path}");
            json!({ "code": "front_matter_unreadable", "message": message, "path": path })
        })
        .collect();
    if all.len() > NOTICES_MAX {
        let dropped = all.len() - NOTICES_MAX;
        all.truncate(NOTICES_MAX);
        all.push(json!({ "code": "notices_truncated", "message": "More files cannot be read in full than are listed", "count": dropped }));
    }
    all
}

/// Removes crash leftovers. Staging folders live in the project folder: it is swept only when
/// it is inside the write root.
pub(crate) fn sweep(roots: Option<&Roots>, w: &Workspace) -> Option<Swept> {
    let project_writable = roots.is_none_or(|r| confine(w.project_dir(), r.write()).is_ok());
    if project_writable { w.sweep() } else { w.sweep_workspace() }.ok()
}

/// For a handle that may not write: the targets the journals name (a journal that cannot be
/// read names itself), at most 1,000; `None` when there is no journal.
fn unapplied(workspace: &Workspace) -> Option<Vec<String>> {
    const MAX: usize = 1_000;
    let journals = match workspace.journals() {
        Ok(list) if list.is_empty() => return None,
        Ok(list) => list,
        Err(_) => return Some(vec![JOURNAL_DIR.to_string()]),
    };
    let mut out: Vec<String> = Vec::new();
    let mut listed: std::collections::HashSet<String> = std::collections::HashSet::new();
    for path in &journals {
        let parsed = workspace.read(path).ok().flatten().and_then(|bytes| Journal::parse(&bytes).ok());
        let names: Vec<String> = match parsed {
            Some(j) => j.ops.iter().map(|op| op.path.as_str().to_string()).collect(),
            None => vec![path.as_str().to_string()],
        };
        for name in names {
            if out.len() < MAX && listed.insert(name.clone()) {
                out.push(name);
            }
        }
    }
    Some(out)
}

/// The command error for a store failure (ADR 0005 error table).
pub(crate) fn store_error(e: StoreError) -> CmdError {
    let message = e.to_string();
    match e {
        StoreError::NotFound { path } => CmdError::new(ErrorCode::NotFound, message).with_detail("path", path),
        StoreError::Refused { reason, .. } => {
            CmdError::new(ErrorCode::InvalidParams, message).with_detail("field", "path").with_detail("reason", reason)
        }
        StoreError::Corrupt { path, error } => {
            let mut out = CmdError::new(ErrorCode::Corrupt, message).with_detail("path", path).with_detail("reason", error.reason.as_str());
            if let (CorruptReason::Field, Some(field)) = (error.reason, error.field) {
                out = out.with_detail("field", field);
            }
            out
        }
        StoreError::InvalidPath { path, .. } | StoreError::Io { path, .. } => CmdError::new(ErrorCode::Io, message).with_detail("path", path),
        StoreError::ReadOnly { path } => CmdError::new(ErrorCode::ReadOnly, message).with_detail("path", path),
        StoreError::PathTooLong { path } => CmdError::new(ErrorCode::Io, message).with_detail("path", path).with_detail("reason", "pathTooLong"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Registry;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("notecraft-engine-unit-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    // A newer format opens read-only, and then every mutating command gives `read_only` (even
    // with nothing to undo), while reads keep working.
    #[test]
    fn a_newer_format_is_read_only_before_the_enabled_check() {
        let dir = scratch("newer");
        let ws = dir.join("notecraft");
        let _ = std::fs::create_dir_all(&ws);
        let manifest = "{\"format\": \"notecraft-workspace2\", \"id\": \"01JDX3PA00TQ4W8E2R6Y0ZK1MN\", \"name\": \"n\"}";
        let _ = std::fs::write(ws.join("workspace.json"), manifest);
        let mut session = Session::new(Registry::builtin());
        let opened = session.run("workspace.open", &json!({ "path": dir.to_string_lossy() }), &crate::Actor::app());
        assert_eq!(opened.as_ref().map(|v| v["readOnlyReason"].clone()).ok(), Some(json!("newerFormat")));
        assert!(session.read_only());
        let undo = session.run("edit.undo", &json!({}), &crate::Actor::app());
        assert_eq!(undo.as_ref().err().map(|e| e.code), Some(ErrorCode::ReadOnly));
        assert!(session.run("workspace.info", &json!({}), &crate::Actor::app()).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_scan_that_fails_is_reported_not_silent() {
        let limit = CmdError::new(ErrorCode::Io, "too large").with_detail("reason", "scan_limit");
        let notices = notices_of(Err::<std::iter::Empty<_>, _>(limit));
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0]["code"], json!("scan_incomplete"));
        assert!(notices[0]["message"].is_string());
    }
}
