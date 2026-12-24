//! The change feed (SPEC §5.0.7): one record for every change to an item, whether a command made
//! it or it was noticed on disk. Internal in v1 (no command, no file) and bounded: the oldest
//! records go first.

use std::collections::{HashMap, HashSet, VecDeque};

use notecraft_model::Id;
use notecraft_store::Actor;

use crate::rescan::Seen;

/// The most records kept.
const FEED_MAX: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Created,
    Changed,
    Moved,
    Trashed,
    Restored,
    Deleted,
    Conflicted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeRecord {
    pub item: Id,
    pub change: ChangeKind,
    /// Where the item's file is now (where it was, for a deletion).
    pub path: String,
    pub rev_before: Option<String>,
    pub rev_after: Option<String>,
    /// Who ran the command; `None`: the change was made outside this session ("external").
    pub actor: Option<Actor>,
    /// Milliseconds since the Unix epoch.
    pub at_ms: u64,
}

/// One file before and after.
pub(crate) type FileChange = (String, Option<Seen>, Option<Seen>);

#[derive(Debug, Default)]
pub(crate) struct Feed {
    records: VecDeque<ChangeRecord>,
    /// How many changes made outside were ever recorded: it only grows.
    external: u64,
}

impl Feed {
    pub fn records(&self) -> Vec<ChangeRecord> {
        self.records.iter().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.records.clear();
    }

    /// Adds the records of one batch of file changes: a file that leaves one path and appears at
    /// another with the same id is one `moved`.
    /// `doubled`: the files that now carry an id another file has.
    pub fn record(&mut self, files: Vec<FileChange>, actor: Option<&Actor>, at_ms: u64, doubled: &HashSet<String>) {
        let mut gone: HashMap<Id, Vec<usize>> = HashMap::new();
        for (i, (_, before, after)) in files.iter().enumerate() {
            if after.is_none()
                && let Some(id) = before.as_ref().and_then(|s| s.item)
            {
                gone.entry(id).or_default().push(i);
            }
        }
        // For each new file, the removed one it is the move of.
        let moved: HashMap<usize, usize> = files
            .iter()
            .enumerate()
            .filter(|(_, (_, before, _))| before.is_none())
            .filter_map(|(i, (_, _, after))| Some((i, gone.get_mut(&after.as_ref()?.item?)?.pop()?)))
            .collect();
        let consumed: HashSet<usize> = moved.values().copied().collect();
        for (i, (path, before, after)) in files.iter().enumerate() {
            if consumed.contains(&i) {
                continue;
            }
            let before = match moved.get(&i) {
                Some(from) => files.get(*from).and_then(|f| f.1.as_ref()),
                None => before.as_ref(),
            };
            let after = after.as_ref();
            let Some(item) = after.or(before).and_then(|s| s.item) else { continue };
            // A file whose id changed is another item: the old one went.
            if let (Some(old), Some(new)) = (before, after)
                && let Some(old_id) = old.item.filter(|o| Some(*o) != new.item)
            {
                self.push(ChangeRecord {
                    item: old_id,
                    change: ChangeKind::Deleted,
                    path: path.clone(),
                    rev_before: old.rev.clone(),
                    rev_after: None,
                    actor: actor.cloned(),
                    at_ms,
                });
                self.push(ChangeRecord {
                    item,
                    change: ChangeKind::Created,
                    path: path.clone(),
                    rev_before: None,
                    rev_after: new.rev.clone(),
                    actor: actor.cloned(),
                    at_ms,
                });
                continue;
            }
            let change = match (before, after) {
                (_, Some(new)) if new.marked && !before.is_some_and(|b| b.marked) => ChangeKind::Conflicted,
                _ if moved.contains_key(&i) => ChangeKind::Moved,
                (None, Some(_)) if doubled.contains(path) => ChangeKind::Conflicted,
                (None, _) => ChangeKind::Created,
                (_, None) => ChangeKind::Deleted,
                (Some(old), Some(new)) if new.trashed && !old.trashed => ChangeKind::Trashed,
                (Some(old), Some(new)) if old.trashed && !new.trashed => ChangeKind::Restored,
                _ => ChangeKind::Changed,
            };
            self.push(ChangeRecord {
                item,
                change,
                path: path.clone(),
                rev_before: before.and_then(|s| s.rev.clone()),
                rev_after: after.and_then(|s| s.rev.clone()),
                actor: actor.cloned(),
                at_ms,
            });
        }
    }

    pub fn external(&self) -> u64 {
        self.external
    }

    fn push(&mut self, record: ChangeRecord) {
        if record.actor.is_none() {
            self.external += 1;
        }
        self.records.push_back(record);
        while self.records.len() > FEED_MAX {
            self.records.pop_front();
        }
    }
}
