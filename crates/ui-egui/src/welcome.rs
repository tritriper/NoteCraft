//! The first launch and the places with nothing in them yet (US-L1-28): the welcome screen, a
//! workspace without pages, a page without text. Each says what will be there and how to start.

use std::path::Path;

use egui::Ui;
use serde_json::json;

use crate::app::{EMPTY_STATE_TITLE, NotecraftApp, tr};
use crate::attachments::Pick;
use crate::commands::{UI_CREATE_WORKSPACE, UI_OPEN_SAMPLE, UI_OPEN_WORKSPACE};
use crate::shell::ShellLayout;

/// The folder the sample goes in when the one chosen holds something.
const SAMPLE_FOLDER: &str = "NoteCraft sample";

impl NotecraftApp {
    /// The window without a workspace.
    pub(crate) fn empty_state(&mut self, ui: &mut Ui) {
        self.layout = ShellLayout::default();
        let mut run: Option<&'static str> = None;
        let mut make = None;
        let gap = self.metrics.gap;
        let width = self.metrics.sidebar_width * 1.5;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 4.0).max(gap));
            ui.heading(tr(EMPTY_STATE_TITLE));
            ui.add_space(gap);
            ui.scope(|ui| {
                ui.set_max_width(width);
                ui.label(tr("A workspace is a folder on your computer. Your pages are plain Markdown files in it: they stay yours, with or without NoteCraft."));
            });
            ui.add_space(gap * 2.0);
            for (id, name, about) in [
                (UI_OPEN_WORKSPACE, "Open…", "A folder that already has one"),
                (UI_CREATE_WORKSPACE, "Create…", "In a folder you choose, such as that of a project"),
                (UI_OPEN_SAMPLE, "Try the sample workspace…", "The notes of a small film, to learn with"),
            ] {
                let button = ui.button(tr(name));
                ui.ctx().accesskit_node_builder(button.id, |n| n.set_description(tr(about)));
                if button.clicked() {
                    run = Some(id);
                }
                ui.label(egui::RichText::new(tr(about)).small());
                ui.add_space(gap);
            }
            if !self.status.is_empty() {
                ui.add_space(gap);
                let said = ui.label(&self.status);
                // A change of the message is announced without moving focus.
                ui.ctx().accesskit_node_builder(said.id, |node| node.set_live(egui::accesskit::Live::Polite));
            }
            if let Some(folder) = &self.offer
                && ui.button(tr("Create a workspace there")).clicked()
            {
                make = Some(folder.clone());
            }
        });
        if let Some(folder) = make {
            self.folder_picked(Pick::NewFolder, &folder);
        } else if let Some(id) = run {
            // What it cannot do is said in `status`.
            let _ = self.run_command(id, &json!({}));
        }
    }

    /// The folder chosen in the dialog: opens its workspace, makes one, or puts the sample there.
    pub(crate) fn folder_picked(&mut self, pick: Pick, folder: &Path) {
        self.offer = None;
        let path = |p: &Path| json!({ "path": p.to_string_lossy() });
        let done = match pick {
            Pick::OpenFolder => {
                let done = self.run_command("workspace.open", &path(folder));
                if done.as_ref().is_err_and(|e| e.code == notecraft_engine::ErrorCode::NotFound) && folder.is_dir() {
                    let name = folder.file_name().map_or_else(|| folder.to_string_lossy(), |n| n.to_string_lossy()).into_owned();
                    self.status = format!("{} “{name}”.", tr("There is no workspace yet in the folder"));
                    // Only the welcome screen shows the offer.
                    self.offer = Some(folder.to_path_buf());
                }
                done
            }
            // A folder that has a workspace is opened: that is what is wanted there.
            Pick::NewFolder if folder.join("notecraft").join("workspace.json").is_file() => self.run_command("workspace.open", &path(folder)),
            Pick::NewFolder => self.run_command("workspace.create", &path(folder)),
            Pick::SampleFolder => {
                let done = self.run_command("workspace.openSample", &path(folder));
                let full = done.as_ref().is_err_and(|e| e.details.get("reason") == Some(&json!("notEmpty")));
                let inside = folder.join(SAMPLE_FOLDER);
                if !full {
                    done
                } else if inside.join("notecraft").is_dir() {
                    // Tried before: it is there as it was left.
                    self.run_command("workspace.open", &path(&inside))
                } else if let Err(e) = std::fs::create_dir_all(&inside) {
                    self.status = format!("{}: {e}", tr("The folder of the sample could not be made"));
                    return;
                } else {
                    self.run_command("workspace.openSample", &path(&inside))
                }
            }
            Pick::Image | Pick::File => return,
        };
        // The first page is there to read.
        if done.is_ok()
            && self.page.is_none()
            && let Some(first) = self.tree.rows().first().map(|r| r.id.clone())
        {
            let _ = self.open_page(&first);
        }
    }

    /// The page area without a page open.
    pub(crate) fn no_page_ui(&mut self, ui: &mut Ui) {
        if !self.tree.rows().is_empty() {
            ui.label(tr("Select a page in the sidebar to read it."));
            return;
        }
        ui.heading(tr("No pages yet"));
        ui.label(tr("A page holds your notes: text, lists, tables, images, and links to other pages."));
        let read_only = self.workspace.as_ref().is_some_and(|w| w.read_only);
        if !read_only && ui.button(tr("Create the first page")).clicked() {
            let _ = self.run_command("page.create", &json!({}));
        }
    }
}
