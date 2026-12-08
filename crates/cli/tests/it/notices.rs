//! US-L1-11 behaviour 3 (ADR 0009 amendment): a page whose front matter cannot be read is a
//! `notecraft: warning:` line on stderr; stdout stays exactly the command's result.

use serde_json::json;

use crate::support::*;

#[test]
fn a_page_with_unreadable_front_matter_is_a_warning_line_and_the_result_is_unchanged() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let broken = p.join("notecraft/pages/broken.md");
    let text = "---\ntitle: bad\nstray line\n---\nbody\n";
    std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
    std::fs::write(&broken, text).unwrap();

    let out = bin(&run_args("workspace.info", &json!({}), &p));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    assert!(out.json().is_object(), "stdout is the command's result");
    assert!(out.json().get("notices").is_none(), "notices are the open's, not the command's");
    let text_err = out.stderr_text();
    let lines: Vec<&str> = text_err.lines().collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    // The line is `notecraft: warning: <message>` and nothing else; the message names the page.
    assert_eq!(lines[0], "notecraft: warning: The metadata of this page could not be read (unreadable): pages/broken.md");
    assert_eq!(std::fs::read_to_string(&broken).unwrap(), text, "the file is never rewritten");

    // A clean workspace says nothing.
    let clean = workspace(&s, "clean");
    let out = bin(&run_args("workspace.info", &json!({}), &clean));
    assert!(out.stderr.is_empty(), "{}", out.stderr_text());
}

#[test]
fn the_notices_of_a_command_result_are_one_warning_line_each_with_the_message_only() {
    let s = Scratch::new();
    let p = workspace(&s, "proj");
    let params = json!({ "title": "T", "markdown": "---\ntitle: X\nother: 1\n---\nbody\n" });
    let out = bin(&run_args("page.create", &params, &p));
    assert_eq!(out.code, 0, "{}", out.stderr_text());
    let notices = out.json()["notices"].as_array().cloned().expect("the result keeps its notices");
    assert_eq!(notices.len(), 1, "{notices:?}");
    let message = notices[0]["message"].as_str().unwrap();
    let text_err = out.stderr_text();
    let lines: Vec<&str> = text_err.lines().collect();
    assert_eq!(lines, [format!("notecraft: warning: {message}")], "exactly the message");
}
