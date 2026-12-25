//! The keymap as data (US-L1-25, SPEC §12.3): every key the window reads, where it works, and what
//! it does. The keys of a command are those of the registry; [`ROWS`] adds the keys that are not a
//! command's own. The window, the text, the tree and source mode look their shortcuts up here, and
//! the shortcut sheet lists it. A plain key such as an arrow has a row too ([`Does::Native`]), for
//! the sheet: what it does depends on where the caret is, and is written there.

use craft_keymap::{Chord, Platform};
use egui::{Event, Key, Modifiers, Ui};
use notecraft_engine::Registry;

use crate::commands::{UI_BLOCK_MENU, UI_LINK_MENU, UI_PALETTE};
use crate::tree::Key as TreeKey;

/// Where a shortcut works. The sheet has one group for each, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Everywhere,
    Text,
    Chosen,
    Tree,
    Source,
    Lists,
}

impl Place {
    pub const ALL: [Place; 6] = [Place::Everywhere, Place::Text, Place::Chosen, Place::Tree, Place::Source, Place::Lists];

    pub fn label(self) -> &'static str {
        match self {
            Place::Everywhere => "Everywhere",
            Place::Text => "In the text of a page",
            Place::Chosen => "With whole blocks chosen",
            Place::Tree => "In the list of pages",
            Place::Source => "In source mode",
            Place::Lists => "In menus and lists",
        }
    }
}

/// The keys of a row on each platform, spelled as the registry does (`Mod+Shift+Up, Mod+Shift+Down`).
#[derive(Debug, Clone, Copy)]
struct Keys {
    mac: &'static str,
    windows: &'static str,
    linux: &'static str,
}

const fn all(keys: &'static str) -> Keys {
    Keys { mac: keys, windows: keys, linux: keys }
}

const fn mac_or(mac: &'static str, other: &'static str) -> Keys {
    Keys { mac, windows: other, linux: other }
}

impl Keys {
    fn on(self, platform: Platform) -> &'static str {
        match platform {
            p if p.is_mac() => self.mac,
            Platform::Windows => self.windows,
            _ => self.linux,
        }
    }
}

/// What a row of the table does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Does {
    /// Runs a command, with this `mode` when it has one.
    Run(&'static str, Option<&'static str>),
    /// Heading 1 to 3, by the place of the key whatever the layout types there.
    Heading(u8),
    /// A mark, by the name `text.toggleMark` takes.
    Mark(&'static str),
    Link,
    SelectAll,
    PastePlain,
    Tree(TreeKey),
    Save,
    /// Read where it is used, or by the system.
    Native,
}

struct Row {
    place: Place,
    label: &'static str,
    keys: Keys,
    does: Does,
}

const fn row(place: Place, label: &'static str, keys: Keys, does: Does) -> Row {
    Row { place, label, keys, does }
}

