//! External changes and conflicted files in the window (US-L1-13): the rescan when the window gets
//! focus back, the notice of a conflicted page and the conflicts panel. Nothing here writes a
//! file: it runs `workspace.rescan`, `conflict.list`, `select.set` and `ui.*` commands.

use egui::accesskit::{Live, Role};
use egui::{Id, Sense, Ui, WidgetInfo};
use notecraft_engine::{Actor, CmdResult};
use serde_json::{Value, json};

use crate::app::{Focus, NotecraftApp, View, tr};
use crate::commands::{UI_CONFLICTS, UI_OPEN_PAGE, UI_SOURCE_MODE, UI_TRASH};

pub(crate) const RESCAN: &str = "workspace.rescan";

/// One entry of `conflict.list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Conflict {
    pub item: String,
    pub path: String,
    pub duplicate: bool,
}

/// The body of a conflicted page: what is shown instead of its blocks, read-only.
pub(crate) enum Conflicted {
    /// Git conflict markers: the file as it is.
    Markers { path: String, text: String },
    /// Several files carry the id: all their paths, and the text of the first two.
    Duplicate { paths: Vec<String>, copies: Vec<(String, String)> },
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn heading_id() -> Id {
    Id::unique("nc-conflicts-heading")
}

impl Conflicted {
    pub(crate) fn duplicate(details: &serde_json::Map<String, Value>) -> Conflicted {
        let list = |key: &str| details.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
        Conflicted::Duplicate {
            paths: list("paths").iter().filter_map(Value::as_str).map(str::to_owned).collect(),
            copies: list("copies")
                .iter()
                .map(|c| {
                    let mut path = text(c, "path").to_owned();
                    if c.get("truncated") == Some(&json!(true)) {
                        path = format!("{path} ({})", tr("only part of this file is shown"));
                    }
                    (path, text(c, "markdown").to_owned())
                })
                .collect(),
        }
    }
}

impl NotecraftApp {
    /// Reads `conflict.list` again and marks the tree.
    pub(crate) fn reload_conflicts(&mut self) {
        let found = self.session.run("conflict.list", &json!({}), &Actor::app()).ok();
        let list = found.as_ref().and_then(|v| v.get("conflicts")).and_then(Value::as_array);
        self.conflicts = list
            .into_iter()
            .flatten()
            .map(|c| Conflict { item: text(c, "item").to_owned(), path: text(c, "path").to_owned(), duplicate: text(c, "reason") == "duplicateId" })
            .collect();
        self.tree.conflicted = self.conflicts.iter().map(|c| c.item.clone()).collect();
    }

    pub(crate) fn conflict_count(&self) -> String {
        match self.conflicts.len() {
            1 => tr("1 conflict").to_owned(),
            n => format!("{n} {}", tr("conflicts")),
        }
    }

    /// `workspace.rescan`: what changed outside is read again. The open page refreshes in place
    /// and the caret stays near where it was; a text not saved in source mode is left alone.
    pub(crate) fn rescanned(&mut self, params: &Value, actor: &Actor) -> CmdResult {
        let kept = self.kept_caret();
        let result = self.session.run(RESCAN, params, actor);
        let found = match &result {
            Ok(v) => v,
            Err(e) => {
                self.status.clone_from(&e.message);
                return result;
            }
        };
        let any = |key: &str| found.get(key).and_then(Value::as_array).is_some_and(|a| !a.is_empty());
        let notices: Vec<&Value> = found.get("notices").and_then(Value::as_array).into_iter().flatten().collect();
        // Nothing changed: nothing on screen moves. A file that appeared and is not opened is no
        // change of a page, and is said all the same.
        if !["changed", "added", "removed"].into_iter().any(any) {
            let skipped: Vec<&str> = notices.iter().filter(|n| text(n, "code") == "file_skipped").map(|n| text(n, "message")).collect();
            if !skipped.is_empty() {
                self.notices += skipped.len();
                self.status = skipped.join(". ");
            }
            return result;
        }
        self.notices += notices.len();
        let cleared: Vec<&str> =
            notices.iter().filter(|n| matches!(text(n, "code"), "undo_history_cleared" | "file_skipped")).map(|n| text(n, "message")).collect();
        let said = if cleared.is_empty() { tr("Files changed outside NoteCraft were read again").to_owned() } else { cleared.join(". ") };
        self.refresh();
        if let Some(kept) = kept {
            self.restore_caret(&kept);
        }
        self.status = if self.conflicts.is_empty() { said } else { format!("{said}. {}", self.conflict_count()) };
        result
    }

