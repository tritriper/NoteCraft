//! US-L1-03 phase B: the block editor, driven by keys and clicks in the window.
use std::path::{Path, PathBuf};

use egui::accesskit::Role;
use egui::os::OperatingSystem;
use egui::{Event, Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_ui_egui::{NotecraftApp, UI_OPEN_PAGE};
use serde_json::json;

use crate::shell::{Scratch, harness_sized, open, press, registry, workspace};

/// Heading 1 to 3 (SPEC §5.1.4), `Ctrl+Shift+digit`: the test window says it runs on Linux on every
/// machine. `headings_are_on_the_digit_keys_of_each_platform_whatever_the_layout` tests macOS.
const HEADING: Modifiers = Modifiers { command: true, shift: true, ..Modifiers::NONE };

type H = Harness<'static, NotecraftApp>;

pub(crate) struct Page {
    _scratch: Scratch,
    project: PathBuf,
    id: String,
    pub(crate) file: PathBuf,
    head: String,
    pub(crate) h: H,
}

impl Page {
    /// A window on a new page whose body is `body`.
    pub(crate) fn new(tag: &str, body: &str) -> Page {
        let scratch = Scratch::new(&format!("ed-{tag}"));
        let (project, ids) = workspace(&scratch, &["Alpha"]);
        let dir = project.join("notecraft").join("pages");
        let file = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "md")).unwrap();
        let mut text = std::fs::read_to_string(&file).unwrap();
        if !body.is_empty() {
            text.push_str(&format!("\n{body}"));
        }
        std::fs::write(&file, &text).unwrap();
        let h = window(&project, &ids[0]);
        let head = text.strip_suffix(body).unwrap().to_owned();
        Page { _scratch: scratch, project, id: ids[0].clone(), file, head, h }
    }

    /// Closes the window and opens the workspace again in a new one.
    pub(crate) fn reopen(&mut self) {
        self.h.state_mut().run_command("workspace.close", &json!({})).unwrap();
        self.h = window(&self.project, &self.id);
    }

    pub(crate) fn project(&self) -> &Path {
        &self.project
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// Types `^` and returns where it landed in block `n` (in characters), then takes it back.
    fn mark(&mut self, n: usize) -> usize {
        let before = texts(&self.h);
        self.type_text("^");
        let after = texts(&self.h);
        let at = after[n].chars().position(|c| c == '^');
        assert!(at.is_some(), "typed outside block {n}: {after:?}");
        self.undo();
        assert_eq!(texts(&self.h), before);
        at.unwrap()
    }

    fn mod_key(&mut self, key: Key) {
        press(&mut self.h, Modifiers::COMMAND, key);
    }

    pub(crate) fn click_at(&mut self, pos: egui::Pos2) {
        self.h.hover_at(pos);
        self.h.drag_at(pos);
        self.h.drop_at(pos);
        self.h.run();
    }

    /// The file's body (what follows the front matter and its blank line).
    pub(crate) fn body(&self) -> String {
        let text = std::fs::read_to_string(&self.file).unwrap();
        let head = self.head.trim_end();
        assert!(text.starts_with(head), "the front matter is untouched: {text:?}");
        text[head.len()..].trim_start_matches('\n').to_owned()
    }

    pub(crate) fn type_text(&mut self, text: &str) {
        self.h.event(Event::Text(text.to_owned()));
        self.h.run();
    }

    /// Types one character at a time, as a keyboard does.
    pub(crate) fn type_keys(&mut self, text: &str) {
        for c in text.chars() {
            self.type_text(&c.to_string());
        }
    }

    pub(crate) fn key(&mut self, key: Key) {
        press(&mut self.h, Modifiers::NONE, key);
    }

    pub(crate) fn undo(&mut self) {
        press(&mut self.h, Modifiers::COMMAND, Key::Z);
    }

    /// Clicks block `n` of the editor (in reading order).
    pub(crate) fn click(&mut self, n: usize) {
        let rect = blocks(&self.h)[n].rect;
        self.h.hover_at(rect.center());
        self.h.drag_at(rect.center());
        self.h.drop_at(rect.center());
        self.h.run();
    }
}

fn window(project: &Path, page: &str) -> H {
    let mut app = NotecraftApp::new(registry());
    open(&mut app, project);
    app.run_command(UI_OPEN_PAGE, &json!({ "page": page })).unwrap();
    harness_sized(app, vec2(1000.0, 640.0))
}

