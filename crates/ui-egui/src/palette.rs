//! The command palette's model: which registered commands it lists, which it can run and how.
//! A command runs from the palette when it needs no parameters, or only ones the palette can
//! supply: the selected page for a `page` id, a typed value for a string. Any other command is
//! listed disabled with the reason (rule 15), never run half-filled.

use notecraft_engine::{CommandSpec, Kind, Registry, Session, fold};
use serde_json::{Map, Value, json};

use crate::app::{Focus, tr};
use crate::commands::{UI_CLICK, UI_INSPECT, UI_KEY, UI_SCREENSHOT, UI_SET_THEME, UI_TEXT, WORKSPACE_INSPECT};
use crate::theme::ThemeChoice;

/// Commands the palette will not run, with the reason it shows.
const REFUSED: [(&str, &str); 6] = [
    ("text.setLink", "use Mod+K in the text"),
    ("page.setMarkdown", "needs the whole text of the page: use Source mode"),
    ("search.query", "use Mod+P"),
    ("page.move", "needs a page picker for the destination"),
    ("page.delete", "needs the trash view: use Open trash"),
    ("page.restore", "needs the trash view: use Open trash"),
];

/// Window commands meant for automation, not for a person at the palette.
const HIDDEN: [&str; 6] = [UI_INSPECT, UI_SCREENSHOT, UI_CLICK, UI_KEY, UI_TEXT, WORKSPACE_INSPECT];

pub enum Invocation {
    /// Runs now with these parameters.
    Ready(Value),
    /// Runs after the palette asks for these string fields, in order.
    Ask {
        fixed: Map<String, Value>,
        fields: Vec<&'static str>,
    },
    Disabled(String),
}

pub struct Entry {
    pub id: &'static str,
    pub label: &'static str,
    pub location: &'static str,
    pub shortcut: Option<&'static str>,
    pub invocation: Invocation,
}

impl Entry {
    pub fn enabled(&self) -> bool {
        !matches!(self.invocation, Invocation::Disabled(_))
    }

    /// The text of the entry: the label, then the shortcut or the reason it is disabled.
    pub fn text(&self, platform: craft_keymap::Platform) -> String {
        match &self.invocation {
            Invocation::Disabled(why) => format!("{} \u{2014} {}", tr(self.label), tr(why)),
            _ => match self.shortcut {
                Some(s) => format!("{}  ({})", tr(self.label), crate::keymap::written_text(s, platform)),
                None => tr(self.label).to_owned(),
            },
        }
    }

    fn matches(&self, query: &str) -> bool {
        let hay = format!("{} {} {}", self.label, self.location, self.id).to_lowercase();
        query.to_lowercase().split_whitespace().all(|w| hay.contains(w))
    }
}

pub struct Prompt {
    pub command: &'static str,
    pub label: &'static str,
    pub params: Map<String, Value>,
    pub pending: Vec<&'static str>,
}

/// What the palette lists: pages to open, or commands to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Pages,
    Commands,
}

pub struct Palette {
    pub mode: Mode,
    pub query: String,
    pub selected: usize,
    /// The arrows chose the entry marked: it is read, and not the field.
    pub arrows: bool,
    pub prompt: Option<Prompt>,
    pub return_focus: Option<Focus>,
    /// The pages listed for a query (id and title), so a frame without typing searches nothing.
    pub found: Option<(String, Vec<(String, String)>)>,
}

impl Palette {
    pub fn new(return_focus: Option<Focus>, mode: Mode) -> Palette {
        Palette { mode, query: String::new(), selected: 0, arrows: false, prompt: None, return_focus, found: None }
    }
}

/// How `spec` would run now. `window_runs` says whether the window itself runs a `ui.*` command.
pub fn invocation(spec: &CommandSpec, session: &Session, page: Option<&str>, window_runs: bool) -> Invocation {
    let is_ui = spec.id.starts_with("ui.");
    if is_ui && !window_runs {
        return Invocation::Disabled(tr("not available yet").to_owned());
    }
    if !is_ui && let Some(reason) = (spec.enabled)(session) {
        return Invocation::Disabled(if reason == "no_workspace" {
            tr("open a workspace first").to_owned()
        } else {
            format!("{} ({reason})", tr("not available now"))
        });
    }
    if let Some((_, why)) = REFUSED.iter().find(|(id, _)| *id == spec.id) {
        return Invocation::Disabled((*why).to_owned());
    }
    let mut fixed = Map::new();
    let mut fields = Vec::new();
    for f in spec.params.0.iter().filter(|f| f.required) {
        match f.kind {
            Kind::Id if f.name == "page" => match page {
                Some(p) => {
                    fixed.insert("page".to_owned(), Value::String(p.to_owned()));
                }
                None => return Invocation::Disabled(tr("needs a selected page").to_owned()),
            },
            Kind::String { .. } | Kind::StringOrNull { .. } | Kind::Text { .. } => fields.push(f.name),
            _ => return Invocation::Disabled(format!("{} {}", tr("needs a value for"), f.name)),
        }
    }
    if fields.is_empty() { Invocation::Ready(Value::Object(fixed)) } else { Invocation::Ask { fixed, fields } }
}

/// Whether the field takes `null`, which an empty answer at the prompt means.
pub fn nullable(registry: &Registry, command: &str, field: &str) -> bool {
    registry.get(command).is_some_and(|s| s.params.0.iter().any(|f| f.name == field && matches!(f.kind, Kind::StringOrNull { .. })))
}

/// The entries matching `query`, in registry order.
pub fn entries(registry: &Registry, session: &Session, page: Option<&str>, window_runs: &dyn Fn(&str) -> bool, query: &str) -> Vec<Entry> {
    registry
        .list()
        .into_iter()
        .filter(|c| !HIDDEN.contains(&c.id))
        .flat_map(|c| {
            // One entry for each theme: there is nothing to type.
            if c.id == UI_SET_THEME {
                let theme = |t: ThemeChoice| Entry {
                    id: c.id,
                    label: t.label(),
                    location: c.location,
                    shortcut: None,
                    invocation: Invocation::Ready(json!({ "theme": t.name() })),
                };
                return ThemeChoice::ALL.into_iter().map(theme).collect();
            }
            let spec = registry.get(c.id).map(|spec| Entry {
                id: c.id,
                label: c.label,
                location: c.location,
                shortcut: c.shortcut,
                invocation: invocation(spec, session, page, window_runs(c.id)),
            });
            spec.into_iter().collect::<Vec<_>>()
        })
        .filter(|e| e.matches(query))
        .collect()
}

/// Whether the letters of `query` appear in `title` in order, ignoring case and accents.
pub fn subsequence(query: &str, title: &str) -> bool {
    let hay = fold(title);
    let mut hay = hay.chars();
    fold(query).chars().filter(|c| !c.is_whitespace()).all(|q| hay.any(|h| h == q))
}

#[cfg(test)]
mod tests {
    use super::subsequence;

    #[test]
    fn subsequence_matches_in_order_and_ignores_case() {
        assert!(subsequence("qrdm", "Quarterly Roadmap"));
        assert!(subsequence("", "Anything"));
        assert!(!subsequence("mq", "Quarterly Roadmap"));
        assert!(!subsequence("zz", "Alpha"));
    }
}