    /// The notice of a conflicted page, the way to fix it, and its files, read-only.
    pub(crate) fn conflicted_ui(&mut self, ui: &mut Ui, id: &str) {
        let Some(crate::app::Body::Conflicted(body)) = self.page.as_ref().map(|p| &p.body) else { return };
        let mono = egui::FontId::monospace(self.metrics.mono_size);
        let shown = |ui: &mut Ui, path: &str, source: &str| {
            ui.label(path);
            let said = ui.label(egui::RichText::new(source).font(mono.clone()));
            ui.ctx().accesskit_node_builder(said.id, |n| n.set_read_only());
        };
        let mut fix = false;
        match body {
            Conflicted::Markers { path, text } => {
                let said = ui.label(tr(
                    "This page holds a Git conflict, so it is read-only and no command overwrites it. Fix it by hand in source mode: keep the lines you want, delete the marker lines and save.",
                ));
                ui.ctx().accesskit_node_builder(said.id, |n| n.set_live(Live::Polite));
                fix = ui.button(tr("Fix in source mode")).clicked();
                shown(ui, path, text);
            }
            Conflicted::Duplicate { paths, copies } => {
                let said = ui.label(format!(
                    "{} {}. {}",
                    tr("These files carry the same id:"),
                    paths.join(", "),
                    tr("Both are read-only and nothing is written. Keep one: delete the other in a file manager, or with page.delete and its path.")
                ));
                ui.ctx().accesskit_node_builder(said.id, |n| n.set_live(Live::Polite));
                for (path, text) in copies {
                    ui.separator();
                    shown(ui, path, text);
                }
            }
        }
        if fix {
            let _ = self.run_command(UI_SOURCE_MODE, &json!({ "page": id, "on": true }));
        }
    }

    /// The conflicts panel (`ui.conflicts`).
    pub(crate) fn conflicts_ui(&mut self, ui: &mut Ui) {
        let mut close = false;
        let mut open: Option<(String, bool)> = None;
        ui.horizontal(|ui| {
            let heading = ui.heading(tr("Conflicts"));
            let stop = ui.interact(heading.rect, heading_id(), Sense::focusable_noninteractive());
            stop.widget_info(|| WidgetInfo::labeled(Role::Heading, true, tr("Conflicts")));
            if std::mem::take(&mut self.focus_conflicts) {
                ui.memory_mut(|m| m.request_focus(heading_id()));
            }
            close = ui.button(tr("Close conflicts")).clicked();
        });
        if self.conflicts.is_empty() {
            ui.label(tr("No conflicted files."));
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for c in &self.conflicts {
                let title = self.tree.title_of(&c.item);
                let name = title.filter(|t| !t.is_empty()).unwrap_or_else(|| tr("Untitled"));
                let why = if c.duplicate { tr("another file carries the same id") } else { tr("Git conflict markers") };
                ui.separator();
                ui.label(format!("{name}: {why}"));
                ui.label(&c.path);
                if title.is_none() {
                    ui.label(tr("This page is in the trash: fix the file in a text editor."));
                    continue;
                }
                ui.push_id(&c.path, |ui| {
                    ui.horizontal(|ui| {
                        let b = ui.button(tr("Open"));
                        ui.ctx().accesskit_node_builder(b.id, |n| n.set_label(format!("{}: {name}", tr("Open"))));
                        if b.clicked() {
                            open = Some((c.item.clone(), false));
                        }
                        if !c.duplicate {
                            let b = ui.button(tr("Fix in source mode"));
                            ui.ctx().accesskit_node_builder(b.id, |n| n.set_label(format!("{}: {name}", tr("Fix in source mode"))));
                            if b.clicked() {
                                open = Some((c.item.clone(), true));
                            }
                        }
                    });
                });
            }
        });
        if close {
            let _ = self.run_command(UI_CONFLICTS, &json!({ "show": false }));
        }
        if let Some((page, source)) = open {
            let _ = if source {
                self.run_command(UI_SOURCE_MODE, &json!({ "page": page, "on": true }))
            } else {
                self.focus_request = Some(Focus::Page);
                self.run_command(UI_OPEN_PAGE, &json!({ "page": page }))
            };
        }
    }

    /// `ui.conflicts {show?}` → `{show, conflicts}`.
    pub(crate) fn show_conflicts(&mut self, params: &Value) -> CmdResult {
        let show = params.get("show").and_then(Value::as_bool).unwrap_or(true);
        if show {
            if self.view == View::Trash {
                let _ = self.run_command(UI_TRASH, &json!({ "show": false }));
            }
            // A text not saved stays in source mode, and the panel does not cover it.
            self.leave_source()?;
            self.reload_conflicts();
            if self.view != View::Conflicts {
                self.conflicts_return = self.last_focus;
            }
            self.view = View::Conflicts;
            self.sidebar_narrow = false;
            self.focus_conflicts = true;
        } else if self.view == View::Conflicts {
            // Closing removes the focused button: the focus goes back where it came from.
            self.view = View::Page;
            self.focus_request = Some(self.conflicts_return.unwrap_or(Focus::Tree));
        }
        Ok(json!({ "show": show, "conflicts": self.conflicts.len() }))
    }
}
