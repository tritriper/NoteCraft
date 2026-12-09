//! Acceptance tests of US-L0-10: atomic multi-file commits and crash recovery, with the intent
//! journal of spec gate-1.5 (SPEC 5.0.6, ADR 0008): temporaries beside the targets, the journal
//! in `.local/journal/` as the commit point, a replay forward on open, a compensating
//! transaction for a failure after the commit point.
//!
//! A many-file `test.writeFiles` (removes plus writes, the staged shape of a page move) stands
//! in for `page.move`, which arrives with US-L1-02. `CrashFiles` models a kill at every step.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use notecraft_engine::{CmdError, Roots, Session};
use notecraft_store::{JOURNAL_DIR, JOURNAL_FAMILY, digest, is_reserved};
use serde_json::{Value, json};

use crate::crash::*;
use crate::support::*;

fn staged_paths(params: &Value) -> Vec<String> {
    params["files"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap().to_string()).collect()
}

/// `recovery` of an open result; `Null` when the key is left out.
fn recovery(opened: &Value) -> &Value {
    &opened["recovery"]
}

/// Spec gate-1.5 commands.md 2: `recovery` is present only when a journal was found.
fn assert_no_recovery(opened: &Value, label: &str) {
    assert!(opened.get("recovery").is_none(), "{label}: no journal was found, so the key is left out: {opened}");
}

fn failed(opened: &Value) -> Vec<String> {
    recovery(opened)["failed"]
        .as_array()
        .unwrap_or_else(|| panic!("no recovery.failed in {opened}"))
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

/// `workspace.open` in a thread, so that a hang fails the test instead of freezing it.
fn open_timeout(project: &Path) -> Result<Value, String> {
    let (tx, rx) = mpsc::channel();
    let project: PathBuf = project.to_path_buf();
    std::thread::spawn(move || {
        let mut s = bare_session();
        let r = s.run("workspace.open", &path_param(&project), &notecraft_engine::Actor::app()).map_err(|e| format!("{}: {}", code(&e), e.message));
        let _ = tx.send(r);
    });
    rx.recv_timeout(Duration::from_secs(30)).expect("workspace.open did not return")
}

/// AT-L0-10-c: the workspace opens read-only `recovery` and says which paths it left alone.
fn assert_refused(opened: &Value, label: &str) {
    assert_eq!(opened["readOnly"], json!(true), "{label}");
    assert_eq!(opened["readOnlyReason"], json!("recovery"), "{label}");
    assert!(recovery(opened)["replayed"].is_u64() && recovery(opened)["rolledBack"].is_u64(), "{label}: {opened}");
    assert!(!failed(opened).is_empty(), "{label}: a refusal lists what it left alone (rule 15)");
}

fn assert_clean_after_open(fx: &Fixture, label: &str) {
    assert!(journal_files(&fx.ws).is_empty(), "{label}: journal files remain: {:?}", journal_files(&fx.ws));
    assert!(leftovers(&fx.ws).is_empty(), "{label}: leftovers {:?}", leftovers(&fx.ws));
}

fn err_of(r: notecraft_engine::CmdResult) -> CmdError {
    r.unwrap_err()
}

/// `content` without the craft-atomic temporaries a failed attempt may have left beside targets.
fn without_temporaries(mut state: BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    state.retain(|k, _| !k.contains("craft_tmp"));
    state
}

// AT-L0-10-a
#[test]
fn at_l0_10_a_crash_at_every_step_of_a_move_reopens_before_or_after() {
    let r = reference();
    for k in 0..=r.n {
        let fx = crashed(&r, k);
        let journal_there = k >= r.h && k < r.r;
        assert_eq!(!journal_paths(&fx.ws).is_empty(), journal_there, "k={k}: the crash left a journal exactly between its write and its removal");
        let (mut s, opened) = reopen(&fx);
        assert_eq!(opened["readOnly"], json!(false), "k={k}");
        let state = content(&fx.ws);
        if k < r.c {
            assert_eq!(state, r.before, "k={k}: a crash before the commit point must give the state before");
        } else {
            assert_eq!(state, r.after, "k={k}: a crash at or after the commit point must give the state after (roll forward)");
        }
        if journal_there {
            let rec = recovery(&opened);
            assert_eq!(failed(&opened), Vec::<String>::new(), "k={k}");
            assert_eq!(rec["replayed"], json!(r.apply - (k - r.h)), "k={k}: recovery applies the operations not yet applied, and only those");
        } else {
            assert_no_recovery(&opened, &format!("k={k}"));
        }
        assert_clean_after_open(&fx, &format!("k={k}"));
        // The reopened session is usable, not stuck in recovery.
        write_ok(&mut s, &[("pages/z.md", "z")]);
    }
}

// AT-L0-10-a (undo)
#[test]
fn crash_during_a_multi_file_undo_reopens_before_or_after() {
    let r = reference();
    let run = |k: usize| -> (Fixture, Vec<(Op, String)>) {
        let fx = clone_fixture(&r.base);
        let (mut s, ctl) = crash_session(&fx, usize::MAX);
        s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()).unwrap();
        let skip = ctl.ops().len();
        ctl.crash_after_more(k);
        let _ = s.run("edit.undo", &json!({}), &notecraft_engine::Actor::app());
        let ops = ctl.ops().split_off(skip);
        (fx, ops)
    };
    let (done, ops) = run(usize::MAX);
    assert_eq!(content(&done.ws), r.before, "an undone move gives back the original state");
    let c = journal_position(&ops, Op::Write, 0).expect("a 12-file undo is journaled");
    let n = mutating(&ops).len();
    for k in 0..=n {
        let (fx, _) = run(k);
        let _ = reopen(&fx);
        let state = content(&fx.ws);
        if k < c {
            assert_eq!(state, r.after, "k={k}: the undo did not commit, so the moved state stays");
        } else {
            assert_eq!(state, r.before, "k={k}: the undo committed");
        }
        assert_clean_after_open(&fx, &format!("undo k={k}"));
    }
}

// AT-L0-10-a (single file)
#[test]
fn a_single_file_commit_keeps_no_journal_and_a_crash_leftover_is_swept() {
    let fx = move_fixture();
    {
        let (mut s, ctl) = crash_session(&fx, usize::MAX);
        write_ok(&mut s, &[("pages/a.md", "one")]);
        let ops = ctl.ops();
        assert!(!ops.is_empty());
        assert!(ops.iter().all(|(_, p)| !is_reserved(p)), "a one-file commit must not touch .cache/ or .local/: {ops:?}");
    }
    // What a killed `atomic_write` leaves beside an intact file.
    let temp = fx.ws.join("pages/.a.md.999-0.craft_tmp");
    std::fs::write(&temp, "half").unwrap();
    let a_before = std::fs::read(fx.ws.join("pages/a.md")).unwrap();
    let (_s, opened) = reopen(&fx);
    assert!(!temp.exists(), "the open sweeps crash leftovers");
    assert_eq!(std::fs::read(fx.ws.join("pages/a.md")).unwrap(), a_before);
    assert!(leftovers(&fx.ws).is_empty());
    assert_no_recovery(&opened, "no journal was found");
}

// ADR 0008 #5
#[test]
fn journal_only_for_two_or_more_changes() {
    let fx = move_fixture();
    // l0 is rewritten with its own bytes: after the plan only one change remains.
    let (mut s, ctl) = crash_session(&fx, usize::MAX);
    write_ok(&mut s, &[("pages/l0.md", &link_body(0, false)), ("pages/x.md", "new")]);
    let ops = ctl.ops();
    assert!(ops.iter().any(|(o, p)| *o == Op::Write && p == "pages/x.md"));
    assert!(ops.iter().all(|(_, p)| !is_reserved(p)), "one real change is not journaled: {ops:?}");
    assert!(ops.iter().all(|(o, _)| *o != Op::Stage), "one real change is one atomic write, nothing is staged: {ops:?}");

    // Two real changes are.
    write_ok(&mut s, &[("pages/l0.md", "changed"), ("pages/y.md", "new")]);
    assert!(ctl.ops().iter().any(|(o, p)| *o == Op::Write && p.starts_with(&format!("{JOURNAL_DIR}/"))), "a write under .local/journal/");
}

