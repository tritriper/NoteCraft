//! Acceptance test of US-L0-13 (rising floor of the parity catalog).

use notecraft_engine::Registry;
use notecraft_engine::catalog::{ROWS, covered};

/// Covered catalog rows today. The story that makes more rows covered raises this number in the
/// same change (SPEC §13); lowering it is never the fix for a failure.
const COVERED_FLOOR: usize = 32;

// AT-L0-13-c
#[test]
fn at_l0_13_c_the_number_of_covered_catalog_rows_never_drops_below_the_floor() {
    let covered_now = covered(&Registry::builtin()).iter().filter(|(_, ok)| *ok).count();
    assert!(covered_now >= COVERED_FLOOR, "{covered_now} covered rows, the floor is {COVERED_FLOOR}");
}

#[test]
fn the_catalog_lists_every_lot_and_each_feature_once() {
    let mut ids: Vec<&str> = ROWS.iter().map(|r| r.feature).collect();
    let total = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), total, "a feature id appears twice");
    for lot in ["L0", "L1", "L2", "L3", "L4", "L5"] {
        assert!(ROWS.iter().any(|r| r.lot == lot), "no row for {lot}");
    }
    assert!(total > COVERED_FLOOR);
}
