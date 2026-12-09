//! The intent journal of a multi-file commit: `.local/journal/<txid>.json` and its codec
//! (SPEC 5.0.6, ADR 0008 #7).

use std::collections::HashSet;
use std::fmt::Write as _;

use craft_format::newer::NewerFile;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::actor::Actor;
use crate::error::{CorruptReason, ManifestError};
use crate::format::JOURNAL;
pub use crate::format::JOURNAL_FAMILY;
use crate::manifest::MANIFEST_MAX_BYTES;
use crate::path::RelPath;
use crate::sweep::is_temp_name;

/// The machine-local folder: lock, holder record and journal (ADR 0008 #1).
pub const LOCAL_DIR: &str = ".local";
/// The folder of the journals, inside the workspace.
pub const JOURNAL_DIR: &str = ".local/journal";
/// A journal lists at most this many operations.
pub const JOURNAL_MAX_OPS: usize = 100_000;
/// A journal file is at most this many bytes (the store's read cap).
pub const JOURNAL_MAX_BYTES: u64 = MANIFEST_MAX_BYTES;
/// A listing of the journal folder returns at most this many journals.
pub const JOURNALS_MAX: usize = 1_000;

const COMMAND_MAX_BYTES: usize = 256;
/// A transaction id is a 26-character id (ASCII letters and digits).
const TXID_LEN: usize = 26;
const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// The workspace path of the journal of transaction `txid`: `.local/journal/<txid>.json`.
pub fn journal_path(txid: &str) -> String {
    format!("{JOURNAL_DIR}/{txid}.json")
}

/// Whether `name` is the file name of a journal: `<26-character id>.json`.
pub(crate) fn is_journal_name(name: &str) -> bool {
    name.strip_suffix(".json").is_some_and(is_txid)
}

fn is_txid(s: &str) -> bool {
    s.len() == TXID_LEN && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// SHA-256 of `bytes` as 64 lower-case hex characters.
pub fn digest(bytes: &[u8]) -> String {
    let sum = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in sum.iter() {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Whether the first segment of `path` is `.cache` or `.local`, in any ASCII case: those folders
/// belong to the store, and a command may not stage a change there (ADR 0006 #8, ADR 0008 #2).
pub fn is_reserved(path: &str) -> bool {
    path.split('/').next().is_some_and(|first| first.eq_ignore_ascii_case(".cache") || first.eq_ignore_ascii_case(".local"))
}

/// What an operation does to its target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpKind {
    /// Rename `temp` (a sibling of the target, holding the after bytes) over the target.
    Write { temp: RelPath },
    /// Remove the target.
    Delete,
}

/// One operation of a transaction: the digests of the target's bytes before and after (`None`:
/// absent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalOp {
    pub path: RelPath,
    pub kind: OpKind,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// A parsed journal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Journal {
    pub txid: String,
    pub command: String,
    /// Who made the call. Replay ignores it; a journal without it is valid (ADR 0017).
    pub actor: Option<Actor>,
    pub ops: Vec<JournalOp>,
}

/// A journal the codec refuses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JournalError {
    /// Written by a newer build (a higher number or an unknown pending change).
    Newer {
        notice: String,
    },
    Corrupt(ManifestError),
}