// ADR 0008 #5, SPEC 5.0.6: the order of the steps.
#[test]
fn the_journal_protocol_orders_its_steps() {
    let r = reference();
    let log = &r.log;
    let params = move_params(5);
    let targets = staged_paths(&params);
    let written: Vec<String> = params["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f.get("remove").and_then(Value::as_bool) != Some(true))
        .map(|f| f["path"].as_str().unwrap().to_string())
        .collect();
    let removed: Vec<String> = targets.iter().filter(|t| !written.contains(t)).cloned().collect();

    let index = |op: Op, pred: &dyn Fn(&str) -> bool| -> Vec<usize> { (0..log.len()).filter(|&i| log[i].0 == op && pred(&log[i].1)).collect() };
    let journal_w = index(Op::Write, &|p| is_journal(p));
    let journal_rm = index(Op::Remove, &|p| is_journal(p));
    assert_eq!((journal_w.len(), journal_rm.len()), (1, 1), "one journal: written once, removed once");
    let (jw, jr) = (journal_w[0], journal_rm[0]);
    assert_eq!(log[jw].1, log[jr].1, "the journal that is removed is the one that was written");
    assert!(jw < jr);

    // Every target is read (planned, hash-checked) before anything is written.
    let first_mutation = log.iter().position(|(o, _)| *o != Op::Read).unwrap();
    for t in &targets {
        assert!(log[..first_mutation].contains(&(Op::Read, t.clone())), "{t} must be read before anything is staged");
    }

    // One temporary per written target, all before the journal; none for a removed one.
    let staged = index(Op::Stage, &|_| true);
    let mut staged_paths_: Vec<String> = staged.iter().map(|&i| log[i].1.clone()).collect();
    staged_paths_.sort();
    let mut want = written.clone();
    want.sort();
    assert_eq!(staged_paths_, want, "each written target gets one temporary, a removed one none");
    assert!(staged.iter().all(|&i| i < jw), "every temporary is staged before the commit point");

    // The apply: a rename per written target, a remove per removed one, between the two journal ops.
    let renames = index(Op::Rename, &|_| true);
    let removes = index(Op::Remove, &|p| !is_journal(p));
    let mut renamed: Vec<String> = renames.iter().map(|&i| log[i].1.clone()).collect();
    renamed.sort();
    assert_eq!(renamed, want);
    let mut gone: Vec<String> = removes.iter().map(|&i| log[i].1.clone()).collect();
    gone.sort();
    let mut want_removed = removed.clone();
    want_removed.sort();
    assert_eq!(gone, want_removed);
    assert!(
        renames.iter().chain(&removes).all(|&i| jw < i && i < jr),
        "no target is touched before the journal is written, and the journal stays until the last is done"
    );

    // Nothing else is written, and nothing but the journal under `.local/`.
    let all_mutations = mutating(log);
    assert_eq!(all_mutations.len(), staged.len() + 1 + renames.len() + removes.len() + 1, "no other mutating op: {all_mutations:?}");
    assert!(all_mutations.iter().filter(|(_, p)| is_reserved(p)).all(|(_, p)| is_journal(p)), "{all_mutations:?}");
}

// ADR 0008 #5: success is the state after; the journal removal is best effort.
#[test]
fn success_is_returned_only_once_the_journal_is_written_and_applied() {
    let r = reference();

    // A failure at the journal write: nothing is committed.
    let fx = clone_fixture(&r.base);
    let h0 = full_state(&fx.ws);
    let (mut s, _) = flaky_session(&fx, &[r.h], true);
    let e = err_of(s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()));
    assert!(!e.message.is_empty());
    assert_eq!(full_state(&fx.ws), h0, "a command that could not commit leaves the state before, no temporary and no journal");
    assert!(!s.can_undo());

    // A failure at the journal removal: every target holds its after bytes, so the command succeeded.
    let fx = clone_fixture(&r.base);
    let (mut s, _) = flaky_session(&fx, &[r.r], true);
    s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()).unwrap();
    assert_eq!(content(&fx.ws), r.after);
    assert!(s.can_undo(), "a successful command is in the history");
    assert_eq!(journal_paths(&fx.ws).len(), 1, "the journal could not be removed and is still there");
    write_ok(&mut s, &[("pages/z.md", "z")]);
    assert!(journal_files(&fx.ws).is_empty(), "the next commit removes it");
}

// ADR 0008 #7: the journal says what recovery needs.
#[test]
fn the_journal_lists_every_operation_and_each_temporary_holds_the_after_bytes() {
    let r = reference();
    let fx = crashed(&r, r.h);
    let (path, journal) = the_journal(&fx.ws);
    assert_eq!(path, format!("{JOURNAL_DIR}/{}.json", journal["txid"].as_str().unwrap()), "the file is named after the transaction");
    assert!(journal["format"].as_str().unwrap().starts_with(JOURNAL_FAMILY));
    assert_eq!(journal["command"], json!("test.writeFiles"));
    let params = move_params(5);
    let items = params["files"].as_array().unwrap();
    let ops = journal["ops"].as_array().unwrap();
    assert_eq!(ops.len(), items.len(), "one operation per target");
    for item in items {
        let target = item["path"].as_str().unwrap();
        let op = ops.iter().find(|o| o["path"] == json!(target)).unwrap_or_else(|| panic!("no operation for {target}"));
        let was = r.before.get(target);
        assert_eq!(op["before"], json!(was.map(|b| digest(b))), "{target}: before");
        if item.get("remove").and_then(Value::as_bool) == Some(true) {
            assert_eq!(op["op"], json!("delete"), "{target}");
            assert_eq!(op["after"], Value::Null, "{target}");
            assert!(op.get("temp").is_none(), "{target}: a delete has no temporary");
        } else {
            let bytes = item["content"].as_str().unwrap().as_bytes();
            assert_eq!(op["op"], json!("write"), "{target}");
            assert_eq!(op["after"], json!(digest(bytes)), "{target}: after");
            let temp = op["temp"].as_str().unwrap_or_else(|| panic!("{target}: no temp"));
            assert_eq!(
                temp.rsplit_once('/').map(|(f, _)| f),
                target.rsplit_once('/').map(|(f, _)| f),
                "{target}: the temporary is beside its target"
            );
            assert!(temp.contains("craft_tmp"), "{temp}");
            assert_eq!(std::fs::read(fx.ws.join(temp)).unwrap(), bytes, "{target}: the temporary holds the after bytes");
        }
    }
}

