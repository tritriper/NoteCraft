//! Order keys (file-format §4.3): strings over `0-9A-Za-z`, compared by code point, with a key
//! always available strictly between two others, and the repair of missing or equal keys ([`place`]).
//!
//! A generated key never ends in `0`, the smallest character: nothing could then be placed
//! before it. Keys that do (hand-made) are not usable as bounds; callers treat them as absent.

/// The digits, in code-point order.
const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
/// The longest key kept (file-format §10 gives none; G2-65): longer ones are treated as absent.
pub const MAX_KEY_CHARS: usize = 1_000;

fn digit(c: u8) -> Option<usize> {
    DIGITS.iter().position(|&d| d == c)
}

/// Whether `key` can be a bound: not empty, at most 1,000 characters, only digits of the
/// alphabet, not ending in `0`.
pub fn is_usable(key: &str) -> bool {
    !key.is_empty() && key.len() <= MAX_KEY_CHARS && key.bytes().all(|c| digit(c).is_some()) && !key.ends_with('0')
}

/// The midpoint of the fractions `a` and `b` (`a` may be empty = 0, `b` `None` = 1), both
/// usable, `a < b`. The result never ends in `0`.
fn midpoint(a: &[u8], b: Option<&[u8]>, depth: usize) -> Option<Vec<u8>> {
    if depth > 4 * MAX_KEY_CHARS {
        return None;
    }
    if let Some(b) = b {
        let mut n = 0;
        while a.get(n).copied().unwrap_or(b'0') == *b.get(n)? {
            n += 1;
        }
        if n > 0 {
            let mut out = b.get(..n)?.to_vec();
            out.extend(midpoint(a.get(n..).unwrap_or_default(), Some(b.get(n..)?), depth + 1)?);
            return Some(out);
        }
    }
    let da = a.first().and_then(|&c| digit(c)).unwrap_or(0);
    let db = match b {
        Some(b) => digit(*b.first()?)?,
        None => DIGITS.len(),
    };
    if db.checked_sub(da)? > 1 {
        let mid = (da + db).div_ceil(2);
        return Some(vec![*DIGITS.get(mid)?]);
    }
    match b {
        Some(b) if b.len() > 1 => Some(b.get(..1)?.to_vec()),
        _ => {
            let mut out = vec![*DIGITS.get(da)?];
            out.extend(midpoint(a.get(1..).unwrap_or_default(), None, depth + 1)?);
            Some(out)
        }
    }
}

/// A key past `key` on an open side: after it (`up`) or before it, without a bound on that side.
/// Halving the space left would add a character every six calls; this counts instead. The run of
/// edge digits at the start of `key` (`z` going up, `0` going down), `n` long, says how wide the
/// counter after it is (`n + 1` digits); when a counter is used up the run grows by one. So the
/// length grows with the logarithm of the number of keys made. `None` when that key would exceed
/// the limit.
fn step(key: &[u8], up: bool) -> Option<String> {
    let (edge, start) = if up { (DIGITS.len() - 1, 1) } else { (0, DIGITS.len() - 1) };
    let value = |i: usize| key.get(i).copied().and_then(digit).unwrap_or(0);
    let run = (0..key.len()).take_while(|&i| value(i) == edge).count();
    let width = run + 1;
    if run + width > MAX_KEY_CHARS {
        return None;
    }
    let mut counter: Vec<usize> = (run..run + width).map(value).collect();
    // One step, and one more when it lands on a `0` at the end, which no key has.
    for _ in 0..2 {
        for d in counter.iter_mut().rev() {
            let wrapped = if up { *d + 1 == DIGITS.len() } else { *d == 0 };
            *d = if wrapped {
                DIGITS.len() - 1 - edge
            } else if up {
                *d + 1
            } else {
                *d - 1
            };
            if !wrapped {
                break;
            }
        }
        if counter.first() == Some(&edge) || counter.last() != Some(&0) {
            break;
        }
    }
    let mut digits = vec![edge; run];
    if counter.first() == Some(&edge) {
        // This width is used up: one more edge digit, and the first value of the wider counter.
        digits.push(edge);
        digits.extend(std::iter::repeat_n(DIGITS.len() - 1 - edge, width));
        digits.push(start);
    } else {
        digits.extend(counter);
    }
    let out: Option<Vec<u8>> = digits.into_iter().map(|d| DIGITS.get(d).copied()).collect();
    String::from_utf8(out?).ok().filter(|k| is_usable(k))
}

