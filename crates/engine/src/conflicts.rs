//! The one place that says whether a file is conflicted (file-format §11): it holds Git conflict
//! markers, or another file carries its id. Every command's changes pass through [`guard`], so a
//! conflicted file is never damaged by a command that forgot to look.

use std::collections::{HashMap, HashSet};

use notecraft_md::frontmatter;
use notecraft_model::Id;
use notecraft_store::is_reserved;

use crate::ctx::Ctx;
use crate::error::{CmdError, ErrorCode};
use crate::pages::{Adopted, Tree, scan};
use crate::rescan::is_page_path;

/// The only command that may write a file holding markers.
const SET_MARKDOWN: &str = "page.setMarkdown";

pub(crate) fn marked(bytes: &[u8]) -> bool {
    frontmatter::has_conflict_markers(&String::from_utf8_lossy(bytes))
}

/// The files of each id that more than one file carries. One pass.
fn groups(tree: &Tree) -> HashMap<Id, Vec<&str>> {
    let mut by_id: HashMap<Id, Vec<&str>> = HashMap::new();
    for page in tree.pages.iter().filter(|p| p.adopted != Some(Adopted::Folder)) {
        by_id.entry(page.id).or_default().push(page.path.as_str());
    }
    by_id.retain(|_, paths| paths.len() > 1);
    by_id
}

/// The paths of the files whose id is not theirs alone.
pub(crate) fn duplicated(tree: &Tree) -> HashSet<String> {
    groups(tree).into_values().flatten().map(str::to_string).collect()
}

/// `conflict`: `path` holds markers.
pub(crate) fn has_markers(path: &str) -> CmdError {
    CmdError::new(ErrorCode::Conflict, format!("{path} has conflict markers; an ordinary command never changes it"))
        .with_detail("reason", "conflicted")
        .with_detail("path", path)
}

fn has_copy(path: &str) -> CmdError {
    CmdError::new(ErrorCode::Conflict, format!("another file carries the id of {path}; nothing was changed"))
        .with_detail("reason", "duplicate_id")
        .with_detail("path", path)
}

/// Refuses what `command` staged when it would change or remove a conflicted file. `copy` is
/// `page.delete` with a `path`: it may remove one copy of a duplicated id.
pub(crate) fn guard(ctx: &Ctx<'_>, command: &str, copy: bool) -> Result<(), CmdError> {
    // The commit refuses a reserved path without reading anything: nothing to look at here.
    if ctx.staged().iter().any(|(p, _)| is_reserved(p)) {
        return Ok(());
    }
    let mut changed = Vec::new();
    for (path, after) in ctx.staged().iter().filter(|(p, _)| is_page_path(p)) {
        if let Some(before) = ctx.before(path)?
            && after.as_ref() != Some(&before)
        {
            changed.push((path, before, after.is_none()));
        }
    }
    if changed.is_empty() {
        return Ok(());
    }
    let duplicated = match ctx.duplicated() {
        Some(set) => set,
        // A context of its own: what the command staged must not change what was there.
        None => duplicated(&scan(&Ctx::new(ctx.session(), ctx.actor().clone()))?),
    };
    for (path, before, removed) in changed {
        let removes_copy = copy && removed && duplicated.contains(path);
        if command != SET_MARKDOWN && !removes_copy && marked(&before) {
            return Err(has_markers(path));
        }
        if !removes_copy && duplicated.contains(path) {
            return Err(has_copy(path));
        }
    }
    Ok(())
}
