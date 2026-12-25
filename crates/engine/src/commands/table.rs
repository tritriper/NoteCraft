//! `table.insertRow`, `table.insertColumn`, `table.deleteRow`, `table.deleteColumn` and
//! `table.setCell` (commands.md §3, US-L1-15). Rows and columns are counted from 0, the header row
//! being row 0. A command makes no table larger than [`MAX_TABLE_ROWS`] by [`MAX_TABLE_COLUMNS`];
//! a larger one written by hand is kept and can be edited and made smaller.

use notecraft_md::{MAX_TABLE_COLUMNS, MAX_TABLE_ROWS, Table};
use serde_json::{Map, Value, json};

use super::block::{MARKDOWN_MAX, offset, open_param, stage};
use super::page::invalid;
use super::page_blocks::{Content, Open};
use crate::blocks::Selection;
use crate::ctx::Ctx;
use crate::error::{CmdError, CmdResult};
use crate::registry::{CommandSpec, Handler};
use crate::schema::{Field, Kind, ParamsSchema};
use crate::session::Session;

const fn index_field(name: &'static str, description: &'static str) -> Field {
    Field { name, kind: Kind::Integer { min: 0, max: 1 << 40 }, required: true, description }
}

const PAGE: Field = Field { name: "page", kind: Kind::Id, required: true, description: "the page" };
const BLOCK: Field = Field { name: "block", kind: Kind::Id, required: true, description: "the table" };
const REV: Field = Field {
    name: "expectedRev",
    kind: Kind::String { max_len: 64 },
    required: false,
    description: "refuse when the page changed since this revision",
};

static INSERT_ROW_FIELDS: [Field; 4] =
    [PAGE, BLOCK, index_field("index", "the place of the new row, from 0 (the header) to the number of rows"), REV];
static INSERT_COLUMN_FIELDS: [Field; 4] = [PAGE, BLOCK, index_field("index", "the place of the new column, from 0 to the number of columns"), REV];
static DELETE_ROW_FIELDS: [Field; 4] = [PAGE, BLOCK, index_field("index", "the row, from 0 (the header)"), REV];
static DELETE_COLUMN_FIELDS: [Field; 4] = [PAGE, BLOCK, index_field("index", "the column, from 0"), REV];
static SET_CELL_FIELDS: [Field; 6] = [
    PAGE,
    BLOCK,
    index_field("row", "the row, from 0 (the header)"),
    index_field("column", "the column, from 0"),
    Field {
        name: "markdown",
        kind: Kind::Text { max_bytes: MARKDOWN_MAX },
        required: true,
        description: "the inline Markdown of the cell, one line",
    },
    REV,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    InsertRow,
    InsertColumn,
    DeleteRow,
    DeleteColumn,
}

fn refused(field: &str, reason: &str, message: &str) -> CmdError {
    invalid(field, message).with_detail("reason", reason)
}

/// The table block the command names.
fn open_table(ctx: &Ctx<'_>, p: &Map<String, Value>) -> Result<(Open, usize, Table), CmdError> {
    let open = open_param(ctx, p, true)?;
    let i = open.find(p, "block")?;
    match open.node(i).map(|n| &n.content) {
        Some(Content::Table(table)) => {
            let table = table.clone();
            Ok((open, i, table))
        }
        _ => Err(refused("block", "not_a_table", "this block is not a table")),
    }
}

/// Writes `table` back as block `i`.
fn put(ctx: &mut Ctx<'_>, mut open: Open, i: usize, table: Table, field: &str) -> CmdResult {
    if let Some(node) = open.nodes.get_mut(i) {
        node.content = Content::Table(table);
    }
    Ok(json!({ "rev": stage(ctx, &mut open, field)? }))
}

fn full(what: &str, most: usize) -> CmdError {
    let message = format!("a table holds at most {most} {what}; use a database for more");
    refused("index", "tableLimit", &message)
}

/// Where a cell at `at` of the rows or columns is after the change at `index`; `left` is how many
/// there are then.
fn moved(at: usize, index: usize, inserted: bool, left: usize) -> usize {
    let at = match (inserted, at.cmp(&index)) {
        (true, std::cmp::Ordering::Less) | (false, std::cmp::Ordering::Less | std::cmp::Ordering::Equal) => at,
        (true, _) => at + 1,
        (false, std::cmp::Ordering::Greater) => at - 1,
    };
    at.min(left.saturating_sub(1))
}

