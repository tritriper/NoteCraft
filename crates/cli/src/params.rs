//! `--params` and `--params-file`: bounded, BOM-tolerant, never echoing the input.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde_json::{Value, json};

use crate::output::safe_text;

/// Largest params text or file (ADR 0009 #10).
pub const MAX_BYTES: u64 = 16 << 20;

fn parse(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("the params are not valid JSON: {}", safe_text(&e.to_string())))
}

/// Params given inline; absent params are `{}`.
pub fn inline(text: Option<&str>) -> Result<Value, String> {
    match text {
        None => Ok(json!({})),
        Some(t) if t.len() as u64 > MAX_BYTES => Err("the params are over 16 MiB".to_string()),
        Some(t) => parse(t.as_bytes()),
    }
}

/// Params read from a file, at most 16 MiB; a leading UTF-8 BOM is dropped.
pub fn from_file(path: &Path) -> Result<Value, String> {
    read_json(path, "params file")
}

/// A script read from a file, with the same bounds as a params file.
pub fn from_script(path: &Path) -> Result<Value, String> {
    read_json(path, "script")
}

fn read_json(path: &Path, what: &str) -> Result<Value, String> {
    let file = File::open(path).map_err(|e| format!("cannot read the {what}: {}", safe_text(&e.to_string())))?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("cannot read the {what}: {}", safe_text(&e.to_string())))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("the {what} is over 16 MiB"));
    }
    parse(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).map_err(|e| e.replace("the params", &format!("the {what}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_params_are_an_empty_object_and_bad_json_never_echoes_the_input() {
        assert_eq!(inline(None), Ok(json!({})));
        let e = inline(Some("{\"secret\": nul")).unwrap_err();
        assert!(!e.contains("secret"));
    }
}
