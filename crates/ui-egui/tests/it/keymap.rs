//! US-L1-25: the keymap as data, and the sheet that shows it.
use craft_keymap::{Chord, Key as ChordKey, Mods, Platform};
use egui::accesskit::Role;
use egui::os::OperatingSystem;
use egui::{Event, Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use notecraft_ui_egui::NotecraftApp;
use notecraft_ui_egui::keymap::{Place, Shortcut, shortcuts};
use serde_json::json;

use crate::editor::Page;
use crate::shell::{harness_sized, press, registry};

const PLATFORMS: [(Platform, OperatingSystem); 3] =
    [(Platform::Mac, OperatingSystem::Mac), (Platform::Windows, OperatingSystem::Windows), (Platform::Linux, OperatingSystem::Nix)];

pub fn lines(h: &Harness<'static, NotecraftApp>) -> Vec<String> {
    h.query_all_by_role(Role::ListItem).filter_map(|n| n.accesskit_node().label()).filter(|l| l.contains(": ")).collect()
}

fn spoken(s: &Shortcut, platform: Platform) -> String {
    s.chords.iter().map(|c| c.spoken(platform)).collect::<Vec<_>>().join(", ")
}

#[test]
fn at_l1_25_a_the_help_lists_every_command_with_a_shortcut_as_the_platform_writes_it() {
    for (platform, os) in PLATFORMS {
        let mut p = Page::new(&format!("keys-help-{os:?}"), "a\n");
        p.h.ctx.set_os(os);
        p.click(0);
        press(&mut p.h, Modifiers::NONE, Key::F1);
        p.h.get_by_role_and_label(Role::Dialog, "Keyboard shortcuts");
        let shown = lines(&p.h);
        for c in registry().list() {
            let Some(keys) = c.shortcut else { continue };
            for key in keys.split(", ") {
                let key = Chord::parse(key).unwrap().spoken(platform);
                assert!(shown.iter().any(|l| l.split(": ").nth(1).unwrap().split(", ").any(|k| k == key)), "{}: {key} on {os:?}\n{shown:#?}", c.id);
            }
        }
        assert_eq!(shown.iter().any(|l| l.contains("Cmd+")), platform.is_mac());
        // The filter finds by name and by key, and says when there is nothing.
        p.h.event(Event::Text("bold".to_owned()));
        p.h.run();
        assert_eq!(lines(&p.h).len(), 1);
        p.h.event(Event::Text("zz".to_owned()));
        p.h.run();
        p.h.get_by_label_contains("No shortcut has this name");
        // Escape gives the focus back to the text.
        press(&mut p.h, Modifiers::NONE, Key::Escape);
        assert!(p.h.query_by_role_and_label(Role::Dialog, "Keyboard shortcuts").is_none());
        p.type_text("b");
        assert_eq!(p.body().trim().len(), 2, "{}", p.body());
    }
}

#[test]
fn the_help_opens_without_a_workspace_and_from_the_palette() {
    let mut h = harness_sized(NotecraftApp::new(registry()), vec2(700.0, 420.0));
    press(&mut h, Modifiers::NONE, Key::F1);
    h.get_by_role_and_label(Role::Dialog, "Keyboard shortcuts");
    h.get_by_role_and_label(Role::Button, "Close").click();
    h.run();
    assert!(lines(&h).is_empty());
    let mut p = Page::new("keys-palette", "a\n");
    p.click(0);
    p.h.state_mut().run_command("ui.palette", &json!({ "mode": "commands" })).unwrap();
    p.h.run();
    p.h.event(Event::Text("keyboard shortcuts".to_owned()));
    p.h.run();
    p.key(Key::Enter);
    assert!(!lines(&p.h).is_empty());
    p.key(Key::Escape);
    p.type_text("b");
    assert!(p.body().contains('b'), "the focus is in the text again");
}

/// SPEC §12.3, as the table writes it. `…` and "every" are spelled out below.
fn reserved(platform: Platform) -> Vec<&'static str> {
    match platform {
        Platform::Mac => vec![
            "Cmd+Q",
            "Cmd+W",
            "Cmd+H",
            "Cmd+Alt+H",
            "Cmd+M",
            "Cmd+Tab",
            "Cmd+Shift+Tab",
            "Cmd+`",
            "Cmd+Space",
            "Cmd+Alt+Space",
            "Ctrl+Space",
            "Cmd+Ctrl+Space",
            "Cmd+Shift+3",
            "Cmd+Shift+4",
            "Cmd+Shift+5",
            "Cmd+Shift+6",
            "Cmd+Shift+Q",
            "Cmd+Ctrl+Q",
            "Cmd+Ctrl+F",
            "Cmd+Alt+Escape",
            "Cmd+Alt+D",
            "Ctrl+Up",
            "Ctrl+Down",
            "Ctrl+Left",
            "Ctrl+Right",
        ],
        Platform::Windows => vec!["Alt+Tab", "Alt+Shift+Tab", "Alt+Escape", "Ctrl+Escape", "Ctrl+Shift+Escape", "Alt+F4", "Alt+Space"],
        _ => vec![
            "Alt+Tab",
            "Alt+`",
            "Alt+Escape",
            "Alt+F1",
            "Alt+F2",
            "Alt+F4",
            "Alt+F7",
            "Alt+F8",
            "Alt+F10",
            "Alt+Space",
            "Ctrl+Alt+Delete",
            "Ctrl+Alt+T",
            "Ctrl+Alt+L",
            "Ctrl+Alt+Up",
            "Ctrl+Alt+Down",
            "Ctrl+Alt+Left",
            "Ctrl+Alt+Right",
            "Ctrl+Space",
            "Ctrl+Shift+U",
        ],
    }
}