#[derive(Debug, PartialEq)]
pub(crate) struct Block {
    role: Role,
    level: Option<usize>,
    text: String,
    pub(crate) focused: bool,
    editable: bool,
    pub(crate) rect: egui::Rect,
}

impl Block {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }
}

/// The editor's blocks as assistive technology sees them, top to bottom.
pub(crate) fn blocks(h: &H) -> Vec<Block> {
    let mut out: Vec<Block> = [Role::Paragraph, Role::Heading, Role::Code]
        .into_iter()
        .flat_map(|role| h.query_all_by_role(role).collect::<Vec<_>>())
        .map(|n| {
            let a = n.accesskit_node();
            Block {
                role: a.role(),
                level: a.level(),
                text: a.value().unwrap_or_default(),
                focused: n.is_focused(),
                editable: a.description().is_some_and(|d| d == "Editable text"),
                rect: n.rect(),
            }
        })
        .collect();
    out.sort_by(|a, b| a.rect.min.y.total_cmp(&b.rect.min.y));
    out
}

pub(crate) fn texts(h: &H) -> Vec<String> {
    blocks(h).into_iter().map(|b| b.text).collect()
}

#[test]
fn at_l1_03_a_typing_on_a_new_page_and_the_heading_2_keys_write_a_heading_two() {
    let mut p = Page::new("a", "");
    p.click(0);
    p.type_keys("Hello");
    assert_eq!(p.body(), "Hello\n");
    press(&mut p.h, HEADING, Key::Num2);
    assert_eq!(p.body(), "## Hello\n");
    let b = blocks(&p.h);
    assert_eq!((b[0].role, b[0].level, b[0].focused), (Role::Heading, Some(2), true), "{b:?}");
    // The caret stays where it was: typing goes on at the end.
    p.type_text("!");
    assert_eq!(p.body(), "## Hello!\n");
}

#[test]
fn at_l1_03_b_one_undo_gives_the_previous_block_and_a_word_is_one_step() {
    let mut p = Page::new("b", "Start\n");
    p.click(0);
    p.key(Key::End);
    p.type_keys(" there");
    press(&mut p.h, HEADING, Key::Num1);
    assert_eq!(p.body(), "# Start there\n");
    p.undo();
    assert_eq!(p.body(), "Start there\n");
    p.undo();
    assert_eq!(p.body(), "Start\n", "the typed word is one step");
    // The caret is back where the typing began.
    p.type_text(".");
    assert_eq!(p.body(), "Start.\n");
}

#[test]
fn at_l1_03_c_backspace_at_the_start_of_a_heading_makes_a_paragraph() {
    let mut p = Page::new("c", "## Title\n\nafter\n");
    p.click(0);
    p.key(Key::Home);
    p.key(Key::Backspace);
    assert_eq!(p.body(), "Title\n\nafter\n");
    assert_eq!(blocks(&p.h)[0].role, Role::Paragraph);
    // The caret is at its start.
    p.type_text("A ");
    assert_eq!(p.body(), "A Title\n\nafter\n");
}

#[test]
fn at_l1_03_d_enter_in_the_middle_splits_the_block_and_the_caret_follows() {
    let mut p = Page::new("d", "HelloWorld\n");
    p.click(0);
    p.key(Key::Home);
    for _ in 0..5 {
        p.key(Key::ArrowRight);
    }
    p.key(Key::Enter);
    assert_eq!(p.body(), "Hello\n\nWorld\n");
    let b = blocks(&p.h);
    assert!(b.len() == 2 && b[1].focused && !b[0].focused, "{b:?}");
    p.type_text(">");
    assert_eq!(texts(&p.h), ["Hello", ">World"]);
    // Undone, typing and split alike, the caret is back where Enter was pressed.
    p.undo();
    p.undo();
    assert!(blocks(&p.h)[0].focused);
    p.type_text("-");
    assert_eq!(p.body(), "Hello-World\n");
}

#[test]
fn at_l1_03_e_hash_hash_space_makes_a_heading_and_one_undo_gives_the_characters_back() {
    let mut p = Page::new("e", "&nbsp;\n");
    p.click(0);
    p.type_keys("## ");
    let b = blocks(&p.h);
    assert_eq!((b.len(), b[0].role, b[0].level, b[0].text.as_str()), (1, Role::Heading, Some(2), ""), "{b:?}");
    p.undo();
    let b = blocks(&p.h);
    assert_eq!((b[0].role, b[0].text.as_str()), (Role::Paragraph, "## "), "{b:?}");
    assert_eq!(p.body(), "\\## \n");
    // The caret is at the end of the restored characters.
    p.type_text("x");
    assert_eq!(texts(&p.h), ["## x"]);
}

