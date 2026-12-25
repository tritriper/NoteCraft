//! US-L1-21: a JSON file of exactly 4 MiB is read; one byte more is not (file-format §10).

use notecraft_store::{CorruptReason, JOURNAL_MAX_BYTES, Journal, MANIFEST_MAX_BYTES, Manifest};

/// `json` with trailing blanks up to `len` bytes.
fn padded(json: &str, len: u64) -> Vec<u8> {
    let mut out = json.as_bytes().to_vec();
    out.resize(usize::try_from(len).unwrap(), b' ');
    out
}

#[test]
fn a_manifest_and_a_journal_of_4_mib_are_read_and_larger_ones_are_not() {
    let manifest = r#"{"format": "notecraft-workspace1", "id": "01JDX3PA00TQ4W8E2R6Y0ZK1MN", "name": "n"}"#;
    assert!(Manifest::parse(&padded(manifest, MANIFEST_MAX_BYTES)).is_ok());
    let over = Manifest::parse(&padded(manifest, MANIFEST_MAX_BYTES + 1));
    assert_eq!(over.err().map(|e| e.reason), Some(CorruptReason::TooLarge));

    let journal = format!(
        r#"{{"format": "notecraft-journal1", "txid": "01KB0A1B2C3D4E5F6G7H8J9KMN", "command": "c", "ops": [{{"op": "delete", "path": "pages/a.md", "before": "{}", "after": null}}]}}"#,
        "a".repeat(64)
    );
    assert!(Journal::parse(&padded(&journal, JOURNAL_MAX_BYTES)).is_ok(), "{:?}", Journal::parse(journal.as_bytes()));
    assert!(Journal::parse(&padded(&journal, JOURNAL_MAX_BYTES + 1)).is_err());
}
