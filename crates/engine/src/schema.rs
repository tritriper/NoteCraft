//! Parameter schemas: one static description that validates and renders JSON Schema.

use serde_json::{Map, Value, json};

use notecraft_model::{Id, SHORT_MIN, is_short_id_text};

use crate::error::CmdError;

/// SPEC §5.0.4 hard limits, applied even when a field declares more.
const MAX_STRING_BYTES: usize = 1 << 20;
const MAX_ARRAY_ITEMS: usize = 10_000;
/// The most any `Kind::Text` may declare: the CLI's whole-request cap (commands.md §1.0).
const MAX_TEXT_BYTES: usize = 64 << 20;

/// The pattern of an id parameter in the listed schema: a whole id (a first digit 0 to 7, then 25
/// characters of the alphabet) or a short id (8 to 25 characters of the alphabet, commands.md §1).
const ID_PATTERN: &str = "^([0-7][0-9A-HJKMNP-TV-Za-hjkmnp-tv-z]{25}|[0-9A-HJKMNP-TV-Za-hjkmnp-tv-z]{8,25})$";

/// A parameter type.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    /// A string of at most `max_len` characters (and never more than 1 MiB).
    String {
        max_len: usize,
    },
    /// A long string with a limit in UTF-8 bytes, for the parameters commands.md §1.0 lists
    /// (whole-page Markdown, 10 MiB). Never more than 64 MiB.
    Text {
        max_bytes: usize,
    },
    Integer {
        min: i64,
        max: i64,
    },
    Number {
        min: f64,
        max: f64,
    },
    Bool,
    /// An item id: 26 Crockford base32 characters, read by `Id::parse` (any case), or a short id of
    /// 8 to 25 of them, which the command resolves against the page tree (commands.md §1).
    Id,
    /// An item id or `null` (`null` means something, like the root: absent is a different thing).
    IdOrNull,
    /// A string of at most `max_len` characters, or `null` (`null` means something, like "remove").
    StringOrNull {
        max_len: usize,
    },
    Enum(&'static [&'static str]),
    Array {
        items: &'static Kind,
        max_items: usize,
    },
    Object(&'static [Field]),
}

/// One named parameter.
#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
    pub required: bool,
    pub description: &'static str,
}

/// The parameters of a command: an object with these fields and no others.
#[derive(Debug, Clone, Copy)]
pub struct ParamsSchema(pub &'static [Field]);

impl ParamsSchema {
    /// A command without parameters.
    pub const NONE: ParamsSchema = ParamsSchema(&[]);

    /// Checks `params`; the first problem found is returned as `invalid_params` with
    /// `details.field` (a dotted path; array items by index).
    pub fn validate(&self, params: &Value) -> Result<(), CmdError> {
        match params.as_object() {
            Some(o) => validate_object(self.0, o, ""),
            None => Err(CmdError::invalid(None, format!("parameters must be an object, got {}", show(params)))),
        }
    }

    /// The JSON Schema (draft 2020-12 subset) of the parameters.
    pub fn to_json_schema(&self) -> Value {
        object_schema(self.0)
    }
}

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() { name.to_string() } else { format!("{prefix}.{name}") }
}

fn show(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 40 {
        let cut: String = s.chars().take(40).collect();
        format!("{cut}…")
    } else {
        s
    }
}

fn validate_object(fields: &[Field], obj: &Map<String, Value>, prefix: &str) -> Result<(), CmdError> {
    for key in obj.keys() {
        if !fields.iter().any(|f| f.name == key) {
            let path = join(prefix, key);
            return Err(CmdError::invalid(Some(&path), format!("{path}: unknown field")));
        }
    }
    for f in fields {
        let path = join(prefix, f.name);
        match obj.get(f.name) {
            Some(v) => validate_value(&f.kind, v, &path)?,
            None if f.required => return Err(CmdError::invalid(Some(&path), format!("{path}: required"))),
            None => {}
        }
    }
    Ok(())
}

