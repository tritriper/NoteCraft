//! The shell: sidebar (page tree), editor area, status line and the palette overlay. Regions are
//! placed from the theme's metrics with a gap between them, so none overlaps another; below the
//! narrow threshold the sidebar collapses to a toggle and takes the place of the editor when shown.
//! Every state change goes through `NotecraftApp::run_command` (rule 14).

use std::collections::{HashMap, HashSet};

use egui::accesskit::Role;
use egui::{
    Align, Align2, Event, Id, Key, Layout, Modifiers, Order, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use notecraft_engine::{Actor, IndexStatus, fold};
use serde_json::{Value, json};

use crate::app::{Body, Confirm, Focus, NotecraftApp, PAGE_CUT, View, tr};
use crate::commands::{UI_BLOCK_MENU, UI_CONFLICTS, UI_OPEN_PAGE, UI_PALETTE, UI_SIDEBAR, UI_SOURCE_MODE};
use crate::palette::{self, Invocation, Mode, Palette, Prompt};
use crate::shortcut;
use crate::source;
use crate::tree::{Key as TreeKey, Row, Step};

/// Where the regions of the last frame stand, for tests and automation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShellLayout {
    /// `None` when the sidebar is hidden or collapsed.
    pub sidebar: Option<Rect>,
    /// `None` when the sidebar takes its place (narrow window).
    pub editor: Option<Rect>,
    pub status: Rect,
}

impl Default for ShellLayout {
    fn default() -> ShellLayout {
        ShellLayout { sidebar: None, editor: None, status: Rect::ZERO }
    }
}

fn row_id(page: &str) -> Id {
    Id::unique(("nc-row", page))
}

pub(crate) fn page_id() -> Id {
    Id::unique("nc-page")
}

fn status_id() -> Id {
    Id::unique("nc-status")
}

fn palette_input_id() -> Id {
    Id::unique("nc-palette-input")
}

fn shown(title: &str) -> String {
    if title.is_empty() { tr("Untitled").to_owned() } else { title.to_owned() }
}

/// The title as shown, after the page's icon when it has one (the accessible name starts with what
/// is drawn).
fn titled(icon: Option<&str>, title: &str) -> String {
    match icon {
        Some(icon) => format!("{icon} {}", shown(title)),
        None => shown(title),
    }
}

/// Said of an icon that is not drawn (US-L1-16): the fonts have no glyph for it.
const NO_EMOJI_FONT: &str = "the app's font does not have this emoji";

/// Whether the icon can be drawn without a replacement box. On the web the browser draws what the
/// installed fonts lack, and egui's check does not count it.
fn drawable(ctx: &egui::Context, icon: &str) -> bool {
    // A variation selector has no glyph of its own in a font: the shaper takes it with its base.
    let font = egui::FontId::proportional(1.0);
    cfg!(target_arch = "wasm32") || ctx.fonts_mut(|f| icon.chars().all(|c| c == '\u{FE0F}' || f.has_glyph(&font, c)))
}

/// What a panel asks for; applied after the frame's widgets are drawn.
enum Act {
    Step(Step),
    Run(&'static str, Value),
    Click { page: String, disclosure: bool },
    Drop { page: String, target: String },
}

impl NotecraftApp {
    pub(crate) fn shell_ui(&mut self, ui: &mut Ui) {
        let m = self.metrics;
        let full = ui.max_rect();
        self.narrow = full.width() < m.narrow_below;
        self.handle_shortcuts(ui);
        let status = Rect::from_min_max(pos2(full.min.x, (full.max.y - m.status_height).max(full.min.y)), full.max);
        let body = Rect::from_min_max(full.min, pos2(full.max.x, (status.min.y - m.gap).max(full.min.y)));
        let (side, editor) = if self.sidebar_visible() {
            if self.narrow {
                (Some(body), None)
            } else {
                let w = m.sidebar_width.min(body.width());
                let side = Rect::from_min_max(body.min, pos2(body.min.x + w, body.max.y));
                let editor = Rect::from_min_max(pos2((side.max.x + m.gap).min(body.max.x), body.min.y), body.max);
                (Some(side), Some(editor))
            }
        } else {
            (None, Some(body))
        };
        self.layout = ShellLayout { sidebar: side, editor, status };
        if let Some(rect) = side {
            self.sidebar_ui(ui, rect);
        }
        if let Some(rect) = editor {
            self.editor_ui(ui, rect);
        }
        self.status_ui(ui, status);
        self.palette_ui(ui, full);
        self.focus_pass(ui.ctx());
    }

