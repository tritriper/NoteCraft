//! `conflict.list` (commands.md §4, US-L1-13): the conflicted files, read from disk. Resolving
//! them in the app is V2; a page with markers is fixed by hand with `page.setMarkdown`.

use serde_json::{Map, Value, json};

use crate::ctx::Ctx;
use crate::error::CmdResult;
use crate::registry::{CommandSpec, Handler};
use crate::rescan;
use crate::schema::ParamsSchema;
use crate::session::Session;

fn enabled(s: &Session) -> Option<&'static str> {
    if s.has_files() { None } else { Some("no_workspace") }
}

/// One entry per file and reason, in path order. `kind` is the kind of item: only pages until
/// databases exist (US-L2).
pub(super) fn list(ctx: &mut Ctx<'_>, _params: &Map<String, Value>) -> CmdResult {
    let view = ctx.session().current_view()?;
    let duplicated = rescan::duplicated(&view);
    let mut found = Vec::new();
    for (path, file) in &view {
        let Some(item) = file.item else { continue };
        let mut add = |reason: &str| found.push(json!({ "item": item.to_string(), "kind": "page", "path": path, "reason": reason }));
        if file.marked {
            add("markers");
        }
        if duplicated.contains(path) {
            add("duplicateId");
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
