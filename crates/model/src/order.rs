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
    String::from_utf8(key).ok()
}

/// A key after every key of `keys` (unusable ones are ignored); the first key of a list when
/// none is usable.
pub fn after_all<'a>(keys: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let last = keys.into_iter().filter(|k| is_usable(k)).max();
    between(last, None)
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
