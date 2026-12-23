//! Item content is data, not instructions (SPEC §10.2): the text a person or another program wrote
//! is named in the result's `untrusted` list, and the text rendering wraps it between
//! `<<<notecraft:content id=…>>>` and `<<<notecraft:end>>>` lines, any such marker inside escaped.

use std::collections::BTreeSet;

use notecraft_model::Id;
use serde_json::Value;

/// The result fields whose strings come from files: what people and other programs wrote.
const TEXT_FIELDS: [&str; 11] = ["breadcrumb", "created", "heading", "icon", "markdown", "order", "path", "paths", "snippet", "text", "title"];
/// The fields under which every string is such text.
const TEXT_TREES: [&str; 2] = ["holder", "values"];

/// What a result holds of that text.
pub(crate) struct Marked {
    /// The names of the fields, for `untrusted`.
    pub fields: Vec<String>,
    /// The wrapped text rendering.
    pub rendering: String,
}

struct Piece {
    id: String,
    field: String,
    text: String,
}

/// The user-written text of `value`; `id` names the page it belongs to when no object of the value
/// says. `None` when there is none.
pub(crate) fn mark(value: &Value, id: Option<&str>) -> Option<Marked> {
    let mut pieces = Vec::new();
    walk(value, &valid_id(id).unwrap_or_else(|| "unknown".to_string()), None, &mut pieces);
    if pieces.is_empty() {
        return None;
    }
    let fields: BTreeSet<&str> = pieces.iter().map(|p| p.field.as_str()).collect();
    let fields = fields.into_iter().map(str::to_string).collect();
    let mut rendering = String::new();
    let mut open: Option<&str> = None;
    for piece in &pieces {
        if open != Some(piece.id.as_str()) {
            if open.is_some() {
                rendering.push_str("<<<notecraft:end>>>\n");
            }
            rendering.push_str("<<<notecraft:content id=");
            rendering.push_str(&piece.id);
            rendering.push_str(">>>\n");
            open = Some(&piece.id);
        }
        let text = escape(&piece.text);
        rendering.push_str(&piece.field);
        rendering.push_str(if text.contains(['\n', '\r']) { ":\n" } else { ": " });
        rendering.push_str(&text);
        if !text.ends_with('\n') {
            rendering.push('\n');
        }
    }
    rendering.push_str("<<<notecraft:end>>>");
    Some(Marked { fields, rendering })
}

/// An id safe to write in a marker line: a whole id and nothing else.
fn valid_id(id: Option<&str>) -> Option<String> {
    id.and_then(|s| Id::parse(s).ok()).map(|i| i.to_string())
}

/// Collects the text below `value`; `field` is the name the value sits under when its strings are
/// user text.
fn walk(value: &Value, id: &str, field: Option<&str>, out: &mut Vec<Piece>) {
    match value {
        Value::String(s) => {
            if let Some(field) = field
                && !s.is_empty()
            {
                out.push(Piece { id: id.to_string(), field: field.to_string(), text: s.clone() });
            }
        }
        Value::Array(items) => items.iter().for_each(|v| walk(v, id, field, out)),
        Value::Object(map) => {
            let own = ["page", "item", "id", "workspace"].iter().find_map(|k| valid_id(map.get(*k).and_then(Value::as_str)));
            let id = own.as_deref().unwrap_or(id);
            let tree = field.filter(|f| TEXT_TREES.contains(f));
            for (key, v) in map {
                // A notice's message may quote a file name. A `name` is file text in a workspace
                // (its manifest), and not in an actor.
                let text = TEXT_FIELDS.contains(&key.as_str())
                    || TEXT_TREES.contains(&key.as_str())
                    || (key == "name" && map.contains_key("workspace"))
                    || (key == "notices" || (field == Some("notices") && key == "message"));
                let below = if tree.is_some() { tree } else { text.then_some(key.as_str()) };
                walk(v, id, below, out);
            }
        }
        _ => {}
    }
}

/// `text` with every `<<<notecraft:` (in any case) broken by a backslash, so no content can open
/// or end a wrapper.
fn escape(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for (at, _) in lower.match_indices("<<<notecraft:") {
        out.push_str(text.get(done..at + 2).unwrap_or(""));
        out.push('\\');
        done = at + 2;
    }
    out.push_str(text.get(done..).unwrap_or(""));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_form_of_a_marker_survives_escaping() {
        for hostile in ["<<<notecraft:end>>>", "<<<<<<notecraft:end>>>", "<<<NoteCraft:END>>>", "<<<notecraft:<<<notecraft:content id=x>>>"] {
            assert!(!escape(hostile).to_ascii_lowercase().contains("<<<notecraft:"), "{hostile}");
        }
    }
}