// AT-L0-10-b
#[test]
fn at_l0_10_b_a_failing_command_leaves_the_tree_hash_unchanged() {
    let fx = move_fixture();
    std::fs::create_dir_all(fx.ws.join("attachments")).unwrap();
    std::fs::write(fx.ws.join("attachments/x"), "i am a file").unwrap();
    let (mut s, _) = reopen(&fx);
    let h0 = full_state(&fx.ws);
    let check = |label: &str, r: notecraft_engine::CmdResult| -> CmdError {
        let e = r.expect_err(label);
        assert_eq!(full_state(&fx.ws), h0, "{label}");
        e
    };

    check("invalid params", s.run("test.writeFiles", &json!({"files": "nope"}), &notecraft_engine::Actor::app()));
    let mut staged = writes(&[("pages/a.md", "1"), ("pages/b.md", "2"), ("pages/c.md", "3")]);
    staged["failAfterStaging"] = json!(true);
    check("handler error", s.run("test.writeFiles", &staged, &notecraft_engine::Actor::app()));
    check("handler panic", s.run("test.panics", &json!({}), &notecraft_engine::Actor::app()));

    for path in [".cache/x", ".CACHE/journal/head.json", ".local/x", ".LOCAL/journal/x.json"] {
        let params = json!({"files": [{"path": "pages/a.md", "content": "1"}, {"path": path, "content": "x"}]});
        let e = check(path, s.run("test.writeFiles", &params, &notecraft_engine::Actor::app()));
        assert_eq!(code(&e), "io", "{path}");
        assert_eq!(detail(&e, "reason"), Some("reserved"), "{path}");
        assert!(e.details.contains_key("path"), "{path}");
    }

    let mut ro = bare_session();
    ro.run("workspace.open", &json!({"path": fx.project.to_str().unwrap(), "readOnly": true}), &notecraft_engine::Actor::app()).unwrap();
    let e = check("read-only", ro.run("test.writeFiles", &writes(&[("pages/a.md", "1"), ("pages/b.md", "2")]), &notecraft_engine::Actor::app()));
    assert_eq!(code(&e), "read_only");

    // A real OS failure on the third target: its parent is a regular file. The failure comes
    // before the commit point or during the apply; either way the compensation puts it all back.
    let e = check(
        "os failure",
        s.run("test.writeFiles", &writes(&[("pages/a.md", "1"), ("pages/b.md", "2"), ("attachments/x/c.md", "3")]), &notecraft_engine::Actor::app()),
    );
    assert_eq!(code(&e), "io");
    // The rollback finished, so the session carries on.
    write_ok(&mut s, &[("pages/c.md", "3"), ("pages/d.md", "4")]);
    assert_eq!(content(&fx.ws).get("pages/d.md"), Some(&b"4".to_vec()));
}

// AT-L0-10-b (every step)
#[test]
fn at_l0_10_b_a_failure_at_every_step_leaves_the_tree_hash_unchanged() {
    let base = move_fixture();
    for journaled in [true, false] {
        let probe = clone_fixture(&base);
        let (mut s, log) = flaky_session(&probe, &[], journaled);
        s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()).unwrap();
        let after = content(&probe.ws);
        let ops = log.lock().unwrap().clone();
        let n = mutating(&ops).len();
        let removal = journal_position(&ops, Op::Remove, 0);
        assert_eq!(removal.is_some(), journaled);

        for k in 1..=n {
            let fx = clone_fixture(&base);
            let h0 = full_state(&fx.ws);
            let (mut s, _) = flaky_session(&fx, &[k], journaled);
            let result = s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app());
            if Some(k) == removal {
                // Every target holds its after bytes: the command succeeded, the journal is left
                // for the next lock holder.
                assert!(result.is_ok(), "journaled: a failed journal removal is not a failed command");
                assert_eq!(content(&fx.ws), after, "k={k}");
                continue;
            }
            match result {
                Err(_) => assert_eq!(full_state(&fx.ws), h0, "journaled={journaled} k={k}: the state before, no temporary, no journal"),
                Ok(_) => {
                    assert!(!journaled, "journaled k={k}: only the journal removal may fail without failing the command");
                    assert_eq!(content(&fx.ws), after, "journaled={journaled} k={k}: success means the state after");
                }
            }
        }
    }
}

// AT-L0-10-b (compensation refused), part (a)
#[test]
fn a_refused_rollback_is_finished_by_the_next_open() {
    let r = reference();
    // The disk stops after the first target was applied: the compensation cannot run either.
    let (fx, res) = crash_run(&r, r.a);
    let e = err_of(res);
    assert!(e.details.contains_key("unrestored"), "{:?}", e.details);
    assert_ne!(content(&fx.ws), r.before, "the first target was applied");
    assert_ne!(content(&fx.ws), r.after, "and the rest was not");
    let (_s, opened) = reopen(&fx);
    assert_eq!(content(&fx.ws), r.after, "recovery rolls forward, as the journal says");
    assert_eq!(failed(&opened), Vec::<String>::new());
    assert_eq!(recovery(&opened)["replayed"], json!(r.apply - 1));
    assert_clean_after_open(&fx, "open");
}

/// The mutating attempts that make a move stick after its commit point: the second apply op
/// fails, and so does the journal of the compensation (found by running the move once with only
/// the first failure). The original journal then stays on disk.
fn stuck_failures(r: &Reference) -> Vec<usize> {
    let probe = clone_fixture(&r.base);
    let (mut s, log) = flaky_session(&probe, &[r.a + 1], true);
    let e = err_of(s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()));
    assert!(!e.details.contains_key("unrestored"), "with one failing op the compensation succeeds: {:?}", e.details);
    assert_eq!(content(&probe.ws), r.before);
    let ops = log.lock().unwrap().clone();
    let q = journal_position(&ops, Op::Write, 1).expect("the compensation writes a journal of its own (ADR 0008 #13)");
    assert!(q > r.a + 1);
    vec![r.a + 1, q]
}

// AT-L0-10-b (compensation refused), part (b)
#[test]
fn a_refused_rollback_is_finished_by_the_next_commit() {
    let r = reference();
    let fx = clone_fixture(&r.base);
    let (mut s, _) = flaky_session(&fx, &stuck_failures(&r), true);
    let e = err_of(s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()));
    assert!(e.details.contains_key("unrestored"), "{:?}", e.details);
    assert_ne!(content(&fx.ws), r.before);
    assert!(!s.can_undo(), "a failed command leaves no undo step");

    write_ok(&mut s, &[("pages/z.md", "z")]);
    let mut expect = r.after.clone();
    expect.insert("pages/z.md".to_string(), b"z".to_vec());
    assert_eq!(without_temporaries(content(&fx.ws)), expect, "the commit recovers first (forward), then makes its one change");
    assert!(journal_files(&fx.ws).is_empty());
}

// AT-L0-10-c, in a session
#[test]
fn a_pending_recovery_that_is_refused_blocks_the_next_commit() {
    let r = reference();
    let fx = clone_fixture(&r.base);
    let (mut s, _) = flaky_session(&fx, &stuck_failures(&r), true);
    err_of(s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()));
    // Someone edits a file the journal covers: recovery must not overwrite it.
    std::fs::write(fx.ws.join("pages/l0.md"), "edited by hand").unwrap();
    let e = err_of(s.run("test.writeFiles", &writes(&[("pages/z.md", "z")]), &notecraft_engine::Actor::app()));
    assert_eq!(code(&e), "read_only");
    assert_eq!(detail(&e, "reason"), Some("recovery"));
    assert!(!fx.ws.join("pages/z.md").exists(), "the command did not run");
    assert_eq!(std::fs::read(fx.ws.join("pages/l0.md")).unwrap(), b"edited by hand", "the hand edit is kept");
    assert_eq!(journal_paths(&fx.ws).len(), 1, "the journal is kept");

    // The session stays read-only: nothing else is written, undo included.
    let h = full_state(&fx.ws);
    for id in ["test.writeFiles", "edit.undo"] {
        let params = if id == "edit.undo" { json!({}) } else { writes(&[("pages/y.md", "y")]) };
        let e = err_of(s.run(id, &params, &notecraft_engine::Actor::app()));
        assert_eq!(code(&e), "read_only", "{id}");
        assert_eq!(detail(&e, "reason"), Some("recovery"), "{id}");
        assert_eq!(full_state(&fx.ws), h, "{id}: nothing else is written");
    }
}

/// The state of a crash after the commit point with no operation applied.
fn committed(r: &Reference) -> Fixture {
    crashed(r, r.h)
}

