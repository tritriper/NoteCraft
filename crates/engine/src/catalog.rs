//! The parity catalog: which feature rows are covered by registered commands.

use crate::registry::Registry;

/// One catalog row (our own wording).
#[derive(Debug, Clone, Copy)]
pub struct Row {
    pub feature: &'static str,
    pub mode: &'static str,
    pub lot: &'static str,
    pub summary: &'static str,
    /// Command ids that cover the row; empty = not command-backed yet.
    pub commands: &'static [&'static str],
}

/// Every feature of the catalog, grouped by lot (our own wording). A row is covered when it names
/// at least one command and every command it names is registered and enabled: headless ids in a
/// headless session ([`covered`]), `ui.*` ids in an off-screen UI session ([`coverage`]); `ui.*`
/// ids belong to `ui-egui`, which the engine cannot see, so the caller says which are enabled.
pub const ROWS: &[Row] = &[
    Row { feature: "F-WS-01", mode: "all", lot: "L0", summary: "Create a workspace in a project folder", commands: &["workspace.create"] },
    Row {
        feature: "F-WS-02",
        mode: "all",
        lot: "L0",
        summary: "Open, close and describe a workspace; validate the manifest",
        commands: &["workspace.open", "workspace.close", "workspace.info"],
    },
    Row { feature: "F-WS-03", mode: "all", lot: "L0", summary: "Stable ids (UUIDv7, base32) that survive renames, moves and merges", commands: &[] },
    Row { feature: "F-WS-04", mode: "all", lot: "L0", summary: "Project access behind one interface (`.craft` pending)", commands: &[] },
    Row { feature: "F-CMD-01", mode: "all", lot: "L0", summary: "Command registry: every action is a `CommandSpec` dispatched by id", commands: &[] },
    Row { feature: "F-CMD-02", mode: "all", lot: "L0", summary: "Undo and redo, one step per command", commands: &["edit.undo", "edit.redo"] },
    Row { feature: "F-CMD-03", mode: "all", lot: "L0", summary: "Structured errors; a failed command changes nothing", commands: &[] },
    Row { feature: "F-CMD-04", mode: "all", lot: "L0", summary: "Hostile-parameter sweep over every command", commands: &[] },
    Row { feature: "F-AG-01", mode: "all", lot: "L0", summary: "CLI: `run`, `commands`, `mcp`, `--version`", commands: &[] },
    Row {
        feature: "F-AG-02",
        mode: "all",
        lot: "L0",
        summary: "MCP server with automation roots: `list_commands`, `execute`, `batch`",
        commands: &[],
    },
    Row { feature: "F-AG-03", mode: "all", lot: "L0", summary: "Control channel (loopback, token)", commands: &["ui.inspect"] },
    Row { feature: "F-UI-01", mode: "all", lot: "L0", summary: "App window, off-screen screenshot", commands: &["ui.screenshot"] },
    Row { feature: "F-GT-01", mode: "all", lot: "L0", summary: "Atomic writes; nothing written on open/close", commands: &[] },
    Row { feature: "F-CMD-10", mode: "all", lot: "L0", summary: "Atomic multi-file transactions and crash recovery", commands: &[] },
    Row {
        feature: "F-CMD-11",
        mode: "all",
        lot: "L0",
        summary: "Workspace lock and single engine for app, CLI and MCP",
        commands: &["workspace.open"],
    },
    Row { feature: "F-CMD-12", mode: "all", lot: "L0", summary: "Benchmark harness and synthetic corpus", commands: &[] },
    Row { feature: "F-CMD-13", mode: "all", lot: "L0", summary: "Surface parity test", commands: &[] },
    Row { feature: "F-CMD-14", mode: "P", lot: "L0", summary: "Markdown parser prototype and round-trip corpus", commands: &[] },
    Row { feature: "F-PG-01", mode: "P", lot: "L1", summary: "Create a page (empty or from Markdown)", commands: &["page.create"] },
    Row { feature: "F-PG-02", mode: "P", lot: "L1", summary: "Rename a page (title only; the file name stays)", commands: &["page.rename"] },
    Row {
        feature: "F-PG-03",
        mode: "P",
        lot: "L1",
        summary: "Trash, restore, permanently delete, empty trash",
        commands: &["page.trash", "page.restore", "page.delete", "page.emptyTrash", "ui.trash"],
    },
    Row {
        feature: "F-PG-04",
        mode: "P",
        lot: "L1",
        summary: "Page tree: nest, move, reorder; cycles refused",
        commands: &["page.move", "page.list"],
    },
    Row { feature: "F-PG-05", mode: "P", lot: "L1", summary: "Read a page with its revision", commands: &["page.get"] },
    Row { feature: "F-PG-06", mode: "P", lot: "L1", summary: "Page icon (emoji)", commands: &["page.setIcon"] },
    Row { feature: "F-PG-07", mode: "P", lot: "L1", summary: "Duplicate a page", commands: &["page.duplicate"] },
    Row {
        feature: "F-BL-01",
        mode: "P",
        lot: "L1",
        summary: "Paragraphs and headings 1–3",
        commands: &["block.insert", "block.setText", "block.turnInto", "text.insert", "text.delete", "text.splitBlock"],
    },
    Row {
        feature: "F-BL-02",
        mode: "P",
        lot: "L1",
        summary: "Inline marks: bold, italic, strikethrough, code, links",
        commands: &["text.toggleMark", "text.setLink", "select.set"],
    },
    Row {
        feature: "F-BL-03",
        mode: "P",
        lot: "L1",
        summary: "Bulleted and numbered lists, indent and outdent",
        commands: &["block.indent", "block.outdent"],
    },
    Row { feature: "F-BL-04", mode: "P", lot: "L1", summary: "To-dos", commands: &["block.setChecked"] },
    Row { feature: "F-BL-05", mode: "P", lot: "L1", summary: "Quote", commands: &["block.insert"] },
    Row { feature: "F-BL-06", mode: "P", lot: "L1", summary: "Callout (kind and optional emoji)", commands: &["block.insert", "block.setProps"] },
    Row { feature: "F-BL-07", mode: "P", lot: "L1", summary: "Code block with language and highlighting", commands: &["block.setProps"] },
    Row { feature: "F-BL-08", mode: "P", lot: "L1", summary: "Divider", commands: &["block.insert"] },
    Row { feature: "F-BL-09", mode: "P", lot: "L1", summary: "Toggle (collapsible block with children)", commands: &["block.insert"] },
    Row { feature: "F-BL-10", mode: "P", lot: "L1", summary: "Image (copied into the workspace)", commands: &["attachment.add"] },
    Row { feature: "F-BL-11", mode: "P", lot: "L1", summary: "File attachment", commands: &["attachment.add"] },
    Row {
        feature: "F-BL-12",
        mode: "P",
        lot: "L1",
        summary: "Simple table",
        commands: &["table.insertRow", "table.insertColumn", "table.deleteRow", "table.deleteColumn"],
    },
    Row { feature: "F-BL-13", mode: "P", lot: "L1", summary: "Slash menu for block insertion", commands: &["ui.slashMenu", "block.insert"] },
    Row { feature: "F-BL-14", mode: "P", lot: "L1", summary: "Markdown shortcuts at line start", commands: &["block.turnInto"] },
    Row { feature: "F-BL-15", mode: "P", lot: "L1", summary: "Reorder blocks by drag and keyboard", commands: &["block.move"] },
    Row { feature: "F-BL-16", mode: "P", lot: "L1", summary: "Turn a block into another type", commands: &["block.turnInto"] },
    Row { feature: "F-BL-17", mode: "P", lot: "L1", summary: "Delete blocks", commands: &["block.delete"] },
    Row { feature: "F-LK-01", mode: "P", lot: "L1", summary: "Page links and mentions by id", commands: &["text.setLink", "block.setText"] },
    Row { feature: "F-LK-02", mode: "P", lot: "L1", summary: "Backlinks panel", commands: &["link.backlinks", "link.list"] },
    Row { feature: "F-LK-03", mode: "P", lot: "L1", summary: "Broken links shown and repairable", commands: &["text.setLink"] },
    Row { feature: "F-SR-01", mode: "all", lot: "L1", summary: "Full-text search with ranking and highlights", commands: &["search.query"] },
    Row { feature: "F-SR-02", mode: "all", lot: "L1", summary: "Quick-open palette by title", commands: &["ui.palette", "search.query"] },
    Row { feature: "F-GT-02", mode: "P", lot: "L1", summary: "Lossless Markdown round trip; hand edits read back", commands: &[] },
    Row { feature: "F-GT-03", mode: "all", lot: "L1", summary: "External changes detected and reloaded", commands: &["workspace.rescan"] },
    Row {
        feature: "F-GT-04",
        mode: "P",
        lot: "L1",
        summary: "Git conflicts on pages detected, shown read-only, never overwritten (in-app resolution: V2, US-L5-25)",
        commands: &["conflict.list", "ui.conflicts"],
    },
    Row {
        feature: "F-AG-04",
        mode: "P",
        lot: "L1",
        summary: "Pages through MCP: read, write, replace a section",
        commands: &["page.get", "page.create", "page.setMarkdown", "section.replace"],
    },
    Row { feature: "F-UI-02", mode: "P", lot: "L1", summary: "Sidebar page tree and page editor", commands: &["ui.openPage", "ui.sidebar"] },
    Row { feature: "F-GT-10", mode: "P", lot: "L1", summary: "Adopt foreign Markdown files", commands: &["workspace.rescan"] },
    Row { feature: "F-BL-20", mode: "P", lot: "L1", summary: "Lazy block ids", commands: &["block.link"] },
    Row { feature: "F-PG-10", mode: "P", lot: "L1", summary: "Order keys after merges", commands: &["page.move"] },
    Row { feature: "F-SR-05", mode: "all", lot: "L1", summary: "Accent- and case-insensitive search", commands: &["search.query"] },
    Row { feature: "F-GT-11", mode: "all", lot: "L1", summary: "Reader limits, pathological corpus, fuzzing", commands: &[] },
    Row { feature: "F-BL-21", mode: "P", lot: "L1", summary: "Source mode for a page", commands: &["ui.sourceMode", "page.setMarkdown"] },
    Row { feature: "F-BL-22", mode: "P", lot: "L1", summary: "Copy and paste Markdown and HTML", commands: &["block.copy", "block.paste"] },
    Row { feature: "F-UI-10", mode: "all", lot: "L1", summary: "Application shell", commands: &[] },
    Row { feature: "F-UI-11", mode: "all", lot: "L1", summary: "Keymap as data and shortcut help", commands: &["ui.shortcuts"] },
    Row { feature: "F-UI-12", mode: "P", lot: "L1", summary: "Editor accessibility", commands: &[] },
    Row { feature: "F-UI-13", mode: "all", lot: "L1", summary: "Light, dark and high-contrast themes", commands: &["ui.setTheme"] },
    Row {
        feature: "F-UI-14",
        mode: "all",
        lot: "L1",
        summary: "Welcome screen, empty states, sample workspace",
        commands: &["workspace.openSample"],
    },
    Row { feature: "F-AG-10", mode: "all", lot: "L1", summary: "MCP notifications and control-channel events", commands: &[] },
    Row { feature: "F-PG-11", mode: "P", lot: "L1", summary: "Rename a page's file to match its title", commands: &["page.renameFile"] },
    Row { feature: "F-DB-01", mode: "D", lot: "L2", summary: "Full-page database", commands: &["db.create"] },
    Row { feature: "F-DB-02", mode: "D", lot: "L2", summary: "Inline database (embedded view block)", commands: &["db.create"] },
    Row {
        feature: "F-DB-03",
        mode: "D",
        lot: "L2",
        summary: "A row opens as a page (properties above body)",
        commands: &["ui.openPage", "page.get"],
    },
    Row { feature: "F-DB-04", mode: "D", lot: "L2", summary: "Add and edit rows", commands: &["row.add", "row.update"] },
    Row { feature: "F-DB-05", mode: "D", lot: "L2", summary: "Query a database (filter, sort, paging)", commands: &["db.query"] },
    Row { feature: "F-PR-01", mode: "D", lot: "L2", summary: "Title and text properties", commands: &["prop.add"] },
    Row { feature: "F-PR-02", mode: "D", lot: "L2", summary: "Number property with display formats", commands: &["prop.add", "prop.setConfig"] },
    Row { feature: "F-PR-03", mode: "D", lot: "L2", summary: "Checkbox property", commands: &["prop.add"] },
    Row { feature: "F-PR-04", mode: "D", lot: "L2", summary: "Date property (optional end and time)", commands: &["prop.add"] },
    Row { feature: "F-PR-05", mode: "D", lot: "L2", summary: "URL property", commands: &["prop.add"] },
    Row { feature: "F-PR-06", mode: "D", lot: "L2", summary: "Email and phone properties", commands: &["prop.add"] },
    Row {
        feature: "F-PR-07",
        mode: "D",
        lot: "L2",
        summary: "Select property with coloured options",
        commands: &["prop.add", "option.add", "option.rename", "option.setColor", "option.delete", "option.move"],
    },
    Row {
        feature: "F-PR-08",
        mode: "D",
        lot: "L2",
        summary: "Multi-select property",
        commands: &["prop.add", "option.add", "option.rename", "option.setColor", "option.delete", "option.move"],
    },
    Row {
        feature: "F-PR-10",
        mode: "D",
        lot: "L2",
        summary: "Status property (options in To do / In progress / Done groups)",
        commands: &["prop.add", "option.add"],
    },
    Row { feature: "F-PR-11", mode: "D", lot: "L2", summary: "Relation property (one- or two-way)", commands: &["prop.add", "row.update"] },
    Row { feature: "F-PR-12", mode: "D", lot: "L2", summary: "Rollup property", commands: &["prop.add"] },
    Row { feature: "F-PR-13", mode: "D", lot: "L2", summary: "Formula property", commands: &["prop.add", "formula.check"] },
    Row { feature: "F-PR-14", mode: "D", lot: "L2", summary: "Created-time property", commands: &["prop.add"] },
    Row {
        feature: "F-PR-15",
        mode: "D",
        lot: "L2",
        summary: "Manage properties: rename, reorder, change type, delete",
        commands: &["prop.rename", "prop.move", "prop.setType", "prop.setConfig", "prop.delete"],
    },
    Row { feature: "F-VW-01", mode: "D", lot: "L2", summary: "Table view, editable, virtualised", commands: &["view.create"] },
    Row { feature: "F-VW-02", mode: "D", lot: "L2", summary: "Filters (nested and/or)", commands: &["view.setFilter"] },
    Row { feature: "F-VW-03", mode: "D", lot: "L2", summary: "Sorts (several keys)", commands: &["view.setSorts"] },
    Row { feature: "F-VW-04", mode: "D", lot: "L2", summary: "Grouping", commands: &["view.setGroup"] },
    Row {
        feature: "F-VW-05",
        mode: "D",
        lot: "L2",
        summary: "Several saved views per database",
        commands: &["view.create", "view.update", "view.duplicate", "view.delete"],
    },
    Row { feature: "F-VW-06", mode: "D", lot: "L2", summary: "Columns: visibility, order, width", commands: &["view.setColumns"] },
    Row { feature: "F-GT-05", mode: "D", lot: "L2", summary: "One file per row; merge-friendly schema and views", commands: &[] },
    Row { feature: "F-GT-06", mode: "D", lot: "L2", summary: "Rebuildable cache; 100,000-row performance", commands: &["workspace.rescan"] },
    Row {
        feature: "F-GT-07",
        mode: "D",
        lot: "L2",
        summary: "Conflicts on rows, schemas and views detected, shown read-only (resolution: V2)",
        commands: &["conflict.list"],
    },
    Row { feature: "F-AG-05", mode: "D", lot: "L2", summary: "Databases through MCP", commands: &["db.query", "row.add", "row.update"] },
    Row { feature: "F-DB-20", mode: "D", lot: "L2", summary: "Performance spike: 100,000 rows", commands: &[] },
    Row { feature: "F-PR-20", mode: "D", lot: "L2", summary: "Rekey a property", commands: &["db.property.rekey"] },
    Row { feature: "F-DB-21", mode: "D", lot: "L2", summary: "Rows in sub-folders above a threshold", commands: &["db.relayout"] },
    Row { feature: "F-GT-12", mode: "all", lot: "L5", summary: "Integrity check after a merge — V2", commands: &["workspace.check"] },
    Row { feature: "F-GT-13", mode: "all", lot: "L5", summary: "Conflict inbox and in-app resolution — V2", commands: &["conflict.resolve"] },
    Row { feature: "F-FX-10", mode: "D", lot: "L2", summary: "Incremental recalculation and dependency cycles", commands: &["db.property.update"] },
    Row { feature: "F-VW-20", mode: "D", lot: "L2", summary: "Column footer calculations", commands: &["view.update"] },
    Row { feature: "F-TK-01", mode: "T", lot: "L3", summary: "\"Tasks\" database template", commands: &["db.createFromTemplate"] },
    Row { feature: "F-TK-02", mode: "T", lot: "L3", summary: "Task role on any database", commands: &["db.setTaskRole", "db.clearTaskRole"] },
    Row {
        feature: "F-VW-07",
        mode: "T",
        lot: "L3",
        summary: "Board view grouped by a select or status property",
        commands: &["view.create", "row.update"],
    },
    Row { feature: "F-VW-08", mode: "T", lot: "L3", summary: "List view", commands: &["view.create"] },
    Row { feature: "F-VW-09", mode: "T", lot: "L3", summary: "Calendar view on a date property", commands: &["view.create", "row.update"] },
    Row { feature: "F-TK-03", mode: "T", lot: "L5", summary: "Link a task to a project item — backlog", commands: &["task.linkItem"] },
    Row { feature: "F-TK-04", mode: "T", lot: "L5", summary: "Link a task to a Git commit — backlog", commands: &["task.linkCommit"] },
    Row {
        feature: "F-TK-05",
        mode: "T",
        lot: "L5",
        summary: "Agent workflow: list, claim, release, update, report — moved to backlog (owner decision H)",
        commands: &["task.claim", "task.release"],
    },
    Row { feature: "F-TK-06", mode: "T", lot: "L5", summary: "My tasks across task databases — V2", commands: &["task.myTasks"] },
    Row { feature: "F-TK-07", mode: "T", lot: "L3", summary: "Due-date reminders in the app", commands: &[] },
    Row { feature: "F-UI-03", mode: "all", lot: "L3", summary: "Modes: Pages, Databases, Tasks", commands: &["ui.mode"] },
    Row {
        feature: "F-IO-01",
        mode: "all",
        lot: "L4",
        summary: "Import a Markdown + CSV export archive from another notes app: pages",
        commands: &["import.archive"],
    },
    Row {
        feature: "F-IO-02",
        mode: "all",
        lot: "L4",
        summary: "Import a Markdown + CSV export archive from another notes app: databases, properties and relations",
        commands: &["import.archive"],
    },
    Row {
        feature: "F-IO-03",
        mode: "all",
        lot: "L4",
        summary: "Import a folder of Markdown files with wiki links",
        commands: &["import.markdownFolder"],
    },
    Row { feature: "F-IO-04", mode: "all", lot: "L4", summary: "Import report", commands: &[] },
    Row { feature: "F-IO-05", mode: "P", lot: "L4", summary: "Export to Markdown", commands: &["export.markdown"] },
    Row { feature: "F-IO-06", mode: "D", lot: "L4", summary: "Export a database to CSV", commands: &["export.csv"] },
    Row { feature: "F-IO-07", mode: "P", lot: "L4", summary: "Export to HTML", commands: &["export.html"] },
    Row { feature: "F-IO-08", mode: "P", lot: "L4", summary: "Export to PDF", commands: &["export.pdf"] },
    Row { feature: "F-BK-01", mode: "all", lot: "L5", summary: "Page and database templates", commands: &[] },
    Row { feature: "F-BK-02", mode: "all", lot: "L5", summary: "Gallery view", commands: &[] },
    Row { feature: "F-BK-03", mode: "all", lot: "L5", summary: "Timeline view", commands: &[] },
    Row { feature: "F-BK-04", mode: "all", lot: "L5", summary: "Comments on blocks", commands: &[] },
    Row { feature: "F-BK-05", mode: "all", lot: "L5", summary: "Git-based page history", commands: &[] },
    Row { feature: "F-BK-06", mode: "all", lot: "L5", summary: "Real-time co-editing", commands: &[] },
    Row { feature: "F-BK-07", mode: "all", lot: "L5", summary: "Static web publishing of a page", commands: &[] },
    Row { feature: "F-BK-08", mode: "all", lot: "L5", summary: "Sync beyond Git", commands: &[] },
    Row { feature: "F-BK-09", mode: "all", lot: "L5", summary: "Sub-grouping in views", commands: &[] },
    Row { feature: "F-BK-10", mode: "all", lot: "L5", summary: "Sprints", commands: &[] },
    Row { feature: "F-BK-11", mode: "all", lot: "L5", summary: "Chart view", commands: &[] },
    Row { feature: "F-BK-12", mode: "all", lot: "L5", summary: "Optional Git merge driver for front matter", commands: &[] },
    Row { feature: "F-BK-13", mode: "all", lot: "L5", summary: "Block links and synced blocks", commands: &[] },
    Row { feature: "F-BK-14", mode: "all", lot: "L5", summary: "Claim timeouts for agents (merged into F-TK-05)", commands: &[] },
    Row { feature: "F-BK-17", mode: "all", lot: "L5", summary: "Agent activity log and attribution", commands: &[] },
    Row { feature: "F-BK-18", mode: "all", lot: "L5", summary: "Review mode and agent proposals awaiting approval", commands: &[] },
    Row {
        feature: "F-BK-19",
        mode: "all",
        lot: "L5",
        summary: "Persistent web workspace (OPFS) — superseded by F-V2-01 unless a serverless web is ever wanted (D-42)",
        commands: &[],
    },
    Row { feature: "F-BK-15", mode: "all", lot: "L5", summary: "Unique-id, files, last-edited and created-by properties", commands: &[] },
    Row {
        feature: "F-BK-16",
        mode: "all",
        lot: "L5",
        summary: "Headings level 4, columns, equations, bookmarks, embeds, table of contents",
        commands: &[],
    },
    Row { feature: "F-V2-01", mode: "all", lot: "L5", summary: "Server edition with web UI (V2)", commands: &[] },
    Row { feature: "F-V2-02", mode: "all", lot: "L5", summary: "Accounts, login and access rights (V2)", commands: &[] },
    Row { feature: "F-V2-03", mode: "all", lot: "L5", summary: "Desktop app connected to a server workspace (V2)", commands: &[] },
];