    /// Runs the registry's shortcuts: a command that needs nothing more than what the window has.
    fn handle_shortcuts(&mut self, ui: &mut Ui) {
        if self.palette.is_some() {
            return;
        }
        let page = self.tree.cursor.clone();
        // `Mod+Shift+P` is the registry's shortcut of `ui.palette` and opens commands mode; `Mod+P`
        // opens pages mode (SPEC "Quick open"): the one command, two modes.
        let mut bound: Vec<(&'static str, Modifiers, Key, Value)> = self
            .registry
            .list()
            .into_iter()
            .flat_map(|c| {
                // A command may have a key for each way.
                c.shortcut.map(shortcut::parse_list).unwrap_or_default().into_iter().map(move |(mods, key)| {
                    let params = if c.id == UI_PALETTE { json!({ "mode": "commands" }) } else { json!({}) };
                    (c.id, mods, key, params)
                })
            })
            .collect();
        if self.command_enabled(UI_PALETTE) {
            bound.push((UI_PALETTE, Modifiers::COMMAND, Key::P, json!({ "mode": "pages" })));
        }
        // The other keys of the block menu (SPEC §5.1.4).
        if self.command_enabled(UI_BLOCK_MENU) {
            bound.push((UI_BLOCK_MENU, Modifiers::SHIFT, Key::F10, json!({})));
            bound.push((UI_BLOCK_MENU, Modifiers::NONE, Key::Menu, json!({})));
        }
        // The more specific shortcut first: `Shift+F6` before `F6`.
        bound.sort_by_key(|(_, mods, _, _)| std::cmp::Reverse([mods.shift, mods.alt, mods.command, mods.ctrl].iter().filter(|b| **b).count()));
        // While the source text has focus, keys such as Enter or `Mod+Z` are the editor's.
        let focused = ui.ctx().memory(|m| m.focused());
        let typing =
            focused == Some(source::editor_id()) || focused == Some(crate::editor::link_field_id()) || focused == Some(crate::links::picker_id());
        // egui matches `Mod+Z` when Shift is down too: a pressed shortcut whose command is not
        // available must not run a less specific one (redo with nothing to redo would undo).
        let mut taken: Option<(Modifiers, Key)> = None;
        for (id, mods, key, params) in bound {
            // The text commands' keys (Enter) belong to the focused block, not to the window.
            if id.starts_with("text.") || (typing && !id.starts_with("ui.")) {
                continue;
            }
            let ready = self
                .registry
                .get(id)
                .is_some_and(|s| matches!(palette::invocation(s, &self.session, page.as_deref(), self.command_enabled(id)), Invocation::Ready(_)));
            if taken.is_some_and(|(m, k)| k == key && m != mods) {
                continue;
            }
            if ready && ui.input_mut(|i| i.consume_key(mods, key)) {
                let _ = self.run_command(id, &params);
                return;
            }
            if !ready
                && ui.input(|i| {
                    i.events
                        .iter()
                        .any(|e| matches!(e, Event::Key { key: k, pressed: true, modifiers: m, .. } if *k == key && m.matches_logically(mods)))
                })
            {
                taken = Some((mods, key));
            }
        }
    }

    fn panel(&self, ui: &mut Ui, rect: Rect, salt: &str, fill: craft_theme::ColorToken) -> Ui {
        ui.painter().rect_filled(rect, self.metrics.radius, self.colour(fill, ui.visuals().panel_fill));
        let mut child = ui.new_child(UiBuilder::new().id_salt(salt).max_rect(rect.shrink(self.metrics.pad)).layout(Layout::top_down(Align::Min)));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        child
    }

    fn sidebar_ui(&mut self, ui: &mut Ui, rect: Rect) {
        let m = self.metrics;
        let region = ui.interact(rect, Id::unique("nc-sidebar"), Sense::hover());
        // `widget_info` gives the node its bounds as well as its role and name.
        region.widget_info(|| WidgetInfo::labeled(Role::Tree, true, tr("Pages")));
        let mut sb = self.panel(ui, rect, "nc-sidebar-panel", craft_theme::ColorToken::SurfacePanel);
        let mut acts: Vec<Act> = Vec::new();
        let narrow = self.narrow;
        sb.horizontal(|ui| {
            ui.heading(tr("Pages"));
            if ui.button(tr("New page")).clicked() {
                acts.push(Act::Run("page.create", json!({})));
            }
            if narrow && ui.button(tr("Hide pages")).clicked() {
                acts.push(Act::Run(UI_SIDEBAR, json!({ "show": false })));
            }
        });
        if !self.conflicts.is_empty() && sb.button(self.conflict_count()).clicked() {
            acts.push(Act::Run(UI_CONFLICTS, json!({})));
        }
        let rows = self.tree.rows();
        let cursor = self.tree.cursor.clone();
        let open = self.page.as_ref().map(|p| p.id.clone());
        let dragging = self.drag.clone();
        let mut drag_started: Option<String> = None;
        let mut hits: Vec<(String, Rect)> = Vec::new();
        if rows.is_empty() {
            sb.label(tr("No pages yet. Use New page."));
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(&mut sb, |ui| {
            for row in &rows {
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), m.row_height));
                let is_cursor = cursor.as_deref() == Some(row.id.as_str());
                // One tab stop for the whole tree: only the cursor row takes focus (roving focus).
                let mut sense = Sense::CLICK | Sense::DRAG;
                if is_cursor {
                    sense |= Sense::FOCUSABLE;
                }
                let resp = ui.interact(rect, row_id(&row.id), sense);
                let name = self.row_label(row);
                resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, name.clone()));
                let undrawn = row.icon.as_deref().is_some_and(|i| !drawable(ui.ctx(), i));
                let resp = if undrawn { resp.on_hover_text(tr(NO_EMOJI_FONT)) } else { resp };
                ui.ctx().accesskit_node_builder(resp.id, |n| {
                    if undrawn {
                        n.set_description(tr(NO_EMOJI_FONT));
                    }
                    n.set_role(Role::TreeItem);
                    n.set_level(row.depth + 1);
                    n.set_selected(open.as_deref() == Some(row.id.as_str()));
                    if row.has_children {
                        n.set_expanded(row.expanded);
                    }
                });
                // A row scrolled out of view is not a drop target.
                if ui.is_rect_visible(rect) {
                    hits.push((row.id.clone(), rect));
                }
                if resp.drag_started() {
                    drag_started = Some(row.id.clone());
                }
                if resp.clicked() {
                    let x = resp.interact_pointer_pos().map_or(f32::MAX, |p| p.x);
                    let glyph_end = rect.min.x + (row.depth as f32 + 1.0) * m.indent;
                    acts.push(Act::Click { page: row.id.clone(), disclosure: row.has_children && x < glyph_end });
                }
                if resp.has_focus() && is_cursor {
                    let keys = [
                        (Modifiers::ALT | Modifiers::SHIFT, Key::ArrowUp, TreeKey::ReorderUp),
                        (Modifiers::ALT | Modifiers::SHIFT, Key::ArrowDown, TreeKey::ReorderDown),
                        (Modifiers::NONE, Key::ArrowUp, TreeKey::Up),
                        (Modifiers::NONE, Key::ArrowDown, TreeKey::Down),
                        (Modifiers::NONE, Key::ArrowLeft, TreeKey::Left),
                        (Modifiers::NONE, Key::ArrowRight, TreeKey::Right),
                        (Modifiers::NONE, Key::Home, TreeKey::Home),
                        (Modifiers::NONE, Key::End, TreeKey::End),
                        (Modifiers::NONE, Key::Enter, TreeKey::Enter),
                    ];
                    for (mods, key, action) in keys {
                        if ui.input_mut(|i| i.consume_key(mods, key)) {
                            if let Some(step) = self.tree.step(&rows, row, action) {
                                acts.push(Act::Step(step));
                            }
                            break;
                        }
                    }
                }
                self.paint_row(ui, row, rect, &resp, (open.as_deref() == Some(row.id.as_str()), dragging.as_deref()));
            }
        });
        if drag_started.is_some() {
            self.drag = drag_started;
        }
        if let Some(page) = self.drag.clone()
            && ui.input(|i| i.pointer.any_released())
        {
            let at = ui.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()));
            if let Some(target) = at.and_then(|p| hits.iter().find(|(_, r)| r.contains(p)).map(|(id, _)| id.clone()))
                && self.may_drop(&page, &target)
            {
                acts.push(Act::Drop { page, target });
            }
            self.drag = None;
        }
        for act in acts {
            self.apply(act);
        }
    }

    /// The accessible name of a tree row: what is drawn, the conflict badge included.
    fn row_label(&self, row: &Row) -> String {
        let name = titled(row.icon.as_deref(), &row.title);
        if self.tree.conflicted.contains(&row.id) { format!("{name} ({})", tr("conflict")) } else { name }
    }

    /// Whether `page` may be dropped onto `target`: not onto itself or into its own subtree.
    fn may_drop(&self, page: &str, target: &str) -> bool {
        !self.tree.within(page, target)
    }

    fn paint_row(&self, ui: &Ui, row: &Row, rect: Rect, resp: &egui::Response, state: (bool, Option<&str>)) {
        let (is_open, dragging) = state;
        use craft_theme::ColorToken as C;
        let m = self.metrics;
        let p = ui.painter();
        let drop_ok = dragging.is_some_and(|d| resp.hovered() && self.may_drop(d, &row.id));
        let drop_refused = dragging.is_some_and(|d| resp.hovered() && !self.may_drop(d, &row.id));
        if drop_ok {
            p.rect_filled(rect, m.radius, self.colour(C::AccentSoft, ui.visuals().selection.bg_fill));
            p.rect_stroke(
                rect,
                m.radius,
                Stroke::new(m.focus_width, self.colour(C::AccentBorder, ui.visuals().selection.stroke.color)),
                StrokeKind::Inside,
            );
        } else if is_open {
            p.rect_filled(rect, m.radius, self.colour(C::StateSelected, ui.visuals().selection.bg_fill));
        } else if resp.hovered() && !drop_refused {
            p.rect_filled(rect, m.radius, self.colour(C::StateHover, ui.visuals().widgets.hovered.bg_fill));
        }
        if drop_refused {
            ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
        }
        let text_colour = self.colour(C::TextNormal, ui.visuals().text_color());
        let x = rect.min.x + row.depth as f32 * m.indent;
        if row.has_children {
            let c = pos2(x + m.indent / 2.0, rect.center().y);
            let s = m.indent / 4.0;
            let points = if row.expanded {
                vec![c + vec2(-s, -s / 2.0), c + vec2(s, -s / 2.0), c + vec2(0.0, s)]
            } else {
                vec![c + vec2(-s / 2.0, -s), c + vec2(-s / 2.0, s), c + vec2(s, 0.0)]
            };
            p.add(Shape::convex_polygon(points, text_colour, Stroke::NONE));
        }
        let font = egui::FontId::proportional(m.body_size);
        let badge = self.tree.conflicted.contains(&row.id);
        let weight_marker = if is_open { Stroke::new(m.stroke_thin, text_colour) } else { Stroke::NONE };
        let mut at = pos2(x + m.indent, rect.center().y);
        let label = match row.icon.as_deref() {
            Some(icon) if !drawable(ui.ctx(), icon) => {
                self.paint_icon_marker(ui, p, pos2(at.x + m.indent / 2.0, at.y));
                at.x += m.indent;
                shown(&row.title)
            }
            icon => titled(icon, &row.title),
        };
        // Words, not a colour (rule 21).
        let label = if badge { format!("{label} ({})", tr("conflict")) } else { label };
        p.text(at, Align2::LEFT_CENTER, label, font, text_colour);
        if is_open {
            // The open page is also marked by a bar, not by colour alone.
            p.line_segment([rect.left_top(), rect.left_bottom()], Stroke::new(m.focus_width, weight_marker.color));
        }
        if resp.has_focus() {
            p.rect_stroke(
                rect,
                m.radius,
                Stroke::new(m.focus_width, self.colour(C::LineFocus, ui.visuals().selection.stroke.color)),
                StrokeKind::Inside,
            );
        }
    }

    /// Stands for an icon the fonts cannot draw: a small ring, not a glyph.
    fn paint_icon_marker(&self, ui: &Ui, painter: &egui::Painter, centre: egui::Pos2) {
        let colour = self.colour(craft_theme::ColorToken::TextNormal, ui.visuals().text_color());
        painter.circle_stroke(centre, self.metrics.indent / 4.0, Stroke::new(self.metrics.stroke_thin, colour));
    }

    fn apply(&mut self, act: Act) {
        match act {
            Act::Run(id, params) => {
                let _ = self.run_command(id, &params);
            }
            Act::Click { page, disclosure } => {
                self.tree.cursor = Some(page.clone());
                self.focus_request = Some(Focus::Tree);
                if disclosure {
                    self.toggle(&page);
                } else {
                    let _ = self.run_command(UI_OPEN_PAGE, &json!({ "page": page }));
                }
            }
            Act::Drop { page, target } => {
                if self.run_command("page.move", &json!({ "page": page, "parent": target })).is_ok() {
                    self.tree.expanded.insert(target);
                    self.tree.cursor = Some(page);
                }
            }
            Act::Step(step) => match step {
                Step::Goto(id) => {
                    self.tree.cursor = Some(id);
                    self.focus_request = Some(Focus::Tree);
                }
                Step::Expand(id) => {
                    self.tree.expanded.insert(id);
                }
                Step::Collapse(id) => {
                    self.tree.expanded.remove(&id);
                }
                Step::Open(id) => {
                    let _ = self.run_command(UI_OPEN_PAGE, &json!({ "page": id }));
                }
                Step::MoveAfter { page, sibling } => {
                    let _ = self.run_command("page.move", &json!({ "page": page, "after": sibling }));
                    self.focus_request = Some(Focus::Tree);
                }
                Step::MoveBefore { page, sibling } => {
                    let _ = self.run_command("page.move", &json!({ "page": page, "before": sibling }));
                    self.focus_request = Some(Focus::Tree);
                }
            },
        }
    }

    fn toggle(&mut self, id: &str) {
        if !self.tree.expanded.remove(id) {
            self.tree.expanded.insert(id.to_owned());
        }
    }

    fn editor_ui(&mut self, ui: &mut Ui, rect: Rect) {
        let mut ed = self.panel(ui, rect, "nc-editor-panel", craft_theme::ColorToken::SurfacePage);
        if !self.sidebar_visible() && ed.button(tr("Show pages")).clicked() {
            let _ = self.run_command(UI_SIDEBAR, &json!({ "show": true }));
        }
        match self.view {
            View::Trash => self.trash_ui(&mut ed),
            View::Conflicts => self.conflicts_ui(&mut ed),
            View::Page => self.page_ui(&mut ed),
        }
    }

    fn page_ui(&mut self, ui: &mut Ui) {
        let m = self.metrics;
        // The one switch between the block view and source mode (`source.rs`).
        if self.source.is_some() {
            self.source_ui(ui);
            return;
        }
        let Some((id, name)) = self.page.as_ref().map(|p| (p.id.clone(), shown(&p.title))) else {
            self.no_page_ui(ui);
            return;
        };
        let icon = self.tree.icon_of(&id);
        let title = titled(icon, &name);
        let undrawn = icon.is_some_and(|i| !drawable(ui.ctx(), i));
        let editable = self.can_edit() && matches!(self.page.as_ref().map(|p| &p.body), Some(Body::Blocks(_)));
        let conflicted = matches!(self.page.as_ref().map(|p| &p.body), Some(Body::Conflicted(_)));
        let cut = matches!(self.page.as_ref().map(|p| &p.body), Some(Body::Cut(_)));
        self.sync_links();
        // Keys are taken before anything is drawn, so the frame shows their result.
        let focus = self.editor_input(ui, page_id());
        let region = ui.available_rect_before_wrap();
        let resp = ui.interact(region, page_id(), Sense::focusable_noninteractive());
        resp.widget_info(|| WidgetInfo::labeled(Role::Document, true, title.clone()));
        ui.ctx().accesskit_node_builder(resp.id, |n| {
            if !editable {
                n.set_read_only();
            }
            if cut {
                n.set_description(tr(PAGE_CUT));
            } else if undrawn {
                n.set_description(tr(NO_EMOJI_FONT));
            }
        });
        if resp.has_focus() {
            ui.painter().rect_stroke(
                region,
                m.radius,
                Stroke::new(m.focus_width, self.colour(craft_theme::ColorToken::LineFocus, ui.visuals().selection.stroke.color)),
                StrokeKind::Inside,
            );
        }
        if undrawn {
            // Wrapped, so a long title goes on under the marker instead of out of the panel.
            ui.horizontal_wrapped(|ui| {
                let (slot, marker) = ui.allocate_exact_size(vec2(m.indent, m.row_height), Sense::hover());
                self.paint_icon_marker(ui, ui.painter(), slot.center());
                marker.on_hover_text(tr(NO_EMOJI_FONT));
                ui.heading(&name).on_hover_text(tr(NO_EMOJI_FONT));
            });
        } else {
            ui.heading(&title);
        }
        if self.workspace.as_ref().is_some_and(|w| w.read_only) {
            ui.label(tr("This workspace is read-only: the page cannot be edited."));
        }
        if cut {
            ui.label(tr(PAGE_CUT));
        }
        // A conflicted page has its own way there, in its notice.
        let source = !conflicted && ui.button(tr("Source")).clicked();
        ui.add_space(m.gap);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match self.page.as_ref().map(|p| &p.body) {
            Some(Body::Conflicted(_)) => self.conflicted_ui(ui, &id),
            Some(Body::Missing(why)) => {
                ui.label(tr(why));
            }
            _ => {
                self.blocks_ui(ui, focus);
                let mut acts = Vec::new();
                self.backlinks_ui(ui, &mut acts);
                for act in acts {
                    if let crate::links::LinkAct::OpenPage(page) = act {
                        let _ = self.run_command(UI_OPEN_PAGE, &json!({ "page": page }));
                        ui.ctx().request_repaint();
                    }
                }
            }
        });
        if source {
            let _ = self.run_command(UI_SOURCE_MODE, &json!({ "on": true }));
        }
    }

    fn trash_ui(&mut self, ui: &mut Ui) {
        let mut acts: Vec<Act> = Vec::new();
        let mut confirm = self.confirm.clone();
        let mut close = false;
        let mut next_focus: Option<Option<String>> = None;
        let heading_id = Id::unique("nc-trash-heading");
        // Where focus goes after a row left the list (set by the click of the frame before).
        let want = self.trash_focus.take();
        let want_row = want.clone().flatten().filter(|id| self.trash.iter().any(|(t, _)| t == id));
        ui.horizontal(|ui| {
            let heading = ui.heading(tr("Trash"));
            let stop = ui.interact(heading.rect, heading_id, Sense::focusable_noninteractive());
            stop.widget_info(|| WidgetInfo::labeled(Role::Heading, true, tr("Trash")));
            if want.is_some() && want_row.is_none() {
                ui.memory_mut(|m| m.request_focus(heading_id));
            }
            if ui.button(tr("Close trash")).clicked() {
                close = true;
            }
        });
        ui.label(tr("Automatic purge is not applied in this version: pages stay in the trash until you delete them."));
        let empty = self.trash.is_empty();
        if empty {
            ui.label(tr("The trash is empty."));
        } else if confirm == Some(Confirm::EmptyTrash) {
            ui.horizontal(|ui| {
                let b = ui.button(tr("Confirm empty trash"));
                if b.clicked() {
                    acts.push(Act::Run("page.emptyTrash", json!({})));
                    confirm = None;
                }
                if ui.button(tr("Cancel")).clicked() {
                    confirm = None;
                }
            });
        } else if ui.button(tr("Empty trash")).clicked() {
            confirm = Some(Confirm::EmptyTrash);
        }
        let order: Vec<String> = self.trash.iter().map(|(id, _)| id.clone()).collect();
        // The row after the one that leaves, else the one before, else the heading.
        let after = |id: &str| {
            let at = order.iter().position(|o| o == id)?;
            order.get(at + 1).or_else(|| at.checked_sub(1).and_then(|p| order.get(p))).cloned()
        };
        for (id, title) in &self.trash {
            ui.push_id(id, |ui| {
                let row = ui.horizontal(|ui| {
                    ui.label(shown(title));
                    let name = |verb: &str| format!("{} {}", tr(verb), shown(title));
                    let restore = ui.button(tr("Restore"));
                    ui.ctx().accesskit_node_builder(restore.id, |n| n.set_label(name("Restore")));
                    if want_row.as_deref() == Some(id.as_str()) {
                        ui.memory_mut(|m| m.request_focus(restore.id));
                    }
                    if restore.clicked() {
                        next_focus = Some(after(id));
                        acts.push(Act::Run("page.restore", json!({ "page": id })));
                    }
                    if confirm == Some(Confirm::Delete(id.clone())) {
                        let sure = ui.button(tr("Confirm delete forever"));
                        ui.ctx().accesskit_node_builder(sure.id, |n| n.set_label(name("Confirm delete forever")));
                        if sure.clicked() {
                            next_focus = Some(after(id));
                            acts.push(Act::Run("page.delete", json!({ "page": id })));
                            confirm = None;
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            confirm = None;
                        }
                    } else {
                        let delete = ui.button(tr("Delete forever"));
                        ui.ctx().accesskit_node_builder(delete.id, |n| n.set_label(name("Delete forever")));
                        if delete.clicked() {
                            confirm = Some(Confirm::Delete(id.clone()));
                        }
                    }
                });
                row.response.widget_info(|| WidgetInfo::labeled(Role::Label, true, shown(title)));
                ui.ctx().accesskit_node_builder(row.response.id, |n| {
                    n.set_role(Role::ListItem);
                    n.set_label(shown(title));
                });
            });
        }
        self.confirm = confirm;
        if next_focus.is_some() {
            self.trash_focus = next_focus;
        }
        if close {
            self.view = View::Page;
            self.confirm = None;
        }
        for act in acts {
            self.apply(act);
        }
    }

    fn status_ui(&mut self, ui: &mut Ui, rect: Rect) {
        let m = self.metrics;
        let region = ui.interact(rect, status_id(), Sense::focusable_noninteractive());
        region.widget_info(|| WidgetInfo::labeled(Role::Status, true, tr("Status")));
        ui.painter().rect_filled(rect, 0.0, self.colour(craft_theme::ColorToken::SurfaceChrome, ui.visuals().panel_fill));
        if region.has_focus() {
            let line = self.colour(craft_theme::ColorToken::LineFocus, ui.visuals().selection.stroke.color);
            ui.painter().rect_stroke(rect, 0.0, Stroke::new(m.focus_width, line), StrokeKind::Inside);
        }
        let mut st = ui.new_child(
            UiBuilder::new().id_salt("nc-status-row").max_rect(rect.shrink2(vec2(m.pad, 0.0))).layout(Layout::left_to_right(Align::Center)),
        );
        st.set_clip_rect(rect.intersect(ui.clip_rect()));
        let (name, read_only) = self.workspace.as_ref().map(|w| (w.name.clone(), w.read_only)).unwrap_or_default();
        st.label(name);
        let pages = self.tree.len();
        st.label(if pages == 1 { tr("1 page").to_owned() } else { format!("{pages} {}", tr("pages")) });
        st.label(if self.notices == 1 { tr("1 notice").to_owned() } else { format!("{} {}", self.notices, tr("notices")) });
        let saved = if self.source_dirty() { tr("Not saved") } else { tr("Saved") };
        st.label(if read_only { tr("Read-only workspace") } else { saved });
        for message in [self.caret_said(), (!self.status.is_empty()).then(|| self.status.clone())].into_iter().flatten() {
            let said = st.label(message);
            // A change of the message is announced without moving focus.
            st.ctx().accesskit_node_builder(said.id, |n| n.set_live(egui::accesskit::Live::Polite));
        }
    }

    /// Pages mode: the live pages for the typed text, at any depth. The title search comes first,
    /// best match first; then the titles that only hold the typed letters in order. While the text
    /// is being indexed there is no search yet: the letters alone find, the closest titles first.
    /// Without text, every page in tree order (there is no list of recent pages yet).
    fn palette_pages(&mut self, pal: &mut Palette) -> Vec<(String, String)> {
        if let Some((query, found)) = &pal.found
            && *query == pal.query
        {
            return found.clone();
        }
        let found = self.find_pages(&pal.query);
        pal.found = Some((pal.query.clone(), found.clone()));
        found
    }

    /// The live pages for `query`, as (id, title shown): what the palette and the page picker list.
    pub(crate) fn find_pages(&mut self, query: &str) -> Vec<(String, String)> {
        fn walk(list: &[crate::tree::Node], out: &mut Vec<(String, String)>) {
            for n in list.iter().filter(|n| !n.trashed) {
                out.push((n.id.clone(), shown(&n.title)));
                walk(&n.children, out);
            }
        }
        let mut all = Vec::new();
        walk(&self.tree.roots, &mut all);
        if query.trim().is_empty() {
            all
        } else if self.session.index_status() == IndexStatus::Building {
            // A search would wait for the build and hold the frame.
            let typed = fold(query.trim());
            all.retain(|(_, title)| palette::subsequence(query, title));
            all.sort_by_cached_key(|(_, title)| {
                let title = fold(title);
                (title != typed, !title.starts_with(&typed), !title.contains(&typed))
            });
            all
        } else {
            let params = json!({ "text": query, "scope": "titles", "limit": 200 });
            // A text the search refuses (too long) leaves the letter matching below.
            let results = self.session.run("search.query", &params, &Actor::app()).unwrap_or_default();
            let titles: HashMap<&str, &str> = all.iter().map(|(id, title)| (id.as_str(), title.as_str())).collect();
            let mut found: Vec<(String, String)> = results
                .get("results")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|r| r.get("item").and_then(Value::as_str))
                .filter_map(|id| Some((id.to_owned(), (*titles.get(id)?).to_owned())))
                .collect();
            let listed: HashSet<String> = found.iter().map(|(id, _)| id.clone()).collect();
            found.extend(all.iter().filter(|(id, title)| !listed.contains(id) && palette::subsequence(query, title)).cloned());
            found
        }
    }

    fn palette_ui(&mut self, ui: &mut Ui, full: Rect) {
        let Some(mut pal) = self.palette.take() else { return };
        let m = self.metrics;
        let ctx = ui.ctx().clone();
        let width = m.palette_width.min((full.width() - 2.0 * m.pad).max(m.row_height));
        let at: Pos2 = pos2(full.center().x - width / 2.0, full.min.y + m.pad * 3.0);
        let page = self.tree.cursor.clone();
        let entries = if pal.prompt.is_none() && pal.mode == Mode::Commands {
            palette::entries(&self.registry, &self.session, page.as_deref(), &|id| self.command_enabled(id), &pal.query)
        } else {
            Vec::new()
        };
        let pages = if pal.mode == Mode::Pages { self.palette_pages(&mut pal) } else { Vec::new() };
        let count = if pal.mode == Mode::Pages { pages.len() } else { entries.len() };
        if pal.selected >= count {
            pal.selected = entries.iter().position(|e| e.enabled()).unwrap_or(0);
        }
        let mut run: Option<(&'static str, Value)> = None;
        let mut ask: Option<Prompt> = None;
        let mut close = false;
        let mut cancel_prompt = false;
        let mut entered = false;
        let fill = self.colour(craft_theme::ColorToken::SurfaceRaised, ui.visuals().window_fill);
        let edge = self.colour(craft_theme::ColorToken::LineBorder, ui.visuals().window_stroke.color);
        egui::Area::new(Id::unique("nc-palette")).order(Order::Foreground).fixed_pos(at).show(&ctx, |ui| {
            let framed = egui::Frame::new()
                .fill(fill)
                .stroke(Stroke::new(m.stroke_thin, edge))
                .inner_margin(m.pad)
                .corner_radius(m.radius_surface)
                .show(ui, |ui| {
                    ui.set_width(width - 2.0 * m.pad);
                    let idle = if pal.mode == Mode::Pages { tr("Search pages") } else { tr("Search commands") };
                    let removable =
                        pal.prompt.as_ref().is_some_and(|p| p.pending.first().is_some_and(|f| palette::nullable(&self.registry, p.command, f)));
                    let heading = pal
                        .prompt
                        .as_ref()
                        .map(|p| if removable { format!("{} ({})", tr(p.label), tr("leave empty to remove")) } else { tr(p.label).to_owned() });
                    let name = match (&pal.prompt, &heading) {
                        (Some(p), Some(heading)) => format!("{heading}: {}", p.pending.first().copied().unwrap_or("")),
                        _ => idle.to_owned(),
                    };
                    if let Some(heading) = &heading {
                        ui.label(heading);
                    }
                    let (down, up) = ui.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::ArrowDown), i.consume_key(Modifiers::NONE, Key::ArrowUp)));
                    let edit = egui::TextEdit::singleline(&mut pal.query).id(palette_input_id()).hint_text(&name).desired_width(f32::INFINITY);
                    let input = ui.add(edit);
                    ctx.accesskit_node_builder(input.id, |n| n.set_label(name.clone()));
                    if input.changed() {
                        pal.selected = 0;
                        // A `>` typed first turns pages mode into commands mode; it stays out of the filter.
                        if pal.mode == Mode::Pages && pal.prompt.is_none() && pal.query.starts_with('>') {
                            pal.mode = Mode::Commands;
                            pal.query.remove(0);
                            ctx.request_repaint();
                        }
                    }
                    // `Mod+Shift+P` and `Mod+P` switch the open palette to commands and pages mode.
                    if pal.prompt.is_none() {
                        let to_commands = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::P));
                        let to_pages = !to_commands && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::P));
                        let to = if to_commands {
                            Some(Mode::Commands)
                        } else if to_pages {
                            Some(Mode::Pages)
                        } else {
                            None
                        };
                        if let Some(mode) = to.filter(|m| *m != pal.mode) {
                            pal.mode = mode;
                            pal.query.clear();
                            pal.selected = 0;
                            ctx.request_repaint();
                        }
                    }
                    if pal.mode == Mode::Pages && self.session.index_status() == IndexStatus::Building {
                        let said = ui.label(tr("The text is being indexed; only titles are searched so far"));
                        ctx.accesskit_node_builder(said.id, |n| n.set_live(egui::accesskit::Live::Polite));
                    }
                    if count == 0 && pal.prompt.is_none() {
                        let said = ui.label(match (pal.mode, pal.query.trim().is_empty()) {
                            (Mode::Pages, true) => tr("There are no pages yet. New page makes the first one, and it will be found here."),
                            (Mode::Pages, false) => tr("No page has these words. Try fewer of them, or make the page with New page."),
                            _ => tr("No command has this name. Leave it empty to see them all."),
                        });
                        ctx.accesskit_node_builder(said.id, |n| n.set_live(egui::accesskit::Live::Polite));
                    }
                    let n = count;
                    if down && n > 0 {
                        pal.selected = (pal.selected + 1) % n;
                    }
                    if up && n > 0 {
                        pal.selected = (pal.selected + n - 1) % n;
                    }
                    let enter = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    entered = enter;
                    if ui.input(|i| i.key_pressed(Key::Escape)) {
                        if pal.prompt.is_some() {
                            cancel_prompt = true;
                        } else {
                            close = true;
                        }
                    }
                    let mut chosen: Option<usize> = if enter { Some(pal.selected) } else { None };
                    egui::ScrollArea::vertical().max_height(m.row_height * m.palette_rows as f32).show(ui, |ui| {
                        for (i, (_, title)) in pages.iter().enumerate() {
                            let text = if i == pal.selected { egui::RichText::new(title).strong() } else { egui::RichText::new(title) };
                            let button =
                                ui.add(egui::Button::new(text).selected(i == pal.selected).min_size(vec2(ui.available_width(), m.row_height)));
                            if button.clicked() {
                                chosen = Some(i);
                            }
                        }
                        for (i, e) in entries.iter().enumerate() {
                            let text =
                                if i == pal.selected && e.enabled() { egui::RichText::new(e.text()).strong() } else { egui::RichText::new(e.text()) };
                            let button = ui.add_enabled(
                                e.enabled(),
                                egui::Button::new(text).selected(i == pal.selected).min_size(vec2(ui.available_width(), m.row_height)),
                            );
                            if button.clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
                    if let Some((id, _)) = chosen.and_then(|i| pages.get(i)) {
                        run = Some((UI_OPEN_PAGE, json!({ "page": id })));
                    }
                    if let Some(e) = chosen.and_then(|i| entries.get(i)).filter(|e| e.enabled()) {
                        match &e.invocation {
                            Invocation::Ready(params) => run = Some((e.id, params.clone())),
                            Invocation::Ask { fixed, fields } => {
                                ask = Some(Prompt { command: e.id, label: e.label, params: fixed.clone(), pending: fields.clone() });
                            }
                            Invocation::Disabled(_) => {}
                        }
                    }
                    // An Enter on an empty prompt does nothing, unless empty means "remove".
                    if enter
                        && (removable || !pal.query.trim().is_empty())
                        && let Some(p) = pal.prompt.as_mut()
                    {
                        if let Some(field) = p.pending.first().copied() {
                            let typed = std::mem::take(&mut pal.query);
                            let value = match typed.trim() {
                                "" if removable => Value::Null,
                                trimmed if removable => Value::String(trimmed.to_owned()),
                                _ => Value::String(typed),
                            };
                            p.params.insert(field.to_owned(), value);
                            p.pending.remove(0);
                        }
                        if p.pending.is_empty() {
                            run = Some((p.command, Value::Object(std::mem::take(&mut p.params))));
                        }
                    }
                });
            let dialog = if pal.mode == Mode::Pages { tr("Open page") } else { tr("Command palette") };
            framed.response.widget_info(|| WidgetInfo::labeled(Role::Dialog, true, dialog));
        });
        if let Some(p) = ask {
            pal.query.clear();
            pal.prompt = Some(p);
            self.focus_request = Some(Focus::Palette);
        }
        if cancel_prompt {
            pal.prompt = None;
            pal.query.clear();
            self.focus_request = Some(Focus::Palette);
        }
        if run.is_some() || close {
            self.focus_request = pal.return_focus;
            if let Some((id, params)) = run {
                let _ = self.run_command(id, &params);
            }
            // The palette is closed; `run_command` may have opened it again (`ui.palette` itself).
        } else {
            // Enter takes focus out of a single-line input, whatever it did: the input gets it back
            // (each field, an empty prompt, a disabled entry, an empty list). Tab to an entry stays free.
            if self.focus_request.is_none() && (entered || ctx.memory(|m| m.focused()).is_none()) {
                self.focus_request = Some(Focus::Palette);
            }
            self.palette = Some(pal);
        }
    }

    /// Sends focus where a command asked, and remembers where it is. A capture (`preview`) asks
    /// for the remembered place again on its fresh context and leaves the pending request alone.
    fn focus_pass(&mut self, ctx: &egui::Context) {
        let id_of = |f: Focus, app: &NotecraftApp| match f {
            Focus::Tree => app.tree.cursor.as_deref().map(row_id),
            Focus::Page if app.view == View::Conflicts => Some(crate::conflicts::heading_id()),
            Focus::Page if app.source.is_some() => Some(source::editor_id()),
            Focus::Page => Some(app.caret_widget().unwrap_or_else(page_id)),
            Focus::Status => Some(status_id()),
            Focus::Palette => Some(palette_input_id()),
        };
        let want = self.focus_request.or(if self.preview { self.last_focus } else { None });
        if let Some(f) = want
            && let Some(id) = id_of(f, self)
        {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        if !self.preview {
            self.focus_request = None;
            if let Some(now) = ctx.memory(|m| m.focused()) {
                for f in [Focus::Tree, Focus::Page, Focus::Status, Focus::Palette] {
                    if id_of(f, self) == Some(now) {
                        self.last_focus = Some(f);
                    }
                }
                if now == page_id() || self.is_block_widget(now) {
                    self.last_focus = Some(Focus::Page);
                }
            }
        }
    }
}