// AT-L0-10-c
#[test]
fn at_l0_10_c_a_file_changed_by_someone_else_is_left_and_listed() {
    let r = reference();
    let fx = committed(&r);
    let target = "pages/l0.md";
    let (journal_path, journal) = the_journal(&fx.ws);
    let temp = temp_of(&journal, target).expect("l0 is rewritten by a write operation");
    let edited = fx.ws.join(target);
    let mut bytes = std::fs::read(&edited).unwrap();
    bytes.extend_from_slice(b"\nedited outside NoteCraft\n");
    std::fs::write(&edited, &bytes).unwrap();

    let (mut s, opened) = reopen(&fx);
    assert_refused(&opened, "changed");
    assert_eq!(failed(&opened), vec![target.to_string()], "the file that is neither before nor after is listed, and only it");
    assert_eq!(recovery(&opened)["replayed"], json!(r.apply - 1), "every other operation was replayed");
    assert_eq!(recovery(&opened)["rolledBack"], json!(0));
    assert!(s.read_only());
    assert_eq!(std::fs::read(&edited).unwrap(), bytes, "the hand edit is kept");
    let mut expect = r.after.clone();
    expect.insert(target.to_string(), bytes.clone());
    expect.insert(temp.clone(), link_body(0, true).into_bytes());
    assert_eq!(content(&fx.ws), expect, "everything else is after; the edited target's temporary is kept with its bytes");
    assert_eq!(journal_paths(&fx.ws), vec![journal_path.clone()], "the journal is kept: it holds the only copy of the after bytes");

    let h = full_state(&fx.ws);
    for id in ["test.writeFiles", "edit.undo"] {
        let params = if id == "edit.undo" { json!({}) } else { writes(&[("pages/z.md", "z")]) };
        let e = err_of(s.run(id, &params, &notecraft_engine::Actor::app()));
        assert_eq!(code(&e), "read_only", "{id}");
        assert_eq!(detail(&e, "reason"), Some("recovery"), "{id}");
    }
    assert_eq!(full_state(&fx.ws), h);

    // The way out is the user's: remove the journal; the edit stays and the sweep takes the temporary.
    std::fs::remove_dir_all(fx.ws.join(JOURNAL_DIR)).unwrap();
    let (_s, reopened) = reopen(&fx);
    assert_eq!(reopened["readOnly"], json!(false));
    assert_no_recovery(&reopened, "the journal is gone");
    assert_eq!(std::fs::read(&edited).unwrap(), bytes);
    assert!(!fx.ws.join(&temp).exists(), "a temporary without a journal is rolled back");
}

/// The first journal of `fx` with `f` applied, planted back under the same name.
fn edit_journal(fx: &Fixture, f: impl FnOnce(&mut Value)) -> String {
    let (path, mut journal) = the_journal(&fx.ws);
    f(&mut journal);
    plant_journal(&fx.ws, &path, &journal);
    path
}

// ADR 0008 #6
#[test]
fn recovery_refuses_a_corrupt_or_newer_journal_and_writes_nothing() {
    let r = reference();
    let cx = committed(&r);
    let (path, journal) = the_journal(&cx.ws);
    let first_write = journal["ops"].as_array().unwrap().iter().position(|o| o["op"] == json!("write")).unwrap();

    type Plant = Box<dyn Fn(&Fixture, &str)>;
    let edit = |f: fn(&mut Value, usize)| -> Plant {
        Box::new(move |fx: &Fixture, path: &str| {
            let mut v: Value = serde_json::from_slice(&std::fs::read(fx.ws.join(path)).unwrap()).unwrap();
            let k = v["ops"].as_array().unwrap().iter().position(|o| o["op"] == json!("write")).unwrap();
            f(&mut v, k);
            plant_journal(&fx.ws, path, &v);
        })
    };
    let cases: Vec<(&str, Plant)> = vec![
        ("invalid json", Box::new(|fx: &Fixture, p: &str| plant_file(&fx.ws, p, b"{not json"))),
        ("newer format", edit(|v, _| v["format"] = json!(format!("{JOURNAL_FAMILY}2")))),
        ("path outside", edit(|v, k| v["ops"][k]["path"] = json!("../x"))),
        ("reserved path", edit(|v, k| v["ops"][k]["path"] = json!(".local/lock"))),
        ("temp in another folder", edit(|v, k| v["ops"][k]["temp"] = json!(".x.1-1.craft_tmp"))),
        ("temp is a user's file", edit(|v, k| v["ops"][k]["temp"] = json!("pages/l1.md"))),
    ];
    for (label, plant) in cases {
        let fx = clone_fixture(&cx);
        plant(&fx, &path);
        let h = full_state(&fx.ws);
        let (s, opened) = reopen(&fx);
        assert_refused(&opened, label);
        assert_eq!(failed(&opened), vec![path.clone()], "{label}: an unusable journal lists its own path");
        assert_eq!(recovery(&opened)["replayed"], json!(0), "{label}");
        assert_eq!(full_state(&fx.ws), h, "{label}: nothing is written");
        assert!(s.read_only(), "{label}");
    }

    // A temporary that is gone or holds other bytes: that target is left alone and listed; the
    // other operations are independent and still replayed.
    let target = journal["ops"][first_write]["path"].as_str().unwrap().to_string();
    let temp = journal["ops"][first_write]["temp"].as_str().unwrap().to_string();
    type Spoil = Box<dyn Fn(&Fixture)>;
    let spoils: Vec<(&str, Spoil)> = vec![
        (
            "missing temporary",
            Box::new({
                let temp = temp.clone();
                move |fx: &Fixture| std::fs::remove_file(fx.ws.join(&temp)).unwrap()
            }),
        ),
        (
            "temporary of the wrong digest",
            Box::new({
                let temp = temp.clone();
                move |fx: &Fixture| std::fs::write(fx.ws.join(&temp), b"not the after bytes").unwrap()
            }),
        ),
    ];
    for (label, spoil) in spoils {
        let fx = clone_fixture(&cx);
        spoil(&fx);
        let (_s, opened) = reopen(&fx);
        assert_refused(&opened, label);
        assert_eq!(failed(&opened), vec![target.clone()], "{label}");
        assert!(!fx.ws.join(&target).exists(), "{label}: the target is untouched");
        assert_eq!(recovery(&opened)["replayed"], json!(r.apply - 1), "{label}");
        assert_eq!(journal_paths(&fx.ws), vec![path.clone()], "{label}: the journal is kept");
    }
}

// ADR 0008 #6: a temporary is checked against its digest before it is renamed over a target.
#[test]
fn a_temporary_that_fails_its_digest_is_never_renamed() {
    let r = reference();
    let cx = committed(&r);
    let target = "pages/l0.md";
    let (path, journal) = the_journal(&cx.ws);
    let temp = temp_of(&journal, target).unwrap();
    std::fs::write(cx.ws.join(&temp), b"tampered").unwrap();
    let (_s, opened) = reopen(&cx);
    assert_refused(&opened, "digest");
    assert_eq!(failed(&opened), vec![target.to_string()]);
    assert_eq!(content(&cx.ws).get(target), r.before.get(target), "the target still holds its before bytes");
    assert_eq!(std::fs::read(cx.ws.join(&temp)).unwrap(), b"tampered", "the temporary is kept as it is");
    assert_eq!(journal_paths(&cx.ws), vec![path]);
    assert_eq!(content(&cx.ws).get("pages/l1.md"), r.after.get("pages/l1.md"), "the others were replayed, last one included");
}

