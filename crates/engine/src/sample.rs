//! `workspace.openSample` (US-L1-28, D-35): a small workspace to learn with, the notes of a short
//! film. All of it is our own work.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::error::{CmdError, CmdResult, ErrorCode};
use crate::session::Session;
use crate::{Actor, linkpath};

const NAME: &str = "Marée basse";

struct Page {
    title: &'static str,
    icon: &'static str,
    /// The place in [`PAGES`] of the page it is under.
    parent: Option<usize>,
    /// `{n}` stands for the path of page `n`, which comes before.
    markdown: &'static str,
}

const PAGES: [Page; 5] = [
    Page {
        title: "Script",
        icon: "🎬",
        parent: None,
        markdown: "**Marée basse** is a short film: eight minutes, two actors, one beach.\n\n## Scene 1 — The beach, dawn\n\nThe tide is out. LÉNA walks along the waterline with a metal detector. It beeps.\n\n> LÉNA\n>\n> Not a coin. Not this time.\n\n## Scene 2 — The harbour\n\nMALO mends a net. He looks up and *does not* smile.\n\n> [!NOTE]\n> Ask the harbour office about the crane: it must not move while we shoot.\n",
    },
    Page {
        title: "Locations",
        icon: "🗺️",
        parent: None,
        markdown: "| Place | Scene | Permit |\n| --- | --- | --- |\n| Beach, north end | 1 | not needed |\n| Harbour | 2 | asked on Monday |\n| Léna's kitchen | 3 | — |\n\n<details>\n<summary>How to get to the beach</summary>\n\nLeave the car at the lighthouse. The path is ten minutes on foot, so pack light.\n\n</details>\n",
    },
    Page {
        title: "Shooting plan",
        icon: "📅",
        parent: None,
        markdown: "## Saturday\n\n1. Meet at the lighthouse at 5:30\n2. Scene 1, before the tide turns\n3. Breakfast\n\n## Sunday\n\n1. Scene 2 at the harbour, see [Locations]({1})\n2. Scene 3 in the kitchen\n\n---\n\nLow tide is at 6:12 on Saturday and at 6:58 on Sunday.\n",
    },
    Page {
        title: "To bring",
        icon: "🎒",
        parent: Some(2),
        markdown: "- [x] Camera and two lenses\n- [ ] Batteries, *charged*\n- [ ] Boots\n  - [ ] Léna: size 38\n  - [ ] Malo: size 43\n- [ ] Coffee\n",
    },
    Page {
        title: "Start here",
        icon: "👋",
        parent: None,
        markdown: "This workspace holds the notes of a small film, *Marée basse*. Everything in it is yours to change: it is a folder of Markdown files on your computer, and nothing else.\n\n## Try it\n\n- [ ] Type `/` on an empty line to see every kind of block\n- [ ] Tick this line with a click\n- [ ] Drag a block by the dots on its left, or move it with the keys\n- [ ] Type `@` and the first letters of a page to link to it\n- [ ] Undo all of it\n- [ ] Press F1 to see every key\n\n## The film\n\nThe story is in [Script]({0}), the places are in [Locations]({1}), and the two days are in [Shooting plan]({2}).\n\n> [!TIP]\n> When you are ready for your own, open the command palette (Ctrl+Shift+P, or Command+Shift+P on a Mac) and choose **Create a workspace**. This one stays where it is.\n",
    },
];

/// Whether the folder holds nothing a person put there.
fn is_empty(dir: &Path) -> Result<bool, CmdError> {
    let read = std::fs::read_dir(dir).map_err(|e| {
        let code = if e.kind() == std::io::ErrorKind::NotFound { ErrorCode::NotFound } else { ErrorCode::Io };
        CmdError::new(code, format!("the folder cannot be read: {e}")).with_detail("field", "path")
    })?;
    // What the systems leave in a folder that was looked at.
    let of_the_system = |name: &str| matches!(name, ".DS_Store" | "Thumbs.db" | "desktop.ini" | ".localized");
    Ok(read.flatten().all(|e| e.file_name().to_str().is_some_and(of_the_system)))
}

/// Creates the sample in the folder `path`, already checked by `create`, which makes the workspace.
pub(crate) fn open(session: &mut Session, params: &Map<String, Value>, create: fn(&mut Session, &Map<String, Value>) -> CmdResult) -> CmdResult {
    let mut given = params.clone();
    given.insert("name".to_string(), json!(NAME));
    let dir = params.get("path").and_then(Value::as_str).unwrap_or("");
    // The roots are judged first: a folder outside them says nothing about itself.
    crate::workspace::may_create(session, params)?;
    if !dir.is_empty() && !is_empty(Path::new(dir))? {
        return Err(CmdError::invalid(Some("path"), "path: the sample needs an empty folder").with_detail("reason", "notEmpty"));
    }
    let made = create(session, &given)?;
    let actor = Actor::app();
    let mut ids: Vec<String> = Vec::new();
    let mut paths: Vec<String> = Vec::new();
    for page in &PAGES {
        let folder = page.parent.and_then(|p| paths.get(p)).and_then(|p| p.strip_suffix(".md")).unwrap_or("pages");
        let mut markdown = page.markdown.to_string();
        for (n, path) in paths.iter().enumerate() {
            markdown = markdown.replace(&format!("{{{n}}}"), &linkpath::write(&linkpath::relative(folder, path), true));
        }
        let mut params = json!({ "title": page.title, "icon": page.icon, "markdown": markdown });
        if let (Some(id), Some(o)) = (page.parent.and_then(|p| ids.get(p)), params.as_object_mut()) {
            o.insert("parent".to_string(), json!(id));
        }
        let r = session.run("page.create", &params, &actor)?;
        let text = |key: &str| r.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        ids.push(text("page"));
        paths.push(text("path"));
    }
    // The page to read first comes first.
    if let Some((first, start)) = ids.first().zip(ids.last()) {
        session.run("page.move", &json!({ "page": start, "before": first }), &actor)?;
    }
    // It is there as it was opened: there is nothing to undo.
    session.forget_steps();
    Ok(made)
}
