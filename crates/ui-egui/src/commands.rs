//! The `ui.*` commands (ADR 0009 #9, ADR 0013): registered in the window's registry so the
//! window, shortcuts and the control channel dispatch by id. Run through a headless `Session` they
//! are disabled (`reason: headless`); the window runs them itself (`NotecraftApp::run_command`).

use notecraft_engine::{CmdError, CmdResult, CommandSpec, Ctx, ErrorCode, Field, Handler, Kind, ParamsSchema, Registry, Session};
use serde_json::{Map, Value};

/// Opens a workspace from the window's empty state.
pub const UI_OPEN_WORKSPACE: &str = "ui.openWorkspace";
/// Creates a workspace from the window's empty state.
pub const UI_CREATE_WORKSPACE: &str = "ui.createWorkspace";
/// Captures the window's UI off-screen as a PNG below the write root.
pub const UI_SCREENSHOT: &str = "ui.screenshot";

/// Shows a page in the editor area.
pub const UI_OPEN_PAGE: &str = "ui.openPage";
/// Shows, hides or (without `show`) toggles the sidebar.
pub const UI_SIDEBAR: &str = "ui.sidebar";
/// Opens the palette (`mode`: `pages`, the default, or `commands`) and moves focus into it.
pub const UI_PALETTE: &str = "ui.palette";
/// Shows the whole file of a page as text, or goes back to its blocks.
pub const UI_SOURCE_MODE: &str = "ui.sourceMode";
/// Opens the menu of the link at the caret.
pub const UI_LINK_MENU: &str = "ui.linkMenu";
/// Opens or closes a toggle (a view state, never written).
pub const UI_TOGGLE_BLOCK: &str = "ui.toggleBlock";
/// Opens the menu of the block at the caret: its format, a callout's kind, the language of code.
pub const UI_BLOCK_MENU: &str = "ui.blockMenu";
/// Opens the slash insertion menu at the caret.
pub const UI_SLASH_MENU: &str = "ui.slashMenu";
/// Asks for an image or a file to add after the block at the caret.
pub const UI_ADD_FILE: &str = "ui.addFile";
/// Clicks an element of the window (the control channel's `ui.click`).
pub const UI_CLICK: &str = "ui.click";
/// Presses a key in the window (the control channel's `ui.key`).
pub const UI_KEY: &str = "ui.key";
/// Types text in the window (the control channel's `ui.text`).
pub const UI_TEXT: &str = "ui.text";
/// The engine's command, to which the window adds what it shows.
pub(crate) const WORKSPACE_INSPECT: &str = "workspace.inspect";
/// Sets the theme.
pub const UI_SET_THEME: &str = "ui.setTheme";
/// Shows every keyboard shortcut.
pub const UI_SHORTCUTS: &str = "ui.shortcuts";
/// Makes the sample workspace in a folder the person picks, and opens it.
pub const UI_OPEN_SAMPLE: &str = "ui.openSample";
/// Shows the trash.
pub const UI_TRASH: &str = "ui.trash";
/// Shows the conflicted files.
pub const UI_CONFLICTS: &str = "ui.conflicts";
/// Moves focus to the next region (tree, page, status line).
pub const UI_FOCUS_NEXT: &str = "ui.focusNext";
/// Moves focus to the previous region.
pub const UI_FOCUS_PREVIOUS: &str = "ui.focusPrevious";

static OPEN_PAGE_FIELDS: [Field; 1] = [Field { name: "page", kind: Kind::Id, required: true, description: "the page (id or short id)" }];
static SIDEBAR_FIELDS: [Field; 1] =
    [Field { name: "show", kind: Kind::Bool, required: false, description: "true shows, false hides; absent toggles" }];

static PALETTE_FIELDS: [Field; 1] = [Field {
    name: "mode",
    kind: Kind::Enum(&["pages", "commands"]),
    required: false,
    description: "pages (default): open a page by title; commands: run a command",
}];

