//! Moving blocks (US-L1-08, SPEC §5.1.7): `Mod+Shift+Up/Down` on the focused block, and the
//! handle beside a block, dragged to a line between blocks. Every move is `block.move`.

use egui::{Key, Modifiers, Pos2, Rect, Sense, Stroke, Ui, WidgetInfo, pos2, vec2};
use notecraft_engine::CmdError;
use notecraft_md::{BlockKind as MdKind, Document};
use serde_json::{Value, json};

use crate::app::{Body, NotecraftApp, tr};
use crate::editor::{Block, BlockType};
use crate::shortcut;

/// The drag of a block's handle.
#[derive(Debug)]
pub(crate) struct Drag {
    /// The block dragged, by id.
    block: String,
}

/// How much of a neighbour's first line a refusal says, in characters.
const LINE_SAID: usize = 60;

/// Where a drop would put the block, and where its line is drawn.
#[derive(Debug, PartialEq)]
pub(crate) struct Target {
    /// `parent` and `after` of `block.move`.
    params: Value,
    line: (Pos2, f32),
}

/// A block on screen: its position and its height.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Row {
    pub n: usize,
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

/// Which way a key press moves, by the shortcuts of `block.move`: up, then down.
fn chord(shortcuts: &[(Modifiers, Key)], key: Key, mods: Modifiers) -> Option<i64> {
    if mods.alt || (mods.ctrl && mods.mac_cmd) {
        return None;
    }
    let way = shortcuts.iter().position(|(want, k)| *k == key && mods.matches_logically(*want))?;
    Some(if way == 0 { -1 } else { 1 })
}

/// Whether block `holder` can take `child` under it, as `block.move` sees it. `before`: the first
/// block it holds now, when `child` would go before it. A paragraph cannot go before a block of
/// another kind in a quote or callout with no text of its own: it would be read as that text.
fn holds(holder: &Block, child: &Block, before: Option<BlockType>) -> bool {
    match holder.kind {
        BlockType::Quote | BlockType::Callout => {
            let taken_for_text = child.kind == BlockType::Paragraph && before.is_some_and(|k| k != BlockType::Paragraph);
            !(holder.text.is_empty() && taken_for_text)
        }
        BlockType::Toggle => true,
        BlockType::Bulleted | BlockType::Numbered | BlockType::Todo(_) => match child.kind {
            BlockType::Heading(_) => false,
            // HTML, say, is no part of an item.
            BlockType::Raw => matches!(
                Document::parse_fragment(&child.text).kind(0),
                Some(MdKind::Paragraph | MdKind::Code | MdKind::Quote | MdKind::Callout | MdKind::Divider | MdKind::Toggle)
            ),
            _ => true,
        },
        _ => false,
    }
}

/// The block `from` or the one above it that stands at `depth`.
fn ancestor(blocks: &[Block], from: usize, depth: usize) -> Option<usize> {
    let mut level = usize::MAX;
    for i in (0..=from).rev() {
        let d = blocks.get(i)?.depth;
        if d < level {
            if d <= depth {
                return (d == depth).then_some(i);
            }
            level = d;
        }
    }
    None
}

/// Where the pointer at `at` puts block `dragged`: between two of `rows` (the blocks on screen,
/// those of the dragged block left out), as deep as the pointer is to the right, among the depths
/// that the blocks there allow.
pub(crate) fn drop_target(blocks: &[Block], rows: &[Row], dragged: usize, closed: &dyn Fn(&str) -> bool, at: Pos2, indent: f32) -> Option<Target> {
    let moved = blocks.get(dragged)?;
    let gap = rows.iter().filter(|r| at.y > (r.top + r.bottom) / 2.0).count();
    let above = gap.checked_sub(1).and_then(|i| rows.get(i));
    let below = rows.get(gap);
    let row = above.or(below)?;
    let y = above.map_or(row.top, |r| r.bottom);
    let line = |depth: usize| {
        let x = row.left + indent + depth as f32 * indent;
        (pos2(x, y), (row.right - x).max(indent))
    };
    let Some(above) = above else { return Some(Target { params: json!({ "after": null }), line: line(0) }) };
    let a = blocks.get(above.n)?;
    let min = below.and_then(|r| blocks.get(r.n)).map_or(0, |b| b.depth);
    // The first block `above` holds, which a child of it would go before.
    let first = blocks.get(above.n + 1).filter(|b| b.depth > a.depth).map(|b| b.kind);
    let max = a.depth + usize::from(holds(a, moved, first) && !(a.kind == BlockType::Toggle && closed(&a.id)));
    let wanted = ((at.x - above.left) / indent).floor().max(0.0) as usize;
    let depth = (min..=max)
        .filter(|d| {
            let holder = |up| ancestor(blocks, above.n, up).and_then(|i| blocks.get(i));
            d.checked_sub(1).is_none_or(|up| holder(up).is_some_and(|b| holds(b, moved, first.filter(|_| *d > a.depth))))
        })
        .min_by_key(|d| d.abs_diff(wanted))?;
    let params = if depth > a.depth {
        json!({ "parent": a.id, "after": null })
    } else {
        json!({ "after": blocks.get(ancestor(blocks, above.n, depth)?)?.id })
    };
    Some(Target { params, line: line(depth) })
}

