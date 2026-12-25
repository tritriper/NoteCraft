//! US-L1-26: every state of the window is walked, and each of its controls has a role and a name.
use egui::accesskit::{Action, Role};
use egui::{Event, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::NodeT;
use notecraft_ui_egui::NotecraftApp;
use serde_json::json;

use crate::editor::Page;
use crate::shell::{press, registry};

type H = Harness<'static, NotecraftApp>;

/// Every block type there is, and blocks in blocks.
const ALL: &str = "# Plan\n\nMeet at the **harbour**, see [map](https://a.org).\n\n- boat\n  - fuel\n1. one\n\n- [x] done\n- [ ] todo\n\n> quoted\n>\n> second\n\n> [!TIP]\n> Bring a coat\n\n```rust\nlet x = 1;\n```\n\n---\n\n<details>\n<summary>More</summary>\n\ninside\n\n</details>\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n![Red](../attachments/none.png)\n\n<div>raw</div>\n\nlast\n";

/// What is wrong with the tree of `state`: a control without a name, names that do not tell two
/// controls apart, or a focus on nothing.
fn faults(h: &H, state: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut focused = 0;
    let mut seen: Vec<(Role, String)> = Vec::new();
    for n in h.root().children_recursive() {
        let a = n.accesskit_node();
        // Plain text is its own name.
        let name = a.label().or_else(|| a.value().filter(|_| a.role() == Role::Label)).unwrap_or_default();
        let control = a.data().supports_action(Action::Click) || a.data().supports_action(Action::Focus);
        focused += usize::from(a.is_focused());
        if a.is_focused() && name.trim().is_empty() {
            out.push(format!("{state}: the focus is on a {:?} without a name", a.role()));
        }
        if !control || matches!(a.role(), Role::GenericContainer | Role::ScrollBar | Role::Window) {
            if control && a.data().supports_action(Action::Focus) && name.is_empty() {
                out.push(format!("{state}: a focusable {:?} has no name", a.role()));
            }
            continue;
        }
        if name.trim().is_empty() {
            out.push(format!("{state}: {:?} without a name at {:?}", a.role(), n.rect()));
        } else if a.role() == Role::Button {
            if seen.contains(&(a.role(), name.clone())) {
                out.push(format!("{state}: two buttons are named {name:?}"));
            }
            seen.push((a.role(), name));
        }
    }
    if focused > 1 {
        out.push(format!("{state}: {focused} nodes have the focus"));
    }
    out
}

#[test]
fn at_l1_26_b_every_control_has_a_role_and_a_name_in_every_state() {
    let mut all = Vec::new();
    let mut h = crate::shell::harness_sized(NotecraftApp::new(registry()), egui::vec2(1000.0, 700.0));
    all.extend(faults(&h, "welcome"));
    h.state_mut().run_command("ui.shortcuts", &json!({})).unwrap();
    h.run();
    all.extend(faults(&h, "shortcuts"));
    for size in [egui::vec2(1000.0, 1700.0), egui::vec2(380.0, 700.0)] {
        let mut p = Page::new(&format!("ax-states-{}", size.x), ALL);
        p.h.set_size(size);
        p.h.run();
        let mut look = |p: &mut Page, state: &str| {
            p.h.run();
            all.extend(faults(&p.h, &format!("{state} ({})", size.x)));
        };
        look(&mut p, "page");
        for command in [("ui.palette", json!({ "mode": "pages" })), ("ui.palette", json!({ "mode": "commands" }))] {
            p.h.state_mut().run_command(command.0, &command.1).unwrap();
            look(&mut p, &format!("{command:?}"));
            p.key(Key::Escape);
        }
        for key in [(Modifiers::COMMAND, Key::K), (Modifiers::COMMAND | Modifiers::SHIFT, Key::Enter), (Modifiers::NONE, Key::Escape)] {
            p.click(1);
            press(&mut p.h, key.0, key.1);
            look(&mut p, &format!("{key:?} in a paragraph"));
            p.key(Key::Escape);
        }
        let last = crate::editor::blocks(&p.h).len() - 1;
        p.click(last);
        for typed in ["/", "@"] {
            p.h.event(Event::Text(typed.to_owned()));
            look(&mut p, &format!("{typed} typed"));
            p.key(Key::Escape);
            p.undo();
            p.click(last);
        }
        p.h.state_mut().run_command("ui.sourceMode", &json!({ "on": true })).unwrap();
        look(&mut p, "source mode");
        p.h.state_mut().run_command("ui.sourceMode", &json!({ "on": false })).unwrap();
        let id = p.id().to_owned();
        p.h.state_mut().run_command("page.trash", &json!({ "page": id })).unwrap();
        look(&mut p, "no page open");
        p.h.state_mut().run_command("ui.trash", &json!({})).unwrap();
        look(&mut p, "trash");
        p.h.state_mut().run_command("ui.conflicts", &json!({})).unwrap();
        look(&mut p, "conflicts");
    }
    assert!(all.is_empty(), "{all:#?}");
}

/// The node a screen reader reads: the one with the focus.
fn read(h: &H) -> (Role, String, String) {
    let all: Vec<_> = h.root().children_recursive().filter(|n| n.accesskit_node().is_focused()).collect();
    let [n] = all.as_slice() else { panic!("{} nodes have the focus", all.len()) };
    let a = n.accesskit_node();
    (a.role(), a.label().unwrap_or_default(), a.data().description().unwrap_or_default().to_owned())
}

#[test]
fn at_l1_26_a_each_block_is_told_with_its_type_and_content_as_the_caret_goes_down() {
    let mut p = Page::new("ax-walk", ALL);
    p.h.set_size(egui::vec2(1000.0, 1700.0));
    p.click(0);
    let expected = [
        (Role::Heading, "Plan", ""),
        (Role::Paragraph, "Meet at the harbour, see map.", ""),
        (Role::ListItem, "boat", ""),
        (Role::ListItem, "fuel", ""),
        (Role::ListItem, "1. one", ""),
        (Role::ListItem, "done", "ticks"),
        (Role::ListItem, "todo", "ticks"),
        (Role::Blockquote, "quoted", ""),
        (Role::Paragraph, "second", "In a quote."),
        (Role::Note, "Tip: Bring a coat", ""),
        (Role::Code, "Language: Rust, let x = 1;", ""),
        (Role::Splitter, "Divider", "Delete removes it"),
        (Role::Paragraph, "More", "Toggle, open"),
        (Role::Paragraph, "inside", "In a toggle."),
        (Role::ColumnHeader, "a, header of column 1", ""),
        (Role::Cell, "1, column a, row 2", ""),
        (Role::Image, "Red. File not found: attachments/none.png", ""),
        (Role::Code, "Block shown as source: <div>raw</div>", ""),
        (Role::Paragraph, "last", ""),
    ];
    for (n, (role, name, about)) in expected.iter().enumerate() {
        let (r, l, d) = read(&p.h);
        assert!((r, l.as_str()) == (*role, *name) && d.contains(about), "block {n}: {r:?} {l:?} {d:?}");
        // The caret comes to the first line of the next block, whatever the block has.
        for _ in 0..3 {
            p.key(Key::ArrowDown);
            if read(&p.h) != (r, l.clone(), d.clone()) {
                break;
            }
        }
    }
    // The same, with whole blocks chosen: the focus stays on the page, and the status line is said.
    p.click(1);
    p.key(Key::Escape);
    for said in ["Paragraph: Meet at the harbour, see map.", "List item: boat", "List item: fuel", "List item 1: one", "To-do, ticked: done"] {
        p.key(Key::ArrowDown);
        assert!(p.h.state().status().ends_with(said), "{:?}, not {said:?}", p.h.state().status());
    }
}

#[test]
fn the_entry_the_arrows_mark_in_a_list_is_the_one_that_is_read() {
    let mut p = Page::new("ax-list", "one\n");
    for title in ["Beta", "Gamma"] {
        p.h.state_mut().run_command("page.create", &json!({ "title": title })).unwrap();
    }
    p.h.run();
    p.click(0);
    p.h.state_mut().run_command("ui.palette", &json!({ "mode": "pages" })).unwrap();
    p.h.run();
    let mut names = Vec::new();
    assert_eq!(read(&p.h).0, Role::TextInput, "the field first");
    for _ in 0..3 {
        p.key(Key::ArrowDown);
        let (role, name, _) = read(&p.h);
        assert_eq!(role, Role::ListBoxOption, "{name}");
        names.push(name);
    }
    assert_eq!(names, ["Beta", "Gamma", "Alpha"]);
    p.key(Key::Escape);
    p.key(Key::End);
    p.type_text(" ");
    p.h.event(Event::Text("@".to_owned()));
    p.h.run();
    p.key(Key::ArrowDown);
    assert_eq!((read(&p.h).0, read(&p.h).1.as_str()), (Role::ListBoxOption, "Beta"));
}
