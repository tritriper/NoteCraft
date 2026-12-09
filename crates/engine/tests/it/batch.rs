//! `Session::batch` (US-L0-06): several commands, one undo step, all or nothing.

use serde_json::json;

use crate::support::*;

fn item(path: &str, content: &str) -> (String, serde_json::Value) {
    ("test.writeFiles".to_string(), writes(&[(path, content)]))
}

#[test]
fn a_batch_that_changes_one_file_twice_is_undone_in_one_step() {
    let dir = TempDir::new();
    dir.put("a.md", "v0");
    let mut s = session(&dir);
    let results = s.batch(&[item("a.md", "v1"), item("a.md", "v2"), item("b.md", "new")], &notecraft_engine::Actor::app()).unwrap();
    assert_eq!(results.len(), 3);
    assert_eq!(dir.get("a.md").as_deref(), Some("v2"));

    s.run("edit.undo", &json!({}), &notecraft_engine::Actor::app()).unwrap();
    assert_eq!(dir.get("a.md").as_deref(), Some("v0"));
    assert_eq!(dir.get("b.md"), None);
    assert!(!s.can_undo(), "the whole batch was one step");
    s.run("edit.redo", &json!({}), &notecraft_engine::Actor::app()).unwrap();
    assert_eq!(dir.get("a.md").as_deref(), Some("v2"));
}

#[test]
fn a_batch_with_a_command_that_cannot_be_batched_runs_nothing() {
    let dir = TempDir::new();
    let mut s = session(&dir);
    for id in ["edit.undo", "workspace.close", "no.such"] {
        let e = s.batch(&[item("a.md", "x"), (id.to_string(), json!({}))], &notecraft_engine::Actor::app()).unwrap_err();
        assert_eq!(e.details.get("index"), Some(&json!(1)), "{id}");
        assert_eq!(e.details.get("command"), Some(&json!(id)), "{id}");
        assert_eq!(dir.get("a.md"), None, "{id}");
    }
    assert!(!s.can_undo());
}
