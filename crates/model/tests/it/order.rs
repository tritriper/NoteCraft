//! US-L1-02: placing a moved page among its siblings (`order::place`, G2-15, G2-65). The
//! display rule is file-format §4.1 / §4.3: keyed siblings by key (code point), equal keys by id,
//! then keyless siblings by title and id.

use notecraft_model::order::{self, MAX_KEY_CHARS};

/// A sibling: a name (id and title at once) and an optional key.
type Sib = (String, Option<String>);

fn display(mut sibs: Vec<Sib>) -> Vec<String> {
    sibs.sort_by(|a, b| match (&a.1, &b.1) {
        (Some(x), Some(y)) => x.cmp(y).then(a.0.cmp(&b.0)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.0.cmp(&b.0),
    });
    sibs.into_iter().map(|s| s.0).collect()
}

/// Places "zz-moved" at `at` among `sibs` (already in display order) and checks the outcome: the
/// moved one shows at `at`, the others keep their order, every new key is usable. Returns the
/// number of siblings that were rewritten.
fn check(sibs: Vec<Sib>, at: usize) -> usize {
    let before: Vec<String> = sibs.iter().map(|s| s.0.clone()).collect();
    assert_eq!(display(sibs.clone()), before, "the fixture is in display order");
    let keys: Vec<Option<&str>> = sibs.iter().map(|s| s.1.as_deref()).collect();
    let placed = order::place(&keys, at).unwrap_or_else(|| panic!("no placement for {} siblings at {at}", keys.len()));
    assert!(order::is_usable(&placed.key), "{}", placed.key);
    let mut after = sibs.clone();
    for (i, k) in &placed.rewrites {
        assert!(order::is_usable(k) && k.len() <= MAX_KEY_CHARS, "{k}");
        after[*i].1 = Some(k.clone());
    }
    // The moved page's id sorts last, so a tie with a neighbour would show.
    after.push(("zz-moved".to_string(), Some(placed.key.clone())));
    let shown = display(after);
    let mut expected = before;
    expected.insert(at, "zz-moved".to_string());
    assert_eq!(shown, expected, "{} siblings at {at}", keys.len());
    placed.rewrites.len()
}

fn keyed(keys: &[&str]) -> Vec<Sib> {
    keys.iter().enumerate().map(|(i, k)| (format!("s{i:05}"), Some((*k).to_string()))).collect()
}

#[test]
fn a_key_between_distinct_neighbours_rewrites_nobody() {
    let sibs = keyed(&["a", "b", "c"]);
    for at in 0..=3 {
        assert_eq!(check(sibs.clone(), at), 0, "at {at}");
    }
    assert_eq!(check(Vec::new(), 0), 0, "no siblings");
    assert_eq!(check(keyed(&["a1", "a2"]), 1), 0, "the spec's example");
}

#[test]
fn equal_neighbour_keys_rewrite_the_fewest_siblings() {
    let sibs = keyed(&["m", "m", "m"]);
    assert_eq!(check(sibs.clone(), 1), 1, "one sibling on the short side");
    assert_eq!(check(sibs.clone(), 2), 1);
    assert_eq!(check(sibs, 3), 0, "after the last of the equal keys the key just has to be larger");
    assert_eq!(check(keyed(&["a", "m", "m", "m", "m", "z"]), 2), 1, "the run is split on its short side");
    assert_eq!(check(keyed(&["a", "m", "m", "m", "m", "z"]), 4), 1);
}

#[test]
fn keyless_siblings_before_the_place_get_keys() {
    let mut sibs = keyed(&["a", "b"]);
    for name in ["k1", "k2", "k3"] {
        sibs.push((name.into(), None));
    }
    assert_eq!(check(sibs.clone(), 2), 0, "before the keyless ones nothing is rewritten");
    assert_eq!(check(sibs.clone(), 3), 1, "after the first keyless one: it gets a key");
    assert_eq!(check(sibs, 5), 3);
    let none: Vec<Sib> = (0..4).map(|i| (format!("k{i}"), None)).collect();
    assert_eq!(check(none.clone(), 0), 0);
    assert_eq!(check(none, 4), 4);
}

#[test]
fn unusable_keys_count_as_absent() {
    let long = "a".repeat(MAX_KEY_CHARS + 1);
    let keys = [Some("b"), Some(long.as_str()), Some("a0")];
    let placed = order::place(&keys, 3).expect("a placement");
    assert!(order::is_usable(&placed.key));
    assert_eq!(placed.rewrites.iter().map(|r| r.0).collect::<Vec<_>>(), vec![1, 2], "both unusable keys are replaced");
    assert!(placed.rewrites.iter().all(|(_, k)| order::is_usable(k)));
}

#[test]
fn ten_thousand_equal_or_missing_keys_stay_within_the_key_limit() {
    let equal: Vec<Sib> = (0..10_000).map(|i| (format!("s{i:05}"), Some("m".to_string()))).collect();
    let n = check(equal, 5_000);
    assert!(n <= 5_000, "the short side only: {n}");
    let none: Vec<Sib> = (0..10_000).map(|i| (format!("k{i:05}"), None)).collect();
    assert_eq!(check(none, 10_000), 10_000);
}

#[test]
fn neighbours_with_no_room_give_a_usable_key_or_nothing() {
    let near = "a".repeat(MAX_KEY_CHARS - 1) + "1";
    let next = "a".repeat(MAX_KEY_CHARS - 1) + "2";
    let keys = [Some(near.as_str()), Some(next.as_str())];
    if let Some(p) = order::place(&keys, 1) {
        assert!(order::is_usable(&p.key));
    }
}

// ---- US-L1-19: key growth, crowded neighbours ----

#[test]
fn at_l1_19_b_keys_stay_short_over_a_thousand_appends_or_prepends() {
    let (mut top, mut bottom) = (order::between(None, None).expect("a first key"), order::between(None, None).expect("a first key"));
    for i in 0..10_000 {
        let above = order::between(Some(&top), None).expect("room above");
        let below = order::between(None, Some(&bottom)).expect("room below");
        assert!(above > top && below < bottom, "{i}: {above} {below}");
        assert!(order::is_usable(&above) && order::is_usable(&below), "{i}: {above} {below}");
        assert!(above.len() <= 6 && below.len() <= 6, "{i}: {above} {below}");
        (top, bottom) = (above, below);
    }
}

#[test]
fn at_l1_19_b_a_thousand_inserts_at_one_spot_grow_a_key_by_at_most_one_character_in_five() {
    for newest_is_upper in [true, false] {
        let (mut lo, mut hi) = ("V".to_string(), "W".to_string());
        for i in 1..=1_000 {
            let k = order::between(Some(&lo), Some(&hi)).expect("room between");
            assert!(lo < k && k < hi && order::is_usable(&k), "{lo} < {k} < {hi}");
            assert!(k.len() <= i / 5 + 2, "insert {i}: {} characters", k.len());
            if newest_is_upper {
                hi = k;
            } else {
                lo = k;
            }
        }
    }
}

#[test]
fn a_run_of_keys_with_no_room_rewrites_as_few_neighbours_as_it_can() {
    let prefix = "a".repeat(MAX_KEY_CHARS - 1);
    let tight: Vec<Sib> = (1..=6).map(|i| (format!("s{i}"), Some(format!("{prefix}{i}")))).collect();
    // Between the third and fourth: the run ends two keys away on each side of the place.
    let n = check(tight.clone(), 3);
    assert!((1..=3).contains(&n), "{n}");
    // Two from the end of the run: the two after the place.
    assert_eq!(check(tight, 4), 2);
}
