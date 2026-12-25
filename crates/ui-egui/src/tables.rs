//! Simple tables in the block editor (US-L1-15, SPEC §5.1.9). A table is one block; each of its
//! cells is a widget, and the caret's cell is edited with the inline editor: while the caret is in
//! a cell, the block's text is that cell's. Cells are reached and changed with `select.set` and the
//! `table.*` commands only (rule 14).

use egui::accesskit::Role;
use egui::emath::{GuiRounding, TSTransform};
use egui::text_selection::CCursorRange;
use egui::{Align, EventFilter, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use serde_json::{Value, json};
use std::sync::Arc;

use crate::app::{NotecraftApp, tr};
use crate::editor::{Block, BlockType, Look, Placed, Pointer, block_widget, cell_size, layout, next_row, styled, text_width};
use crate::links::LinkAct;

/// The cells of a table block as the window holds them.
#[derive(Debug, Clone)]
pub(crate) struct Cells {
    /// Row by row, the header first.
    pub rows: Vec<Vec<String>>,
    pub align: Vec<Align>,
    /// The row and column of the cell the block's text is that of.
    pub at: (usize, usize),
}

impl Cells {
    pub(crate) fn read(block: &Value) -> Cells {
        let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
        let list = |v: &Value| v.as_array().into_iter().flatten().map(text).collect::<Vec<_>>();
        let rows = block.get("rows").and_then(Value::as_array).into_iter().flatten().map(list).collect();
        let side = |v: &Value| match v.as_str() {
            Some("center") => Align::Center,
            Some("right") => Align::Max,
            _ => Align::Min,
        };
        let align = block.get("align").and_then(Value::as_array).into_iter().flatten().map(side).collect();
        Cells { rows, align, at: (0, 0) }
    }

    fn cell(&self, (row, column): (usize, usize)) -> Option<&str> {
        self.rows.get(row)?.get(column).map(String::as_str)
    }

    fn columns(&self) -> usize {
        self.rows.first().map_or(0, Vec::len)
    }

    /// The cell before or after `at` in reading order.
    fn beside(&self, (row, column): (usize, usize), forward: bool) -> Option<(usize, usize)> {
        let columns = self.columns();
        let at = row.checked_mul(columns)?.checked_add(column)?;
        let to = if forward { at.checked_add(1)? } else { at.checked_sub(1)? };
        (to < self.rows.len() * columns).then(|| (to / columns, to % columns))
    }

    /// The text the block stands for: that of the cell at `at`, which stays inside the table.
    pub(crate) fn words(&mut self) -> String {
        self.at = (self.at.0.min(self.rows.len().saturating_sub(1)), self.at.1.min(self.columns().saturating_sub(1)));
        self.cell(self.at).unwrap_or("").to_owned()
    }
}

/// Gives each table block the text of its cell: the selection's, else the one it had.
pub(crate) fn follow_cells(blocks: &mut [Block], selection: Option<(String, (usize, usize))>) {
    for block in blocks {
        let Some(cells) = block.table.as_mut().map(Arc::make_mut) else { continue };
        if let Some((_, at)) = selection.as_ref().filter(|(id, _)| *id == block.id) {
            cells.at = *at;
        }
        block.text = cells.words();
    }
}

/// The widget of a cell.
fn cell_widget(page: &str, n: usize, (row, column): (usize, usize)) -> Id {
    block_widget(page, n).with(("cell", row, column))
}

/// A table with more cells than this is drawn only where it is in sight.
const DRAWN_WHOLE: usize = 400;

/// The widest a cell's text gets before it wraps.
pub(crate) fn cell_width(app: &NotecraftApp) -> f32 {
    app.metrics.body_size * 18.0
}

/// What the table menu offers, and the command and place each stands for.
pub(crate) const ACTIONS: [(&str, &str, usize); 5] = [
    ("Insert row below", "table.insertRow", 1),
    ("Insert column to the right", "table.insertColumn", 1),
    ("Delete row", "table.deleteRow", 0),
    ("Delete column", "table.deleteColumn", 0),
    ("Delete table", "block.delete", 0),
];

impl NotecraftApp {
    pub(crate) fn cells(&self, n: usize) -> Option<&Cells> {
        self.blocks()?.1.get(n)?.table.as_deref()
    }

    /// The session's selection as far as the table blocks care: its block and cell.
    pub(crate) fn chosen_cell(&self) -> Option<(String, (usize, usize))> {
        let sel = self.session.selection()?;
        Some((sel.block.to_string(), sel.cell?))
    }

    pub(crate) fn sync_cells(&mut self) {
        let chosen = self.chosen_cell();
        if let Some(page) = self.page.as_mut()
            && let crate::app::Body::Blocks(blocks) = &mut page.body
        {
            follow_cells(Arc::<Vec<Block>>::make_mut(blocks), chosen);
        }
    }

    /// The widget that holds the focus for block `n`: in a table, the caret's cell.
    pub(crate) fn widget(&self, page: &str, n: usize) -> Id {
        self.cells(n).map_or_else(|| block_widget(page, n), |c| cell_widget(page, n, c.at))
    }

    /// The block, and in a table the cell, that the widget `id` stands for.
    pub(crate) fn widget_block(&self, id: Id) -> Option<(usize, Option<(usize, usize)>)> {
        let (page, blocks) = self.blocks()?;
        blocks
            .iter()
            .enumerate()
            .find_map(|(n, b)| match &b.table {
                Some(cells) => (0..cells.rows.len())
                    .flat_map(|r| (0..cells.columns()).map(move |c| (r, c)))
                    .find(|at| cell_widget(page, n, *at) == id)
                    .map(|at| (n, Some(at))),
                None => (block_widget(page, n) == id).then_some((n, None)),
            })
            .or_else(|| (block_widget(page, blocks.len()) == id).then_some((blocks.len(), None)))
    }

    /// Puts the selection in cell `at` of table `n`.
    pub(crate) fn select_cell(&mut self, n: usize, at: (usize, usize), from: usize, to: usize) -> bool {
        let Some((page, block)) = self.blocks().and_then(|(p, b)| Some((p.to_owned(), b.get(n)?.id.clone()))) else { return false };
        self.editor.row_end = None;
        self.run_command("select.set", &json!({ "page": page, "block": block, "row": at.0, "column": at.1, "from": from, "to": to })).is_ok()
    }

    /// The caret goes to the end of cell `at`, or with `start` to its start.
    fn go_to_cell(&mut self, n: usize, at: (usize, usize), start: bool) -> bool {
        let Some(view) = self.cells(n).and_then(|c| c.cell(at)).map(|t| self.view(&Block::cell("", t))) else { return false };
        let caret = view.typing(if start { 0 } else { view.len() });
        self.select_cell(n, at, caret, caret)
    }

    /// The caret comes into table `n` from before (`forward`) or after it.
    pub(crate) fn enter_table(&mut self, n: usize, forward: bool) -> bool {
        let Some(cells) = self.cells(n) else { return false };
        let at = if forward { (0, 0) } else { (cells.rows.len().saturating_sub(1), cells.columns().saturating_sub(1)) };
        self.editor.focused = Some(n);
        self.go_to_cell(n, at, forward)
    }

    /// To the next or previous cell of table `n`; `false` at its first or last cell, or in another
    /// block.
    pub(crate) fn step_cell(&mut self, n: usize, forward: bool) -> bool {
        let to = self.cells(n).and_then(|c| c.beside(c.at, forward));
        to.is_some_and(|at| self.go_to_cell(n, at, forward))
    }

    /// To the cell above or below; `false` at the table's edge, or in another block.
    pub(crate) fn step_row(&mut self, n: usize, down: bool) -> bool {
        let to = self.cells(n).and_then(|c| {
            let row = if down { c.at.0.checked_add(1) } else { c.at.0.checked_sub(1) }?;
            (row < c.rows.len()).then_some((row, c.at.1))
        });
        to.is_some_and(|at| self.go_to_cell(n, at, false))
    }

    /// Tab and Shift+Tab in a table. Tab at the last cell adds a row; Shift+Tab at the first one
    /// goes to the block before.
    pub(crate) fn table_tab(&mut self, n: usize, shift: bool) {
        if self.step_cell(n, !shift) {
            return;
        }
        if shift {
            self.step_to(n, false);
            return;
        }
        let Some(rows) = self.cells(n).map(|c| c.rows.len()) else { return };
        if self.block_command("table.insertRow", n, json!({ "index": rows })) {
            self.go_to_cell(n, (rows, 0), true);
        }
    }

    /// Runs one of [`ACTIONS`] at the caret's cell of table `n`.
    pub(crate) fn table_action(&mut self, n: usize, command: &str, after: usize) -> bool {
        if command == "block.delete" {
            return self.block_command(command, n, json!({}));
        }
        let Some((row, column)) = self.cells(n).map(|c| c.at) else { return false };
        let at = if command.ends_with("Row") { row } else { column };
        self.block_command(command, n, json!({ "index": at + after }))
    }

    /// Draws table `n`, which scrolls sideways in itself. What the pointer did and which control was
    /// used are given back as for any block.
    #[expect(clippy::too_many_arguments, reason = "the state of one frame of the editor")]
    pub(crate) fn table_ui(
        &mut self,
        ui: &mut Ui,
        place: (&str, usize, &Block),
        focus: Option<usize>,
        roving: Option<usize>,
        caret: Option<(usize, usize, usize)>,
        pointed: &mut Option<(usize, Pointer)>,
        acts: &mut Vec<LinkAct>,
    ) -> bool {
        let (page, n, block) = place;
        let Some(cells) = block.table.as_deref() else { return false };
        let m = self.metrics;
        let editable = self.can_edit();
        let columns = cells.columns();

        // A column on the left holds the block's handle.
        let gutter = m.indent;
        let indent = gutter + block.depth as f32 * m.indent;

        // The button that opens the table's menu.
        let (_, head) = ui.allocate_space(vec2(ui.available_width(), m.control_height));
        let head = Rect::from_min_max(pos2((head.min.x + indent).min(head.max.x), head.min.y), head.max);
        let menu = self.header_button(ui, block_widget(page, n), head, tr("Table"), editable);

        // Every cell is measured, for the widths of the columns.
        let mut widths = vec![m.indent * 3.0; columns];
        let mut heights = vec![m.row_height; cells.rows.len()];
        for (r, height) in heights.iter_mut().enumerate() {
            for (c, width) in widths.iter_mut().enumerate() {
                let size = cell_size(self, ui, &block.id, cells.cell((r, c)).unwrap_or(""));
                *width = width.max(size.x + 2.0 * m.gap);
                *height = height.max(size.y + m.gap);
            }
        }
        // A large table is drawn where it is in sight, with the caret's cell.
        let large = columns * cells.rows.len() > DRAWN_WHOLE;
        let size = vec2(widths.iter().sum(), heights.iter().sum());

        let table_id = block_widget(page, n).with("table");
        let here = caret.filter(|c| c.0 == n).map(|_| cells.at);
        let linking = self.editor.link_of(&block.id);
        egui::ScrollArea::horizontal().id_salt(table_id).auto_shrink([false, true]).show(ui, |ui| {
            let (_, area) = ui.allocate_space(vec2(indent + size.x, size.y));
            self.paint_frames(ui, area.with_min_x(area.min.x + gutter), Some(block));
            // The table and each row are `Ui`s of their own, so that assistive technology finds the
            // cells in them: the focused cell's node is made as the widget is.
            let mut table = ui.new_child(UiBuilder::new().id_salt("table").max_rect(area));
            ui.ctx().accesskit_node_builder(table.unique_id(), |node| {
                node.set_role(Role::Table);
                node.set_label(tr("Table"));
                node.set_row_count(cells.rows.len());
                node.set_column_count(columns);
            });
            let mut top = area.min.y;
            for (r, height) in heights.iter().enumerate() {
                let within = Rect::from_min_size(pos2(area.min.x, top), vec2(area.width(), *height));
                top += height;
                if large && r != cells.at.0 && !ui.is_rect_visible(within) {
                    continue;
                }
                let mut row = table.new_child(UiBuilder::new().id_salt(("row", r)).max_rect(within));
                let ui = &mut row;
                ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
                    node.set_role(Role::Row);
                    node.set_row_index(r);
                });
                let mut left = area.min.x + indent;
                for (c, width) in widths.iter().enumerate() {
                    let at = (r, c);
                    let rect = Rect::from_min_size(pos2(left, within.min.y), vec2(*width, *height));
                    left += width;
                    if large && at != cells.at && !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let cell = Block::cell(&block.id, cells.cell(at).unwrap_or(""));
                    let view = self.view(&cell);
                    let galley = layout(self, ui, Some(&cell), cell_width(self));
                    let free = width - 2.0 * m.gap - galley.size().x;
                    let shift = match cells.align.get(c) {
                        Some(Align::Center) => free / 2.0,
                        Some(Align::Max) => free,
                        _ => 0.0,
                    };
                    // On whole pixels, or the second painting of bold text would fall on the first.
                    let origin = (rect.min + vec2(m.gap + shift.max(0.0), m.gap / 2.0)).round_to_pixels(ui.pixels_per_point());
                    let id = cell_widget(page, n, at);
                    let mut sense = if editable { Sense::CLICK | Sense::DRAG } else { Sense::hover() };
                    if roving == Some(n) && at == cells.at && !self.editor.left {
                        sense |= Sense::FOCUSABLE;
                    }
                    let resp = ui.interact(rect, id, sense);
                    let column = cells
                        .cell((0, c))
                        .filter(|h| !h.is_empty())
                        .map_or_else(|| (c + 1).to_string(), |h| self.view(&Block::cell(&block.id, h)).text().to_owned());
                    describe_cell(ui, &resp, at, view.text(), &column, editable);
                    if focus == Some(n) && at == cells.at {
                        ui.memory_mut(|mem| mem.request_focus(id));
                    }
                    let focused = ui.memory(|mem| mem.has_focus(id));
                    if focused {
                        let filter = EventFilter { tab: editable, horizontal_arrows: true, vertical_arrows: true, escape: true };
                        ui.memory_mut(|mem| mem.set_focus_lock_filter(id, filter));
                    }
                    let cursor_at = |p: Pos2| galley.cursor_from_pos(p - origin);
                    let pointer = resp.interact_pointer_pos();
                    let what = if resp.triple_clicked() {
                        Some(Pointer::All)
                    } else if resp.double_clicked() {
                        pointer.map(|p| Pointer::Word(cursor_at(p).index.0))
                    } else if resp.clicked() {
                        Some(Pointer::Click(pointer.map(cursor_at), ui.input(|i| i.modifiers.shift) && here == Some(at)))
                    } else if resp.dragged() {
                        ui.input(|i| i.pointer.press_origin()).zip(pointer).map(|(a, b)| Pointer::Drag(cursor_at(a), cursor_at(b)))
                    } else {
                        None
                    };
                    if let Some(what) = what {
                        // The other cells are left to the cell that was clicked first.
                        if here == Some(at) || self.go_to_cell(n, at, false) {
                            *pointed = Some((n, what));
                        }
                    }
                    let fill = if r == 0 { craft_theme::ColorToken::SurfaceSunken } else { craft_theme::ColorToken::SurfacePage };
                    ui.painter().rect_filled(rect, 0.0, self.colour(fill, self.background()));
                    let line = self.colour(craft_theme::ColorToken::TextMuted, ui.visuals().text_color());
                    ui.painter().rect_stroke(rect, 0.0, Stroke::new(m.stroke_thin, line), StrokeKind::Inside);
                    let selection = caret.filter(|_| here == Some(at) && (focused || linking)).map(|c| {
                        let (stays, head) = self.ends(c);
                        (next_row(stays), self.cursor(n, head))
                    });
                    if let Some((stays, head)) = selection {
                        let range = CCursorRange::two(stays, head);
                        let place = TSTransform::from_translation(origin.to_vec2());
                        egui::text_selection::accesskit_text::update_accesskit_for_text_widget(ui.ctx(), id, Some(range), place, &galley);
                        if let Some(said) = self.format_said() {
                            ui.ctx().accesskit_node_builder(id, |node| {
                                let about = node.description().unwrap_or_default().to_owned();
                                node.set_description(format!("{about} {said}"));
                            });
                        }
                    }
                    // The header is bold, as marked text is.
                    let bold = (r == 0 || cell.text.contains(['*', '_'])).then(|| {
                        let mut job = styled(self, &cell, &view, text_width(self, Some(&cell), cell_width(self)), r != 0);
                        if r == 0 {
                            job.sections.iter_mut().for_each(|s| s.format.background = egui::Color32::TRANSPARENT);
                        }
                        ui.painter().layout_job(job)
                    });
                    let moved = self.caret() != self.editor.seen || here != self.editor.seen_cell;
                    if cell.text.contains(['[', '<', ':']) {
                        let mut found = Vec::new();
                        self.link_widgets(ui, n, id, &cell.text, (&galley, origin, rect), &mut found);
                        if !found.is_empty() && (here == Some(at) || self.go_to_cell(n, at, false)) {
                            acts.append(&mut found);
                        }
                    }
                    let look = Look { selection, focused, moved };
                    self.paint_text(ui, Placed { rect, origin, galley }, look);
                    // The whole of the caret's cell, not only the caret.
                    if moved && focused && here == Some(at) {
                        ui.scroll_to_rect(rect, None);
                    }
                    if let Some(bold) = bold {
                        ui.painter().galley(origin + vec2(m.stroke_thin / 2.0, 0.0), bold, egui::Color32::TRANSPARENT);
                    }
                }
            }
        });
        menu
    }
}

/// Role, name, text and place of a cell (rule 21). The name starts with what the cell shows and
/// says its column and row.
fn describe_cell(ui: &Ui, resp: &egui::Response, (row, column): (usize, usize), text: &str, header: &str, editable: bool) {
    let shown = if text.is_empty() { tr("Empty cell") } else { text };
    let name = if row == 0 {
        format!("{shown}, {} {}", tr("header of column"), column + 1)
    } else {
        format!("{shown}, {} {header}, {} {}", tr("column"), tr("row"), row + 1)
    };
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, &name));
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_role(if row == 0 { Role::ColumnHeader } else { Role::Cell });
        node.set_label(name.as_str());
        node.set_value(text);
        node.set_row_index(row);
        node.set_column_index(column);
        if editable {
            node.set_description(tr("Editable text. Tab and Shift+Tab move between cells, Tab at the last one adds a row; Escape leaves."));
        } else {
            node.set_read_only();
            node.set_description(tr("Read-only text"));
        }
    });
}

/// Whether the block is a table: the block itself, or one of its cells.
pub(crate) fn is_table(block: &Block) -> bool {
    block.kind == BlockType::Table
}
