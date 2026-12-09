//! AT-L0-10-d (engine part, retouch of US-L0-10): every call carries an actor; the journal and the
//! undo step keep it; item files never do. The CLI and MCP halves are in the cli crate's tests.

use notecraft_engine::Actor;
use notecraft_store::Journal;
use serde_json::json;

use crate::crash::*;
use crate::support::*;

/// What the workspace holds outside the machine-local folder, as text.
fn item_text(fx: &Fixture) -> String {
    content(&fx.ws)
        .into_iter()
        .filter(|(path, _)| !path.starts_with(".local/") && !path.starts_with(".cache/"))
        .map(|(_, bytes)| String::from_utf8_lossy(&bytes).into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

// AT-L0-10-d
#[test]
fn the_journal_and_the_undo_step_record_the_actor_and_no_item_file_does() {
    for actor in [Actor::cli(Some("bot")), Actor::mcp(Some("agent-x"))] {
        let who = actor.name().unwrap_or_default().to_string();
        // Where the commit point lies for this command.
        let probe = move_fixture();
        let (mut s, ctl) = crash_session(&probe, usize::MAX);
        s.run("test.writeFiles", &move_params(3), &actor).unwrap();
        let h = journal_position(&ctl.ops(), Op::Write, 0).expect("a multi-file command is journaled");

        // The undo step keeps the actor.
        let history = s.history();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].command, "test.writeFiles");
        assert_eq!(history[0].actor, actor);
        assert_eq!(history[0].actor.to_json()["kind"], json!(actor.kind.as_str()));

        // A crash right after the journal is written leaves it on disk with the actor in it.
        let fx = move_fixture();
        let (mut s, _) = crash_session(&fx, h);
        assert!(s.run("test.writeFiles", &move_params(3), &actor).is_err());
        let left = journal_files(&fx.ws);
        assert_eq!(left.len(), 1, "{left:?}");
        let bytes = std::fs::read(fx.ws.join(&left[0])).unwrap();
        let journal = Journal::parse(&bytes).unwrap();
        assert_eq!(journal.actor, Some(actor.clone()));

        // Replay does not need the actor: the reopened workspace is complete and clean.
        let (_s, opened) = reopen(&fx);
        assert_eq!(opened["readOnly"], json!(false));
        assert!(journal_files(&fx.ws).is_empty());
        assert!(!item_text(&fx).contains(&who), "the actor name is in an item file");
        assert!(!item_text(&probe).contains(&who), "the actor name is in an item file");
    }
}

// AT-L0-10-d
#[test]
fn a_journal_written_before_actors_existed_still_replays() {
    let fx = move_fixture();
    let (mut s, ctl) = crash_session(&fx, usize::MAX);
    s.run("test.writeFiles", &move_params(2), &Actor::app()).unwrap();
    let h = journal_position(&ctl.ops(), Op::Write, 0).unwrap();
    let crashed = move_fixture();
    let (mut s, _) = crash_session(&crashed, h);
    assert!(s.run("test.writeFiles", &move_params(2), &Actor::app()).is_err());
    let path = crashed.ws.join(&journal_files(&crashed.ws)[0]);
    let text = std::fs::read_to_string(&path).unwrap();
    let without: String = text.lines().filter(|l| !l.contains("\"actor\"")).collect::<Vec<_>>().join("\n") + "\n";
    assert!(!without.contains("actor"));
    std::fs::write(&path, without).unwrap();
    let (_s, opened) = reopen(&crashed);
    assert_eq!(opened["readOnly"], json!(false));
    let pages = |ws: &std::path::Path| content(ws).into_iter().filter(|(p, _)| p.starts_with("pages/")).collect::<Vec<_>>();
    assert_eq!(pages(&crashed.ws), pages(&fx.ws), "the replay completed the move");
}

// AT-L0-10-d
#[test]
fn a_batch_uses_one_actor_and_undo_keeps_the_step_actor() {
    let fx = move_fixture();
    let (mut s, _) = crash_session(&fx, usize::MAX);
    let bot = Actor::cli(Some("bot"));
    let commands =
        vec![("test.writeFiles".to_string(), writes(&[("pages/a.md", "a")])), ("test.writeFiles".to_string(), writes(&[("pages/b.md", "b")]))];
    s.batch(&commands, &bot).unwrap();
    let history = s.history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].command, "batch");
    assert_eq!(history[0].actor, bot);

    // Someone else undoes and redoes it: the step still names who made it.
    s.run("edit.undo", &json!({}), &Actor::app()).unwrap();
    assert!(s.history().is_empty());
    s.run("edit.redo", &json!({}), &Actor::control()).unwrap();
    assert_eq!(s.history()[0].actor, bot);
}

// AT-L0-10-d
#[test]
fn a_failed_command_leaves_no_step_and_a_handler_sees_its_actor() {
    let fx = move_fixture();
    let (mut s, _) = crash_session(&fx, usize::MAX);
    let err = s.run("test.nope", &json!({}), &Actor::control());
    assert!(err.is_err());
    assert!(s.history().is_empty());
    let seen = s.run("test.whoami", &json!({}), &Actor::mcp(Some("agent-x"))).unwrap();
    assert_eq!(seen, json!({ "kind": "mcp", "name": "agent-x" }));
}