/// A key strictly between `before` and `after`; either may be absent (`None`: no bound on that
/// side). `None` when a given bound is not usable or `before >= after`: the caller decides what
/// to do (a bound that is not usable is treated as absent by `between_lenient`).
///
/// Lengths: with one bound only (appending, prepending) a key grows with the logarithm of the
/// number of calls; between two bounds, where nothing says which side the next insert takes, by
/// at most one character for every five inserts at the same spot.
pub fn between(before: Option<&str>, after: Option<&str>) -> Option<String> {
    if before.is_some_and(|k| !is_usable(k)) || after.is_some_and(|k| !is_usable(k)) {
        return None;
    }
    if let (Some(a), Some(b)) = (before, after)
        && a >= b
    {
        return None;
    }
    let open = match (before, after) {
        (Some(a), None) => step(a.as_bytes(), true),
        (None, Some(b)) => step(b.as_bytes(), false),
        _ => None,
    };
    if open.is_some() {
        return open;
    }
    // Both bounds, neither, or a counter too long for the limit: the middle.
    let key = midpoint(before.unwrap_or("").as_bytes(), after.map(str::as_bytes), 0)?;
    String::from_utf8(key).ok().filter(|k| is_usable(k))
}

/// A key after every key of `keys` (unusable ones are ignored); the first key of a list when
/// none is usable.
pub fn after_all<'a>(keys: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let last = keys.into_iter().filter(|k| is_usable(k)).max();
    between(last, None)
}

/// Up to this many neighbours, every run around the place is tried, so the fewest are rewritten.
/// A run of keys with no room between them can be longer (at the length limit, or one key shared
/// by many): [`place`] then widens its search up to every sibling.
const EXACT_WINDOW: usize = 64;

/// Where a moved page goes among its siblings: its own key, and the keys of the siblings that had
/// to be rewritten so that it can sit there (indices into the list given to [`place`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub key: String,
    pub rewrites: Vec<(usize, String)>,
}

/// Appends `n` keys, increasing, strictly between `lo` and `hi`, spread by bisection so that
/// their length grows with the logarithm of `n`, not with `n`.
fn spread(lo: Option<&str>, hi: Option<&str>, n: usize, out: &mut Vec<String>) -> Option<()> {
    if n == 0 {
        return Some(());
    }
    match hi {
        None => {
            let top = between(lo, None)?;
            spread(lo, Some(&top), n - 1, out)?;
            out.push(top);
            Some(())
        }
        Some(h) => {
            let mid = between(lo, Some(h))?;
            let left = (n - 1) / 2;
            spread(lo, Some(&mid), left, out)?;
            out.push(mid.clone());
            spread(Some(&mid), Some(h), n - 1 - left, out)
        }
    }
}

