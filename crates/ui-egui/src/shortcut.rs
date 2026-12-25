//! What is typed comes before what is a shortcut.

use egui::{Event, ImeEvent};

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