fn change(ctx: &mut Ctx<'_>, p: &Map<String, Value>, what: Change) -> CmdResult {
    let index = offset(p, "index")?;
    let (open, i, mut table) = open_table(ctx, p)?;
    let (rows, columns) = (table.rows(), table.columns());
    let end = match what {
        Change::InsertRow => rows + 1,
        Change::InsertColumn => columns + 1,
        Change::DeleteRow => rows,
        Change::DeleteColumn => columns,
    };
    if index >= end {
        return Err(refused("index", "outOfRange", "the table has no such place"));
    }
    match what {
        Change::InsertRow if rows >= MAX_TABLE_ROWS => return Err(full("rows", MAX_TABLE_ROWS)),
        Change::InsertColumn if columns >= MAX_TABLE_COLUMNS => return Err(full("columns", MAX_TABLE_COLUMNS)),
        Change::DeleteRow if rows == 1 => return Err(refused("index", "lastRow", "the only row stays; delete the table instead")),
        Change::DeleteColumn if columns == 1 => return Err(refused("index", "lastColumn", "the only column stays; delete the table instead")),
        Change::InsertRow => table.insert_row(index),
        Change::InsertColumn => table.insert_column(index),
        Change::DeleteRow => table
            .delete_row(index)
            .map_err(|_| refused("index", "unrepresentable", "the next row holds more cells than the table has columns: it cannot be the header"))?,
        Change::DeleteColumn => table.delete_column(index),
    }
    let (page, block) = (open.page.id, open.node(i).map(|n| n.id));
    let (rows, columns) = (table.rows(), table.columns());
    let result = put(ctx, open, i, table, "index")?;
    // The caret stays in its cell, or goes to the start of the one that takes its place.
    let mut state = ctx.session().edit_state().borrow_mut();
    if let Some(sel) = state.selection.filter(|s| s.page == page && Some(s.block) == block)
        && let Some((row, column)) = sel.cell
    {
        let inserted = matches!(what, Change::InsertRow | Change::InsertColumn);
        let by_row = matches!(what, Change::InsertRow | Change::DeleteRow);
        let gone = !inserted && index == if by_row { row } else { column };
        let cell = if by_row { (moved(row, index, inserted, rows), column) } else { (row, moved(column, index, inserted, columns)) };
        let (from, to) = if gone { (0, 0) } else { (sel.from, sel.to) };
        state.selection = Some(Selection { cell: Some(cell), from, to, ..sel });
        (state.coalesce, state.armed) = (None, None);
    }
    Ok(result)
}

fn insert_row(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    change(ctx, p, Change::InsertRow)
}

fn insert_column(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    change(ctx, p, Change::InsertColumn)
}

fn delete_row(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    change(ctx, p, Change::DeleteRow)
}

fn delete_column(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    change(ctx, p, Change::DeleteColumn)
}

fn set_cell(ctx: &mut Ctx<'_>, p: &Map<String, Value>) -> CmdResult {
    let (row, column) = (offset(p, "row")?, offset(p, "column")?);
    let text = p.get("markdown").and_then(Value::as_str).unwrap_or("");
    let (open, i, mut table) = open_table(ctx, p)?;
    if table.cell(row, column).is_none() {
        let field = if row < table.rows() { "column" } else { "row" };
        return Err(refused(field, "outOfRange", "the table has no such cell"));
    }
    if text.contains(['\n', '\r']) {
        return Err(refused("markdown", "line_break", "a cell is one line"));
    }
    table.set_cell(row, column, text);
    put(ctx, open, i, table, "markdown")
}

fn enabled(_: &Session) -> Option<&'static str> {
    None
}

pub(crate) fn specs() -> [CommandSpec; 5] {
    let spec = |id, label, location, params, run| CommandSpec {
        id,
        label,
        location,
        shortcut: None,
        params: ParamsSchema(params),
        mutates: true,
        enabled,
        run: Handler::Apply(run),
    };
    [
        spec("table.insertRow", "Insert row", "Table › Insert row", &INSERT_ROW_FIELDS, insert_row),
        spec("table.insertColumn", "Insert column", "Table › Insert column", &INSERT_COLUMN_FIELDS, insert_column),
        spec("table.deleteRow", "Delete row", "Table › Delete row", &DELETE_ROW_FIELDS, delete_row),
        spec("table.deleteColumn", "Delete column", "Table › Delete column", &DELETE_COLUMN_FIELDS, delete_column),
        spec("table.setCell", "Set cell text", "Table › Set cell", &SET_CELL_FIELDS, set_cell),
    ]
}