/// Rows whose commands exist but whose story has not landed: they never count as covered, and the
/// generated checklist prints the reason. F-BL-05/08/09 name `block.insert`, which makes paragraphs,
/// headings (US-L1-03), lists and to-dos (US-L1-04) only.
pub const NOT_YET: &[(&str, &str)] = &[
    ("F-DB-03", "rows are L2"),
    ("F-GT-03", "rescan on focus and reload work; the desktop file watcher is not done (it needs a new dependency)"),
    ("F-GT-06", "the rebuildable cache is US-L2-14"),
    ("F-GT-07", "conflicted rows, schemas and views arrive with databases (L2); only pages are detected"),
    ("F-BL-05", "block.insert makes paragraphs, headings, lists and to-dos only; quote is a later story"),
    ("F-BL-08", "block.insert makes paragraphs, headings, lists and to-dos only; divider is a later story"),
    ("F-BL-09", "block.insert makes paragraphs, headings, lists and to-dos only; toggle is a later story"),
];

/// Why a row is not covered although its commands exist, when it is listed in `NOT_YET`.
pub fn not_yet_reason(feature: &str) -> Option<&'static str> {
    NOT_YET.iter().find(|(f, _)| *f == feature).map(|(_, why)| *why)
}

/// Whether `id` is a window command (`ui.*`), run by the UI crate and not by a headless session.
pub fn is_ui_command(id: &str) -> bool {
    id.split_once('.').is_some_and(|(area, _)| area == "ui")
}

