//! Acceptance test of US-L0-13 (`cargo xtask parity`). The committed checklist must be the
//! generated one, group features by lot, mark each covered or missing and stay in our own words.

use std::path::{Path, PathBuf};
use std::process::Command;

use notecraft_engine::catalog::ROWS;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn checklist() -> String {
    std::fs::read_to_string(root().join("docs/parity-checklist.md")).unwrap()
}

// AT-L0-13-b
#[test]
fn at_l0_13_b_the_committed_checklist_is_the_generated_one() {
    let out = Command::new(env!("CARGO_BIN_EXE_xtask")).arg("parity").arg("--check").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

// AT-L0-13-b
#[test]
fn at_l0_13_b_the_checklist_marks_each_feature_covered_or_missing_grouped_by_lot() {
    let text = checklist();
    let flags = notecraft_ui_egui::coverage();
    let mut last_heading_pos = 0;
    for lot in ["L0", "L1", "L2", "L3", "L4", "L5"] {
        let pos = text.find(&format!("## {lot}")).unwrap_or_else(|| panic!("no section {lot}"));
        assert!(pos >= last_heading_pos, "{lot} is out of order");
        last_heading_pos = pos;
    }
    for (row, cov) in ROWS.iter().zip(&flags) {
        let (id, ok) = (&cov.feature, &cov.covered);
        let line = text.lines().find(|l| l.contains(id)).unwrap_or_else(|| panic!("{id} is not listed"));
        let mark = if *ok { "- [x] " } else { "- [ ] " };
        assert!(line.starts_with(mark), "{id}: {line}");
        assert_eq!(line.contains(", UI)"), cov.ui_only, "{id}: UI marker");
        let section = text.find(&format!("## {}", row.lot)).unwrap();
        assert!(text.find(line).unwrap() > section, "{id} is not under its lot");
    }
}

// AT-L0-13-b
#[test]
fn the_checklist_names_no_third_party_product() {
    let deny = std::fs::read_to_string(root().join("docs/cleanroom-denylist.txt")).unwrap();
    let text = checklist().to_lowercase();
    for term in deny.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let term = term.to_lowercase();
        let hit = text.match_indices(&term).any(|(i, _)| {
            let before = text[..i].chars().next_back();
            let after = text[i + term.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        });
        assert!(!hit, "the checklist contains a denylisted term");
    }
}
