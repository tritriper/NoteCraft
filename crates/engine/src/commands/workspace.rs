//! `workspace.create`, `workspace.open`, `workspace.close` and `workspace.info` (ADR 0005).
//! The first three are run by the session (`Handler::Lifecycle`); `info` is an ordinary read;
//! `workspace.rescan` is run by the session too (`Handler::Rescan`, see `rescan`).

use serde_json::{Map, Value, json};

use crate::ctx::{Ctx, no_workspace};
use crate::error::CmdResult;
use crate::registry::{CommandSpec, Handler, Lifecycle};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;

/// Windows' limit for a path, in characters.
const PATH_MAX_CHARS: usize = 32_767;
/// A workspace name, in characters.
const NAME_MAX_CHARS: usize = 1_000;

static CREATE_FIELDS: [Field; 2] = [
    Field { name: "path", kind: Kind::String { max_len: PATH_MAX_CHARS }, required: true, description: "the project folder (must exist)" },
    Field {
        name: "name",
        kind: Kind::String { max_len: NAME_MAX_CHARS },
        required: false,
        description: "the workspace name; defaults to the folder's name",
    },
];

static SAMPLE_FIELDS: [Field; 1] =
    [Field { name: "path", kind: Kind::String { max_len: PATH_MAX_CHARS }, required: true, description: "an empty project folder" }];

static OPEN_FIELDS: [Field; 2] = [
    Field {
        name: "path",
        kind: Kind::String { max_len: PATH_MAX_CHARS },
        required: true,
        description: "the project folder, or its notecraft folder",
    },
    Field { name: "readOnly", kind: Kind::Bool, required: false, description: "open without allowing changes" },
];

static PATH_ITEM: Kind = Kind::String { max_len: 4096 };
static RESCAN_FIELDS: [Field; 1] = [Field {
    name: "paths",
    kind: Kind::Array { items: &PATH_ITEM, max_items: 10_000 },
    required: false,
    description: "only these files or folders, relative to the notecraft folder; absent: everything",
}];

fn always(_: &Session) -> Option<&'static str> {
    None
}

fn info_enabled(s: &Session) -> Option<&'static str> {
    if s.is_open() { None } else { Some("no_workspace") }
}

/// `workspace.info`: what the open workspace is and how many items it holds.
fn info(ctx: &mut Ctx<'_>, _params: &Map<String, Value>) -> CmdResult {
    let ws = ctx.session().workspace().ok_or_else(no_workspace)?;
    let manifest = ws.manifest();
    let counts = ws.count_items();
    let reason = ws.read_only().map(|r| r.as_str());
    let mut out = json!({
        "workspace": manifest.workspace.id.to_string(),
        "name": ws.name(),
        "path": ws.project_dir().to_string_lossy(),
        "pages": counts.map(|c| c.pages),
        "databases": counts.map(|c| c.databases),
        "rows": counts.map(|c| c.rows),
        "readOnly": reason.is_some(),
        "format": manifest.format,
    });
    if let (Some(reason), Some(map)) = (reason, out.as_object_mut()) {
        map.insert("readOnlyReason".to_string(), json!(reason));
    }
    Ok(out)
}

/// `workspace.inspect`: the state of the session: what is open, where the selection is, what can be
/// undone. The app window adds what only it knows.
fn inspect(ctx: &mut Ctx<'_>, params: &Map<String, Value>) -> CmdResult {
    if !ctx.session().is_open() {
        return Ok(json!({ "open": false }));
    }
    let workspace = info(ctx, params)?;
    let conflicts = if ctx.session().has_files() { super::conflict::list(ctx, params)? } else { json!({ "conflicts": [] }) };
    let session = ctx.session();
    let selection = session.selection().map(|s| {
        let cell = s.cell.map(|(row, column)| json!({ "row": row, "column": column }));
        json!({ "page": s.page.to_string(), "block": s.block.to_string(), "from": s.from, "to": s.to, "cell": cell })
    });
    Ok(json!({
        "open": true,
        "workspace": workspace,
        "conflicts": conflicts.get("conflicts").and_then(Value::as_array).map_or(0, Vec::len),
        "selection": selection,
        "canUndo": session.can_undo(),
        "canRedo": session.can_redo(),
    }))
}

pub(crate) fn specs() -> [CommandSpec; 7] {
    [
        CommandSpec {
            id: "workspace.create",
            label: "Create workspace",
            location: "File › New workspace…",
            shortcut: None,
            params: ParamsSchema(&CREATE_FIELDS),
            // It writes files, but outside the commit path and without an undo step (ADR 0005 #3).
            mutates: false,
            enabled: always,
            run: Handler::Lifecycle(Lifecycle::Create),
        },
        CommandSpec {
            id: "workspace.openSample",
            label: "Open the sample workspace",
            location: "File › Sample workspace…",
            shortcut: None,
            params: ParamsSchema(&SAMPLE_FIELDS),
            mutates: false,
            enabled: always,
            run: Handler::Lifecycle(Lifecycle::Sample),
        },
        CommandSpec {
            id: "workspace.open",
            label: "Open workspace",
            location: "File › Open workspace…",
            shortcut: None,
            params: ParamsSchema(&OPEN_FIELDS),
            mutates: false,
            enabled: always,
            run: Handler::Lifecycle(Lifecycle::Open),
        },
        CommandSpec {
            id: "workspace.close",
            label: "Close workspace",
            location: "File › Close workspace",
            shortcut: None,
            params: ParamsSchema::NONE,
            mutates: false,
            enabled: always,
            run: Handler::Lifecycle(Lifecycle::Close),
        },
        CommandSpec {
            id: "workspace.info",
            label: "Workspace info",
            location: "File › Workspace info",
            shortcut: None,
            params: ParamsSchema::NONE,
            mutates: false,
            enabled: info_enabled,
            run: Handler::Apply(info),
        },
        CommandSpec {
            id: "workspace.inspect",
            label: "Describe the open workspace",
            location: "File › Workspace state",
            shortcut: None,
            params: ParamsSchema::NONE,
            mutates: false,
            enabled: always,
            run: Handler::Apply(inspect),
        },
        CommandSpec {
            id: "workspace.rescan",
            label: "Rescan workspace",
            location: "File › Rescan workspace",
            shortcut: None,
            params: ParamsSchema(&RESCAN_FIELDS),
            mutates: false,
            enabled: info_enabled,
            run: Handler::Rescan,
        },
    ]
}
