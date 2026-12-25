//! Shortcuts as the registry spells them (`Mod+Shift+P`, `F6`): `Mod` is Ctrl, or Cmd on macOS.

use egui::{Event, ImeEvent, Key, Modifiers};

pub fn parse(text: &str) -> Option<(Modifiers, Key)> {
    let mut mods = Modifiers::NONE;
    let mut key = None;
    for part in text.split('+') {
        match part {
            "Mod" => mods |= Modifiers::COMMAND,
            "Shift" => mods |= Modifiers::SHIFT,
            "Alt" => mods |= Modifiers::ALT,
            "Ctrl" => mods |= Modifiers::CTRL,
            name if key.is_none() => key = Some(Key::from_name(name)?),
            _ => return None,
        }
    }
    key.map(|k| (mods, k))
}

/// The shortcuts of a command that has one for each way, listed as `Mod+Shift+Up, Mod+Shift+Down`.
pub fn parse_list(text: &str) -> Vec<(Modifiers, Key)> {
    text.split(", ").filter_map(parse).collect()
}

/// Text comes first (SPEC §12.3): takes out of a frame's events the key presses that typed a
/// character, so no shortcut runs for them. Off macOS that is every Ctrl+Alt press too: it is how
/// some systems report AltGr, and NoteCraft binds none. Elsewhere in the window nothing but this
/// has to know it.
pub fn text_first(events: &mut Vec<Event>, mac: bool) {
    let types = |e: &Event| matches!(e, Event::Text(t) | Event::Ime(ImeEvent::Commit(t)) if !t.is_empty());
    let mut at = 0;
    while let Some(event) = events.get(at) {
        let chord = match event {
            Event::Key { pressed: true, modifiers: m, .. } => {
                (!mac && m.ctrl && m.alt) || ((m.ctrl || m.alt || m.command) && events.get(at + 1).is_some_and(types))
            }
            _ => false,
        };
        if chord {
            events.remove(at);
        } else {
            at += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_spellings_parse() {
        assert_eq!(parse("Mod+P"), Some((Modifiers::COMMAND, Key::P)));
        assert_eq!(parse("Shift+F6"), Some((Modifiers::SHIFT, Key::F6)));
        assert_eq!(parse("Mod+Shift+Z"), Some((Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)));
        assert_eq!(parse("Mod+"), None);
        assert_eq!(parse("Bogus"), None);
        // A list is not one shortcut.
        let both = "Mod+Shift+Up, Mod+Shift+Down";
        assert_eq!(parse(both), None);
        assert_eq!(parse_list(both), [Key::ArrowUp, Key::ArrowDown].map(|k| (Modifiers::COMMAND | Modifiers::SHIFT, k)));
    }
}
