//! `search.query` (commands.md §4, US-L1-10). `workspace.rescan` is declared here too and run by
//! the session.

use notecraft_search::{Options, Query};
use serde_json::{Map, Value, json};

use crate::ctx::Ctx;
use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::registry::{CommandSpec, Handler, Lifecycle};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;

const LIMIT_DEFAULT: u64 = 20;
const LIMIT_MAX: i64 = 200;
/// The longest search text, in characters.
const TEXT_MAX: usize = 1_000;

static QUERY_FIELDS: [Field; 5] = [
    Field { name: "text", kind: Kind::String { max_len: TEXT_MAX }, required: true, description: "words that must all match; \"…\" a phrase" },
    Field { name: "limit", kind: Kind::Integer { min: 1, max: LIMIT_MAX }, required: false, description: "results, default 20" },
    Field { name: "scope", kind: Kind::Enum(&["all", "titles"]), required: false, description: "all (default) or titles only" },
    Field { name: "database", kind: Kind::Id, required: false, description: "not supported yet (databases are L2)" },
    Field { name: "includeTrashed", kind: Kind::Bool, required: false, description: "also find pages in the trash" },
];
static RESCAN_FIELDS: [Field; 1] = [Field {
    name: "paths",
    kind: Kind::Array { items: &Kind::String { max_len: 4096 }, max_items: 10_000 },
    required: false,
    description: "page files to read again, relative to the notecraft folder; absent: all",
}];

fn enabled(s: &Session) -> Option<&'static str> {
    if s.has_files() { None } else { Some("no_workspace") }
}

fn query(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let text = p.get("text").and_then(Value::as_str).unwrap_or_default();
    if text.trim().is_empty() {
        return Err(CmdError::invalid(Some("text"), "text: there is nothing to search for"));
    }
    if p.contains_key("database") {
        return Err(CmdError::new(ErrorCode::Unsupported, "searching one database is not supported yet").with_detail("field", "database"));
    }
    let limit = p.get("limit").and_then(Value::as_u64).unwrap_or(LIMIT_DEFAULT);
    let options = Options {
        titles_only: p.get("scope").and_then(Value::as_str) == Some("titles"),
        limit: usize::try_from(limit).unwrap_or_default().min(LIMIT_MAX as usize),
    };
    let include_trashed = p.get("includeTrashed").and_then(Value::as_bool).unwrap_or(false);
    let results = crate::search::query(ctx, &Query::parse(text), options, include_trashed)?;
    Ok(json!({ "results": results }))
}

pub(crate) fn specs() -> [CommandSpec; 2] {
    [
        CommandSpec {
            id: "search.query",
            label: "Search",
            location: "Edit › Search",
            shortcut: None,
            params: ParamsSchema(&QUERY_FIELDS),
            mutates: false,
            enabled,
            run: Handler::Apply(query),
        },
        CommandSpec {
            id: "workspace.rescan",
            label: "Rescan workspace",
            location: "File › Rescan workspace",
            shortcut: None,
            params: ParamsSchema(&RESCAN_FIELDS),
            mutates: false,
            enabled,
            run: Handler::Lifecycle(Lifecycle::Rescan),
        },
    ]
}