#[test]
fn at_l1_25_b_no_binding_takes_a_key_of_the_system_nor_one_of_another_binding() {
    for (platform, _) in PLATFORMS {
        let all = shortcuts(&registry(), platform);
        let taken: Vec<Chord> = reserved(platform).iter().map(|t| Chord::parse(t).unwrap().effective(platform)).collect();
        for s in &all {
            assert!(!s.chords.is_empty(), "{}: its keys are not read", s.label);
            for c in s.chords.iter().map(|c| c.effective(platform)) {
                assert!(!taken.contains(&c), "{} is on {}, which is the system's", s.label, c.display(platform));
                // On Windows every Ctrl+Alt is AltGr; on Linux Ctrl+Alt+F1 to F12 are the consoles.
                assert!(platform.is_mac() || !(c.mods.cmd && c.mods.alt), "{} is on Ctrl+Alt", s.label);
                assert!(c.key != ChordKey::F1 || s.command == Some("ui.shortcuts"), "F1 is help");
            }
        }
        // In one place a key does one thing, and what works everywhere is hidden by no place.
        for (n, a) in all.iter().enumerate() {
            for b in &all[n + 1..] {
                let meet = a.place == b.place || a.place == Place::Everywhere;
                let same = a.chords.iter().any(|c| b.chords.iter().any(|d| c.effective(platform) == d.effective(platform)));
                assert!(!(meet && same), "{} and {} on {platform:?}", spoken(a, platform), spoken(b, platform));
            }
        }
    }
}

/// A key with Ctrl, Cmd or Alt, or a function key, that does something is in the table: a binding
/// written elsewhere would not be in the help, nor checked against the system's.
#[test]
fn no_key_does_anything_without_being_in_the_keymap() {
    for (platform, os) in [PLATFORMS[0], PLATFORMS[2]] {
        let all = shortcuts(&registry(), platform);
        let mut p = Page::new(&format!("keys-sweep-{os:?}"), "one two\n\nthree\n");
        p.h.ctx.set_os(os);
        let state = |p: &Page| {
            (p.body(), p.h.state().status().to_owned(), p.h.state().last_command(), p.h.ctx.memory(|m| m.focused()), p.h.ctx.zoom_factor())
        };
        for &key in Key::ALL {
            let Some(named) = ChordKey::from_egui(key).filter(|k| !TOOLKIT.contains(k)) else { continue };
            for bits in 0..8 {
                let (command, alt, shift) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
                let function = named.name().starts_with('F') && named.name().len() > 1;
                if !(command || alt || function) {
                    continue;
                }
                let mac = platform.is_mac();
                let mods = Modifiers { alt, shift, command, ctrl: command && !mac, mac_cmd: command && mac };
                let chord = Chord::new(Mods { cmd: command, ctrl: false, alt, shift }, named);
                if all.iter().any(|s| s.chords.iter().any(|c| craft_keymap::egui::matches(c, key, &mods, platform))) {
                    continue;
                }
                p.click(0);
                // With text selected, a format shows in the file.
                press(&mut p.h, if mac { Modifiers::MAC_CMD | Modifiers::COMMAND } else { Modifiers::COMMAND }, Key::A);
                p.h.state_mut().run_command("ui.palette", &json!({})).unwrap();
                p.h.run();
                p.key(Key::Escape);
                let before = state(&p);
                assert!(before.0.starts_with("one two"), "the text to act on is there");
                p.h.input_mut().events.push(Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: mods });
                p.h.run();
                let after = state(&p);
                assert!(before == after, "{} does something: {before:?} {after:?}", chord.spoken(platform));
            }
        }
    }
}

/// Held with more modifiers these are the same key with fewer, or say what is not there yet: the
/// editing keys, and those of the size, which are the toolkit's.
const TOOLKIT: [ChordKey; 15] = [
    ChordKey::Plus,
    ChordKey::Equals,
    ChordKey::Minus,
    ChordKey::Num0,
    ChordKey::Enter,
    ChordKey::Backspace,
    ChordKey::Delete,
    ChordKey::Up,
    ChordKey::Down,
    ChordKey::Left,
    ChordKey::Right,
    ChordKey::Home,
    ChordKey::End,
    ChordKey::Escape,
    ChordKey::Tab,
];

#[test]
fn a_shortcut_that_has_no_place_to_choose_in_yet_says_so() {
    let mut p = Page::new("keys-notyet", "a\n");
    p.click(0);
    for key in [Key::M, Key::Slash] {
        let mods = if key == Key::M { Modifiers::COMMAND | Modifiers::SHIFT } else { Modifiers::COMMAND };
        press(&mut p.h, mods, key);
        assert!(p.h.state().status().contains("not available yet"), "{}", p.h.state().status());
        assert_eq!(p.body(), "a\n");
    }
}