static ROWS: [Row; 52] = [
    row(Place::Everywhere, "Open page", all("Mod+P"), Does::Run(UI_PALETTE, Some("pages"))),
    row(Place::Everywhere, "Everything larger", all("Mod+Plus, Mod+Equals"), Does::Native),
    row(Place::Everywhere, "Everything smaller", all("Mod+Minus"), Does::Native),
    row(Place::Everywhere, "The usual size", all("Mod+0"), Does::Native),
    row(Place::Text, "Block options", all("Shift+F10, Menu"), Does::Run(UI_BLOCK_MENU, None)),
    row(Place::Text, "Bold", all("Mod+B"), Does::Mark("bold")),
    row(Place::Text, "Italic", all("Mod+I"), Does::Mark("italic")),
    row(Place::Text, "Strikethrough", all("Mod+Shift+X"), Does::Mark("strike")),
    row(Place::Text, "Inline code", all("Mod+E"), Does::Mark("code")),
    row(Place::Text, "Set link", all("Mod+K"), Does::Link),
    row(Place::Text, "Heading 1", mac_or("Mod+Alt+1", "Mod+Shift+1"), Does::Heading(1)),
    row(Place::Text, "Heading 2", mac_or("Mod+Alt+2", "Mod+Shift+2"), Does::Heading(2)),
    row(Place::Text, "Heading 3", mac_or("Mod+Alt+3", "Mod+Shift+3"), Does::Heading(3)),
    row(Place::Text, "Tick a to-do, open or close a toggle, leave code", all("Mod+Enter"), Does::Native),
    row(Place::Text, "New block", all("Enter"), Does::Native),
    row(Place::Text, "Put a list item under the one above, indent code", all("Tab"), Does::Native),
    row(Place::Text, "Take a list item out, outdent code", all("Shift+Tab"), Does::Native),
    row(Place::Text, "Select all", all("Mod+A"), Does::SelectAll),
    row(Place::Text, "Copy", all("Mod+C"), Does::Native),
    row(Place::Text, "Cut", all("Mod+X"), Does::Native),
    row(Place::Text, "Paste", all("Mod+V"), Does::Native),
    row(Place::Text, "Paste without format", all("Mod+Shift+V"), Does::PastePlain),
    row(Place::Text, "Move the caret", all("Left, Right, Up, Down"), Does::Native),
    row(Place::Text, "Start or end of the line", all("Home, End"), Does::Native),
    row(Place::Text, "Start or end of the block", all("Mod+Home, Mod+End"), Does::Native),
    row(Place::Text, "Select", all("Shift+Left, Shift+Right, Shift+Up, Shift+Down"), Does::Native),
    row(Place::Text, "Delete", all("Backspace, Delete"), Does::Native),
    row(Place::Text, "Delete a word", mac_or("Alt+Backspace, Alt+Delete", "Mod+Backspace, Mod+Delete"), Does::Native),
    row(Place::Text, "Leave the text to choose whole blocks", all("Escape"), Does::Native),
    row(Place::Chosen, "Choose the block above or below", all("Up, Down"), Does::Native),
    row(Place::Chosen, "Choose more or fewer blocks", all("Shift+Up, Shift+Down"), Does::Native),
    row(Place::Chosen, "Move the blocks", all("Mod+Shift+Up, Mod+Shift+Down"), Does::Native),
    row(Place::Chosen, "Copy", all("Mod+C"), Does::Native),
    row(Place::Chosen, "Cut", all("Mod+X"), Does::Native),
    row(Place::Chosen, "Paste after the blocks", all("Mod+V"), Does::Native),
    row(Place::Chosen, "Delete the blocks", all("Backspace, Delete"), Does::Native),
    row(Place::Chosen, "Write in the block", all("Enter"), Does::Native),
    row(Place::Chosen, "Choose no block", all("Escape"), Does::Native),
    row(Place::Tree, "Page above", all("Up"), Does::Tree(TreeKey::Up)),
    row(Place::Tree, "Page below", all("Down"), Does::Tree(TreeKey::Down)),
    row(Place::Tree, "Close, or go to the page above it", all("Left"), Does::Tree(TreeKey::Left)),
    row(Place::Tree, "Open, or go to the first page in it", all("Right"), Does::Tree(TreeKey::Right)),
    row(Place::Tree, "First page", all("Home"), Does::Tree(TreeKey::Home)),
    row(Place::Tree, "Last page", all("End"), Does::Tree(TreeKey::End)),
    row(Place::Tree, "Read the page", all("Enter"), Does::Tree(TreeKey::Enter)),
    row(Place::Tree, "Move the page up", all("Alt+Shift+Up"), Does::Tree(TreeKey::ReorderUp)),
    row(Place::Tree, "Move the page down", all("Alt+Shift+Down"), Does::Tree(TreeKey::ReorderDown)),
    row(Place::Source, "Save the text", all("Mod+S"), Does::Save),
    row(Place::Source, "Go to the buttons", all("Escape"), Does::Native),
    row(Place::Lists, "Entry above or below", all("Up, Down"), Does::Native),
    row(Place::Lists, "Take the entry", all("Enter"), Does::Native),
    row(Place::Lists, "Close", all("Escape"), Does::Native),
];

/// Commands whose shortcut the window cannot follow yet, and what it says instead (rule 15).
const NOT_YET: [(&str, &str); 2] = [
    ("page.move", "Choosing where a page goes from the keyboard is not available yet. Drag it in the list of pages."),
    ("block.turnInto", "The menu to turn a block into another kind is not available yet."),
];

/// What the window says for the shortcut of `id`, when it cannot follow it yet.
pub(crate) fn not_yet(id: &str) -> Option<&'static str> {
    NOT_YET.iter().find(|(command, _)| *command == id).map(|(_, why)| *why)
}

/// The shortcuts of `text`, listed as `Mod+Shift+Up, Mod+Shift+Down`.
fn chords(text: &str) -> impl Iterator<Item = Chord> + '_ {
    text.split(", ").filter_map(|t| Chord::parse(t).ok())
}

/// One shortcut, or one for each way, as the sheet lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    pub place: Place,
    pub label: &'static str,
    /// The command whose shortcut this is, for one of the registry.
    pub command: Option<&'static str>,
    pub chords: Vec<Chord>,
}

impl Shortcut {
    /// Whether the window only says that it is not there yet.
    pub fn is_not_yet(&self) -> bool {
        self.command.is_some_and(|id| not_yet(id).is_some())
    }
}

/// Where a command's shortcut works.
fn place_of(id: &str) -> Place {
    let text = id.starts_with("text.") || id.starts_with("block.") || id == UI_BLOCK_MENU || id == UI_LINK_MENU;
    if text { Place::Text } else { Place::Everywhere }
}

