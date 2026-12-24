//! The sweep of crash leftovers (ADR 0008 #8): craft-atomic temporaries that no journal names
//! and staging folders of a killed `create`. Best effort; links are never followed.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::Path;

use crate::journal::{JOURNAL_DIR, JOURNAL_MAX_BYTES, JOURNALS_MAX, Journal, OpKind, is_journal_name};

const MAX_DEPTH: usize = 64;
const MAX_ENTRIES: u64 = 1_000_000;
const TEMP_SUFFIX: &str = ".craft_tmp";
const STAGING_PREFIX: &str = ".notecraft-new.";

/// What a sweep did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Swept {
    /// Leftovers removed, staging folders included.
    pub removed: u64,
    /// Temporaries removed: the leftovers of uncommitted transactions (`rolledBack`).
    pub temporaries: u64,
    /// `false` when a bound (depth or entry count) cut the walk short.
    pub complete: bool,
}

/// `.<name>.<pid>-<n>.craft_tmp`, the name craft-atomic gives a temporary file.
pub(crate) fn is_temp_name(name: &str) -> bool {
    let Some(inner) = name.strip_suffix(TEMP_SUFFIX) else { return false };
    let Some(inner) = inner.strip_prefix('.') else { return false };
    let Some((stem, counter)) = inner.rsplit_once('.') else { return false };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match counter.split_once('-') {
        Some((pid, n)) => !stem.is_empty() && digits(pid) && digits(n),
        None => false,
    }
}

/// `.notecraft-new.<id>.craft_tmp`, the staging folder of `Workspace::create`.
fn is_staging_name(name: &str) -> bool {
    name.len() > STAGING_PREFIX.len() + TEMP_SUFFIX.len() && name.starts_with(STAGING_PREFIX) && name.ends_with(TEMP_SUFFIX)
}

/// Removes the staging folders of killed creates inside `project`. Returns how many went.
pub(crate) fn remove_staging(project: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(project) else { return 0 };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        // `DirEntry::file_type` does not follow links: a link is never a folder here.
        if is_staging_name(name) && entry.file_type().is_ok_and(|t| t.is_dir()) && fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// The workspace paths of the temporaries the journals in `dir` name; `None` when any journal
/// cannot be read or parsed, or there are more than the listing bound: every temporary may then
/// hold bytes recovery needs.
fn named_temporaries(dir: &Path) -> Option<HashSet<String>> {
    let real_dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir());
    let journal = dir.join(JOURNAL_DIR);
    if !real_dir(&dir.join(".local")) || !real_dir(&journal) {
        return Some(HashSet::new());
    }
    let entries = fs::read_dir(&journal).ok()?;
    let mut named = HashSet::new();
    let mut count = 0usize;
    for entry in entries {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !is_journal_name(name) || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        count += 1;
        if count > JOURNALS_MAX {
            return None;
        }
        let mut bytes = Vec::new();
        fs::File::open(entry.path()).ok()?.take(JOURNAL_MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
        let parsed = Journal::parse(&bytes).ok()?;
        for op in parsed.ops {
            if let OpKind::Write { temp } = op.kind {
                named.insert(temp.as_str().to_string());
            }
        }
    }
    Some(named)
}

/// The sweep of a workspace folder `dir`; with `project` also the staging folders of that
/// project folder (never the parent of `dir`, which differs when `notecraft` is a link).
pub(crate) fn sweep(dir: &Path, project: Option<&Path>) -> Swept {
    let mut removed = 0;
    let mut temporaries = 0;
    if let Some(project) = project {
        removed += remove_staging(project);
    }
    let named = named_temporaries(dir);
    let mut complete = true;
    let mut seen: u64 = 0;
    let mut stack = vec![(dir.to_path_buf(), String::new(), 0usize)];
    'walk: while let Some((folder, rel, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_ENTRIES {
                complete = false;
                break 'walk;
            }
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if kind.is_dir() {
                // Dot folders belong to other tools or to later versions (file-format §9.2), and
                // `.cache/` is rebuildable and not ours to clean (ADR 0008 #1). Only `.local/`,
                // where this version writes, is swept.
                if name.starts_with('.') && !(depth == 0 && name == ".local") {
                    continue;
                }
                if depth + 1 > MAX_DEPTH {
                    complete = false;
                } else {
                    stack.push((entry.path(), format!("{rel}{name}/"), depth + 1));
                }
            } else if kind.is_file()
                && is_temp_name(name)
                && named.as_ref().is_some_and(|n| !n.contains(&format!("{rel}{name}")))
                && fs::remove_file(entry.path()).is_ok()
            {
                removed += 1;
                temporaries += 1;
            }
        }
    }
    Swept { removed, temporaries, complete }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_names_follow_the_craft_atomic_pattern() {
        assert!(is_temp_name(".a.md.123-4.craft_tmp"));
        assert!(is_temp_name("..x.1-2.craft_tmp"));
        for no in ["a.craft_tmp", ".a.craft_tmp", ".a.1.craft_tmp", ".a.x-2.craft_tmp", ".a.1-.craft_tmp", "..1-2.craft_tmp", ".a.1-2"] {
            assert!(!is_temp_name(no), "{no}");
        }
    }
}
