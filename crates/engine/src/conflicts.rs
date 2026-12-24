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
/// The areas of the commands that edit the content of items: none of them may put markers in a
/// file that had none (SPEC §9.4: NoteCraft never writes them itself).
const CONTENT_AREAS: [&str; 8] = ["attachment", "block", "page", "row", "section", "table", "task", "text"];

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

/// Refuses what `command` staged when it would change or remove a conflicted file, or make a
/// page conflicted. `copy` is the `path` given to `page.delete`: that one file may go when another
/// carries its id. Returns the copies it removes.
pub(crate) fn guard(ctx: &Ctx<'_>, command: &str, copy: Option<&str>) -> Result<Vec<String>, CmdError> {
    // The commit refuses a reserved path without reading anything: nothing to look at here.
    if ctx.staged().iter().any(|(p, _)| is_reserved(p)) {
        return Ok(Vec::new());
    }
    let edits_content = command != SET_MARKDOWN && command.split_once('.').is_some_and(|(area, _)| CONTENT_AREAS.contains(&area));
    let mut changed = Vec::new();
    let mut introduced = None;
    for (path, after) in ctx.staged().iter().filter(|(p, _)| is_page_path(p)) {
        let before = ctx.before(path)?;
        if *after == before {
            continue;
        }
        if edits_content && after.as_deref().is_some_and(marked) && !before.as_deref().is_some_and(marked) {
            introduced = Some(path);
        }
        if let Some(before) = before {
            changed.push((path, before, after.is_none()));
        }
    }
    let mut copies = Vec::new();
    if !changed.is_empty() {
        let duplicated = match ctx.duplicated() {
            Some(set) => set,
            // A context of its own: what the command staged must not change what was there.
            None => duplicated(&scan(&Ctx::new(ctx.session(), ctx.actor().clone()))?),
        };
        for (path, before, removed) in changed {
            let removes_copy = removed && copy == Some(path.as_str()) && duplicated.contains(path);
            if command != SET_MARKDOWN && !removes_copy && marked(&before) {
                return Err(has_markers(path));
            }
            if !removes_copy && duplicated.contains(path) {
                return Err(has_copy(path));
            }
            if removes_copy {
                copies.push(path.clone());
            }
        }
    }
    // After the files that are conflicted already, so that moving one says so.
    if let Some(path) = introduced {
        return Err(CmdError::invalid(
            None,
            format!("{path}: this text holds Git conflict markers, which would make the page conflicted; nothing was written"),
        )
        .with_detail("reason", "conflict_markers")
        .with_detail("path", path.as_str()));
    }
    Ok(copies)
}
