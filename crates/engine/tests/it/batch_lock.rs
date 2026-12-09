//! `Session::batch` under spec D-49: one lock, one journal, one undo step, all or nothing.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use notecraft_engine::{CmdResult, CommandSpec, Ctx, Handler, ParamsSchema, Registry, Session};
use notecraft_store::{Holder, OpenMode, Project, Workspace};
use serde_json::{Map, Value, json};

use crate::crash::*;
use crate::support::*;

static INSIDE: AtomicBool = AtomicBool::new(false);

fn item(path: &str, content: &str) -> (String, Value) {
    ("test.writeFiles".to_string(), writes(&[(path, content)]))
}

fn never_disabled(_: &Session) -> Option<&'static str> {
    None
}

fn enter(_: &mut Ctx<'_>, _: &Map<String, Value>) -> CmdResult {
    INSIDE.store(true, Ordering::SeqCst);
    Ok(json!({}))
}

fn leave(_: &mut Ctx<'_>, _: &Map<String, Value>) -> CmdResult {
    INSIDE.store(false, Ordering::SeqCst);
    Ok(json!({}))
}

fn marker(id: &'static str, run: fn(&mut Ctx<'_>, &Map<String, Value>) -> CmdResult) -> CommandSpec {
    CommandSpec {
        id,
        label: "Marker",
        location: "Test > Marker",
        shortcut: None,
        params: ParamsSchema::NONE,
        mutates: true,
        enabled: never_disabled,
        run: Handler::Apply(run),
    }
}

fn marked_registry() -> Registry {
    let mut r = registry();
    r.register(marker("test.enter", enter)).unwrap();
    r.register(marker("test.leave", leave)).unwrap();
    r
}

fn other_writer() -> Holder {
    Holder { process: Some("cli".into()), pid: Some(std::process::id()), host: None, since: None }
}

/// Tries the workspace write lock in a loop, without waiting, and counts the times it got it
/// while a batch was between its first and its last command.
fn intruder(project: &Path, stop: &Arc<AtomicBool>, got_in: &Arc<AtomicUsize>, tries: &Arc<AtomicUsize>) -> std::thread::JoinHandle<()> {
    let (project, stop, got_in, tries) = (project.to_path_buf(), Arc::clone(stop), Arc::clone(got_in), Arc::clone(tries));
    std::thread::spawn(move || {
        let Ok(ws) = Workspace::open(&Project::new(&project), OpenMode::ReadWrite) else { return };
        let me = other_writer();
        while !stop.load(Ordering::SeqCst) {
            let inside_before = INSIDE.load(Ordering::SeqCst);
            if let Ok(guard) = ws.lock(&me, Duration::ZERO) {
                if inside_before && INSIDE.load(Ordering::SeqCst) {
                    got_in.fetch_add(1, Ordering::SeqCst);
                }
                drop(guard);
            }
            tries.fetch_add(1, Ordering::SeqCst);
            std::thread::yield_now();
        }
    })
}

#[test]
fn a_foreign_writer_never_gets_the_lock_between_two_commands_of_a_batch() {
    let fx = move_fixture();
    let mut s = Session::new(marked_registry());
    s.run("workspace.open", &path_param(&fx.project), &notecraft_engine::Actor::app()).unwrap();
    s.set_lock_wait(Duration::from_secs(60));
    let stop = Arc::new(AtomicBool::new(false));
    let (got_in, tries) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let thread = intruder(&fx.project, &stop, &got_in, &tries);

    let mut commands = vec![("test.enter".to_string(), json!({}))];
    for i in 0..60 {
        commands.push(item(&format!("pages/batch{i}.md"), "x"));
    }
    commands.push(("test.leave".to_string(), json!({})));
    let outcome = s.batch(&commands, &notecraft_engine::Actor::app());
    INSIDE.store(false, Ordering::SeqCst);
    stop.store(true, Ordering::SeqCst);
    thread.join().unwrap();

    outcome.unwrap();
    assert!(tries.load(Ordering::SeqCst) > 0, "the other writer did try");
    assert_eq!(got_in.load(Ordering::SeqCst), 0, "the lock was never free while the batch was running");
}

