//! Order keys (file-format §4.3): strings over `0-9A-Za-z`, compared by code point, with a key
//! always available strictly between two others. This is the minimal part US-L1-01 needs (append,
//! insert after a sibling); the full module, with repair of equal keys, comes with US-L1-02.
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

/// A key strictly between `before` and `after`; either may be absent (`None`: no bound on that
/// side). `None` when a given bound is not usable or `before >= after`: the caller decides what
/// to do (a bound that is not usable is treated as absent by `between_lenient`).
pub fn between(before: Option<&str>, after: Option<&str>) -> Option<String> {
    if before.is_some_and(|k| !is_usable(k)) || after.is_some_and(|k| !is_usable(k)) {
        return None;
    }
    if let (Some(a), Some(b)) = (before, after)
        && a >= b
    {
        return None;
    }
    let key = midpoint(before.unwrap_or("").as_bytes(), after.map(str::as_bytes), 0)?;
    String::from_utf8(key).ok().filter(|k| is_usable(k))
}

/// A key after every key of `keys` (unusable ones are ignored); the first key of a list when
/// none is usable.
pub fn after_all<'a>(keys: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let last = keys.into_iter().filter(|k| is_usable(k)).max();
    between(last, None)
}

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
    let finish = |mut keys: Vec<String>, first: usize, moved_last: bool| {
        if keys.iter().any(|k| !is_usable(k)) {
            return None;
        }
        let moved = if moved_last { keys.pop()? } else { keys.remove(0) };
        let rewrites = (first..).zip(keys).collect();
        Some(Placement { key: moved, rewrites })
    };
    let prev_missing = at > 0 && key(at - 1).is_none();
    if prev_missing {
        // Every keyless sibling from the first one up to the place needs a key.
        let first = (0..siblings.len()).find(|&i| key(i).is_none())?;
        let mut keys = Vec::new();
        spread(first.checked_sub(1).and_then(key), None, at - first + 1, &mut keys)?;
        return finish(keys, first, true);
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
            if left <= right {
                spread(a.checked_sub(1).and_then(key), Some(p), left + 1, &mut keys)?;
                finish(keys, a, true)
            } else {
                spread(Some(p), key(b), right + 1, &mut keys)?;
                finish(keys, at, false)
            }
        }
        _ => match between(prev, next) {
            Some(k) => Some(Placement { key: k, rewrites: Vec::new() }),
            // Two long neighbours leave no room within the key limit: give one of them a new key.
            None => {
                let mut keys = Vec::new();
                if at > 0 && spread(at.checked_sub(2).and_then(key), next, 2, &mut keys).is_some() {
                    return finish(keys, at - 1, true);
                }
                keys.clear();
                spread(prev, key(at + 1), 2, &mut keys)?;
                finish(keys, at, false)
            }
        },
    }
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
}