const ELEMENT_ID: Field =
    Field { name: "id", kind: Kind::String { max_len: 32 }, required: false, description: "the element's `id`, as ui.inspect gives it" };
const ELEMENT_LABEL: Field =
    Field { name: "label", kind: Kind::String { max_len: 10_000 }, required: false, description: "or its whole label, when only one element has it" };
const ELEMENT_ROLE: Field =
    Field { name: "role", kind: Kind::String { max_len: 64 }, required: false, description: "with `label`, or alone: its role" };
static ELEMENT_FIELDS: [Field; 3] = [ELEMENT_ID, ELEMENT_LABEL, ELEMENT_ROLE];
static KEY_FIELDS: [Field; 4] = [
    Field {
        name: "key",
        kind: Kind::String { max_len: 64 },
        required: true,
        description: "a key, with what is held: Enter, Down, Mod+Shift+P (Mod is Ctrl, or Cmd on macOS)",
    },
    ELEMENT_ID,
    ELEMENT_LABEL,
    ELEMENT_ROLE,
];
static TEXT_FIELDS: [Field; 4] = [
    Field {
        name: "text",
        kind: Kind::String { max_len: crate::drive::TEXT_MAX },
        required: true,
        description: "the text to type where the focus is, or in the element named, without line breaks",
    },
    ELEMENT_ID,
    ELEMENT_LABEL,
    ELEMENT_ROLE,
];

static THEME_FIELDS: [Field; 1] = [Field {
    name: "theme",
    kind: Kind::Enum(&["light", "dark", "highContrast", "system"]),
    required: true,
    description: "system: light or dark as the system is; highContrast: stronger contrast, light or dark as the system is",
}];

static SOURCE_MODE_FIELDS: [Field; 3] = [
    Field { name: "page", kind: Kind::Id, required: false, description: "the page; default the open page" },
    Field { name: "on", kind: Kind::Bool, required: false, description: "true shows the source, false the blocks (saving); absent toggles" },
    Field { name: "discard", kind: Kind::Bool, required: false, description: "true shows the blocks without saving the text" },
];

static TOGGLE_FIELDS: [Field; 2] = [
    Field { name: "block", kind: Kind::Id, required: false, description: "the toggle; default the one with the caret" },
    Field { name: "open", kind: Kind::Bool, required: false, description: "true opens, false closes; absent switches" },
];

static ADD_FILE_FIELDS: [Field; 1] =
    [Field { name: "kind", kind: Kind::Enum(&["image", "file"]), required: false, description: "which files the dialog offers first; default file" }];

static TRASH_FIELDS: [Field; 1] =
    [Field { name: "show", kind: Kind::Bool, required: false, description: "false closes the trash view; default true" }];

static CONFLICTS_FIELDS: [Field; 1] =
    [Field { name: "show", kind: Kind::Bool, required: false, description: "false closes the conflicts panel; default true" }];

static SCREENSHOT_FIELDS: [Field; 4] = [
    Field {
        name: "path",
        kind: Kind::String { max_len: 4096 },
        required: false,
        description: "PNG file, relative to the write root; absent: the PNG is returned as base64 in the result",
    },
    Field { name: "width", kind: Kind::Integer { min: 1, max: 8192 }, required: false, description: "pixels, default 1280" },
    Field { name: "height", kind: Kind::Integer { min: 1, max: 8192 }, required: false, description: "pixels, default 720" },
    Field { name: "pixelsPerPoint", kind: Kind::Number { min: 0.25, max: 8.0 }, required: false, description: "scale, default 1" },
];

/// Reads the window's accessibility tree (the control channel's `ui.inspect`).
pub const UI_INSPECT: &str = "ui.inspect";

static INSPECT_FIELDS: [Field; 2] = [
    Field { name: "width", kind: Kind::Integer { min: 1, max: 8192 }, required: false, description: "pixels, default 1280" },
    Field { name: "height", kind: Kind::Integer { min: 1, max: 8192 }, required: false, description: "pixels, default 720" },
];