// ADR 0008 #11
#[test]
fn a_journal_is_not_replayed_when_the_open_may_not_write() {
    let r = reference();
    let targets = staged_paths(&move_params(5));
    let assert_not_replayed = |opened: &Value, fx: &Fixture, h: &(String, BTreeMap<String, Vec<u8>>), label: &str| {
        let rec = recovery(opened);
        assert_eq!(rec["replayed"], json!(0), "{label}");
        assert_eq!(rec["rolledBack"], json!(0), "{label}");
        let listed = failed(opened);
        for t in &targets {
            assert!(listed.contains(t), "{label}: {t} was not applied and is listed: {listed:?}");
        }
        assert!(opened["notice"].as_str().is_some_and(|n| !n.is_empty()), "{label}: the notice says an interrupted change was not applied: {opened}");
        assert_eq!(&full_state(&fx.ws), h, "{label}: a read-only open never recovers");
    };

    // Requested read-only.
    let fx = committed(&r);
    let h = full_state(&fx.ws);
    let mut s = bare_session();
    let opened = s.run("workspace.open", &json!({"path": fx.project.to_str().unwrap(), "readOnly": true}), &notecraft_engine::Actor::app()).unwrap();
    assert_eq!(opened["readOnly"], json!(true));
    assert_eq!(opened["readOnlyReason"], json!("requested"));
    assert_not_replayed(&opened, &fx, &h, "requested");

    // Outside the write root.
    let fx = committed(&r);
    let h = full_state(&fx.ws);
    let w = fx.dir.path().join("w");
    std::fs::create_dir_all(&w).unwrap();
    let mut s = bare_session();
    s.set_roots(Some(Roots::new(fx.dir.path(), &w).unwrap()));
    let opened = s.run("workspace.open", &path_param(&fx.project), &notecraft_engine::Actor::app()).unwrap();
    assert_not_replayed(&opened, &fx, &h, "outside the write root");

    // A newer format.
    let fx = committed(&r);
    let manifest = fx.ws.join("workspace.json");
    let text = std::fs::read_to_string(&manifest).unwrap();
    assert!(text.contains("notecraft-workspace1"));
    std::fs::write(&manifest, text.replace("notecraft-workspace1", "notecraft-workspace2")).unwrap();
    let h = full_state(&fx.ws);
    let (_s, opened) = reopen(&fx);
    assert_eq!(opened["readOnlyReason"], json!("newerFormat"));
    assert_not_replayed(&opened, &fx, &h, "newer format");
}

fn hostile_journals(journal: &Value) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<(String, Vec<u8>)> = Vec::new();
    let mut raw = |label: &str, bytes: Vec<u8>| v.push((label.to_string(), bytes));
    raw("empty", vec![]);
    raw("bom only", vec![0xEF, 0xBB, 0xBF]);
    raw("invalid utf8", vec![b'{', 0xFF, 0xFE, b'}']);
    raw("null", b"null".to_vec());
    raw("array", b"[]".to_vec());
    raw("deep nesting", "[".repeat(100_000).into_bytes());
    raw("over 4 MiB", vec![b' '; 4 * 1024 * 1024 + 1]);
    let mut edits: Vec<(String, Value)> = Vec::new();
    let mut edit = |label: &str, f: &dyn Fn(&mut Value)| {
        let mut j = journal.clone();
        f(&mut j);
        edits.push((label.to_string(), j));
    };
    // ops[0] deletes an existing page, ops[1] writes a new one (see `move_params`).
    edit("format missing", &|j| {
        j.as_object_mut().unwrap().remove("format");
    });
    for tag in ["notecraft-journal0", "notecraft-journal1x", "notecraft-workspace1", "notecraft-journal2"] {
        edit(tag, &|j| j["format"] = json!(tag));
    }
    edit("1 MiB tag", &|j| j["format"] = json!(format!("{JOURNAL_FAMILY}{}", "1".repeat(1 << 20))));
    edit("txid number", &|j| j["txid"] = json!(7));
    edit("command number", &|j| j["command"] = json!(7));
    edit("command 1 MiB", &|j| j["command"] = json!("c".repeat(1 << 20)));
    edit("ops object", &|j| j["ops"] = json!({}));
    edit("ops empty", &|j| j["ops"] = json!([]));
    edit("ops 100001", &|j| j["ops"] = Value::Array(vec![json!(0); 100_001]));
    edit("op not an object", &|j| j["ops"][0] = json!(5));
    for p in ["/x", ".cache/x", ".CACHE/x", ".local/lock", ".LOCAL/journal/x.json", "con.md", "", "../x"] {
        edit(&format!("path {p:?}"), &|j| j["ops"][0]["path"] = json!(p));
    }
    edit("path number", &|j| j["ops"][0]["path"] = json!(5));
    edit("duplicate paths", &|j| {
        let p = j["ops"][0]["path"].clone();
        j["ops"][1]["path"] = p;
    });
    for t in ["pages/l1.md", "other/.x.1-1.craft_tmp", "../.x.1-1.craft_tmp", "pages/new/.p0.md.craft_tmp", "", "/etc/.x.1-1.craft_tmp"] {
        edit(&format!("temp {t:?}"), &|j| j["ops"][1]["temp"] = json!(t));
    }
    edit("temp number", &|j| j["ops"][1]["temp"] = json!(5));
    edit("temp missing", &|j| {
        j["ops"][1].as_object_mut().unwrap().remove("temp");
    });
    for k in ["move", "rename", "WRITE", ""] {
        edit(&format!("op {k:?}"), &|j| j["ops"][1]["op"] = json!(k));
    }
    edit("op number", &|j| j["ops"][1]["op"] = json!(5));
    let digest64 = "a".repeat(64);
    for (label, bad) in
        [("63 chars", "a".repeat(63)), ("65 chars", "a".repeat(65)), ("upper case", digest64.to_uppercase()), ("non hex", "g".repeat(64))]
    {
        edit(&format!("before {label}"), &|j| j["ops"][0]["before"] = json!(bad));
        edit(&format!("after {label}"), &|j| j["ops"][1]["after"] = json!(bad));
    }
    edit("hash number", &|j| j["ops"][0]["before"] = json!(5));
    edit("delete without before", &|j| j["ops"][0]["before"] = Value::Null);
    edit("write without after", &|j| j["ops"][1]["after"] = Value::Null);
    for (label, j) in edits {
        v.push((label, serde_json::to_vec(&j).unwrap()));
    }
    v
}

/// A journal that is valid and already fully applied: one delete of a file that is absent.
fn applied_journal(txid: &str) -> Value {
    json!({
        "format": format!("{JOURNAL_FAMILY}1"),
        "txid": txid,
        "command": "test.writeFiles",
        "ops": [{"op": "delete", "path": "pages/gone.md", "before": "a".repeat(64), "after": null}],
    })
}

// Hostile input (recovery): every planted journal is refused and writes nothing.
#[test]
fn recovery_survives_hostile_journals() {
    let r = reference();
    let cx = committed(&r);
    let (path, journal) = the_journal(&cx.ws);
    for (label, bytes) in hostile_journals(&journal) {
        let fx = clone_fixture(&cx);
        plant_file(&fx.ws, &path, &bytes);
        let h = full_state(&fx.ws);
        let opened = open_timeout(&fx.project).unwrap_or_else(|e| panic!("{label}: open failed: {e}"));
        assert_refused(&opened, &label);
        assert_eq!(failed(&opened), vec![path.clone()], "{label}");
        assert_eq!(full_state(&fx.ws), h, "{label}");
    }

    // Names that are not journals are left alone: the open is an ordinary clean open.
    let fx = clone_fixture(&r.base);
    for name in ["x.json", ".json", "x.txt", "head.json"] {
        plant_file(&fx.ws, &format!("{JOURNAL_DIR}/{name}"), b"{}");
    }
    let id = "01H00000000000000000000001";
    std::fs::create_dir_all(fx.ws.join(format!("{JOURNAL_DIR}/{id}.json"))).unwrap();
    let h = full_state(&fx.ws);
    let opened = open_timeout(&fx.project).unwrap();
    assert_eq!(opened["readOnly"], json!(false), "files that are not journals do not stop the open");
    assert_no_recovery(&opened, "no journal among them");
    assert_eq!(full_state(&fx.ws), h, "and they are left alone");

    // More journals than the bound: no hang, nothing written to the pages, no journal skipped silently.
    let fx = clone_fixture(&r.base);
    for i in 0..1001 {
        let id = format!("01H{i:023}");
        plant_journal(&fx.ws, &format!("{JOURNAL_DIR}/{id}.json"), &applied_journal(&id));
    }
    let opened = open_timeout(&fx.project).unwrap();
    assert_eq!(content(&fx.ws), r.before, "nothing in the pages changed");
    assert!(
        opened["readOnly"] == json!(true) || journal_paths(&fx.ws).len() <= 1,
        "either the open refuses, or it replays up to the bound and leaves at most the one beyond it: {} left",
        journal_paths(&fx.ws).len()
    );
}

