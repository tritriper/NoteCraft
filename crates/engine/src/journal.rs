//! The intent journal over the `Files` port: the journaled commit, its compensation and the
//! forward replay (SPEC 5.0.6, ADR 0008 #5, #6, #13).

use notecraft_model::IdGen;
use notecraft_store::{
    Actor, JOURNAL_DIR, JOURNAL_MAX_BYTES, JOURNAL_MAX_OPS, Journal, JournalError, JournalOp, OpKind, RelPath, digest, journal_path,
};
use serde_json::json;

use crate::error::{CmdError, ErrorCode};
use crate::files::{FileError, Files};

/// A planned change: what the file holds now and what the commit will leave there.
pub(crate) struct Planned {
    pub path: String,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

/// Why a journal cannot be built.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BuildError {
    /// More operations or bytes than the journal allows.
    TooLarge,
    /// A path, or a temporary, that the journal cannot name.
    InvalidPath(String),
}

/// The longest command id the journal keeps.
const COMMAND_MAX: usize = 256;
/// The most failed paths `recovery.failed` lists.
const FAILED_MAX: usize = 1_000;

/// Whether a journal of `ops` operations and `bytes` bytes is within the bounds of ADR 0008 #7.
pub(crate) fn within_bounds(ops: usize, bytes: usize) -> bool {
    ops <= JOURNAL_MAX_OPS && u64::try_from(bytes).is_ok_and(|b| b <= JOURNAL_MAX_BYTES)
}

fn clip_command(command: &str) -> String {
    let mut end = command.len().min(COMMAND_MAX);
    while end > 0 && !command.is_char_boundary(end) {
        end -= 1;
    }
    command.get(..end).unwrap_or_default().to_string()
}

/// The bytes of the journal of transaction `txid` for the planned changes; `temps[i]` is the
/// staged temporary of `plan[i]` when it writes. The result is parsed back, so recovery will
/// accept what is written.
pub(crate) fn build(txid: &str, command: &str, actor: Option<&Actor>, plan: &[Planned], temps: &[Option<String>]) -> Result<Vec<u8>, BuildError> {
    if !within_bounds(plan.len(), 0) {
        return Err(BuildError::TooLarge);
    }
    if temps.len() != plan.len() {
        return Err(BuildError::InvalidPath(String::new()));
    }
    let mut ops = Vec::with_capacity(plan.len());
    for (p, temp) in plan.iter().zip(temps) {
        let path = RelPath::parse(&p.path).map_err(|_| BuildError::InvalidPath(p.path.clone()))?;
        let kind = match (&p.after, temp) {
            (Some(_), Some(t)) => OpKind::Write { temp: RelPath::parse(t).map_err(|_| BuildError::InvalidPath(t.clone()))? },
            (Some(_), None) => return Err(BuildError::InvalidPath(p.path.clone())),
            (None, _) => OpKind::Delete,
        };
        ops.push(JournalOp { path, kind, before: p.before.as_deref().map(digest), after: p.after.as_deref().map(digest) });
    }
    let bytes = Journal { txid: txid.to_string(), command: clip_command(command), actor: actor.cloned(), ops }.to_bytes();
    if !within_bounds(plan.len(), bytes.len()) {
        return Err(BuildError::TooLarge);
    }
    match Journal::parse(&bytes) {
        Ok(_) => Ok(bytes),
        Err(_) => Err(BuildError::InvalidPath(plan.first().map(|p| p.path.clone()).unwrap_or_default())),
    }
}

fn build_error(e: BuildError) -> CmdError {
    match e {
        BuildError::TooLarge => CmdError::new(ErrorCode::Io, "the command changes too many files or too much to be made safe against a crash")
            .with_detail("reason", "too_large"),
        BuildError::InvalidPath(path) => CmdError::new(ErrorCode::Io, "a path is not a workspace path, or a temporary file is not beside its target")
            .with_detail("reason", "invalid_path")
            .with_detail("path", path.chars().take(200).collect::<String>()),
    }
}

/// Stages the after bytes of every write beside its target; `temps[i]` is `plan[i]`'s temporary.
/// On an error `temps` holds what was staged so far.
fn stage_all(files: &mut dyn Files, plan: &[Planned], temps: &mut Vec<Option<String>>) -> Result<(), FileError> {
    for p in plan {
        match &p.after {
            Some(bytes) => temps.push(Some(files.stage(&p.path, bytes)?)),
            None => temps.push(None),
        }
    }
    Ok(())
}

/// Removes staged temporaries, best effort (the sweep removes what stays).
fn discard(files: &mut dyn Files, temps: &[Option<String>]) {
    for temp in temps.iter().flatten() {
        let _ = files.remove(temp);
    }
}

