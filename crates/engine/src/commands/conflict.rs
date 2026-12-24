//! `conflict.list` (commands.md §4, US-L1-13): the conflicted files, read from disk. Resolving
//! them in the app is V2; a page with markers is fixed by hand with `page.setMarkdown`.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use crate::conflicts;
use crate::ctx::Ctx;
use crate::error::CmdResult;
use crate::pages::{Adopted, scan};
use crate::registry::{CommandSpec, Handler};
use crate::schema::ParamsSchema;
use crate::session::Session;

fn enabled(s: &Session) -> Option<&'static str> {
    if s.has_files() { None } else { Some("no_workspace") }
}

/// One entry per file and reason, in path order. `kind` is the kind of item: only pages until
/// databases exist (US-L2).
fn list(ctx: &mut Ctx<'_>, _params: &Map<String, Value>) -> CmdResult {
    let tree = scan(ctx)?;
    let duplicated: HashSet<String> = conflicts::duplicated(&tree);
    let mut found = Vec::new();
    for page in tree.pages.iter().filter(|p| p.adopted != Some(Adopted::Folder)) {
        let mut add = |reason: &str| found.push(json!({ "item": page.id.to_string(), "kind": "page", "path": page.path, "reason": reason }));
        if ctx.session().holds_markers(&page.path) {
            add("markers");
        }
        if duplicated.contains(&page.path) {
            add("duplicate_id");
        }
    }
    Ok(json!({ "conflicts": found }))
}

pub(crate) fn specs() -> [CommandSpec; 1] {
    [CommandSpec {
        id: "conflict.list",
        label: "List conflicts",
        location: "Conflicts",
        shortcut: None,
        params: ParamsSchema::NONE,
        mutates: false,
        enabled,
        run: Handler::Apply(list),
    }]
}
