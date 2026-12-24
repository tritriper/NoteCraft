//! US-L1-13, the folder watcher in the window: over a fake port, and once on the real disk.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use egui::accesskit::{Live, Role};
use egui::{Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_engine::{Actor, FolderWatch, WatchBatch};
use notecraft_ui_egui::{NotecraftApp, UI_OPEN_PAGE, Waker, WatcherFactory, disk_watcher};
use serde_json::json;

use crate::shell::{Scratch, find, harness_sized, item, open, press, registry, workspace};

/// How long the real watcher may take on a loaded machine before the test gives up.
const DEADLINE: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
struct Fake(Rc<RefCell<Vec<WatchBatch>>>);

impl FolderWatch for Fake {
    fn take(&mut self) -> WatchBatch {
        self.0.borrow_mut().pop().unwrap_or_default()
    }
}

struct W {
    _s: Scratch,
    project: PathBuf,
    file: PathBuf,
    h: Harness<'static, NotecraftApp>,
}

impl W {
    /// A window on page "Alpha" holding one paragraph, watched by what `factory` makes.
    fn new(tag: &str, factory: WatcherFactory) -> W {
        let s = Scratch::new(tag);
        let (project, ids) = workspace(&s, &["Alpha"]);
        let file = std::fs::read_dir(project.join("notecraft").join("pages")).unwrap().flatten().next().unwrap().path();
        let text = std::fs::read_to_string(&file).unwrap() + "\nfirst line\n";
        std::fs::write(&file, text).unwrap();
        let mut app = NotecraftApp::new(registry());
        app.set_folder_watcher(factory);
        open(&mut app, &project);
        app.run_command(UI_OPEN_PAGE, &json!({ "page": ids[0] })).unwrap();
        let h = harness_sized(app, vec2(1000.0, 640.0));
        W { _s: s, project, file, h }
    }

    fn faked(tag: &str) -> (W, Fake) {
        let fake = Fake::default();
        let port = fake.clone();
        (W::new(tag, Box::new(move |_, _| Ok(Box::new(port.clone())))), fake)
    }

    fn edit_outside(&self, from: &str, to: &str) {
        let text = std::fs::read_to_string(&self.file).unwrap();
        std::fs::write(&self.file, text.replace(from, to)).unwrap();
    }

    fn event(&mut self, fake: &Fake) {
        let name = self.file.file_name().unwrap().to_string_lossy();
        fake.0.borrow_mut().push(WatchBatch { paths: vec![format!("pages/{name}")], ..WatchBatch::default() });
        // Frames of the harness's clock, a quarter of a second each: well past the quiet time.
        for _ in 0..12 {
            self.h.step();
        }
    }
}

#[test]
fn an_outside_change_reaches_the_window_without_a_focus_change() {
    let (mut w, fake) = W::faked("watch-outside");
    w.edit_outside("first line", "changed outside");
    w.event(&fake);
    assert!(find(&w.h, Role::Paragraph, "changed outside").is_some(), "{}", w.h.state().status());
}

#[test]
fn the_window_s_own_typing_causes_no_reload_no_notice_and_keeps_undo() {
    let (mut w, fake) = W::faked("watch-own");
    item(&w.h, Role::Paragraph, "first line").click();
    w.h.run();
    press(&mut w.h, Modifiers::NONE, Key::End);
    item(&w.h, Role::Paragraph, "first line").type_text(" typed");
    w.h.run();
    let status = w.h.state().status().to_owned();
    w.event(&fake);
    assert!(fake.0.borrow().is_empty(), "the watcher was asked");
    assert_eq!(w.h.state().status(), status);
    assert!(item(&w.h, Role::Paragraph, "first line typed").is_focused());
    w.h.state_mut().run_command("edit.undo", &json!({})).unwrap();
    assert!(!std::fs::read_to_string(&w.file).unwrap().contains("typed"));
    // Right after a write of its own, an outside one to the same file is still seen.
    w.edit_outside("first line", "changed outside");
    w.event(&fake);
    assert!(find(&w.h, Role::Paragraph, "changed outside").is_some(), "{}", w.h.state().status());
}

#[test]
fn a_watcher_that_cannot_start_is_said_once_and_focus_still_rescans() {
    let tried = Rc::new(RefCell::new(0));
    let count = tried.clone();
    let mut w = W::new(
        "watch-fails",
        Box::new(move |_, _| {
            *count.borrow_mut() += 1;
            Err("no watches left".to_owned())
        }),
    );
    let said = w.h.state().status().to_owned();
    assert!(said.contains("not watched") && said.contains("no watches left"), "{said}");
    assert!(announced(&w, "no watches left"), "a live region says it");
    w.h.state_mut().run_command("workspace.info", &json!({})).unwrap();
    w.h.run();
    assert_eq!(*tried.borrow(), 1, "not tried again for the same folder");
    assert_eq!(w.h.state().status().matches("not watched").count(), 1);
    w.h.input_mut().focused = false;
    w.h.run();
    w.edit_outside("first line", "changed outside");
    w.h.input_mut().focused = true;
    w.h.run();
    assert!(find(&w.h, Role::Paragraph, "changed outside").is_some(), "{}", w.h.state().status());
}

/// Whether the accessibility tree holds `needle` in a polite live region.
fn announced(w: &W, needle: &str) -> bool {
    w.h.query_all_by(|_| true).any(|n| {
        let n = n.accesskit_node();
        n.live() == Live::Polite && n.label().or_else(|| n.value()).is_some_and(|text| text.contains(needle))
    })
}

#[test]
fn a_workspace_folder_that_goes_away_is_said_and_opening_it_again_watches_it() {
    let made = Rc::new(RefCell::new(Vec::<Fake>::new()));
    let keep = made.clone();
    let mut w = W::new(
        "watch-stops",
        Box::new(move |_, _| {
            let fake = Fake::default();
            keep.borrow_mut().push(fake.clone());
            Ok(Box::new(fake))
        }),
    );
    let first = made.borrow()[0].clone();
    first.0.borrow_mut().push(WatchBatch { stopped: true, ..WatchBatch::default() });
    w.h.step();
    w.h.step();
    assert!(announced(&w, "Watching the folder stopped"), "{}", w.h.state().status());
    assert_eq!(Rc::strong_count(&first.0), 2, "the watcher is dropped: the test and the list hold the rest");
    assert_eq!(made.borrow().len(), 1);
    let project = w.project.clone();
    open(w.h.state_mut(), &project);
    w.h.run();
    assert_eq!(made.borrow().len(), 2, "the same folder, opened again, is watched again");
}

/// A watcher whose drop fails, as a library's may.
struct Brittle;

impl FolderWatch for Brittle {
    fn take(&mut self) -> WatchBatch {
        WatchBatch::default()
    }
}

impl Drop for Brittle {
    fn drop(&mut self) {
        panic!("the watcher's thread is gone");
    }
}

#[test]
fn a_watcher_that_fails_while_it_is_dropped_does_not_take_the_window_down() {
    let mut w = W::new("watch-brittle", Box::new(|_, _| Ok(Box::new(Brittle))));
    w.h.state_mut().run_command("workspace.close", &json!({})).unwrap();
    w.h.run();
}

/// The real watcher, telling `woken` when something arrived.
fn real() -> (WatcherFactory, Receiver<()>) {
    let (tx, rx) = channel();
    let factory: WatcherFactory = Box::new(move |dir, waker| {
        let tx = tx.clone();
        let both: Waker = Arc::new(move || {
            let _ = tx.send(());
            waker();
        });
        disk_watcher(dir, both)
    });
    (factory, rx)
}

/// Draws frames until `done`, waiting for the watcher between them.
fn until(w: &mut W, woken: &Receiver<()>, what: &str, done: impl Fn(&W) -> bool) {
    let start = Instant::now();
    while !done(w) {
        assert!(start.elapsed() < DEADLINE, "{what}: {}", w.h.state().status());
        let _ = woken.recv_timeout(Duration::from_millis(100));
        w.h.step();
    }
}

#[test]
fn the_real_watcher_sees_files_written_outside_and_a_pages_folder_that_is_replaced() {
    let (factory, woken) = real();
    let mut w = W::new("watch-real", factory);
    w.edit_outside("first line", "changed outside");
    until(&mut w, &woken, "an edited file", |w| find(&w.h, Role::Paragraph, "changed outside").is_some());
    // As a branch switch may do it: `pages/` goes away and another one takes its place.
    let pages = w.project.join("notecraft").join("pages");
    let aside = w.project.join("aside");
    std::fs::rename(&pages, &aside).unwrap();
    std::fs::create_dir(&pages).unwrap();
    std::fs::write(pages.join("new.md"), "---\ntitle: Newcomer\n---\n").unwrap();
    until(&mut w, &woken, "a replaced folder", |w| find(&w.h, Role::TreeItem, "Newcomer").is_some());
    std::fs::write(pages.join("later.md"), "---\ntitle: Latecomer\n---\n").unwrap();
    until(&mut w, &woken, "a file in the new folder", |w| find(&w.h, Role::TreeItem, "Latecomer").is_some());
}

#[test]
fn closing_the_workspace_ends_the_watching() {
    let alive = Rc::new(RefCell::new(Vec::new()));
    let made = alive.clone();
    let mut w = W::new(
        "watch-close",
        Box::new(move |_, _| {
            let fake = Fake::default();
            made.borrow_mut().push(Rc::downgrade(&fake.0));
            Ok(Box::new(fake))
        }),
    );
    assert!(alive.borrow().iter().all(|f| f.upgrade().is_some()), "watching while the workspace is open");
    w.h.state_mut().run_as("workspace.close", &json!({}), &Actor::app()).unwrap();
    w.h.run();
    assert_eq!(alive.borrow().len(), 1);
    assert!(alive.borrow().iter().all(|f| f.upgrade().is_none()));
}