impl NotecraftApp {
    /// Which way `Mod+Shift+Up/Down` moves; `None` for another key.
    pub(crate) fn move_chord(&self, key: Key, mods: Modifiers) -> Option<i64> {
        let declared = self.registry.get("block.move").and_then(|s| s.shortcut).map(shortcut::parse_list).unwrap_or_default();
        chord(&declared, key, mods)
    }

    /// Whether the block `id` is being dragged.
    pub(crate) fn is_dragged(&self, id: &str) -> bool {
        self.editor.drag.as_ref().is_some_and(|d| d.block == id)
    }

    /// Why the open page's blocks cannot be moved, when they cannot.
    fn no_move(&self) -> Option<&'static str> {
        let page = self.page.as_ref()?;
        if self.workspace.as_ref().is_some_and(|w| w.read_only) {
            Some(tr("The workspace is read-only, so blocks cannot be moved."))
        } else if matches!(page.body, Body::Conflicted(_)) {
            Some(tr("This page has a conflict. Resolve it before moving blocks."))
        } else if self.registry.get("block.move").is_none() {
            Some(tr("Moving blocks is not available."))
        } else {
            None
        }
    }

    /// Before the editor takes the keys: Escape gives up a drag, and on a page whose blocks cannot
    /// move the shortcut says why.
    pub(crate) fn reorder_input(&mut self, ui: &mut Ui, page_region: egui::Id) {
        if self.editor.drag.is_some() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.editor.drag = None;
            self.status = tr("The move was cancelled.").to_owned();
        }
        let Some(why) = self.no_move() else { return };
        let elsewhere = ui.memory(|m| m.focused()).is_some_and(|f| f != page_region && !self.is_block_widget(f));
        if elsewhere {
            return;
        }
        let pressed = ui.input_mut(|i| {
            let before = i.events.len();
            i.events.retain(|e| !matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. } if self.move_chord(*key, *modifiers).is_some()));
            before != i.events.len()
        });
        if pressed {
            self.status = why.to_owned();
        }
    }

    /// The refusal of a move names the neighbour in the way by its id, page text being kept out of
    /// messages: a person is told its first line instead.
    fn say_neighbour(&mut self, e: &CmdError) {
        let Some(id) = e.details.get("block").and_then(Value::as_str) else { return };
        let Some(block) = self.blocks().and_then(|(_, b)| b.iter().find(|b| b.id == id)) else { return };
        let view = self.view(block);
        let line = view.text().lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_else(|| kind_word(block.kind));
        let mut said: String = line.chars().take(LINE_SAID).collect();
        if line.chars().nth(LINE_SAID).is_some() {
            said.push('…');
        }
        self.status = e.message.replace(&format!("(block {id})"), &format!("“{said}”"));
    }

    /// `Mod+Shift+Up/Down` on block `n`: one place among the blocks at its level, with what is
    /// under it. The caret stays in it.
    pub(crate) fn move_by_key(&mut self, n: usize, delta: i64) {
        let Some((page, block)) = self.blocks().and_then(|(p, b)| Some((p.to_owned(), b.get(n)?.id.clone()))) else {
            self.status = tr("There is no block to move here.").to_owned();
            return;
        };
        self.editor.close_panels();
        self.editor.row_end = None;
        match self.run_command("block.move", &json!({ "page": page, "block": block, "delta": delta })) {
            Ok(_) => {
                let what = if delta < 0 { tr("Block moved up: place {n} of {count}") } else { tr("Block moved down: place {n} of {count}") };
                self.said_moved(&block, what);
            }
            Err(e) if e.details.get("reason") == Some(&json!("atEdge")) => {
                let edge = if delta < 0 { tr("The block is already first at its level.") } else { tr("The block is already last at its level.") };
                self.status = edge.to_owned();
            }
            Err(e) => self.say_neighbour(&e),
        }
    }

    /// Says where the block now is, for the status line and the live region.
    fn said_moved(&mut self, block: &str, what: &str) {
        let Some((_, blocks)) = self.blocks() else { return };
        let Some(n) = blocks.iter().position(|b| b.id == block) else { return };
        let depth = blocks.get(n).map_or(0, |b| b.depth);
        let level = |b: &&Block| b.depth == depth;
        let before = blocks.get(..n).unwrap_or(&[]).iter().rev().take_while(|b| b.depth >= depth).filter(level).count();
        let after = blocks.get(n + 1..).unwrap_or(&[]).iter().take_while(|b| b.depth >= depth).filter(level).count();
        self.status = what.replace("{n}", &(before + 1).to_string()).replace("{count}", &(before + 1 + after).to_string());
    }

    /// The handle beside block `n`, shown while the pointer is over its row, the block has the
    /// focus or it is being dragged. `true`: it was clicked.
    pub(crate) fn drag_handle(&mut self, ui: &mut Ui, id: egui::Id, block: &Block, row: Rect, focused: bool) -> bool {
        use craft_theme::ColorToken as C;
        let dragged = self.editor.drag.as_ref().is_some_and(|d| d.block == block.id);
        // A press on it stays its own while the pointer moves off the row, until the drag starts.
        let pressed = ui.input(|i| i.pointer.primary_down() && i.pointer.press_origin().is_some_and(|p| row.contains(p)));
        if !(focused || dragged || pressed || ui.rect_contains_pointer(row)) {
            return false;
        }
        let m = self.metrics;
        let why = self.no_move();
        let left = row.min.x + block.depth as f32 * m.indent;
        let area = Rect::from_min_size(pos2(left, row.min.y), vec2(m.indent, row.height().min(m.row_height))).intersect(row);
        // Not a stop for Tab: the keyboard moves the block itself.
        let resp = ui.interact(area, id.with("move"), Sense::CLICK | Sense::DRAG);
        let view = self.view(block);
        // A table is not called by the text of the cell the caret is in.
        let text = if view.is_empty() || block.kind == BlockType::Table { kind_word(block.kind) } else { view.text() };
        let name = format!("{}: {text}", tr("Move block"));
        resp.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Button, why.is_none(), &name));
        let how = why.unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                tr("Drag to move the block. Keyboard: Command+Shift+Up or Down in the block.")
            } else {
                tr("Drag to move the block. Keyboard: Control+Shift+Up or Down in the block.")
            }
        });
        ui.ctx().accesskit_node_builder(resp.id, |node| node.set_description(how));
        let colour = self.colour(if why.is_none() { C::TextNormal } else { C::TextMuted }, ui.visuals().text_color());
        if resp.hovered() || dragged {
            ui.painter().rect_stroke(area, m.radius, Stroke::new(m.stroke_thin, colour), egui::StrokeKind::Inside);
        }
        // Six dots.
        let step = m.indent / 4.0;
        for (x, y) in [(-0.5, -1.0), (0.5, -1.0), (-0.5, 0.0), (0.5, 0.0), (-0.5, 1.0), (0.5, 1.0)] {
            ui.painter().circle_filled(area.center() + vec2(x * step, y * step), m.stroke_thin, colour);
        }
        if resp.drag_started() {
            match why {
                None => self.editor.drag = Some(Drag { block: block.id.clone() }),
                Some(why) => self.status = why.to_owned(),
            }
        }
        let mut clicked = resp.clicked();
        if let Some(why) = why.filter(|_| clicked) {
            self.status = why.to_owned();
            clicked = false;
        }
        resp.on_hover_text(how);
        clicked
    }

    /// After the blocks are drawn: the drop line of a drag, and the move when the pointer lets go.
    pub(crate) fn drag_blocks(&mut self, ui: &mut Ui, rows: &[Row]) {
        // A capture of the window has a pointer of its own, which holds nothing.
        if self.preview {
            return;
        }
        let Some(id) = self.editor.drag.as_ref().map(|d| d.block.clone()) else { return };
        let found = self.blocks().and_then(|(p, b)| Some((p.to_owned(), b, b.iter().position(|b| b.id == id)?)));
        let Some((page, blocks, n)) = found else {
            // A change made outside gives the blocks new ids.
            self.editor.drag = None;
            self.status = tr("The page changed, so the move was cancelled.").to_owned();
            return;
        };
        let depth = blocks.get(n).map_or(0, |b| b.depth);
        let end = n + 1 + blocks.iter().skip(n + 1).take_while(|b| b.depth > depth).count();
        let rows: Vec<Row> = rows.iter().copied().filter(|r| !(n..end).contains(&r.n) && r.n < blocks.len()).collect();
        let (pointer, held, released) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down(), i.pointer.primary_released()));
        let clip = ui.clip_rect();
        let closed = |id: &str| self.is_closed(id);
        let target = pointer.filter(|p| clip.contains(*p)).and_then(|p| drop_target(blocks, &rows, n, &closed, p, self.metrics.indent));
        if held {
            // Near an edge the page scrolls, to reach what is out of sight.
            if let Some(p) = pointer {
                let edge = self.metrics.row_height;
                let by = if p.y < clip.min.y + edge {
                    edge / 2.0
                } else if p.y > clip.max.y - edge {
                    -edge / 2.0
                } else {
                    0.0
                };
                if by != 0.0 && ui.clip_rect().height() < ui.min_rect().height() {
                    ui.scroll_with_delta(vec2(0.0, by));
                    ui.ctx().request_repaint();
                }
            }
            if let Some(t) = &target {
                let colour = self.colour(craft_theme::ColorToken::LineFocus, ui.visuals().selection.stroke.color);
                let (from, width) = t.line;
                ui.painter().hline(from.x..=from.x + width, from.y, Stroke::new(self.metrics.focus_width, colour));
            }
            return;
        }
        self.editor.drag = None;
        // A drag whose release was not seen here (the page was not drawn) moves nothing.
        let Some(Value::Object(mut params)) = target.filter(|_| released).map(|t| t.params) else { return };
        params.insert("page".to_owned(), json!(page));
        params.insert("block".to_owned(), json!(id));
        self.editor.close_panels();
        self.editor.row_end = None;
        let before: Vec<(String, usize)> = self.places();
        match self.run_command("block.move", &Value::Object(params)) {
            Ok(_) if self.places() == before => self.status = tr("The block stays where it was.").to_owned(),
            Ok(_) => self.said_moved(&id, tr("Block moved: place {n} of {count}")),
            Err(e) => self.say_neighbour(&e),
        }
        ui.ctx().request_repaint();
    }

    /// Each block with its depth, in order.
    fn places(&self) -> Vec<(String, usize)> {
        self.blocks().map(|(_, b)| b.iter().map(|b| (b.id.clone(), b.depth)).collect()).unwrap_or_default()
    }
}

/// What a block without text is called.
pub(crate) fn kind_word(kind: BlockType) -> &'static str {
    match kind {
        BlockType::Divider => tr("Divider"),
        BlockType::Table => tr("Table"),
        BlockType::Code => tr("Empty code"),
        BlockType::Quote => tr("Empty quote"),
        BlockType::Callout => tr("Empty callout"),
        BlockType::Toggle => tr("Empty toggle"),
        BlockType::Heading(_) => tr("Empty heading"),
        BlockType::Bulleted | BlockType::Numbered => tr("Empty list item"),
        BlockType::Todo(_) => tr("Empty to-do"),
        BlockType::Image => tr("Image"),
        BlockType::File => tr("File"),
        BlockType::Raw => tr("Block shown as source"),
        BlockType::Paragraph => tr("Empty paragraph"),
    }
}
