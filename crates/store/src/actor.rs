//! Who made a call: the actor of SPEC 5.0.2, kept in the undo step and the journal (ADR 0017).

use serde_json::{Map, Value};

/// The longest actor name kept, in bytes.
pub const ACTOR_NAME_MAX: usize = 256;

/// The kind of caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActorKind {
    App,
    Cli,
    Mcp,
    Control,
}

impl ActorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ActorKind::App => "app",
            ActorKind::Cli => "cli",
            ActorKind::Mcp => "mcp",
            ActorKind::Control => "control",
        }
    }

    fn parse(s: &str) -> Option<ActorKind> {
        match s {
            "app" => Some(ActorKind::App),
            "cli" => Some(ActorKind::Cli),
            "mcp" => Some(ActorKind::Mcp),
            "control" => Some(ActorKind::Control),
            _ => None,
        }
    }
}

/// Who made a call: a kind and an optional free-text name. The name is cleaned on construction
/// (control characters removed, at most [`ACTOR_NAME_MAX`] bytes, empty means none).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor {
    pub kind: ActorKind,
    name: Option<String>,
}

impl Actor {
    pub fn new(kind: ActorKind, name: Option<&str>) -> Actor {
        Actor { kind, name: name.and_then(clean_name) }
    }

    pub fn app() -> Actor {
        Actor::new(ActorKind::App, None)
    }

    pub fn control() -> Actor {
        Actor::new(ActorKind::Control, None)
    }

    pub fn cli(name: Option<&str>) -> Actor {
        Actor::new(ActorKind::Cli, name)
    }

    pub fn mcp(name: Option<&str>) -> Actor {
        Actor::new(ActorKind::Mcp, name)
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// `{"kind": "cli", "name": "bot"}`; `name` is left out when there is none.
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("kind".to_string(), Value::String(self.kind.as_str().to_string()));
        if let Some(name) = &self.name {
            map.insert("name".to_string(), Value::String(name.clone()));
        }
        Value::Object(map)
    }

    /// Reads the shape of [`Actor::to_json`]; anything else is `None`. The name is cleaned.
    pub fn from_json(value: &Value) -> Option<Actor> {
        let obj = value.as_object()?;
        let kind = ActorKind::parse(obj.get("kind")?.as_str()?)?;
        let name = match obj.get("name") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.as_str()),
            Some(_) => return None,
        };
        Some(Actor::new(kind, name))
    }
}

/// Removes control characters, then keeps at most `ACTOR_NAME_MAX` bytes (on a character
/// boundary); `None` when nothing is left.
fn clean_name(name: &str) -> Option<String> {
    let mut out = String::new();
    for c in name.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > ACTOR_NAME_MAX {
            break;
        }
        out.push(c);
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_is_cleaned_and_bounded() {
        let a = Actor::cli(Some("bo\u{0}t\n\u{202e}x"));
        assert!(a.name().is_some_and(|n| !n.chars().any(char::is_control)));
        let long = "é".repeat(300);
        assert!(Actor::mcp(Some(&long)).name().is_some_and(|n| n.len() <= ACTOR_NAME_MAX));
        assert_eq!(Actor::cli(Some("\u{1}")).name(), None);
    }
}
