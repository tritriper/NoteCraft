//! The shortcut sheet (US-L1-25): every key of the keymap, grouped by where it works and written as
//! this system writes it, with a filter.

use egui::accesskit::Live;
use egui::accesskit::Role;
use egui::{Align2, FontId, Id, Key, Modifiers, Sense, Ui, WidgetInfo, pos2, vec2};

use crate::app::{Focus, NotecraftApp, tr};
use crate::keymap::{self, Place, Shortcut};

/// The open sheet.
#[derive(Default)]
pub(crate) struct Sheet {
    query: String,
    /// Where the focus was, by its place in the shell, or by its widget on the welcome screen.
    pub(crate) back: Option<Focus>,
    from: Option<Id>,
    shown: bool,
}

/// The id of the filter.
fn filter_id() -> Id {
    Id::unique("nc-shortcuts-filter")
}

/// What one line of the sheet says.
struct Line {
    name: String,
    keys: String,
    spoken: String,
}

impl NotecraftApp {
    pub(crate) fn open_shortcuts(&mut self) {
        // The palette gives back the focus it took when it runs a command.
        let back = self.focus_request.take().or(self.last_focus);
        if self.shortcuts.is_none() {
            self.shortcuts = Some(Sheet { back, ..Sheet::default() });
        }
    }

    pub(crate) fn shortcuts_ui(&mut self, ui: &mut Ui) {
        let Some(mut sheet) = self.shortcuts.take() else { return };
        let m = self.metrics;
        let ctx = ui.ctx().clone();
        if !sheet.shown {
            sheet.from = ctx.memory(|mem| mem.focused());
            sheet.shown = !self.preview;
        }
        let platform = craft_keymap::egui::platform(&ctx);
        let list = keymap::shortcuts(&self.registry, platform);
        let room = ui.max_rect().size();
        let width = (m.palette_width * 1.2).min(room.x - 4.0 * m.pad).max(m.row_height);
        let mut close = false;
        // At once: nothing here moves or fades.
        let id = Id::unique("nc-shortcuts");
        let modal = egui::Modal::new(id).area(egui::Modal::default_area(id).fade_in(false)).show(&ctx, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.heading(tr("Keyboard shortcuts"));
                close = ui.button(tr("Close")).clicked();
            });
            // The filter keeps the focus: these keys scroll the list.
            let mut scroll = 0.0;
            ui.input_mut(|i| {
                for (key, by) in [(Key::ArrowDown, -1.0), (Key::ArrowUp, 1.0), (Key::PageDown, -10.0), (Key::PageUp, 10.0)] {
                    scroll += by * i.count_and_consume_key(Modifiers::NONE, key) as f32;
                }
            });
            let filter = egui::TextEdit::singleline(&mut sheet.query).id(filter_id()).hint_text(tr("Search shortcuts")).desired_width(f32::INFINITY);
            let filter = ui.add(filter);
            ctx.accesskit_node_builder(filter.id, |n| n.set_label(tr("Search shortcuts")));
            if ctx.memory(|mem| mem.focused()).is_none_or(|id| Some(id) == sheet.from) {
                filter.request_focus();
            }
            let words: Vec<String> = sheet.query.to_lowercase().split_whitespace().map(str::to_owned).collect();
            let mut found = 0;
            let height = (room.y - 8.0 * m.row_height).max(2.0 * m.row_height);
            egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(height).show(ui, |ui| {
                if scroll != 0.0 {
                    ui.scroll_with_delta(vec2(0.0, scroll * m.row_height));
                }
                for place in Place::ALL {
                    let lines: Vec<Line> =
                        list.iter().filter(|s| s.place == place).map(|s| line(&ctx, s, platform)).filter(|l| l.has(&words)).collect();
                    if lines.is_empty() {
                        continue;
                    }
                    found += lines.len();
                    ui.add_space(m.gap);
                    let heading = ui.strong(tr(place.label()));
                    ctx.accesskit_node_builder(heading.id, |n| {
                        n.set_role(Role::Heading);
                        n.set_label(tr(place.label()));
                    });
                    for l in &lines {
                        self.shortcut_line(ui, l);
                    }
                }
            });
            if found == 0 {
                let said = ui.label(tr("No shortcut has this name or key. Leave it empty to see them all."));
                ctx.accesskit_node_builder(said.id, |n| n.set_live(Live::Polite));
            }
        });
        modal.response.widget_info(|| WidgetInfo::labeled(Role::Dialog, true, tr("Keyboard shortcuts")));
        if close || modal.should_close() {
            self.focus_request = sheet.back;
            if let Some(id) = sheet.from.filter(|_| sheet.back.is_none()) {
                ctx.memory_mut(|mem| mem.request_focus(id));
            }
            ctx.request_repaint();
        } else {
            self.shortcuts = Some(sheet);
        }
    }

    /// The name at the left, on as many rows as it needs, and the keys at the right.
    fn shortcut_line(&self, ui: &mut Ui, l: &Line) {
        let m = self.metrics;
        let (text, muted) = (ui.visuals().text_color(), self.colour(craft_theme::ColorToken::TextMuted, ui.visuals().weak_text_color()));
        let font = FontId::proportional(m.body_size);
        let width = ui.available_width() - m.gap;
        let keys = ui.painter().layout(l.keys.clone(), font.clone(), muted, width / 2.0);
        let name = ui.painter().layout(l.name.clone(), font, text, width - keys.size().x - 2.0 * m.gap);
        let (rect, resp) = ui.allocate_exact_size(vec2(width, keys.size().y.max(name.size().y) + m.gap), Sense::hover());
        resp.widget_info(|| WidgetInfo::labeled(Role::ListItem, true, format!("{}: {}", l.name, l.spoken)));
        let top = rect.min.y + m.gap / 2.0;
        ui.painter().galley(pos2(rect.min.x, top), name, text);
        let at = Align2::RIGHT_TOP.anchor_size(pos2(rect.max.x, top), keys.size());
        ui.painter().galley(at.min, keys, muted);
    }
}

fn line(ctx: &egui::Context, s: &Shortcut, platform: craft_keymap::Platform) -> Line {
    let (written, spoken) = keymap::written(&s.chords, platform);
    // The symbols of macOS, when the fonts have them.
    let keys = if crate::shell::drawable(ctx, &written) { written } else { spoken.clone() };
    let name = if s.is_not_yet() { format!("{} ({})", tr(s.label), tr("not available yet")) } else { tr(s.label).to_owned() };
    Line { name, keys, spoken }
}

impl Line {
    fn has(&self, words: &[String]) -> bool {
        let hay = format!("{} {} {}", self.name, self.keys, self.spoken).to_lowercase();
        words.iter().all(|w| hay.contains(w.as_str()))
    }
}