/// Opens `fx` and checks that `target` alone is listed and the others were replayed.
fn assert_only_target_failed(fx: &Fixture, target: &str, replayed: usize, label: &str) {
    let opened = open_timeout(&fx.project).unwrap_or_else(|e| panic!("{label}: {e}"));
    assert_refused(&opened, label);
    assert_eq!(failed(&opened), vec![target.to_string()], "{label}");
    assert_eq!(recovery(&opened)["replayed"], json!(replayed), "{label}");
    assert_eq!(journal_paths(&fx.ws).len(), 1, "{label}: the journal is kept");
}

// Hostile input (recovery): temporaries and targets that are not regular files.
#[test]
fn recovery_survives_hostile_temporaries_and_targets() {
    let r = reference();
    let cx = committed(&r);
    let (path, journal) = the_journal(&cx.ws);
    let target = "pages/new/p0.md";
    let temp = temp_of(&journal, target).unwrap();

    // Larger than the read cap (4 MiB).
    let fx = clone_fixture(&cx);
    std::fs::write(fx.ws.join(&temp), vec![b'x'; 4 * 1024 * 1024 + 1]).unwrap();
    assert_only_target_failed(&fx, target, r.apply - 1, "huge temporary");
    assert!(!fx.ws.join(target).exists());

    // A folder where the temporary should be.
    let fx = clone_fixture(&cx);
    std::fs::remove_file(fx.ws.join(&temp)).unwrap();
    std::fs::create_dir(fx.ws.join(&temp)).unwrap();
    assert_only_target_failed(&fx, target, r.apply - 1, "temporary folder");
    assert!(fx.ws.join(&temp).is_dir());

    // A FIFO where the temporary should be: reading it would block forever.
    #[cfg(unix)]
    {
        let fx = clone_fixture(&cx);
        std::fs::remove_file(fx.ws.join(&temp)).unwrap();
        if std::process::Command::new("mkfifo").arg(fx.ws.join(&temp)).status().is_ok_and(|s| s.success()) {
            assert_only_target_failed(&fx, target, r.apply - 1, "temporary fifo");
        }
    }

    // A journal that is a folder: not a journal, so a value or an error, never a hang or a write.
    let fx = clone_fixture(&cx);
    std::fs::remove_file(fx.ws.join(&path)).unwrap();
    std::fs::create_dir(fx.ws.join(&path)).unwrap();
    let opened = open_timeout(&fx.project).unwrap();
    assert!(fx.ws.join(&path).is_dir());
    if opened["readOnly"] == json!(true) {
        assert_eq!(opened["readOnlyReason"], json!("recovery"));
    }

    // A target whose parent is a regular file: the replay cannot be done, and it says so.
    let fx = clone_fixture(&cx);
    std::fs::create_dir_all(fx.ws.join("attachments")).unwrap();
    std::fs::write(fx.ws.join("attachments/x"), "a file").unwrap();
    edit_journal(&fx, |j| {
        j["ops"][1]["path"] = json!("attachments/x/p0.md");
        j["ops"][1]["temp"] = json!("attachments/x/.p0.md.1-1.craft_tmp");
    });
    let opened = open_timeout(&fx.project).unwrap();
    assert_refused(&opened, "target under a file");
    assert!(failed(&opened).contains(&"attachments/x/p0.md".to_string()), "{opened}");
    assert_eq!(std::fs::read(fx.ws.join("attachments/x")).unwrap(), b"a file");
}

// ADR 0008 #2 and the hostile staged paths
#[test]
fn cache_and_local_are_reserved_in_any_case_and_only_at_the_first_segment() {
    let fx = move_fixture();
    let h = full_state(&fx.ws);
    for path in [
        ".cache",
        ".cache/",
        ".Cache/x",
        ".CACHE/journal/head.json",
        ".cache/journal/0.before",
        ".local",
        ".local/",
        ".Local/x",
        ".LOCAL/journal/head.json",
        ".local/lock",
        ".local/journal/0.before",
    ] {
        for remove in [false, true] {
            let (mut s, ctl) = crash_session(&fx, usize::MAX);
            let item = if remove { json!({"path": path, "remove": true}) } else { json!({"path": path, "content": "x"}) };
            let params = json!({"files": [{"path": "pages/a.md", "content": "1"}, item]});
            let e = err_of(s.run("test.writeFiles", &params, &notecraft_engine::Actor::app()));
            assert_eq!(code(&e), "io", "{path}");
            assert_eq!(detail(&e, "reason"), Some("reserved"), "{path}");
            assert!(e.details.contains_key("path"), "{path}");
            assert!(ctl.ops().is_empty(), "{path}: nothing is read or written: {:?}", ctl.ops());
            assert_eq!(full_state(&fx.ws), h, "{path}");
        }
    }
    // Only the first segment is reserved.
    let (mut s, _) = crash_session(&fx, usize::MAX);
    write_ok(&mut s, &[("a/.cache/x", "fine"), ("a/.local/x", "fine too")]);
    assert_eq!(content(&fx.ws).get("a/.cache/x"), Some(&b"fine".to_vec()));
    assert_eq!(content(&fx.ws).get("a/.local/x"), Some(&b"fine too".to_vec()));
}

// Clean open stays free of journal files (regression for AT-L0-03-d, with the sweep on).
#[test]
fn a_clean_open_leaves_the_tree_hash_unchanged() {
    let fx = move_fixture();
    let h = full_state(&fx.ws);
    let (_s, opened) = reopen(&fx);
    assert_no_recovery(&opened, "a clean open");
    assert_eq!(full_state(&fx.ws), h);
}

// ---- review round 1 ----

// Rule 18, required change 1: the open-time sweep must stay inside the write root.
#[test]
fn open_with_roots_on_the_workspace_folder_leaves_the_project_folder_alone() {
    let fx = move_fixture();
    let stray = fx.project.join(".notecraft-new.OTHER.craft_tmp");
    std::fs::create_dir_all(&stray).unwrap();
    std::fs::write(stray.join("precious.md"), "keep me").unwrap();
    let outside =
        |fx: &Fixture| -> Vec<String> { tree(&fx.project).into_keys().filter(|k| k != "notecraft" && !k.starts_with("notecraft/")).collect() };
    let before = outside(&fx);
    assert!(before.contains(&".notecraft-new.OTHER.craft_tmp/precious.md".to_string()));

    let mut s = bare_session();
    s.set_roots(Some(Roots::new(&fx.ws, &fx.ws).unwrap()));
    let opened = s.run("workspace.open", &path_param(&fx.project), &notecraft_engine::Actor::app()).unwrap();
    assert_eq!(opened["readOnly"], json!(false));
    assert_eq!(outside(&fx), before, "nothing outside the write root is touched");
    assert_eq!(std::fs::read(stray.join("precious.md")).unwrap(), b"keep me");
}

// Required change 2: a handler reads the recovered bytes, not the half-applied ones.
#[test]
fn a_command_after_a_refused_rollback_reads_the_recovered_bytes() {
    let r = reference();
    let fx = clone_fixture(&r.base);
    let path = "pages/l0.md";
    // The disk stops after the first apply op: neither the move nor its compensation completes.
    let (mut s, ctl) = crash_append_session(&fx, r.a);
    let e = err_of(s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()));
    assert!(e.details.contains_key("unrestored"), "{:?}", e.details);
    assert_ne!(content(&fx.ws).get(path), r.after.get(path), "{path} is not yet rewritten");
    ctl.heal();

    s.run("test.append", &json!({ "path": path }), &notecraft_engine::Actor::app()).unwrap();
    let mut expect = r.after.clone();
    expect.get_mut(path).unwrap().extend_from_slice(SUFFIX.as_bytes());
    assert_eq!(content(&fx.ws), expect, "the append is built on the recovered (after) file, not the half-applied one");
    assert!(journal_files(&fx.ws).is_empty());
}

