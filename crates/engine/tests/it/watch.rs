//! US-L1-13, the folder watcher over a fake port: gathering, overflow, errors and the session's
//! own writes.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;

use notecraft_engine::{Actor, FolderWatch, MAX_WAIT_MS, QUIET_MS, Registry, Session, WatchBatch, WatchStep, Watching};
use serde_json::{Value, json};

type Queue = Rc<RefCell<VecDeque<WatchBatch>>>;

struct Fake(Queue);

impl FolderWatch for Fake {
    fn take(&mut self) -> WatchBatch {
        self.0.borrow_mut().pop_front().unwrap_or_default()
    }
}

struct Ws {
    dir: PathBuf,
    session: Session,
    queue: Queue,
    watching: Watching,
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Ws {
    fn new(tag: &str) -> Ws {
        let dir = std::env::temp_dir().join(format!("nc-watch-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut session = Session::new(Registry::builtin());
        session.run("workspace.create", &json!({ "path": dir.to_str().unwrap(), "name": "Demo" }), &Actor::app()).unwrap();
        let queue = Queue::default();
        let watching = Watching::new(Box::new(Fake(queue.clone())));
        let mut ws = Ws { dir, session, queue, watching };
        // The rescan that watching starts with.
        let _ = ws.settle(0);
        ws
    }

    fn run(&mut self, id: &str, params: Value) -> Value {
        self.session.run(id, &params, &Actor::app()).unwrap()
    }

    /// The workspace-relative page files.
    fn files(&self) -> Vec<String> {
        let root = self.session.workspace_dir().unwrap().to_path_buf();
        let mut out = Vec::new();
        let mut stack = vec![root.join("pages")];
        while let Some(folder) = stack.pop() {
            for e in std::fs::read_dir(folder).unwrap().flatten() {
                if e.path().is_dir() {
                    stack.push(e.path());
                } else {
                    out.push(e.path().strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        out.sort();
        out
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.session.workspace_dir().unwrap().join(path), text).unwrap();
    }

    fn event(&self, paths: &[&str]) {
        let batch = WatchBatch { paths: paths.iter().map(|p| p.to_string()).collect(), ..WatchBatch::default() };
        self.queue.borrow_mut().push_back(batch);
    }

    fn poll(&mut self, now: u64) -> WatchStep {
        self.watching.poll(&self.session, now)
    }

    /// Takes what is queued at `now` and asks again once the folder has been quiet.
    fn settle(&mut self, now: u64) -> Option<Value> {
        let first = self.poll(now);
        first.rescan.or_else(|| self.poll(now + QUIET_MS).rescan)
    }
}

#[test]
fn watching_starts_with_one_full_rescan() {
    let ws = Ws::new("start");
    let mut watching = Watching::new(Box::new(Fake(Queue::default())));
    assert_eq!(watching.poll(&ws.session, 100).rescan, None);
    assert_eq!(watching.poll(&ws.session, 100 + QUIET_MS).rescan, Some(json!({})), "what was written since the open is seen");
    assert_eq!(watching.poll(&ws.session, 9_000), WatchStep::default(), "once");
}

/// A folder may be named like a page file; moved away, its pages must not stay.
#[test]
fn a_folder_named_like_a_page_that_is_moved_away_is_read_again() {
    let mut ws = Ws::new("md-folder");
    let folder = ws.session.workspace_dir().unwrap().join("pages/release.md");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("note.md"), "x\n").unwrap();
    ws.run("workspace.rescan", json!({}));
    std::fs::rename(&folder, ws.dir.join("aside")).unwrap();
    ws.event(&["pages/release.md"]);
    let params = ws.settle(100_000).expect("a rescan");
    assert_eq!(params, json!({ "paths": ["pages"] }));
    assert_eq!(ws.run("workspace.rescan", params)["removed"], json!(["pages/release.md/note.md"]));
}

#[test]
fn events_are_gathered_until_the_folder_is_quiet() {
    let mut ws = Ws::new("quiet");
    ws.write("pages/a.md", "one");
    ws.write("pages/b.md", "two");
    ws.event(&["pages/a.md"]);
    let step = ws.poll(1_000);
    assert_eq!((step.rescan, step.wait_ms), (None, Some(QUIET_MS)));
    ws.event(&["pages/b.md", "pages/a.md"]);
    assert_eq!(ws.poll(1_200).rescan, None);
    assert_eq!(ws.poll(1_200 + QUIET_MS - 1).rescan, None, "the second event started the quiet again");
    let step = ws.poll(1_200 + QUIET_MS);
    assert_eq!(step.rescan, Some(json!({ "paths": ["pages/a.md", "pages/b.md"] })));
    assert_eq!(step.wait_ms, None);
    assert_eq!(ws.poll(9_000), WatchStep::default(), "said once");
}

#[test]
fn a_folder_that_never_goes_quiet_is_still_read() {
    let mut ws = Ws::new("busy");
    ws.write("pages/a.md", "one");
    let mut now = 1_000;
    let due = loop {
        ws.event(&["pages/a.md"]);
        if ws.poll(now).rescan.is_some() {
            break now;
        }
        now += QUIET_MS / 2;
        assert!(now < 1_000 + MAX_WAIT_MS + QUIET_MS, "nothing was read");
    };
    assert!(due >= 1_000 + MAX_WAIT_MS);
}

#[test]
fn lost_events_lead_to_a_full_rescan_and_a_failure_is_passed_on_once() {
    let mut ws = Ws::new("lost");
    ws.event(&["pages/a.md"]);
    ws.queue.borrow_mut().push_back(WatchBatch { lost: true, failure: Some("too many watches".into()), ..WatchBatch::default() });
    assert_eq!(ws.poll(0).failure, None);
    assert_eq!(ws.poll(10).failure.as_deref(), Some("too many watches"));
    let step = ws.poll(10 + QUIET_MS);
    assert_eq!((step.rescan, step.failure), (Some(json!({})), None));
    // More paths than are worth listing, and the folder `pages` itself.
    let many: Vec<String> = (0..2_000).map(|i| format!("pages/p{i}.md")).collect();
    ws.event(&many.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(ws.settle(20_000), Some(json!({})));
    ws.event(&["pages"]);
    assert_eq!(ws.settle(30_000), Some(json!({})));
}

#[test]
fn the_session_s_own_writes_lead_to_no_rescan_and_keep_undo() {
    let mut ws = Ws::new("own");
    let parent = ws.run("page.create", json!({ "title": "Parent" }))["page"].clone();
    let child = ws.run("page.create", json!({ "title": "Child", "parent": parent }))["page"].clone();
    let page = ws.run("page.get", json!({ "page": child, "format": "source" }));
    let text = format!("{}\ntyped here\n", page["markdown"].as_str().unwrap());
    ws.run("page.setMarkdown", json!({ "page": child, "text": text, "expectedRev": page["rev"] }));
    let files = ws.files();
    let mut paths: Vec<&str> = files.iter().map(String::as_str).collect();
    // The folder of the children, a temporary file already gone and a file that is not a page.
    let folder = files.iter().find_map(|f| f.rsplit_once('/').map(|(d, _)| d).filter(|d| *d != "pages")).unwrap().to_string();
    paths.extend([folder.as_str(), "pages/.a.md.1.craft_tmp", "pages/gone.md"]);
    ws.event(&paths);
    assert_eq!(ws.settle(0), None);
    ws.run("edit.undo", json!({}));
}

#[test]
fn a_change_outside_is_named_and_the_rescan_takes_it_in() {
    let mut ws = Ws::new("outside");
    let parent = ws.run("page.create", json!({ "title": "Parent" }))["page"].clone();
    ws.run("page.create", json!({ "title": "Child", "parent": parent }));
    let before = ws.files();
    let child = before.iter().find(|f| f.matches('/').count() == 2).unwrap().clone();
    let folder = child.rsplit_once('/').unwrap().0.to_string();
    let root = ws.session.workspace_dir().unwrap().to_path_buf();
    std::fs::rename(root.join(&folder), root.join("pages/moved")).unwrap();
    // As a watcher says it: the two folders, not the files in them.
    ws.event(&[&folder, "pages/moved"]);
    let params = ws.settle(0).expect("a rescan");
    let mut both = vec![folder.as_str(), "pages/moved"];
    both.sort_unstable();
    assert_eq!(params, json!({ "paths": both }));
    let found = ws.run("workspace.rescan", params);
    assert_eq!(found["removed"], json!([child]));
    assert_eq!(found["added"].as_array().map(Vec::len), Some(1));
}

#[test]
fn hostile_paths_are_ignored() {
    let mut ws = Ws::new("hostile");
    let long = format!("pages/{}.md", "a".repeat(100_000));
    let deep = format!("pages{}", "/d".repeat(5_000));
    ws.event(&[
        "",
        "..",
        "../x.md",
        "/etc/passwd",
        "pages/../x.md",
        "pages/.cache/x.md",
        ".cache/x.md",
        "pages\\x.md",
        "C:x",
        "pages/\0.md",
        "attachments/a.md",
        &long,
    ]);
    assert_eq!(ws.settle(0), None);
    ws.event(&[&deep]);
    let _ = ws.settle(1 << 60);
    let _ = ws.poll(0);
}

// US-L1-21: a file that is not opened because of its name is still noticed.
#[test]
fn a_file_with_a_name_that_is_not_opened_leads_to_a_rescan_that_names_it() {
    let mut ws = Ws::new("odd-name");
    ws.write("pages/CON.md", "x\n");
    ws.event(&["pages/CON.md"]);
    let params = ws.settle(100_000).expect("a rescan");
    let found = ws.run("workspace.rescan", params);
    assert_eq!(found["notices"][0]["code"], json!("file_skipped"), "{found}");
}