/// A value over its limit: `invalid_params` with `details.field`, `details.param` and
/// `details.limit` (commands.md §1.0).
fn over_limit(path: &str, limit: usize, message: String) -> CmdError {
    CmdError::invalid(Some(path), message).with_detail("param", path).with_detail("limit", limit as u64)
}

fn wrong(path: &str, expected: &str, v: &Value) -> CmdError {
    CmdError::invalid(Some(path), format!("{path}: expected {expected}, got {}", show(v)))
}

fn validate_value(kind: &Kind, v: &Value, path: &str) -> Result<(), CmdError> {
    match kind {
        Kind::String { max_len } => {
            let s = v.as_str().ok_or_else(|| wrong(path, "a string", v))?;
            let limit = (*max_len).min(MAX_STRING_BYTES);
            // The byte cap is the cheap first check; the declared limit counts characters.
            if s.len() > MAX_STRING_BYTES || s.chars().count() > limit {
                return Err(over_limit(path, limit, format!("{path}: longer than {limit} characters")));
            }
        }
        Kind::Text { max_bytes } => {
            let s = v.as_str().ok_or_else(|| wrong(path, "a string", v))?;
            let limit = (*max_bytes).min(MAX_TEXT_BYTES);
            if s.len() > limit {
                return Err(over_limit(path, limit, format!("{path}: longer than {limit} bytes")));
            }
        }
        Kind::Integer { min, max } => {
            let n = v.as_i64().ok_or_else(|| wrong(path, "an integer", v))?;
            if n < *min || n > *max {
                return Err(CmdError::invalid(Some(path), format!("{path}: must be between {min} and {max}")));
            }
        }
        Kind::Number { min, max } => {
            let n = v.as_f64().ok_or_else(|| wrong(path, "a number", v))?;
            if !n.is_finite() || n < *min || n > *max {
                return Err(CmdError::invalid(Some(path), format!("{path}: must be between {min} and {max}")));
            }
        }
        Kind::Bool => {
            if !v.is_boolean() {
                return Err(wrong(path, "a boolean", v));
            }
        }
        Kind::Id => {
            let s = v.as_str().ok_or_else(|| wrong(path, "an id (a string)", v))?;
            // Id::parse checks the length first and never copies the input. A short id is resolved
            // against the page tree by the command.
            if Id::parse(s).is_err() && !(s.len() < Id::LEN && is_short_id_text(s)) {
                return Err(CmdError::invalid(
                    Some(path),
                    format!("{path}: not an id (8 to 26 characters of 0-9 and A-Z without I, L, O, U; a whole id has 26)"),
                ));
            }
        }
        Kind::IdOrNull => {
            if !v.is_null() {
                validate_value(&Kind::Id, v, path)?;
            }
        }
        Kind::StringOrNull { max_len } => {
            if !v.is_null() {
                validate_value(&Kind::String { max_len: *max_len }, v, path)?;
            }
        }
        Kind::Enum(options) => {
            let s = v.as_str().ok_or_else(|| wrong(path, "a string", v))?;
            if !options.contains(&s) {
                return Err(CmdError::invalid(Some(path), format!("{path}: must be one of {}", options.join(", "))));
            }
        }
        Kind::Array { items, max_items } => {
            let a = v.as_array().ok_or_else(|| wrong(path, "an array", v))?;
            let limit = (*max_items).min(MAX_ARRAY_ITEMS);
            if a.len() > limit {
                return Err(over_limit(path, limit, format!("{path}: more than {limit} items")));
            }
            for (i, item) in a.iter().enumerate() {
                validate_value(items, item, &format!("{path}.{i}"))?;
            }
        }
        Kind::Object(fields) => {
            let o = v.as_object().ok_or_else(|| wrong(path, "an object", v))?;
            validate_object(fields, o, path)?;
        }
    }
    Ok(())
}

fn object_schema(fields: &[Field]) -> Value {
    let mut props = Map::new();
    let mut required = Vec::new();
    for f in fields {
        let mut s = kind_schema(&f.kind);
        if let Some(o) = s.as_object_mut() {
            o.insert("description".into(), json!(f.description));
        }
        props.insert(f.name.to_string(), s);
        if f.required {
            required.push(json!(f.name));
        }
    }
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}

