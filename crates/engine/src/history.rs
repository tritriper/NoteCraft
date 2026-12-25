//! Undo and redo stacks of file snapshots (ADR 0003 #5, #7).

use std::collections::{BTreeSet, HashSet, VecDeque};

use notecraft_store::Actor;

use crate::blocks::Selection;

/// The most steps kept; the oldest are dropped first.
pub const UNDO_LIMIT: usize = 1000;
/// The most bytes of file contents the history holds (SPEC 5.0.2); the newest step is kept
/// whatever its size.
pub(crate) const UNDO_BYTES_MAX: usize = 256 << 20;

/// One file changed by a step: its bytes before and after (`None` = absent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    pub path: String,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

/// One command's effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Step {
    pub command: String,
    pub actor: Actor,
    pub changes: Vec<Change>,
    /// The selection before the command and after it: undo and redo give it back when the command
    /// moved it, so typing goes on where it was.
    pub selection: (Option<Selection>, Option<Selection>),
    /// The files it removed as copies of a duplicated id (`page.delete` with `path`).
    pub copies: Vec<String>,
}

impl Step {
    fn bytes(&self) -> usize {
        let len = |b: &Option<Vec<u8>>| b.as_ref().map_or(0, Vec::len);
        self.changes.iter().fold(0, |n, c| n.saturating_add(c.path.len()).saturating_add(len(&c.before)).saturating_add(len(&c.after)))
    }
}

/// What `Session::history` shows of an undo step: its command and who made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub command: String,
    pub actor: Actor,
}

#[derive(Debug, Default)]
pub(crate) struct History {
    pub undo: VecDeque<Step>,
    pub redo: VecDeque<Step>,
    /// Steps were dropped to stay within the bounds; `told` once it was said.
    trimmed: bool,
    told: bool,
}

fn bounded_push(stack: &mut VecDeque<Step>, step: Step) {
    stack.push_back(step);
    while stack.len() > UNDO_LIMIT {
        stack.pop_front();
    }
}

impl History {
    /// Records a new step and clears redo. An empty step is ignored.
    pub fn push(&mut self, step: Step) {
        if step.changes.is_empty() {
            return;
        }
        self.redo.clear();
        self.undo.push_back(step);
        self.trim();
    }

    /// Drops the oldest undo steps until the history is within its bounds.
    fn trim(&mut self) {
        let mut bytes = self.undo.iter().fold(0usize, |n, s| n.saturating_add(s.bytes()));
        while self.undo.len() > UNDO_LIMIT || (self.undo.len() > 1 && bytes > UNDO_BYTES_MAX) {
            let Some(old) = self.undo.pop_front() else { break };
            bytes = bytes.saturating_sub(old.bytes());
            self.trimmed = true;
        }
    }

    /// Whether to say now that old steps were dropped: true once, the first time.
    pub fn take_trim_notice(&mut self) -> bool {
        let now = self.trimmed && !self.told;
        self.told |= now;
        now
    }

    /// Joins `step` to the newest undo step: the files keep the older step's bytes before and take
    /// this step's bytes after. An empty step is ignored; with no older step it is pushed.
    pub fn merge_last(&mut self, step: Step) {
        if step.changes.is_empty() {
            return;
        }
        let Some(last) = self.undo.back_mut() else { return self.push(step) };
        self.redo.clear();
        last.selection.1 = step.selection.1;
        last.copies.extend(step.copies);
        for c in step.changes {
            match last.changes.iter_mut().find(|l| l.path == c.path) {
                Some(l) => l.after = c.after,
                None => last.changes.push(c),
            }
        }
        self.trim();
    }

    /// Drops the steps that touch one of `paths`, and those that share a file with a dropped
    /// step further along the stack: they could no longer run.
    /// Returns the paths of `paths` that a dropped step touched.
    pub fn drop_touching(&mut self, paths: &HashSet<String>) -> BTreeSet<String> {
        let mut hit = BTreeSet::new();
        for stack in [&mut self.undo, &mut self.redo] {
            let mut gone = paths.clone();
            let mut kept = VecDeque::with_capacity(stack.len());
            // The back of a stack runs first.
            while let Some(step) = stack.pop_back() {
                if step.changes.iter().any(|c| gone.contains(&c.path)) {
                    hit.extend(step.changes.iter().filter(|c| paths.contains(&c.path)).map(|c| c.path.clone()));
                    gone.extend(step.changes.into_iter().map(|c| c.path));
                } else {
                    kept.push_front(step);
                }
            }
            *stack = kept;
        }
        hit
    }

    /// Moves the newest undo step to redo.
    pub fn undone(&mut self) {
        if let Some(s) = self.undo.pop_back() {
            bounded_push(&mut self.redo, s);
        }
    }

    /// Moves the newest redo step back to undo.
    pub fn redone(&mut self) {
        if let Some(s) = self.redo.pop_back() {
            bounded_push(&mut self.undo, s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(n: usize) -> Step {
        Step {
            command: "x.y".into(),
            actor: Actor::app(),
            changes: vec![Change { path: format!("{n}"), before: None, after: Some(vec![1]) }],
            selection: (None, None),
            copies: vec![],
        }
    }

    #[test]
    fn push_clears_redo_and_ignores_empty_steps() {
        let mut h = History::default();
        h.push(step(1));
        h.undone();
        assert_eq!(h.redo.len(), 1);
        h.push(Step { command: "x.y".into(), actor: Actor::app(), changes: vec![], selection: (None, None), copies: vec![] });
        assert_eq!(h.redo.len(), 1);
        h.push(step(2));
        assert!(h.redo.is_empty());
    }

    #[test]
    fn bounded() {
        let mut h = History::default();
        for i in 0..UNDO_LIMIT + 3 {
            h.push(step(i));
        }
        assert_eq!(h.undo.len(), UNDO_LIMIT);
        assert_eq!(h.undo.front().and_then(|s| s.changes.first()).map(|c| c.path.as_str()), Some("3"));
    }

    /// A step holding `n` bytes, its one-byte path included.
    fn sized(n: usize) -> Step {
        let mut s = step(0);
        if let Some(c) = s.changes.first_mut() {
            // Zeroed memory that is never touched costs no real memory.
            c.after = Some(vec![0; n - 1]);
        }
        s
    }

    #[test]
    fn bounded_to_256_mib_and_the_last_step_is_always_kept() {
        let mut h = History::default();
        h.push(sized(UNDO_BYTES_MAX / 2));
        h.push(sized(UNDO_BYTES_MAX / 2));
        assert_eq!((h.undo.len(), h.take_trim_notice()), (2, false));
        h.push(sized(2));
        assert_eq!((h.undo.len(), h.take_trim_notice(), h.take_trim_notice()), (2, true, false));
        h.push(sized(UNDO_BYTES_MAX + 1));
        assert_eq!(h.undo.len(), 1);
    }
}