#[test]
fn at_l1_03_f_an_empty_paragraph_and_hashes_typed_as_text_come_back_as_they_were() {
    let mut p = Page::new("f", "one\n\n&nbsp;\n\ntwo\n\n\\## not a heading\n");
    assert_eq!(texts(&p.h), ["one", "", "two", "## not a heading"]);
    p.click(0);
    p.key(Key::End);
    p.type_text("!");
    assert_eq!(p.body(), "one!\n\n&nbsp;\n\ntwo\n\n\\## not a heading\n");
    assert_eq!(texts(&p.h), ["one!", "", "two", "## not a heading"]);
}

/// AT-L1-03-f with both blocks made by keys, then read back by a new window.
#[test]
fn at_l1_03_f_blocks_made_by_keys_are_in_the_file_and_come_back_after_reopening() {
    let mut p = Page::new("f-keys", "one\n");
    p.click(0);
    p.key(Key::End);
    p.key(Key::Enter);
    p.key(Key::Enter);
    // The shortcut makes a heading; one undo gives the characters back as a paragraph.
    p.type_keys("## ");
    p.undo();
    p.type_keys("not a heading");
    assert_eq!(p.body(), "one\n\n&nbsp;\n\n\\## not a heading\n");
    p.reopen();
    let b = blocks(&p.h);
    assert!(b.iter().all(|b| b.role == Role::Paragraph), "{b:?}");
    assert_eq!(texts(&p.h), ["one", "", "## not a heading"]);
}

#[test]
fn at_l1_03_g_a_space_typed_between_two_words_survives_the_reading_of_the_file() {
    let mut p = Page::new("g", "&nbsp;\n");
    p.click(0);
    p.type_text("Hello");
    p.type_text(" ");
    assert_eq!(texts(&p.h), ["Hello "]);
    p.type_text("world");
    assert_eq!(p.body(), "Hello world\n");
}

#[test]
fn arrows_move_the_caret_across_blocks_and_delete_joins_them() {
    let mut p = Page::new("arrows", "ab\n\ncd\n");
    p.click(0);
    p.key(Key::End);
    p.key(Key::ArrowRight);
    p.type_text("1");
    assert_eq!(texts(&p.h), ["ab", "1cd"]);
    p.key(Key::ArrowUp);
    p.key(Key::End);
    p.type_text("2");
    assert_eq!(texts(&p.h), ["ab2", "1cd"]);
    p.key(Key::ArrowDown);
    p.key(Key::Home);
    p.key(Key::ArrowLeft);
    assert!(blocks(&p.h)[0].focused);
    p.key(Key::Delete);
    assert_eq!(p.body(), "ab21cd\n");
}

#[test]
fn a_click_puts_the_caret_in_the_clicked_block() {
    let mut p = Page::new("click", "first\n\nsecond\n");
    p.click(1);
    p.key(Key::Home);
    p.type_text("+");
    assert_eq!(p.body(), "first\n\n+second\n");
}

#[test]
fn a_block_shows_its_role_and_text_takes_focus_and_escape_leaves_the_editor() {
    let mut p = Page::new("a11y", "# Top\n\nbody\n");
    let b = blocks(&p.h);
    assert_eq!((b[0].role, b[0].level, b[0].text.as_str()), (Role::Heading, Some(1), "Top"));
    assert_eq!((b[1].role, b[1].text.as_str()), (Role::Paragraph, "body"));
    assert!(b.iter().all(|b| b.editable && !b.focused), "{b:?}");
    p.click(1);
    assert!(blocks(&p.h)[1].focused);
    p.key(Key::Escape);
    assert!(blocks(&p.h).iter().all(|b| !b.focused), "Escape leaves the blocks");
    p.type_text("zzz");
    assert_eq!(p.body(), "# Top\n\nbody\n", "typing outside a block writes nothing");
    // Back in with the keyboard alone, and out again with F6.
    p.key(Key::Enter);
    assert!(blocks(&p.h)[1].focused, "Enter goes back to the block that was left");
    p.key(Key::F6);
    assert!(blocks(&p.h).iter().all(|b| !b.focused), "F6 leaves the blocks");
}