/// Applies one operation: the rename of its temporary, or the removal of its target.
fn apply_op(files: &mut dyn Files, p: &Planned, temp: Option<&str>) -> Result<(), FileError> {
    match (&p.after, temp) {
        (Some(_), Some(temp)) => files.rename(temp, &p.path),
        (Some(bytes), None) => files.write(&p.path, bytes),
        (None, _) => files.remove(&p.path),
    }
}

/// One journaled transaction, from the plan to the removal of its journal. The state is kept
/// outside the steps so that a failure (or a panic) can be undone from wherever it stopped.
pub(crate) struct Tx {
    pub plan: Vec<Planned>,
    command: String,
    actor: Actor,
    txid: String,
    temps: Vec<Option<String>>,
    /// The journal is written: the commit point is passed.
    committed: bool,
    /// Operations started, the one that failed included.
    started: usize,
}

impl Tx {
    pub(crate) fn new(txid: String, command: &str, actor: Actor, plan: Vec<Planned>) -> Tx {
        Tx { plan, command: clip_command(command), actor, txid, temps: Vec::new(), committed: false, started: 0 }
    }

    /// Stage, write the journal (the commit point), apply, remove the journal. `Ok(true)` when
    /// the journal could be removed; `Ok(false)` leaves a journal whose targets all hold their
    /// after bytes (the next recovery removes it).
    pub(crate) fn run(&mut self, files: &mut dyn Files) -> Result<bool, CmdError> {
        stage_all(files, &self.plan, &mut self.temps)?;
        let bytes = build(&self.txid, &self.command, Some(&self.actor), &self.plan, &self.temps).map_err(build_error)?;
        files.write(&journal_path(&self.txid), &bytes)?;
        self.committed = true;
        for (i, p) in self.plan.iter().enumerate() {
            self.started = i + 1;
            apply_op(files, p, self.temps.get(i).and_then(|t| t.as_deref()))?;
        }
        Ok(files.remove(&journal_path(&self.txid)).is_ok())
    }

    /// Undoes a failed `run`. Before the commit point the temporaries are removed. After it, a
    /// compensating transaction takes the applied targets back (ADR 0008 #13). Returns the error
    /// to report and whether a recovery is still pending.
    pub(crate) fn fail(&mut self, files: &mut dyn Files, ids: &mut IdGen, error: CmdError) -> (CmdError, bool) {
        if !self.committed {
            discard(files, &self.temps);
            return (error, false);
        }
        match self.compensate(files, ids) {
            Ok(pending) => (error, pending),
            Err(unrestored) => {
                let mut e = error;
                e.message = format!("{}; could not restore: {}; the next command or open completes the recovery", e.message, unrestored.join(", "));
                (e.with_detail("unrestored", json!(unrestored)), true)
            }
        }
    }

    /// A second journal takes every target from its after bytes back to its before bytes. It
    /// lists all of them, the ones never applied too: with both journals on disk the replay goes
    /// forward (the first journal completes the change), then back (this one), and must end at
    /// the state before. A target that was never applied already holds its before bytes now, so
    /// applying its operation here changes nothing. A crash anywhere in here recovers to one
    /// side.
    fn compensate(&mut self, files: &mut dyn Files, ids: &mut IdGen) -> Result<bool, Vec<String>> {
        let all: Vec<String> = self.plan.iter().take(self.started).rev().map(|p| p.path.clone()).collect();
        let back: Vec<Planned> =
            self.plan.iter().rev().map(|p| Planned { path: p.path.clone(), before: p.after.clone(), after: p.before.clone() }).collect();
        let txid = ids.generate().map_err(|_| all.clone())?.to_string();
        let mut temps = Vec::new();
        if stage_all(files, &back, &mut temps).is_err() {
            discard(files, &temps);
            return Err(all);
        }
        let Ok(bytes) = build(&txid, &self.command, Some(&self.actor), &back, &temps) else {
            discard(files, &temps);
            return Err(all);
        };
        let path = journal_path(&txid);
        if files.write(&path, &bytes).is_err() {
            discard(files, &temps);
            return Err(all);
        }
        // The compensation is committed. The original journal goes first: with both on disk,
        // recovery would run the original forward before running this one.
        if files.remove(&journal_path(&self.txid)).is_err() {
            return Err(all);
        }
        discard(files, self.temps.get(self.started.saturating_sub(1)..).unwrap_or_default());
        for (i, p) in back.iter().enumerate() {
            if apply_op(files, p, temps.get(i).and_then(|t| t.as_deref())).is_err() {
                return Err(back.iter().skip(i).map(|q| q.path.clone()).collect());
            }
        }
        Ok(files.remove(&path).is_err())
    }
}