// Required change 2: undo and redo recover before they compute their ops.
#[test]
fn undo_and_redo_run_a_pending_recovery_first() {
    let r = reference();
    // A page the move does not touch.
    let target = "pages/solo.md";
    let original = b"solo\n".to_vec();
    let mut edited = original.clone();
    edited.extend_from_slice(SUFFIX.as_bytes());
    for redo in [false, true] {
        let fx = clone_fixture(&r.base);
        fx.dir.put("proj/notecraft/pages/solo.md", "solo\n");
        let (mut s, ctl) = crash_append_session(&fx, usize::MAX);
        s.run("test.append", &json!({ "path": target }), &notecraft_engine::Actor::app()).unwrap();
        assert_eq!(content(&fx.ws)[target], edited);
        if redo {
            s.run("edit.undo", &json!({}), &notecraft_engine::Actor::app()).unwrap();
            assert_eq!(content(&fx.ws)[target], original);
        }
        ctl.crash_after_more(r.a);
        let e = err_of(s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()));
        assert!(e.details.contains_key("unrestored"), "redo={redo}: {:?}", e.details);
        ctl.heal();

        let (cmd, want) = if redo { ("edit.redo", &edited) } else { ("edit.undo", &original) };
        s.run(cmd, &json!({}), &notecraft_engine::Actor::app()).unwrap();
        let mut expect = r.after.clone();
        expect.insert(target.to_string(), want.clone());
        assert_eq!(content(&fx.ws), expect, "redo={redo}: {cmd} acts on the recovered tree");
        assert!(journal_files(&fx.ws).is_empty(), "redo={redo}");
    }
}

// Required change 3: a target recovery cannot read is a refusal, never "absent".
#[test]
fn recovery_refuses_a_created_target_it_cannot_read() {
    let r = reference();
    let cx = committed(&r);
    let created = "pages/new/p0.md";
    let (path, journal) = the_journal(&cx.ws);
    assert!(
        journal["ops"].as_array().unwrap().iter().any(|o| o["path"] == json!(created) && o["before"].is_null()),
        "the target is created by the move"
    );
    let target = cx.ws.join(created);
    assert!(!target.exists());
    std::fs::create_dir(&target).unwrap();

    let (_s, opened) = reopen(&cx);
    assert_refused(&opened, "unreadable target");
    assert_eq!(failed(&opened), vec![created.to_string()]);
    assert_eq!(recovery(&opened)["replayed"], json!(r.apply - 1), "the other targets are replayed");
    assert!(target.is_dir(), "a folder is never replaced");
    assert_eq!(journal_paths(&cx.ws), vec![path], "the journal stays");
}

// Optional 1 (mutant: a failed journal clear does not leave a recovery pending).
#[test]
fn a_failed_journal_clear_is_recovered_before_the_next_commit() {
    let r = reference();
    let fx = clone_fixture(&r.base);
    let (mut s, log) = flaky_session(&fx, &[r.r], true);
    s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()).expect("the targets all hold their after bytes: success");
    let ops = mutating(&log.lock().unwrap());
    assert!(is_journal(&ops[r.r - 1].1) && ops[r.r - 1].0 == Op::Remove, "the failed op is the journal's removal: {ops:?}");
    assert_eq!(content(&fx.ws), r.after);
    assert_eq!(journal_paths(&fx.ws).len(), 1, "the journal is still there");

    write_ok(&mut s, &[("pages/z.md", "z")]);
    assert!(journal_files(&fx.ws).is_empty(), "the next commit cleared the old journal first");
    assert_eq!(content(&fx.ws).get("pages/z.md"), Some(&b"z".to_vec()));
}

// ---- rework R2: new tests ----

// SPEC 5.0.6 step 2, ADR 0008 #4
#[test]
fn a_target_changed_since_the_engine_read_it_is_a_conflict() {
    let fx = move_fixture();
    let on_disk = |name: &str| fx.ws.join(format!("pages/{name}.md"));
    for name in ["a", "s", "d", "q", "w", "u"] {
        std::fs::write(on_disk(name), "one").unwrap();
    }
    let mut s = append_bare_session();
    s.run("workspace.open", &path_param(&fx.project), &notecraft_engine::Actor::app()).unwrap();

    let expect_conflict = |s: &mut Session, label: &str, files: &[(&str, &str)], path: &str| {
        let h0 = full_state(&fx.ws);
        let e = err_of(s.run("test.writeFiles", &writes(files), &notecraft_engine::Actor::app()));
        assert_eq!(code(&e), "conflict", "{label}: {e:?}");
        assert_eq!(detail(&e, "path"), Some(path), "{label}");
        assert_eq!(detail(&e, "reason"), Some("changed"), "{label}");
        assert_eq!(full_state(&fx.ws), h0, "{label}: nothing was written, no temporary, no journal");
        assert!(!s.can_undo(), "{label}: no undo step");
    };

    // Read, changed on disk by someone else, then written together with a second file.
    assert_eq!(read_via_command(&mut s, "pages/a.md"), json!("one"));
    std::fs::write(on_disk("a"), "two").unwrap();
    expect_conflict(&mut s, "changed", &[("pages/a.md", "three"), ("pages/b.md", "b")], "pages/a.md");
    assert!(!on_disk("b").exists());
    assert_eq!(std::fs::read(on_disk("a")).unwrap(), b"two");

    // The same for a one-file command (no journal): the check belongs to the plan.
    read_via_command(&mut s, "pages/s.md");
    std::fs::write(on_disk("s"), "two").unwrap();
    expect_conflict(&mut s, "one file", &[("pages/s.md", "three")], "pages/s.md");

    // Seen absent, then created on disk.
    assert_eq!(read_via_command(&mut s, "pages/new-file.md"), Value::Null);
    std::fs::write(fx.ws.join("pages/new-file.md"), "created elsewhere").unwrap();
    expect_conflict(&mut s, "absent then created", &[("pages/new-file.md", "mine"), ("pages/b.md", "b")], "pages/new-file.md");

    // Seen present, then deleted on disk.
    read_via_command(&mut s, "pages/d.md");
    std::fs::remove_file(on_disk("d")).unwrap();
    expect_conflict(&mut s, "present then deleted", &[("pages/d.md", "mine"), ("pages/b.md", "b")], "pages/d.md");

    // A re-read refreshes what the engine knows: the same write now succeeds.
    assert_eq!(read_via_command(&mut s, "pages/a.md"), json!("two"));
    write_ok(&mut s, &[("pages/a.md", "three"), ("pages/b.md", "b")]);
    assert_eq!(std::fs::read(on_disk("a")).unwrap(), b"three");
    assert_eq!(std::fs::read(on_disk("b")).unwrap(), b"b");

    // A file the session never read is a blind write and is accepted.
    std::fs::write(on_disk("u"), "changed before any read").unwrap();
    write_ok(&mut s, &[("pages/u.md", "mine"), ("pages/b2.md", "b")]);
    assert_eq!(std::fs::read(on_disk("u")).unwrap(), b"mine");

    // A command that reads and writes in one go is its own baseline.
    read_via_command(&mut s, "pages/q.md");
    std::fs::write(on_disk("q"), "edited").unwrap();
    s.run("test.append", &json!({ "path": "pages/q.md" }), &notecraft_engine::Actor::app()).unwrap();
    assert_eq!(std::fs::read(on_disk("q")).unwrap(), format!("edited{SUFFIX}").into_bytes());

    // Opening a workspace forgets what was read before.
    read_via_command(&mut s, "pages/w.md");
    std::fs::write(on_disk("w"), "edited").unwrap();
    s.run("workspace.open", &path_param(&fx.project), &notecraft_engine::Actor::app()).unwrap();
    write_ok(&mut s, &[("pages/w.md", "mine"), ("pages/b3.md", "b")]);
    assert_eq!(std::fs::read(on_disk("w")).unwrap(), b"mine");
}