#[test]
fn a_raw_block_is_shown_read_only_says_why_and_is_not_edited() {
    let mut p = Page::new("raw", "text\n\n<div>\n");
    let b = blocks(&p.h);
    assert_eq!((b[1].role, b[1].text.as_str(), b[1].editable), (Role::Code, "<div>", false), "{b:?}");
    let node = p.h.get_by_role(Role::Code);
    assert!(node.accesskit_node().description().is_some_and(|d| d.contains("cannot be edited")), "says why");
    p.click(1);
    p.type_text("x");
    assert_eq!(p.body(), "text\n\n<div>\n");
    // The arrows go past it, and a line after it can still be written.
    p.click(0);
    p.key(Key::End);
    p.key(Key::ArrowRight);
    p.key(Key::ArrowRight);
    p.type_text("after");
    assert_eq!(p.body(), "text\n\n<div>\n\nafter\n");
}

#[test]
fn a_heading_that_ends_in_a_hash_is_shown_without_the_escape_of_the_file() {
    let mut p = Page::new("hash", "&nbsp;\n");
    p.click(0);
    p.type_keys("# C #");
    assert_eq!(texts(&p.h), ["C #"]);
    assert_eq!(p.body(), "# C \\#\n");
}

/// SPEC §5.1.4: in the text Tab nests or does nothing and says so; Escape then Tab, or F6, leaves.
#[test]
fn tab_and_shift_tab_stay_in_a_paragraph_and_escape_then_tab_or_f6_leaves() {
    let mut p = Page::new("tab", "one\n\ntwo\n");
    for (mods, hint) in [(Modifiers::NONE, "Nothing to indent under"), (Modifiers::SHIFT, "Already at the top level")] {
        // A paragraph, and the empty line where a new one starts.
        for empty_line in [false, true] {
            p.click(1);
            if empty_line {
                p.key(Key::End);
                p.key(Key::ArrowRight);
            }
            press(&mut p.h, mods, Key::Tab);
            assert!(p.h.state().status().contains(hint), "{:?}", p.h.state().status());
            if !empty_line {
                assert!(blocks(&p.h)[1].focused, "{mods:?} stays in the text");
            }
            p.type_text("!");
            assert!(p.body().contains('!'), "typing still goes to the text");
            p.undo();
            p.key(Key::Escape);
            press(&mut p.h, mods, Key::Tab);
            assert!(blocks(&p.h).iter().all(|b| !b.focused), "Escape then {mods:?}+Tab leaves");
            p.type_text("zzz");
            assert_eq!(p.body(), "one\n\ntwo\n", "and typing no longer reaches the text");
        }
        p.click(1);
        press(&mut p.h, mods, Key::Tab);
        p.key(Key::F6);
        assert!(blocks(&p.h).iter().all(|b| !b.focused), "F6 leaves");
    }
}

/// One frame with a key press as a platform sends it, and the text it types if it types any.
fn keystroke(h: &mut H, mods: Modifiers, key: Key, physical: Key, text: Option<&str>) {
    let events = &mut h.input_mut().events;
    events.push(Event::ModifiersChanged(mods));
    events.push(Event::Key { key, physical_key: Some(physical), pressed: true, repeat: false, modifiers: mods });
    events.extend(text.map(|t| Event::Text(t.to_owned())));
    events.push(Event::Key { key, physical_key: Some(physical), pressed: false, repeat: false, modifiers: mods });
    events.push(Event::ModifiersChanged(Modifiers::NONE));
    h.run();
}

/// AltGr where it is reported as it is pressed: Ctrl and Alt.
const ALT_GR: Modifiers = Modifiers { ctrl: true, command: true, alt: true, ..Modifiers::NONE };