/// What a recovery found and did.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Recovered {
    /// Journals found (the unreadable ones included).
    pub journals: usize,
    /// Operations applied.
    pub replayed: u64,
    /// Targets (or journal paths) left alone; at most 1,000.
    pub failed: Vec<String>,
}

impl Recovered {
    fn fail(&mut self, path: &str) {
        if self.failed.len() < FAILED_MAX && !self.failed.iter().any(|p| p == path) {
            self.failed.push(path.chars().take(200).collect());
        }
    }
}

/// Replays the journals forward, in name order (ADR 0008 #6). Each operation is decided by the
/// digest of its target now: at "after" it is skipped; at "before", with a temporary that
/// holds the "after" bytes, it is applied; anything else is left alone and listed. Operations
/// are independent. A journal without a failure is removed; one with a failure is kept with
/// its temporaries, and later journals are not touched. A journal that cannot be read or
/// parsed writes nothing and lists its own path.
pub(crate) fn recover(files: &mut dyn Files) -> Recovered {
    let mut out = Recovered::default();
    let list = match files.journals() {
        Ok(list) => list,
        Err(_) => {
            out.journals = 1;
            out.fail(JOURNAL_DIR);
            return out;
        }
    };
    for path in list {
        let bytes = match files.read(&path) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(_) => {
                out.journals += 1;
                out.fail(&path);
                break;
            }
        };
        out.journals += 1;
        let journal = match Journal::parse(&bytes) {
            Ok(j) => j,
            Err(JournalError::Newer { .. } | JournalError::Corrupt(_)) => {
                out.fail(&path);
                break;
            }
        };
        drop(bytes);
        let mut clean = true;
        for op in &journal.ops {
            match replay_op(files, op) {
                Ok(true) => out.replayed += 1,
                Ok(false) => {}
                Err(()) => {
                    clean = false;
                    out.fail(op.path.as_str());
                }
            }
        }
        if clean && files.remove(&path).is_err() {
            clean = false;
            out.fail(&path);
        }
        if !clean {
            break;
        }
    }
    out
}

/// `Ok(true)` when the operation was applied, `Ok(false)` when its target already holds the
/// after bytes, `Err` when the target must be left alone.
fn replay_op(files: &mut dyn Files, op: &JournalOp) -> Result<bool, ()> {
    let path = op.path.as_str();
    let now = files.read(path).map_err(|_| ())?.as_deref().map(digest);
    if now == op.after {
        return Ok(false);
    }
    if now != op.before {
        return Err(());
    }
    match &op.kind {
        OpKind::Delete => files.remove(path).map_err(|_| ())?,
        OpKind::Write { temp } => {
            let held = files.read(temp.as_str()).map_err(|_| ())?;
            if held.as_deref().map(digest) != op.after {
                return Err(());
            }
            files.rename(temp.as_str(), path).map_err(|_| ())?;
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TXID: &str = "01KB0A1B2C3D4E5F6G7H8J9KMN";

    fn plan(n: usize) -> Vec<Planned> {
        (0..n).map(|i| Planned { path: format!("p{i}.md"), before: None, after: Some(vec![b'x']) }).collect()
    }

    fn temps(n: usize) -> Vec<Option<String>> {
        (0..n).map(|i| Some(format!(".p{i}.md.1-{i}.craft_tmp"))).collect()
    }

    #[test]
    fn the_operation_bound_is_100_000() {
        assert!(within_bounds(100_000, 0));
        assert!(!within_bounds(100_001, 0));
        let at_cap = usize::try_from(JOURNAL_MAX_BYTES).unwrap_or(usize::MAX);
        assert!(within_bounds(1, at_cap));
        assert!(!within_bounds(1, at_cap + 1));
    }

    #[test]
    fn a_journal_of_100_001_operations_is_refused_and_a_small_one_is_built() {
        assert_eq!(build(TXID, "c", None, &plan(100_001), &temps(100_001)), Err(BuildError::TooLarge));
        let head = build(TXID, "c", None, &plan(3), &temps(3)).unwrap_or_default();
        assert_eq!(Journal::parse(&head).map(|j| j.ops.len()), Ok(3));
    }

    #[test]
    fn a_path_or_temporary_the_journal_cannot_name_is_refused() {
        let bad = vec![Planned { path: "../x".to_string(), before: None, after: Some(vec![]) }];
        assert_eq!(build(TXID, "c", None, &bad, &temps(1)), Err(BuildError::InvalidPath("../x".to_string())));
        // A temporary that is not beside its target would let a replay rename a stranger's file.
        let stranger = vec![Some("other/.p0.md.1-1.craft_tmp".to_string())];
        assert!(matches!(build(TXID, "c", None, &plan(1), &stranger), Err(BuildError::InvalidPath(_))));
    }
}