/// Whether a row names only window commands: the checklist marks such a feature "UI".
pub fn is_ui_only(row: &Row) -> bool {
    !row.commands.is_empty() && row.commands.iter().all(|c| is_ui_command(c))
}

/// One row's standing: covered or missing, and whether it is a UI-only feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Coverage {
    pub feature: &'static str,
    pub covered: bool,
    pub ui_only: bool,
}

/// Covered rows over both surfaces (SPEC §13): every command id of a row must be usable, a headless
/// id when it is registered in `headless`, a `ui.*` id when `ui_enabled` says the off-screen UI
/// session registers and enables it. Both kinds count in the same total.
pub fn coverage(headless: &Registry, ui_enabled: &dyn Fn(&str) -> bool) -> Vec<Coverage> {
    ROWS.iter()
        .map(|r| {
            let usable = |c: &str| if is_ui_command(c) { ui_enabled(c) } else { headless.get(c).is_some() };
            Coverage {
                feature: r.feature,
                covered: not_yet_reason(r.feature).is_none() && !r.commands.is_empty() && r.commands.iter().all(|c| usable(c)),
                ui_only: is_ui_only(r),
            }
        })
        .collect()
}

/// For each row, whether every command it names is registered in a headless registry; rows naming
/// `ui.*` ids stay missing here (the CLI = MCP surface covers headless commands only).
pub fn covered(registry: &Registry) -> Vec<(&'static str, bool)> {
    ROWS.iter()
        .map(|r| (r.feature, not_yet_reason(r.feature).is_none() && !r.commands.is_empty() && r.commands.iter().all(|c| registry.get(c).is_some())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_and_undo_rows_are_covered_by_the_builtin_registry() {
        let c = covered(&Registry::builtin());
        assert!(c.contains(&("F-CMD-02", true)));
        assert!(c.contains(&("F-WS-01", true)));
        assert!(c.contains(&("F-WS-02", true)));
        assert!(c.contains(&("F-CMD-11", true)));
    }

    #[test]
    fn a_row_whose_story_has_not_landed_is_not_covered_though_its_command_is_registered() {
        let registry = Registry::builtin();
        assert!(registry.get("page.move").is_some());
        assert!(covered(&registry).contains(&("F-PG-04", true)));
        assert!(registry.get("block.insert").is_some());
        assert!(covered(&registry).contains(&("F-BL-05", false)), "block.insert does not make quotes yet");
        assert!(coverage(&registry, &|_| true).iter().any(|c| c.feature == "F-BL-05" && !c.covered));
    }

    #[test]
    fn a_ui_row_is_covered_only_when_its_command_is_enabled_in_the_ui_session() {
        let registry = Registry::builtin();
        let find = |cov: &[Coverage]| cov.iter().copied().find(|c| c.feature == "F-UI-01");
        let off = coverage(&registry, &|_| false);
        let on = coverage(&registry, &|id| id == "ui.screenshot");
        assert_eq!(find(&off).map(|c| c.covered), Some(false));
        assert_eq!(find(&on).map(|c| (c.covered, c.ui_only)), Some((true, true)));
        // The headless view never covers a window command.
        assert!(covered(&registry).contains(&("F-UI-01", false)));
    }

    #[test]
    fn the_ui_answer_changes_only_rows_that_name_window_commands() {
        let registry = Registry::builtin();
        let headless = covered(&registry);
        for (row, (cov, (_, ok))) in ROWS.iter().zip(coverage(&registry, &|_| true).iter().zip(&headless)) {
            if !row.commands.iter().any(|c| is_ui_command(c)) {
                assert_eq!(cov.covered, *ok, "{}", row.feature);
            }
        }
    }
}