#[test]
fn at_l1_25_c_a_character_typed_with_alt_gr_is_inserted_and_runs_nothing() {
    for os in [OperatingSystem::Windows, OperatingSystem::Nix] {
        let mut p = Page::new(&format!("altgr-{os:?}"), "a\n");
        p.h.ctx.set_os(os);
        p.click(0);
        p.key(Key::End);
        // AZERTY: `~` is AltGr+2, `#` AltGr+3, `@` AltGr+0. Reported as Ctrl+Alt, then as no
        // modifier at all (winit takes AltGr out when it knows the layout has it).
        for mods in [ALT_GR, Modifiers::NONE] {
            for (digit, c) in [(Key::Num2, "~"), (Key::Num3, "#"), (Key::Num0, "@")] {
                keystroke(&mut p.h, mods, digit, digit, Some(c));
            }
        }
        // A text event alone, and a key whose character is that of a shortcut.
        p.type_text("{");
        keystroke(&mut p.h, ALT_GR, Key::Z, Key::Z, Some("«"));
        assert_eq!(texts(&p.h), ["a~#@~#@{«"], "{os:?}");
        assert_eq!(blocks(&p.h)[0].role, Role::Paragraph, "no heading");
        // Without its text, Ctrl+Alt still runs nothing: it is never a binding.
        for key in [Key::Num1, Key::Num2, Key::Num3, Key::Z, Key::Backspace] {
            keystroke(&mut p.h, ALT_GR, key, key, None);
        }
        assert_eq!((texts(&p.h), blocks(&p.h)[0].role), (vec!["a~#@~#@{«".to_owned()], Role::Paragraph), "{os:?}");
    }
}

#[test]
fn headings_are_on_the_digit_keys_of_each_platform_whatever_the_layout() {
    let mac = Modifiers { mac_cmd: true, command: true, alt: true, ..Modifiers::NONE };
    let other = Modifiers { ctrl: true, command: true, shift: true, ..Modifiers::NONE };
    for (os, mine, theirs) in [(OperatingSystem::Mac, mac, other), (OperatingSystem::Windows, other, ALT_GR), (OperatingSystem::Nix, other, ALT_GR)] {
        let mut p = Page::new(&format!("digits-{os:?}"), "text\n");
        p.h.ctx.set_os(os);
        p.click(0);
        // What AZERTY's digit row types without Shift is not a digit: the key's place counts.
        for (level, physical) in [(1, Key::Num1), (2, Key::Num2), (3, Key::Num3)] {
            keystroke(&mut p.h, theirs, Key::Quote, physical, None);
            assert_ne!(blocks(&p.h)[0].level, Some(level), "{os:?}");
            keystroke(&mut p.h, mine, Key::Quote, physical, None);
            assert_eq!(blocks(&p.h)[0].level, Some(level), "{os:?}");
        }
    }
}

/// Rule 15: what the editor cannot do yet says so, in words, and writes nothing.
#[test]
fn copy_several_pasted_lines_and_shift_enter_say_they_are_not_available() {
    let mut p = Page::new("notyet", "one\n");
    p.click(0);
    for event in [Event::Copy, Event::Cut, Event::Paste("a\nb".to_owned())] {
        p.h.event(event);
        p.h.run();
        let said = p.h.state().status().to_owned();
        assert!(said.contains("not available yet"), "{said:?}");
    }
    press(&mut p.h, Modifiers::SHIFT, Key::Enter);
    assert!(p.h.state().status().contains("not available yet"));
    assert_eq!(p.body(), "one\n");
}

/// A window so narrow that the second paragraph takes several rows.
fn wrapped(tag: &str) -> Page {
    let words = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec romeo";
    let words = [words; 3].join(" ");
    let mut p = Page::new(tag, &format!("prev\n\n{words}\n"));
    p.h.set_size(vec2(360.0, 640.0));
    p.h.run();
    let b = blocks(&p.h);
    assert!(b[1].rect.height() > 2.0 * b[0].rect.height(), "it wraps: {b:?}");
    p.click(1);
    p.mod_key(Key::Home);
    p
}

#[test]
fn up_down_home_and_end_stay_on_their_row_at_a_soft_wrap() {
    let mut p = wrapped("wrap-keys");
    p.key(Key::ArrowDown);
    let second = p.mark(1);
    assert!(second > 0);
    // Undo gave the caret back to the start of the second row.
    p.key(Key::Home);
    p.key(Key::Home);
    assert_eq!(p.mark(1), second, "Home twice stays on the row");
    p.key(Key::ArrowUp);
    assert_eq!(p.mark(1), 0, "Up from the second row goes to the first, not to the block above");

    p.mod_key(Key::Home);
    p.key(Key::ArrowDown);
    p.key(Key::ArrowDown);
    assert!(p.mark(1) > second, "Down twice reaches the third row");

    p.mod_key(Key::Home);
    p.key(Key::ArrowDown);
    p.key(Key::End);
    assert!(p.mark(1) > second, "End is the end of the second row, not of the first");

    // The end of the first row is the same offset as the start of the second.
    p.mod_key(Key::Home);
    p.key(Key::End);
    p.key(Key::End);
    assert_eq!(p.mark(1), second);
    p.mod_key(Key::Home);
    p.key(Key::End);
    p.key(Key::Home);
    assert_eq!(p.mark(1), 0, "Home after End goes back along the same row");
    p.key(Key::End);
    p.key(Key::ArrowDown);
    p.key(Key::ArrowUp);
    p.key(Key::Home);
    assert_eq!(p.mark(1), 0, "from the end of the first row, down and up come back to it");
    assert_eq!(texts(&p.h)[0], "prev");
}