/// A key for a page placed at index `at` among `siblings`, the keys of its new siblings in display
/// order (the moved page not among them; `None` = no key). A key that is not usable counts as
/// absent. Siblings with equal keys are shown by id and keyless ones after the keyed ones, so
/// when no key fits between the neighbours, the fewest siblings are given keys of their own
/// (`rewrites`): the keyless ones before the place, or the shorter side of a run of equal keys.
/// `None` when the keys that would be needed exceed the key limit, or `at` is out of range.
pub fn place(siblings: &[Option<&str>], at: usize) -> Option<Placement> {
    let key = |i: usize| siblings.get(i).copied().flatten().filter(|k| is_usable(k));
    if at > siblings.len() {
        return None;
    }
    // `moved` is the index, among `keys`, of the moved page's key; the others are those of the
    // siblings from `first` on.
    let finish = |mut keys: Vec<String>, first: usize, moved: usize| {
        if moved >= keys.len() || keys.iter().any(|k| !is_usable(k)) {
            return None;
        }
        let key = keys.remove(moved);
        let rewrites = (first..).zip(keys).collect();
        Some(Placement { key, rewrites })
    };
    let prev_missing = at > 0 && key(at - 1).is_none();
    if prev_missing {
        // Every keyless sibling from the first one up to the place needs a key.
        let first = (0..siblings.len()).find(|&i| key(i).is_none())?;
        let mut keys = Vec::new();
        spread(first.checked_sub(1).and_then(key), None, at - first + 1, &mut keys)?;
        return finish(keys, first, at - first);
    }
    let prev = at.checked_sub(1).and_then(key);
    let next = key(at);
    match (prev, next) {
        (Some(p), Some(n)) if p == n => {
            let mut a = at - 1;
            while a > 0 && key(a - 1) == Some(p) {
                a -= 1;
            }
            let mut b = at;
            while key(b) == Some(p) {
                b += 1;
            }
            let (left, right) = (at - a, b - at);
            let mut keys = Vec::new();
            let spread_done = if left <= right {
                spread(a.checked_sub(1).and_then(key), Some(p), left + 1, &mut keys)
            } else {
                spread(Some(p), key(b), right + 1, &mut keys)
            };
            if spread_done.is_some() {
                return if left <= right { finish(keys, a, left) } else { finish(keys, at, 0) };
            }
        }
        _ => {
            if let Some(k) = between(prev, next) {
                return Some(Placement { key: k, rewrites: Vec::new() });
            }
        }
    }
    // Long or equal neighbours leave no room within the key limit: give keys of their own to the
    // smallest run of siblings around the place that makes some, those before it first.
    let window = |count: usize, before: usize| {
        let first = at.checked_sub(before)?;
        let end = first.checked_add(count).filter(|&end| end <= siblings.len())?;
        let mut keys = Vec::new();
        spread(first.checked_sub(1).and_then(key), key(end), count + 1, &mut keys)?;
        finish(keys, first, before)
    };
    let all = siblings.len();
    if let Some(found) = (1..=all.min(EXACT_WINDOW)).find_map(|count| (0..=count).rev().find_map(|before| window(count, before))) {
        return Some(found);
    }
    // Further out, trying every run costs too much: only those that reach back, forward or both
    // ways from the place, first doubling until one has room, then halving down to the smallest.
    // The whole list, which has no bound on either side, is the last one.
    let around = |count: usize| {
        let lowest = count.saturating_sub(all - at);
        [at.min(count), lowest, (count / 2).clamp(lowest, at.min(count))].into_iter().find_map(|before| window(count, before))
    };
    let (mut none, mut count) = (all.min(EXACT_WINDOW), EXACT_WINDOW);
    while none < all {
        count = count.saturating_mul(2).min(all);
        let Some(mut found) = around(count) else {
            none = count;
            continue;
        };
        while count - none > 1 {
            let mid = none + (count - none) / 2;
            match around(mid) {
                Some(smaller) => (found, count) = (smaller, mid),
                None => none = mid,
            }
        }
        return Some(found);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn between_is_strict_and_never_ends_in_the_smallest_digit() {
        let mut keys: Vec<String> = Vec::new();
        let mut last = between(None, None).unwrap_or_default();
        keys.push(last.clone());
        for _ in 0..200 {
            let next = between(Some(&last), None).unwrap_or_default();
            assert!(next > last, "{next} > {last}");
            last = next;
            keys.push(last.clone());
        }
        // Insert again and again at the front, and between the two newest.
        let mut hi = keys.first().cloned().unwrap_or_default();
        for _ in 0..200 {
            let k = between(None, Some(&hi)).unwrap_or_default();
            assert!(!k.is_empty() && k < hi && is_usable(&k), "{k} < {hi}");
            hi = k;
        }
        let (mut lo, hi) = ("V".to_string(), "W".to_string());
        for _ in 0..200 {
            let k = between(Some(&lo), Some(&hi)).unwrap_or_default();
            assert!(lo < k && k < hi && is_usable(&k), "{lo} < {k} < {hi}");
            lo = k;
        }
    }

    #[test]
    fn unusable_or_unordered_bounds_give_nothing() {
        assert_eq!(between(Some("b"), Some("a")), None);
        assert_eq!(between(Some("a"), Some("a")), None);
        assert_eq!(between(Some("a0"), None), None, "a key ending in 0 is not a bound");
        assert_eq!(between(Some("a-"), None), None);
        assert_eq!(between(Some(&"a".repeat(1001)), None), None);
        assert_eq!(after_all(["a0", "zz", "-"]), between(Some("zz"), None));
        assert!(after_all(std::iter::empty()).is_some());
    }

    #[test]
    fn keys_compare_by_code_point_in_the_alphabet_order() {
        let sorted: Vec<char> = DIGITS.iter().map(|&b| char::from(b)).collect();
        assert!(sorted.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn room_is_found_further_than_the_window_tried_one_by_one() {
        // Every key that fits after `head`, in order, the shorter ones included: no room inside.
        let head = "a".repeat(MAX_KEY_CHARS - 2);
        let digits: Vec<char> = DIGITS[1..].iter().map(|&d| char::from(d)).collect();
        let keys: Vec<String> = digits[..5]
            .iter()
            .flat_map(|&a| std::iter::once(format!("{head}{a}")).chain(digits.iter().map(|b| format!("{head}{a}{b}"))).collect::<Vec<_>>())
            .collect();
        let siblings: Vec<Option<&str>> = keys.iter().map(|k| Some(k.as_str())).collect();
        let at = 100;
        let placed = place(&siblings, at).unwrap();
        assert!(placed.rewrites.len() > EXACT_WINDOW && placed.rewrites.len() < keys.len(), "{}", placed.rewrites.len());
        let mut after: Vec<String> = keys.clone();
        for (i, k) in &placed.rewrites {
            after[*i] = k.clone();
        }
        after.insert(at, placed.key);
        assert!(after.windows(2).all(|w| w[0] < w[1] && is_usable(&w[1])));
    }
}
