//! US-L1-06 in the window: images and files are shown, pasted, dropped and chosen, and what cannot
//! be shown says why.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::accesskit::Role;
use egui::{Color32, ColorImage, Event, Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_ui_egui::Pick;
use serde_json::json;

use crate::editor::Page;
use crate::shell::press;

const MOD: Modifiers = Modifiers::COMMAND;
const SHIFT: Modifiers = Modifiers::SHIFT;

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    craft_png::write_8bit(&mut out, w, h, craft_png::Layout::Rgba, &[200, 30, 30, 255].repeat((w * h) as usize)).unwrap();
    out
}

/// The workspace folder of the page.
fn workspace(p: &Page) -> PathBuf {
    p.project().join("notecraft")
}

/// Writes a file under `attachments/` as another program would.
fn put(p: &Page, name: &str, bytes: &[u8]) {
    let folder = workspace(p).join("attachments");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(name), bytes).unwrap();
}

/// The name and size of the image blocks, once none is being read.
fn images(p: &mut Page) -> Vec<(String, egui::Vec2)> {
    for _ in 0..400 {
        p.h.step();
        let found: Vec<_> = p.h.query_all_by_role(Role::Image).map(|n| (n.accesskit_node().label().unwrap_or_default(), n.rect().size())).collect();
        if found.iter().all(|i| !i.0.contains("Loading")) {
            return found;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("an image is still being read");
}

fn attachments(p: &Page) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(workspace(p).join("attachments"))
        .map(|d| d.map(|e| e.unwrap().file_name().into_string().unwrap()).collect())
        .unwrap_or_default();
    names.sort();
    names
}

fn focused_role(p: &Page) -> Option<Role> {
    [Role::Paragraph, Role::Image, Role::Group].into_iter().find(|r| p.h.query_all_by_role(*r).any(|n| n.is_focused()))
}

#[test]
fn at_l1_06_a_a_pasted_image_is_copied_and_shown_and_one_undo_takes_it_away() {
    let mut p = Page::new("md-paste", "one\n\ntwo\n");
    p.click(0);
    let before = p.body();
    p.h.event(Event::PasteImage(Arc::new(ColorImage::filled([300, 100], Color32::RED))));
    p.h.step();
    let names = attachments(&p);
    assert_eq!(names.len(), 1, "{names:?}");
    assert_eq!(p.body(), format!("one\n\n![Pasted image.png](../attachments/{})\n\ntwo\n", names[0]));
    let shown = images(&mut p);
    assert_eq!(shown[0].0, "Pasted image.png");
    assert!(shown[0].1.y > 90.0, "{shown:?}");
    assert_eq!(focused_role(&p), Some(Role::Image), "the image has the focus");
    p.key(Key::Enter);
    p.type_text("after");
    assert!(p.body().contains(")\n\nafter\n\ntwo\n"), "{}", p.body());
    for _ in 0..3 {
        p.undo();
    }
    assert_eq!((p.body(), attachments(&p).len()), (before, 0));
}

#[test]
fn at_l1_06_b_a_missing_file_is_a_panel_with_its_path_and_the_image_comes_when_the_file_does() {
    let mut p = Page::new("md-missing", "a\n\n![Plan](../attachments/x1-plan.png)\n\n[Notes](../attachments/x2-notes.pdf)\n\nb\n");
    let said = images(&mut p);
    assert_eq!(said[0].0, "Plan. File not found: attachments/x1-plan.png");
    assert!(p.h.get_by_role(Role::Group).accesskit_node().label().unwrap().contains("File not found: attachments/x2-notes.pdf"));
    assert_eq!(p.h.query_all_by_role(Role::Paragraph).count(), 2, "the rest of the page is there");
    put(&p, "x1-plan.png", &png(40, 40));
    put(&p, "x2-notes.pdf", &[0; 1500]);
    assert_eq!(images(&mut p)[0].0, "Plan");
    assert_eq!(p.h.get_by_role(Role::Group).accesskit_node().label().as_deref(), Some("Notes. 1.5 KB"));
}

#[test]
fn at_l1_06_c_an_image_that_cannot_be_shown_says_why_and_keeps_its_reference() {
    let mut p = Page::new("md-bad", "a\n\n![Cut](../attachments/cut.png)\n\n![Odd](../attachments/odd.png)\n");
    let body = p.body();
    put(&p, "cut.png", &png(40, 40)[..50]);
    put(&p, "odd.png", b"what is this");
    let said = images(&mut p);
    assert_eq!(said[0].0, "Cut. This image can't be displayed: the data is damaged");
    assert_eq!(said[1].0, "Odd. This image can't be displayed: unsupported format");
    assert_eq!(p.body(), body);
}

#[test]
fn an_image_is_never_wider_than_the_text_and_never_larger_than_it_is() {
    let mut p = Page::new("md-size", "![Wide](../attachments/w.png)\n\n![Small](../attachments/s.png)\n");
    put(&p, "w.png", &png(3000, 300));
    put(&p, "s.png", &png(60, 200));
    let shown = images(&mut p);
    let page = p.h.get_by_label("Wide").rect();
    assert!(page.max.x <= 1000.0 && shown[0].1.y < 110.0, "{shown:?}");
    assert!(shown[1].1.y >= 200.0 && shown[1].1.y < 240.0, "{shown:?}");
}

#[test]
fn a_caption_is_given_in_the_menu_of_the_image() {
    let mut p = Page::new("md-caption", "a\n\n![Plan](../attachments/p.png)\n");
    put(&p, "p.png", &png(40, 40));
    images(&mut p);
    p.click(0);
    p.key(Key::ArrowDown);
    assert_eq!(focused_role(&p), Some(Role::Image));
    press(&mut p.h, MOD | SHIFT, Key::Enter);
    p.h.get_by_role(Role::TextInput).focus();
    p.h.run();
    p.type_text("The harbour");
    p.key(Key::Enter);
    assert_eq!(p.body(), "a\n\n![Plan](../attachments/p.png \"The harbour\")\n");
    assert_eq!(focused_role(&p), Some(Role::Image), "the focus is back on the image");
    assert!(p.h.get_by_role(Role::Image).accesskit_node().description().unwrap().starts_with("The harbour"));
}

#[test]
fn a_file_is_chosen_from_the_slash_menu_and_takes_the_place_of_the_empty_line() {
    let mut p = Page::new("md-pick", "a\n\n&nbsp;\n");
    p.h.state_mut().set_file_help(true, Box::new(|_| Ok(())));
    let source = p.project().join("Budget.csv");
    std::fs::write(&source, "a,b\n").unwrap();
    p.click(1);
    press(&mut p.h, MOD, Key::Home);
    p.key(Key::Delete);
    p.type_keys("/file");
    p.key(Key::Enter);
    assert_eq!(p.h.state_mut().take_pick(), Some(Pick::File));
    assert_eq!(p.h.state_mut().take_pick(), None);
    // Closed without a choice: nothing is added.
    p.h.state_mut().picked(Ok(Vec::new()));
    assert!(attachments(&p).is_empty());
    p.h.state_mut().run_command("ui.addFile", &json!({ "kind": "image" })).unwrap();
    assert_eq!(p.h.state_mut().take_pick(), Some(Pick::Image));
    p.h.state_mut().picked(Ok(vec![source]));
    p.h.run();
    assert_eq!(p.body(), format!("a\n\n[Budget.csv](../attachments/{})\n", attachments(&p)[0]));
    assert_eq!(focused_role(&p), Some(Role::Group));
}

#[test]
fn a_file_opens_with_the_system_and_one_that_may_be_a_program_is_asked_about() {
    let mut p = Page::new("md-open", "[Doc](../attachments/d.pdf)\n\n[Run](../attachments/r.sh)\n\n[Gone](../attachments/g.pdf)\n");
    put(&p, "d.pdf", b"%PDF");
    put(&p, "r.sh", b"#!/bin/sh\n");
    let opened: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = Arc::clone(&opened);
    p.h.state_mut().set_file_help(
        false,
        Box::new(move |path| {
            seen.lock().unwrap().push(path.file_name().unwrap().to_string_lossy().into_owned());
            Ok(())
        }),
    );
    let names = |o: &Arc<Mutex<Vec<String>>>| o.lock().unwrap().clone();
    let open = |p: &mut Page, n: usize| {
        let at = p.h.query_all_by_role(Role::Group).map(|n| n.rect()).nth(n).unwrap();
        p.click_at(at.center());
        press(&mut p.h, MOD | SHIFT, Key::Enter);
        p.h.get_by_label("Open file").click();
        p.h.run();
    };
    open(&mut p, 0);
    assert_eq!(names(&opened), ["d.pdf"]);
    open(&mut p, 1);
    assert_eq!(names(&opened).len(), 1, "asked first");
    assert!(p.h.get_by_label("Cancel").is_focused());
    p.key(Key::Enter);
    assert_eq!(names(&opened).len(), 1);
    open(&mut p, 1);
    p.h.get_by_label("Open file").click();
    p.h.run();
    assert_eq!(names(&opened), ["d.pdf", "r.sh"]);
    open(&mut p, 2);
    assert!(p.h.state().status().contains("File not found"), "{}", p.h.state().status());
}

#[test]
fn a_capture_of_the_window_shows_the_image_at_once() {
    let mut p = Page::new("md-shot", "![Red](../attachments/red.png)\n");
    put(&p, "red.png", &png(200, 200));
    let shot = notecraft_ui_egui::capture::render(p.h.state_mut(), 900, 500, 1.0).unwrap();
    let red = shot.rgba.as_chunks::<4>().0.iter().filter(|c| c[0] > 150 && c[1] < 60 && c[2] < 60).count();
    assert!(red > 30_000, "{red} red pixels");
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

#[test]
fn dropped_files_go_after_the_block_they_are_dropped_on_in_their_order() {
    let mut p = Page::new("md-drop", "one\n\ntwo\n");
    let files: Vec<PathBuf> = ["b.png", "a.txt"].iter().map(|n| p.project().join(n)).collect();
    std::fs::write(&files[0], png(10, 10)).unwrap();
    std::fs::write(&files[1], "x").unwrap();
    let at = crate::editor::blocks(&p.h)[0].rect.center();
    p.h.hover_at(at);
    p.h.step();
    p.h.input_mut().dropped_files = files.iter().map(|f| Arc::new(Dropped(f.clone())) as egui::DroppedFileHandle).collect();
    // The image is read beside the window, and shows when it is ready.
    images(&mut p);
    let body = p.body();
    let (one, image, file, two) = (body.find("one"), body.find("![b.png]("), body.find("[a.txt]("), body.find("two"));
    assert!(one < image && image < file && file < two && image.is_some(), "{body}");
    // A folder is refused, and says so.
    p.h.input_mut().dropped_files = vec![Arc::new(Dropped(p.project().to_path_buf()))];
    p.h.run();
    assert_eq!(p.body(), body);
    assert!(p.h.state().status().contains("not a file"), "{}", p.h.state().status());
}
