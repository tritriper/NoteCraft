//! What a command handler sees: reads that include its own staged changes, and staging.

use std::cell::RefCell;
use std::collections::HashSet;

use notecraft_model::{Clock, Id, SystemClock};
use notecraft_store::Actor;

use crate::blocks::Typing;
use crate::conflicts;
use crate::error::{CmdError, ErrorCode};
use crate::files::{DirEntry, EntryKind};
use crate::pages::Tree;
use crate::rescan::Noticed;
use crate::session::Session;

/// A staged change: `Some(bytes)` writes, `None` removes.
pub(crate) type Staged = (String, Option<Vec<u8>>);

/// The handler's view of the session. Nothing is written until the handler returns `Ok` and the
/// session commits.
pub struct Ctx<'a> {
    session: &'a Session,
    actor: Actor,
    staged: Vec<Staged>,
    typing: Option<Typing>,
    mid: Option<Staged>,
    /// The files whose id another file carries too, as the last scan of the command saw them.
    duplicated: RefCell<Option<HashSet<String>>>,
    /// The files read that were not what the session last saw of them: changed outside.
    noticed: RefCell<Vec<Noticed>>,
}

impl<'a> Ctx<'a> {
    pub(crate) fn new(session: &'a Session, actor: Actor) -> Ctx<'a> {
        Ctx { session, actor, staged: Vec::new(), typing: None, mid: None, duplicated: RefCell::new(None), noticed: RefCell::new(Vec::new()) }
    }

    /// Marks the command's undo step as typing (it may join the previous typing step).
    pub(crate) fn set_typing(&mut self, t: Typing) {
        self.typing = Some(t);
    }

    /// The file's bytes in between the two undo steps of a command that makes two (a Markdown
    /// shortcut: the typed characters, then the conversion).
    pub(crate) fn set_mid(&mut self, path: &str, bytes: &[u8]) {
        self.mid = Some((path.to_string(), Some(bytes.to_vec())));
    }

    pub(crate) fn take_extra(&mut self) -> (Option<Typing>, Option<Staged>) {
        (self.typing.take(), self.mid.take())
    }

    /// Who made the call. A handler never writes it into an item file (SPEC 5.0.2); the change feed
    /// reads it from here later.
    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    /// Reads a file, seeing the changes this command staged so far and, in a batch, those of the
    /// commands before it.
    pub fn read(&self, path: &str) -> Result<Option<Vec<u8>>, CmdError> {
        if let Some((_, v)) = self.staged.iter().rev().find(|(p, _)| p == path) {
            return Ok(v.clone());
        }
        if let Some(v) = self.session.pending_read(path) {
            return Ok(v);
        }
        match self.session.files() {
            Some(f) => {
                let bytes = f.read(path)?;
                // What the commit's hash check compares against (ADR 0008 #4).
                self.session.note_seen(path, bytes.as_deref());
                if let Some(found) = self.session.changed_outside(path, bytes.as_deref()) {
                    self.noticed.borrow_mut().push(found);
                }
                Ok(bytes)
            }
            None => Err(no_workspace()),
        }
    }

    /// The first `max` bytes of a file, seeing staged changes like `read`, without recording
    /// what was seen (a scan reads many files it never changes).
    pub fn peek(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, CmdError> {
        let cut = |mut b: Vec<u8>| {
            b.truncate(max);
            b
        };
        if let Some((_, v)) = self.staged.iter().rev().find(|(p, _)| p == path) {
            return Ok(v.clone().map(cut));
        }
        if let Some(v) = self.session.pending_read(path) {
            return Ok(v.map(cut));
        }
        match self.session.files() {
            Some(f) => Ok(f.read_head(path, max)?),
            None => Err(no_workspace()),
        }
    }

    /// The entries of a folder in name order, as they will be once this command (and, in a
    /// batch, the commands before it) is committed: staged writes appear, staged removals vanish.
    /// A folder that only a staged write implies is listed as a folder.
    pub fn list(&self, folder: &str) -> Result<Vec<DirEntry>, CmdError> {
        let mut entries = match self.session.files() {
            Some(f) => f.list(folder)?,
            None => return Err(no_workspace()),
        };
        let mut changes: Vec<(String, bool)> = self.session.pending_changes();
        changes.extend(self.staged.iter().map(|(p, v)| (p.clone(), v.is_some())));
        let prefix = format!("{folder}/");
        for (path, written) in changes {
            let Some(rest) = path.strip_prefix(&prefix) else { continue };
            let (name, kind) = match rest.split_once('/') {
                Some((dir, _)) => (dir, EntryKind::Dir),
                None => (rest, EntryKind::File),
            };
            if name.is_empty() {
                continue;
            }
            let at = entries.iter().position(|e| e.name == name);
            match (written, kind, at) {
                (true, _, None) => entries.push(DirEntry { name: name.to_string(), kind }),
                (false, EntryKind::File, Some(i)) if entries.get(i).is_some_and(|e| e.kind == EntryKind::File) => {
                    entries.remove(i);
                }
                _ => {}
            }
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    /// The next id of the session.
    pub fn new_id(&self) -> Result<Id, CmdError> {
        self.session.next_id().map_err(|e| CmdError::new(ErrorCode::Io, e.to_string()).with_detail("reason", "id"))
    }

    /// Milliseconds since the Unix epoch now.
    pub fn now_ms(&self) -> Result<u64, CmdError> {
        SystemClock.now_ms().ok_or_else(|| CmdError::new(ErrorCode::Io, "no usable clock").with_detail("reason", "clock"))
    }

    pub(crate) fn take_noticed(&self) -> Vec<Noticed> {
        std::mem::take(&mut *self.noticed.borrow_mut())
    }

    pub(crate) fn note_scanned(&self, tree: &Tree) {
        *self.duplicated.borrow_mut() = Some(conflicts::duplicated(tree));
    }

    pub(crate) fn duplicated(&self) -> Option<HashSet<String>> {
        self.duplicated.borrow().clone()
    }

    pub(crate) fn staged(&self) -> &[Staged] {
        &self.staged
    }

    /// The bytes of a file as they are before this command (in a batch, after the commands
    /// before it).
    pub(crate) fn before(&self, path: &str) -> Result<Option<Vec<u8>>, CmdError> {
        if let Some(v) = self.session.pending_read(path) {
            return Ok(v);
        }
        Ok(self.session.files().ok_or_else(no_workspace)?.read(path)?)
    }

    /// Stages a write.
    pub fn write(&mut self, path: &str, bytes: &[u8]) {
        self.staged.push((path.to_string(), Some(bytes.to_vec())));
    }

    /// Stages a removal.
    pub fn remove(&mut self, path: &str) {
        self.staged.push((path.to_string(), None));
    }

    pub fn session(&self) -> &Session {
        self.session
    }

    /// The staged changes, the last one per path winning, in order of first staging.
    pub(crate) fn into_staged(self) -> Vec<Staged> {
        let mut out: Vec<Staged> = Vec::new();
        for (p, v) in self.staged {
            match out.iter_mut().find(|(q, _)| *q == p) {
                Some(slot) => slot.1 = v,
                None => out.push((p, v)),
            }
        }
        out
    }
}

pub(crate) fn no_workspace() -> CmdError {
    CmdError::new(ErrorCode::Disabled, "no workspace is open").with_detail("reason", "no_workspace")
}