#[test]
fn a_batch_that_fails_at_a_later_command_writes_nothing_and_names_the_index() {
    let fx = move_fixture();
    let (mut s, _) = reopen(&fx);
    let hash = tree_hash(&fx.ws);
    let journals = journal_files(&fx.ws);
    let failing: [(&str, (String, Value)); 2] =
        [("a reserved path", ("test.writeFiles".to_string(), writes(&[(".local/evil", "x")]))), ("a panic", ("test.panics".to_string(), json!({})))];
    for (label, bad) in failing {
        let commands = vec![item("pages/a.md", "A"), item("pages/old/p0.md", "changed"), item("pages/c.md", "C"), bad.clone()];
        let e = s.batch(&commands, &notecraft_engine::Actor::app()).unwrap_err();
        assert_eq!(e.details.get("failedIndex"), Some(&json!(3)), "{label}: {e:?}");
        assert_eq!(e.details.get("index"), Some(&json!(3)), "{label}");
        assert_eq!(e.details.get("command"), Some(&json!(bad.0)), "{label}");
        assert_eq!(tree_hash(&fx.ws), hash, "{label}: the tree is as it was");
        assert_eq!(journal_files(&fx.ws), journals, "{label}: no journal is left");
        assert!(!s.can_undo(), "{label}: no undo step");
        // The session's memory is as before: it still edits what the batch had touched.
        s.run("test.writeFiles", &writes(&[("pages/old/p0.md", "after")]), &notecraft_engine::Actor::app()).unwrap();
        assert_eq!(read_via_command(&mut s, "pages/old/p0.md"), json!("after"), "{label}");
        s.run("edit.undo", &json!({}), &notecraft_engine::Actor::app()).unwrap();
        assert_eq!(tree_hash(&fx.ws), hash, "{label}");
        assert!(!s.can_undo(), "{label}");
    }
}

#[test]
fn a_later_command_of_a_batch_sees_what_an_earlier_one_staged() {
    let fx = move_fixture();
    let (mut s, _) = reopen(&fx);
    let commands = vec![
        item("pages/n.md", ""),
        ("test.appendLine".to_string(), json!({ "path": "pages/n.md", "line": "two" })),
        ("test.appendLine".to_string(), json!({ "path": "pages/n.md", "line": "three" })),
    ];
    s.batch(&commands, &notecraft_engine::Actor::app()).unwrap();
    assert_eq!(std::fs::read_to_string(fx.ws.join("pages/n.md")).unwrap(), "two\nthree\n");
}

#[test]
fn a_successful_batch_is_one_journal_and_one_undo_step_that_takes_back_everything() {
    let fx = move_fixture();
    let hash = tree_hash(&fx.ws);
    let (mut s, log) = flaky_session(&fx, &[], true);
    let commands = vec![item("pages/a.md", "A"), item("pages/b.md", "B"), item("pages/old/p0.md", "changed"), item("pages/a.md", "A2")];
    s.batch(&commands, &notecraft_engine::Actor::app()).unwrap();
    assert_ne!(tree_hash(&fx.ws), hash);
    let journal_writes = {
        let log: &Mutex<Vec<(Op, String)>> = &log;
        let log = log.lock().unwrap();
        mutating(&log).iter().filter(|(op, p)| *op == Op::Write && is_journal(p)).count()
    };
    assert_eq!(journal_writes, 1, "one journal for the whole batch");

    s.run("edit.undo", &json!({}), &notecraft_engine::Actor::app()).unwrap();
    assert_eq!(tree_hash(&fx.ws), hash, "one undo took back every command");
    assert!(!s.can_undo(), "the batch was one step");
    s.run("edit.redo", &json!({}), &notecraft_engine::Actor::app()).unwrap();
    assert_eq!(std::fs::read_to_string(fx.ws.join("pages/a.md")).unwrap(), "A2");
}

#[test]
fn a_batch_refused_by_a_foreign_lock_runs_nothing() {
    let fx = move_fixture();
    let (mut s, _) = reopen(&fx);
    s.set_lock_wait(Duration::ZERO);
    let ws = Workspace::open(&Project::new(&fx.project), OpenMode::ReadWrite).unwrap();
    let guard = ws.lock(&other_writer(), Duration::from_secs(60)).unwrap();
    let hash = tree_hash(&fx.ws);
    let e = s.batch(&[item("pages/a.md", "A"), item("pages/b.md", "B")], &notecraft_engine::Actor::app()).unwrap_err();
    assert_eq!(code(&e), "disabled", "{e:?}");
    assert_eq!(detail(&e, "reason"), Some("locked"), "{e:?}");
    assert_eq!(tree_hash(&fx.ws), hash);
    drop(guard);
    assert!(!s.can_undo());
    s.batch(&[item("pages/a.md", "A")], &notecraft_engine::Actor::app()).unwrap();
}