fn headless(_: &Session) -> Option<&'static str> {
    Some("headless")
}

fn only_in_the_window(_: &mut Ctx<'_>, _: &Map<String, Value>) -> CmdResult {
    Err(CmdError::new(ErrorCode::Disabled, "this command runs only in the app window").with_detail("reason", "headless"))
}

fn specs() -> [CommandSpec; 23] {
    let spec = |id, label, params| CommandSpec {
        id,
        label,
        location: "Window",
        shortcut: None,
        params,
        mutates: false,
        enabled: headless,
        run: Handler::Apply(only_in_the_window),
    };
    [
        spec(UI_OPEN_WORKSPACE, "Open a workspace", ParamsSchema::NONE),
        spec(UI_CREATE_WORKSPACE, "Create a workspace", ParamsSchema::NONE),
        spec(UI_OPEN_SAMPLE, "Try the sample workspace", ParamsSchema::NONE),
        spec(UI_SCREENSHOT, "Capture the window as a PNG", ParamsSchema(&SCREENSHOT_FIELDS)),
        spec(UI_INSPECT, "Read the window's accessibility tree", ParamsSchema(&INSPECT_FIELDS)),
        spec(UI_OPEN_PAGE, "Open page", ParamsSchema(&OPEN_PAGE_FIELDS)),
        spec(UI_SIDEBAR, "Show or hide the sidebar", ParamsSchema(&SIDEBAR_FIELDS)),
        CommandSpec { shortcut: Some("Mod+Shift+P"), ..spec(UI_PALETTE, "Command palette", ParamsSchema(&PALETTE_FIELDS)) },
        spec(UI_SOURCE_MODE, "Source mode", ParamsSchema(&SOURCE_MODE_FIELDS)),
        CommandSpec { shortcut: Some("Alt+Enter"), ..spec(UI_LINK_MENU, "Link options", ParamsSchema::NONE) },
        spec(UI_TOGGLE_BLOCK, "Open or close a toggle", ParamsSchema(&TOGGLE_FIELDS)),
        CommandSpec { shortcut: Some("Mod+Shift+Enter"), ..spec(UI_BLOCK_MENU, "Block options", ParamsSchema::NONE) },
        spec(UI_SLASH_MENU, "Insert a block", ParamsSchema::NONE),
        spec(UI_ADD_FILE, "Add an image or a file…", ParamsSchema(&ADD_FILE_FIELDS)),
        spec(UI_CLICK, "Click an element", ParamsSchema(&ELEMENT_FIELDS)),
        spec(UI_KEY, "Press a key", ParamsSchema(&KEY_FIELDS)),
        spec(UI_TEXT, "Type text", ParamsSchema(&TEXT_FIELDS)),
        spec(UI_SET_THEME, "Set the theme", ParamsSchema(&THEME_FIELDS)),
        CommandSpec { shortcut: Some("F1"), ..spec(UI_SHORTCUTS, "Keyboard shortcuts", ParamsSchema::NONE) },
        spec(UI_TRASH, "Open trash", ParamsSchema(&TRASH_FIELDS)),
        spec(UI_CONFLICTS, "Show conflicts", ParamsSchema(&CONFLICTS_FIELDS)),
        CommandSpec { shortcut: Some("F6"), ..spec(UI_FOCUS_NEXT, "Focus next region", ParamsSchema::NONE) },
        CommandSpec { shortcut: Some("Shift+F6"), ..spec(UI_FOCUS_PREVIOUS, "Focus previous region", ParamsSchema::NONE) },
    ]
}

/// Adds the `ui.*` commands to `registry`; an id already taken is an error (nothing is half-added
/// silently: the first refusal is returned).
pub fn register_commands(registry: &mut Registry) -> Result<(), CmdError> {
    for spec in specs() {
        registry.register(spec)?;
    }
    Ok(())
}