fn kind_schema(kind: &Kind) -> Value {
    match kind {
        Kind::String { max_len } => json!({ "type": "string", "maxLength": (*max_len).min(MAX_STRING_BYTES) }),
        Kind::Integer { min, max } => json!({ "type": "integer", "minimum": min, "maximum": max }),
        Kind::Number { min, max } => json!({ "type": "number", "minimum": min, "maximum": max }),
        Kind::Text { max_bytes } => json!({ "type": "string", "maxLength": (*max_bytes).min(MAX_TEXT_BYTES) }),
        Kind::Bool => json!({ "type": "boolean" }),
        Kind::Id => json!({ "type": "string", "minLength": SHORT_MIN, "maxLength": Id::LEN, "pattern": ID_PATTERN }),
        Kind::IdOrNull => json!({ "type": ["string", "null"], "minLength": SHORT_MIN, "maxLength": Id::LEN, "pattern": ID_PATTERN }),
        Kind::StringOrNull { max_len } => json!({ "type": ["string", "null"], "maxLength": (*max_len).min(MAX_STRING_BYTES) }),
        Kind::Enum(options) => json!({ "type": "string", "enum": options }),
        Kind::Array { items, max_items } => {
            json!({ "type": "array", "items": kind_schema(items), "maxItems": (*max_items).min(MAX_ARRAY_ITEMS) })
        }
        Kind::Object(fields) => object_schema(fields),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static ITEM: [Field; 1] = [Field { name: "p", kind: Kind::String { max_len: 3 }, required: true, description: "d" }];
    static FIELDS: [Field; 5] = [
        Field { name: "list", kind: Kind::Array { items: &Kind::Object(&ITEM), max_items: 2 }, required: true, description: "l" },
        Field { name: "n", kind: Kind::Integer { min: 0, max: 5 }, required: false, description: "n" },
        Field { name: "x", kind: Kind::Number { min: 0.0, max: 1.0 }, required: false, description: "x" },
        Field { name: "e", kind: Kind::Enum(&["a", "b"]), required: false, description: "e" },
        Field { name: "huge", kind: Kind::String { max_len: usize::MAX }, required: false, description: "h" },
    ];
    const S: ParamsSchema = ParamsSchema(&FIELDS);

    fn field_of(v: Value) -> Option<String> {
        S.validate(&v).err().and_then(|e| e.details.get("field").and_then(Value::as_str).map(str::to_string))
    }

    #[test]
    fn accepts_valid() {
        assert!(S.validate(&json!({ "list": [{ "p": "abc" }], "n": 5, "x": 0.5, "e": "a" })).is_ok());
    }

    #[test]
    fn rejects_with_field_paths() {
        assert_eq!(field_of(json!({ "list": [], "zzz": 1 })).as_deref(), Some("zzz"));
        assert_eq!(field_of(json!({})).as_deref(), Some("list"));
        assert_eq!(field_of(json!({ "list": [{ "p": "abcd" }] })).as_deref(), Some("list.0.p"));
        assert_eq!(field_of(json!({ "list": [{ "p": "a" }, { "p": "a" }, { "p": "a" }] })).as_deref(), Some("list"));
        assert_eq!(field_of(json!({ "list": [], "n": 1.5 })).as_deref(), Some("n"));
        assert_eq!(field_of(json!({ "list": [], "n": 6 })).as_deref(), Some("n"));
        assert_eq!(field_of(json!({ "list": [], "x": 2 })).as_deref(), Some("x"));
        assert_eq!(field_of(json!({ "list": [], "e": "c" })).as_deref(), Some("e"));
        assert!(S.validate(&json!(null)).is_err());
    }

    #[test]
    fn declared_limits_are_capped() {
        let big = "a".repeat(MAX_STRING_BYTES + 1);
        assert_eq!(field_of(json!({ "list": [], "huge": big })).as_deref(), Some("huge"));
    }

    #[test]
    fn max_len_counts_characters_not_bytes() {
        // "ééé" is 3 characters and 6 bytes; the limit of `p` is 3.
        assert!(S.validate(&json!({ "list": [{ "p": "ééé" }] })).is_ok());
        assert_eq!(field_of(json!({ "list": [{ "p": "éééé" }] })).as_deref(), Some("list.0.p"));
    }

    static ID_FIELD: [Field; 1] = [Field { name: "page", kind: Kind::Id, required: true, description: "an id" }];
    const ID_SCHEMA: ParamsSchema = ParamsSchema(&ID_FIELD);

    #[test]
    fn an_id_is_26_characters_of_the_alphabet_in_any_case() {
        for ok in ["01JDX3Q5A0Z9V8K3F9X2AB0000", "01jdx3q5a0z9v8k3f9x2ab0000"] {
            assert!(ID_SCHEMA.validate(&json!({ "page": ok })).is_ok(), "{ok}");
        }
        for bad in [
            json!(""),
            json!("0"),
            json!("81JDX3Q5A0Z9V8K3F9X2AB0000"),
            json!("ILOU0000000000000000000000"),
            json!(5),
            json!(null),
            json!("é".repeat(26)),
        ] {
            let e = ID_SCHEMA.validate(&json!({ "page": bad })).err();
            assert_eq!(e.and_then(|e| e.details.get("field").cloned()), Some(json!("page")), "{bad}");
        }
        let j = ID_SCHEMA.to_json_schema();
        let pattern = j["properties"]["page"]["pattern"].as_str().unwrap_or("");
        assert!(pattern.starts_with("^([0-7]") && pattern.ends_with("{8,25})$"), "a whole id or a short id of 8 to 25 characters");
        assert_eq!(j["properties"]["page"]["minLength"], json!(8));
    }

    #[test]
    fn a_short_id_of_8_to_25_characters_is_accepted_and_a_bad_26th_character_is_not() {
        for ok in ["X2AB0000", "x2ab0000", "K3F9X2AB0000", "1JDX3Q5A0Z9V8K3F9X2AB0000"] {
            assert!(ID_SCHEMA.validate(&json!({ "page": ok })).is_ok(), "{ok}");
        }
        for bad in ["X2AB000", "X2AB000I", "X2AB 000", "81JDX3Q5A0Z9V8K3F9X2AB0000", "01JDX3Q5A0Z9V8K3F9X2AB000U"] {
            assert!(ID_SCHEMA.validate(&json!({ "page": bad })).is_err(), "{bad}");
        }
    }

    static NULLABLE: [Field; 1] = [Field { name: "parent", kind: Kind::IdOrNull, required: false, description: "an id, or null" }];

    #[test]
    fn an_id_or_null_accepts_null_but_nothing_else_that_is_not_an_id() {
        let schema = ParamsSchema(&NULLABLE);
        assert!(schema.validate(&json!({ "parent": null })).is_ok());
        assert!(schema.validate(&json!({ "parent": "01JDX3Q5A0Z9V8K3F9X2AB0000" })).is_ok());
        assert!(schema.validate(&json!({})).is_ok());
        for bad in [json!(""), json!(5), json!("x".repeat(26)), json!([])] {
            assert!(schema.validate(&json!({ "parent": bad })).is_err(), "{bad}");
        }
        assert_eq!(schema.to_json_schema()["properties"]["parent"]["type"], json!(["string", "null"]));
    }

    #[test]
    fn renders_json_schema() {
        let j = S.to_json_schema();
        assert_eq!(j["type"], "object");
        assert_eq!(j["required"], json!(["list"]));
        assert_eq!(j["additionalProperties"], json!(false));
        assert_eq!(j["properties"]["list"]["items"]["properties"]["p"]["maxLength"], json!(3));
        assert_eq!(j["properties"]["list"]["maxItems"], json!(2));
        assert_eq!(j["properties"]["e"]["enum"], json!(["a", "b"]));
        assert_eq!(j["properties"]["n"]["maximum"], json!(5));
    }
}