impl std::fmt::Display for JournalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JournalError::Newer { notice } => f.write_str(notice),
            JournalError::Corrupt(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for JournalError {}

fn corrupt(reason: CorruptReason, message: &str) -> JournalError {
    JournalError::Corrupt(ManifestError::new(reason, message))
}

fn field(name: &'static str, message: &str) -> JournalError {
    JournalError::Corrupt(ManifestError::field(name, message))
}

impl Journal {
    /// Reads a journal. Never panics; every refusal is a `JournalError`.
    pub fn parse(bytes: &[u8]) -> Result<Journal, JournalError> {
        if u64::try_from(bytes.len()).map_or(true, |n| n > JOURNAL_MAX_BYTES) {
            return Err(corrupt(CorruptReason::TooLarge, "the journal is larger than 4 MiB"));
        }
        let body = bytes.strip_prefix(&BOM).unwrap_or(bytes);
        let text = std::str::from_utf8(body).map_err(|_| corrupt(CorruptReason::Encoding, "the journal is not valid UTF-8 text"))?;
        let mut value: Value = serde_json::from_str(text)
            .map_err(|e| corrupt(CorruptReason::Syntax, &format!("the journal is not valid JSON (line {}, column {})", e.line(), e.column())))?;
        if !value.is_object() {
            return Err(corrupt(CorruptReason::NotObject, "the journal is not a JSON object"));
        }
        let (version, applied) = JOURNAL
            .take_version(&mut value)
            .map_err(|_| corrupt(CorruptReason::Format, "the format tag is missing or damaged, or this is not a NoteCraft journal"))?;
        if let Some(newer) = JOURNAL.newer(version, applied.as_deref()) {
            return Err(JournalError::Newer { notice: NewerFile::new("NoteCraft", &newer).notice() });
        }
        let txid = match value.get("txid") {
            Some(Value::String(s)) if is_txid(s) => s.clone(),
            _ => return Err(field("txid", "`txid` is missing, is not text or is not a 26-character id")),
        };
        let command = match value.get("command") {
            Some(Value::String(s)) if s.len() <= COMMAND_MAX_BYTES => s.clone(),
            _ => return Err(field("command", "`command` is missing, is not text or is longer than 256 bytes")),
        };
        // A damaged actor must not make an otherwise good journal unreadable: recovery needs it.
        let actor = value.get("actor").and_then(Actor::from_json);
        let list = match value.get("ops") {
            Some(Value::Array(a)) if !a.is_empty() && a.len() <= JOURNAL_MAX_OPS => a,
            _ => return Err(field("ops", "`ops` is missing, is not a list, is empty or has more than 100,000 items")),
        };
        let mut seen: HashSet<RelPath> = HashSet::with_capacity(list.len());
        let mut ops = Vec::with_capacity(list.len());
        for item in list {
            let Some(obj) = item.as_object() else { return Err(field("ops", "an item of `ops` is not an object")) };
            let write = match obj.get("op").and_then(Value::as_str) {
                Some("write") => true,
                Some("delete") => false,
                _ => return Err(field("op", "`op` is missing or is not `write` or `delete`")),
            };
            let path = obj
                .get("path")
                .and_then(Value::as_str)
                .filter(|p| !is_reserved(p))
                .and_then(|p| RelPath::parse(p).ok())
                .ok_or_else(|| field("path", "`path` is missing, is not a workspace path or lies in `.cache` or `.local`"))?;
            if !seen.insert(path.clone()) {
                return Err(field("path", "a path is listed twice"));
            }
            let kind = if write {
                let temp = obj
                    .get("temp")
                    .and_then(Value::as_str)
                    .and_then(|t| RelPath::parse(t).ok())
                    .filter(|t| is_sibling_temp(&path, t))
                    .ok_or_else(|| field("temp", "`temp` is missing or is not a temporary file beside the target"))?;
                OpKind::Write { temp }
            } else {
                OpKind::Delete
            };
            let before = hash(obj.get("before"), "before")?;
            let after = hash(obj.get("after"), "after")?;
            match kind {
                OpKind::Write { .. } if after.is_none() => return Err(field("after", "a write has no `after` digest")),
                OpKind::Delete if before.is_none() => return Err(field("before", "a delete has no `before` digest")),
                OpKind::Delete if after.is_some() => return Err(field("after", "a delete has an `after` digest")),
                _ => {}
            }
            ops.push(JournalOp { path, kind, before, after });
        }
        Ok(Journal { txid, command, actor, ops })
    }

    /// The canonical bytes: keys `format`, `txid`, `command`, `actor` (when known), `ops`; 2 spaces, LF, a final newline.
    pub fn to_bytes(&self) -> Vec<u8> {
        let tag = format!("{JOURNAL_FAMILY}{}", JOURNAL.current());
        let actor = self.actor.as_ref().map_or_else(String::new, |a| format!("  \"actor\": {},\n", a.to_json()));
        let mut out = format!(
            "{{\n  \"format\": {},\n  \"txid\": {},\n  \"command\": {},\n{actor}  \"ops\": [",
            quote(&tag),
            quote(&self.txid),
            quote(&self.command)
        );
        for (i, op) in self.ops.iter().enumerate() {
            out.push_str(if i == 0 { "\n" } else { ",\n" });
            let (name, temp) = match &op.kind {
                OpKind::Write { temp } => ("write", format!("      \"temp\": {},\n", quote(temp.as_str()))),
                OpKind::Delete => ("delete", String::new()),
            };
            let _ = write!(
                out,
                "    {{\n      \"op\": \"{name}\",\n      \"path\": {},\n{temp}      \"before\": {},\n      \"after\": {}\n    }}",
                quote(op.path.as_str()),
                opt(op.before.as_deref()),
                opt(op.after.as_deref())
            );
        }
        out.push_str(if self.ops.is_empty() { "]\n}\n" } else { "\n  ]\n}\n" });
        out.into_bytes()
    }
}

/// Whether `temp` is a craft-atomic temporary name in the same folder as `path`. A planted
/// journal must not be able to rename an arbitrary file over a target.
fn is_sibling_temp(path: &RelPath, temp: &RelPath) -> bool {
    let folder = |p: &RelPath| p.as_str().rsplit_once('/').map(|(f, _)| f.to_string());
    let name = temp.as_str().rsplit('/').next().unwrap_or_default();
    folder(path) == folder(temp) && is_temp_name(name) && !is_reserved(temp.as_str())
}

/// `null` or exactly 64 lower-case hex characters.
fn hash(v: Option<&Value>, name: &'static str) -> Result<Option<String>, JournalError> {
    match v {
        Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) => Ok(Some(s.clone())),
        _ => Err(field(name, "a digest is missing or is not 64 lower-case hex characters")),
    }
}

fn quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn opt(s: Option<&str>) -> String {
    s.map_or_else(|| "null".to_string(), quote)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_declared_family_writes_number_one() {
        assert_eq!(JOURNAL.current(), 1);
    }

    #[test]
    fn journal_names_are_a_26_character_id_and_json() {
        assert!(is_journal_name("01KB0A1B2C3D4E5F6G7H8J9KMN.json"));
        for no in ["x.json", ".json", "01KB0A1B2C3D4E5F6G7H8J9KMN.json.tmp", "01KB0A1B2C3D4E5F6G7H8J9KM.json", "01KB0A1B2C3D4E5F6G7H8J9K-.json"] {
            assert!(!is_journal_name(no), "{no}");
        }
    }
}