/// The whole keymap on `platform`, grouped by place. A row that says better than the command's
/// name what its key does there takes its place.
pub fn shortcuts(registry: &Registry, platform: Platform) -> Vec<Shortcut> {
    let rows: Vec<Shortcut> =
        ROWS.iter().map(|r| Shortcut { place: r.place, label: r.label, command: None, chords: chords(r.keys.on(platform)).collect() }).collect();
    let commands: Vec<Shortcut> = registry
        .list()
        .into_iter()
        .filter_map(|c| Some(Shortcut { place: place_of(c.id), label: c.label, command: Some(c.id), chords: chords(c.shortcut?).collect() }))
        .filter(|c| !rows.iter().any(|r| r.place == c.place && r.chords == c.chords))
        .collect();
    let mut out = Vec::new();
    for place in Place::ALL {
        out.extend(commands.iter().chain(&rows).filter(|s| s.place == place).cloned());
    }
    out
}

/// The shortcuts the window itself runs: a command and its `mode`.
pub(crate) fn window(registry: &Registry, platform: Platform) -> Vec<(Chord, &'static str, Option<&'static str>)> {
    let own = registry.list().into_iter().flat_map(|c| {
        let mode = (c.id == UI_PALETTE).then_some("commands");
        c.shortcut.into_iter().flat_map(chords).map(move |chord| (chord, c.id, mode))
    });
    let more = ROWS.iter().filter_map(|r| if let Does::Run(id, mode) = r.does { Some((r.keys, id, mode)) } else { None });
    own.chain(more.flat_map(|(keys, id, mode)| chords(keys.on(platform)).map(move |chord| (chord, id, mode)))).collect()
}

/// Whether this key press is `chord`: the same modifiers, no more and no fewer.
pub(crate) fn pressed(chord: &Chord, key: Key, mods: Modifiers, platform: Platform) -> bool {
    craft_keymap::egui::matches(chord, key, &mods, platform)
}

/// What a key press does in `place`, when a row other than a plain key says so.
pub(crate) fn action(place: Place, key: Key, physical: Option<Key>, mods: Modifiers, platform: Platform) -> Option<Does> {
    let is = |r: &&Row| {
        let key = if matches!(r.does, Does::Heading(_)) { physical.unwrap_or(key) } else { key };
        r.place == place && !matches!(r.does, Does::Native | Does::Run(..)) && chords(r.keys.on(platform)).any(|c| pressed(&c, key, mods, platform))
    };
    ROWS.iter().find(is).map(|r| r.does)
}

/// Takes out of the frame's events the first key press that does something in `place`.
pub(crate) fn take(ui: &Ui, place: Place) -> Option<Does> {
    let platform = craft_keymap::egui::platform(ui.ctx());
    ui.input_mut(|i| {
        let found = i.events.iter().enumerate().find_map(|(n, e)| match e {
            Event::Key { key, physical_key, pressed: true, modifiers, .. } => {
                action(place, *key, *physical_key, *modifiers, platform).map(|does| (n, does))
            }
            _ => None,
        });
        found.map(|(n, does)| {
            i.events.remove(n);
            does
        })
    })
}

/// The mode of the palette a key press of the frame asks for; the press is taken.
pub(crate) fn take_mode(ui: &Ui, registry: &Registry) -> Option<&'static str> {
    let platform = craft_keymap::egui::platform(ui.ctx());
    let modes: Vec<(Chord, &'static str)> =
        window(registry, platform).into_iter().filter(|(_, id, _)| *id == UI_PALETTE).filter_map(|(c, _, mode)| Some((c, mode?))).collect();
    let mut asked = None;
    ui.input_mut(|i| {
        i.events.retain(|e| {
            let Event::Key { key, pressed: true, modifiers, .. } = e else { return true };
            let found = modes.iter().find(|(c, _)| pressed(c, *key, *modifiers, platform)).map(|(_, mode)| *mode);
            asked = asked.or(found);
            found.is_none()
        });
    });
    asked
}

/// The way a press moves the block it is in: the shortcut of `block.move`, which has one for each.
pub(crate) fn block_way(registry: &Registry, key: Key, mods: Modifiers, platform: Platform) -> Option<i64> {
    let keys = registry.get("block.move")?.shortcut?;
    let at = chords(keys).position(|c| pressed(&c, key, mods, platform))?;
    Some(if at == 0 { -1 } else { 1 })
}

/// Shortcuts as `platform` writes them, and as a screen reader says them.
pub(crate) fn written(chords: &[Chord], platform: Platform) -> (String, String) {
    let join = |f: &dyn Fn(&Chord) -> String| chords.iter().map(f).collect::<Vec<_>>().join(", ");
    (join(&|c| c.display(platform)), join(&|c| c.spoken(platform)))
}

/// A registry shortcut as a screen reader says it.
pub(crate) fn spoken_text(text: &str, platform: Platform) -> String {
    written(&chords(text).collect::<Vec<_>>(), platform).1
}

/// A registry shortcut as `platform` writes it.
pub(crate) fn written_text(text: &str, platform: Platform) -> String {
    written(&chords(text).collect::<Vec<_>>(), platform).0
}