// file-format 9.1: `.cache/` holds nothing the transaction needs.
#[test]
fn a_commit_writes_nothing_under_cache() {
    let fx = move_fixture();
    assert!(!fx.ws.join(".cache").exists());
    let (mut s, _) = reopen(&fx);
    s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()).unwrap();
    assert!(!fx.ws.join(".cache").exists(), "`.cache/` is not ours to create");
    s.run("edit.undo", &json!({}), &notecraft_engine::Actor::app()).unwrap();
    assert!(!fx.ws.join(".cache").exists());

    std::fs::create_dir_all(fx.ws.join(".cache/sub")).unwrap();
    std::fs::write(fx.ws.join(".cache/sub/index.bin"), [1u8, 2, 3]).unwrap();
    let planted = tree(&fx.ws.join(".cache"));
    s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app()).unwrap();
    s.run("edit.undo", &json!({}), &notecraft_engine::Actor::app()).unwrap();
    let _ = s.run("test.writeFiles", &writes(&[("pages/a.md", "1")]), &notecraft_engine::Actor::app());
    assert_eq!(tree(&fx.ws.join(".cache")), planted, "a 12-file move and its undo leave `.cache/` as it was");
}

// SPEC 5.0.6, file-format 9.1: the cache can be deleted at any time and loses nothing.
#[test]
fn deleting_cache_after_a_crash_loses_nothing() {
    let r = reference();
    let fx = crashed(&r, r.h + 3);
    std::fs::create_dir_all(fx.ws.join(".cache")).unwrap();
    std::fs::write(fx.ws.join(".cache/index.bin"), b"rebuildable").unwrap();
    std::fs::remove_dir_all(fx.ws.join(".cache")).unwrap();
    let (_s, opened) = reopen(&fx);
    assert_eq!(content(&fx.ws), r.after);
    assert_eq!(failed(&opened), Vec::<String>::new());
    assert_clean_after_open(&fx, "open");
}

// ADR 0008 #13: a crash anywhere in the compensation still recovers to one side.
#[test]
fn a_crash_during_the_compensation_recovers_to_one_side() {
    let r = reference();
    let run = |m: usize| -> (Fixture, Ctl) {
        let fx = clone_fixture(&r.base);
        let (mut s, ctl) = crash_session(&fx, r.a + m);
        // The second apply op fails on its own, as a disk error would; then the disk dies after
        // `m` more successful ops of the compensation.
        ctl.fail_at.store(r.a + 1, std::sync::atomic::Ordering::SeqCst);
        let _ = s.run("test.writeFiles", &move_params(5), &notecraft_engine::Actor::app());
        (fx, ctl)
    };
    let (_, probe) = run(usize::MAX - r.a);
    let steps = probe.done.load(std::sync::atomic::Ordering::SeqCst) - r.a;
    assert!(steps >= 3, "the compensation takes several steps: stage, journal, apply, remove ({steps})");
    let (mut saw_before, mut saw_after) = (false, false);
    for m in 0..=steps {
        let (fx, _) = run(m);
        let (_s, opened) = reopen(&fx);
        let state = content(&fx.ws);
        assert!(state == r.before || state == r.after, "m={m}: the state is neither before nor after");
        saw_before |= state == r.before;
        saw_after |= state == r.after;
        assert_eq!(opened["readOnly"], json!(false), "m={m}");
        assert_clean_after_open(&fx, &format!("m={m}"));
    }
    assert!(saw_after, "a crash before the compensation commits recovers forward");
    assert!(saw_before, "a compensation that completes (or is replayed) gives the state before");
}

// SPEC 5.0.6: a temporary without a journal is an uncommitted transaction and is rolled back.
#[test]
fn a_temporary_without_a_journal_is_rolled_back() {
    let r = reference();
    let fx = crashed(&r, r.h - 1);
    let temps = leftovers(&fx.ws);
    assert!(!temps.is_empty(), "the crash left staged temporaries");
    assert!(journal_paths(&fx.ws).is_empty());
    let (_s, opened) = reopen(&fx);
    assert_eq!(content(&fx.ws), r.before, "every temporary is gone and every target is as it was");
    assert!(leftovers(&fx.ws).is_empty());
    assert_no_recovery(&opened, "no journal was found");

    // With an unrelated committed journal present, the open does report, and counts the temporaries.
    let (a, b) = (("pages/a.md", "A"), ("pages/b.md", "B"));
    let small = clone_fixture(&r.base);
    let (mut s, ctl) = crash_session(&small, usize::MAX);
    write_ok(&mut s, &[a, b]);
    let removal = journal_position(&ctl.ops(), Op::Remove, 0).unwrap();
    let applied = clone_fixture(&r.base);
    let (mut s, _) = crash_session(&applied, removal - 1);
    let _ = s.run("test.writeFiles", &writes(&[a, b]), &notecraft_engine::Actor::app());
    assert_eq!(journal_paths(&applied.ws).len(), 1, "a committed, fully applied journal");

    let fx = crashed(&r, r.h - 1);
    let temps = leftovers(&fx.ws);
    let (jpath, journal) = the_journal(&applied.ws);
    plant_journal(&fx.ws, &jpath, &journal);
    for (p, text) in [a, b] {
        plant_file(&fx.ws, p, text.as_bytes());
    }
    let (_s, opened) = reopen(&fx);
    let mut expect = r.before.clone();
    expect.insert(a.0.to_string(), a.1.as_bytes().to_vec());
    expect.insert(b.0.to_string(), b.1.as_bytes().to_vec());
    assert_eq!(content(&fx.ws), expect);
    assert_eq!(failed(&opened), Vec::<String>::new());
    assert_eq!(recovery(&opened)["replayed"], json!(0), "every operation of the unrelated journal was already applied");
    assert_eq!(recovery(&opened)["rolledBack"], json!(temps.len()), "the temporaries of the uncommitted move are counted");
    assert_clean_after_open(&fx, "open");
}

// ADR 0007 #7, ADR 0008 #6: recovery runs under the lock, before the handler reads.
#[test]
fn recovery_inside_a_session_replays_before_the_handler_reads() {
    let r = reference();
    let fx = clone_fixture(&r.base);
    let mut s = append_bare_session();
    s.run("workspace.open", &path_param(&fx.project), &notecraft_engine::Actor::app()).unwrap();
    // Another process crashed after its commit point while this session was open.
    let planted = crashed(&r, r.h + 2);
    copy_state(&planted, &fx);
    assert_ne!(content(&fx.ws), r.after);

    let path = "pages/l0.md";
    s.run("test.append", &json!({ "path": path }), &notecraft_engine::Actor::app()).unwrap();
    let mut expect = r.after.clone();
    expect.get_mut(path).unwrap().extend_from_slice(SUFFIX.as_bytes());
    assert_eq!(content(&fx.ws), expect, "the handler read the recovered bytes of the other process's commit");
    assert!(journal_files(&fx.ws).is_empty());
}

// AT-L0-10-a: a staged save keeps the permission bits of the file it replaces (rework R2).
#[cfg(unix)]
#[test]
fn a_multi_file_commit_keeps_each_targets_permission_bits() {
    use std::os::unix::fs::PermissionsExt;

    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let fx = move_fixture();
    let (private, group) = (fx.ws.join("pages/l0.md"), fx.ws.join("pages/l1.md"));
    std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::set_permissions(&group, std::fs::Permissions::from_mode(0o640)).unwrap();

    let (mut s, _) = reopen(&fx);
    // A one-file create is the reference for "normal creation permissions".
    write_ok(&mut s, &[("pages/single.md", "s")]);
    let normal = mode(&fx.ws.join("pages/single.md"));

    write_ok(&mut s, &[("pages/l0.md", "one"), ("pages/l1.md", "two"), ("pages/fresh.md", "new")]);

    assert_eq!(std::fs::read_to_string(&private).unwrap(), "one", "the commit applied");
    assert_eq!(mode(&private), 0o600, "a private page stays private");
    assert_eq!(mode(&group), 0o640, "each target keeps its own mode");
    assert_eq!(mode(&fx.ws.join("pages/fresh.md")), normal, "a new file gets the ordinary creation mode");
}
