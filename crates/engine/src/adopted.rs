//! Ids of adopted files (file-format §2.1, ADR 0004 #11, ADR 0015): a Markdown file NoteCraft did
//! not create has no id of its own, so it gets one derived from the workspace and its path. Two
//! clones that adopt the same file agree on it without talking.

use notecraft_model::Id;
use notecraft_store::digest;
use unicode_normalization::UnicodeNormalization;

/// The id of the adopted file at `path` (relative to `pages/`, `/` separators): a UUIDv8 whose 122
/// free bits are the first 122 bits of SHA-256(`workspace_id` + `"/"` + the path in NFC). The
/// bits fill the free positions of RFC 9562 §5.8 in order (48, then 12, then 62), between the
/// version nibble `8` and the variant bits `10`. `workspace_id` is the id as written in
/// `workspace.json`.
///
/// This lives in the engine until `Id::derived` moves to `model` with US-L1-17 (ADR 0004 #11).
pub fn adopted_id(workspace_id: &str, path: &str) -> Id {
    let normalised: String = path.nfc().collect();
    let hex = digest(format!("{workspace_id}/{normalised}").as_bytes());
    // The first 128 bits of the hash; `digest` is 64 lower-case hex characters.
    let hash = hex.chars().take(32).fold(0u128, |acc, c| (acc << 4) | u128::from(c.to_digit(16).unwrap_or(0)));
    let head = hash >> 80; // bits 0..48
    let middle = (hash >> 68) & 0xFFF; // bits 48..60
    let tail = (hash >> 6) & ((1u128 << 62) - 1); // bits 60..122
    Id::from_bytes(((head << 80) | (0x8 << 76) | (middle << 64) | (0b10 << 62) | tail).to_be_bytes())
}
