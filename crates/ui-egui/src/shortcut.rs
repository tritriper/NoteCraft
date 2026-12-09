//! Shortcuts as the registry spells them (`Mod+Shift+K`, `F6`): `Mod` is Ctrl, or Cmd on macOS.

use egui::{Key, Modifiers};

pub fn parse(text: &str) -> Option<(Modifiers, Key)> {
    let mut mods = Modifiers::NONE;
    let mut key = None;
    for part in text.split('+') {
        match part {
            "Mod" => mods |= Modifiers::COMMAND,
            "Shift" => mods |= Modifiers::SHIFT,
            "Alt" => mods |= Modifiers::ALT,
            "Ctrl" => mods |= Modifiers::CTRL,
            name if key.is_none() => key = Key::from_name(name),
            _ => return None,
        }
    }
    key.map(|k| (mods, k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_spellings_parse() {
        assert_eq!(parse("Mod+K"), Some((Modifiers::COMMAND, Key::K)));
        assert_eq!(parse("Shift+F6"), Some((Modifiers::SHIFT, Key::F6)));
        assert_eq!(parse("Mod+Shift+Z"), Some((Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)));
        assert_eq!(parse("Mod+"), None);
        assert_eq!(parse("Bogus"), None);
    }
}