#[test]
fn a_click_at_a_soft_wrap_puts_the_caret_on_the_clicked_row() {
    let mut p = wrapped("wrap-click");
    let rect = blocks(&p.h)[1].rect;
    // Where the last row starts, by the keyboard.
    p.mod_key(Key::End);
    p.key(Key::Home);
    let last = p.mark(1);
    assert!(last > 0);
    p.mod_key(Key::Home);
    p.click_at(egui::pos2(rect.min.x + 1.0, rect.max.y - 8.0));
    p.key(Key::Home);
    assert_eq!(p.mark(1), last, "a click at the start of a row stays on it");
    // A click past the end of the first row is on the first row.
    p.click_at(egui::pos2(rect.max.x - 1.0, rect.min.y + 8.0));
    p.key(Key::Home);
    assert_eq!(p.mark(1), 0);
}

/// Rule 15: arrows with Mod say they are not available and move nothing. `Mod+Shift+Up/Down`
/// move the block since US-L1-08 and are tested in `reorder`.
#[test]
fn mod_arrows_say_they_are_not_available_and_do_not_move() {
    let mut p = Page::new("modarrows", "one two\n\nthree\n");
    p.click(0);
    p.mod_key(Key::Home);
    p.key(Key::ArrowRight);
    for mods in [Modifiers::COMMAND, Modifiers::COMMAND | Modifiers::SHIFT] {
        for key in [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown] {
            if mods.shift && matches!(key, Key::ArrowUp | Key::ArrowDown) {
                continue;
            }
            // Something else in the status line first, so that the message is this key's.
            p.h.state_mut().run_command("workspace.info", &json!({})).unwrap();
            press(&mut p.h, mods, key);
            let said = p.h.state().status().to_owned();
            assert!(said.contains("not available yet"), "{mods:?} {key:?}: {said:?}");
        }
    }
    assert_eq!(p.mark(0), 1);
}

#[test]
fn a_read_only_workspace_leaves_the_editor_not_editable_and_says_so() {
    let mut p = Page::new("ro", "text\n");
    // A newer format opens read-only.
    let manifest = p.project.join("notecraft").join("workspace.json");
    let newer = std::fs::read_to_string(&manifest).unwrap().replace("notecraft-workspace1", "notecraft-workspace2");
    std::fs::write(&manifest, newer).unwrap();
    p.reopen();
    let b = blocks(&p.h);
    assert_eq!(texts(&p.h), ["text"], "no line to type a new paragraph on");
    assert!(!b[0].editable, "{b:?}");
    let node = p.h.get_by_role(Role::Paragraph);
    assert!(node.accesskit_node().data().is_read_only());
    assert_eq!(node.accesskit_node().description().as_deref(), Some("Read-only text"));
    assert!(p.h.get_by_role(Role::Document).accesskit_node().data().is_read_only());
    p.h.get_by_label_contains("This workspace is read-only");
    p.click(0);
    p.type_text("x");
    p.key(Key::Enter);
    p.type_text("y");
    assert_eq!(p.body(), "text\n");
    assert_eq!(texts(&p.h), ["text"]);
}

/// `Mod+Shift+Z` is redo and nothing else: with nothing to redo it does not fall back to `Mod+Z`.
#[test]
fn redo_with_nothing_to_redo_does_not_undo() {
    let mut p = Page::new("redo", "a\n");
    p.click(0);
    p.key(Key::End);
    p.type_text("b");
    press(&mut p.h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(texts(&p.h), ["ab"], "nothing to redo");
    press(&mut p.h, Modifiers::COMMAND, Key::Z);
    assert_eq!(texts(&p.h), ["a"]);
    press(&mut p.h, Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    assert_eq!(texts(&p.h), ["ab"], "redone");
}
