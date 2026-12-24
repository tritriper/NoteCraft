//! Hostile-input sweep for id strings (never crash).

use notecraft_model::Id;

#[test]
fn hostile_id_strings_never_panic() {
    let hostile: Vec<String> = vec![
        String::new(),
        "0".repeat(1 << 20),
        "\u{0}".to_string(),
        "\u{0}".repeat(26),
        "😀".repeat(26),
        format!("\u{200F}{}", "0".repeat(25)),
        "Z".repeat(26),
        "I".repeat(26),
        "-".repeat(26),
        "0123456789ABCDEFGHJKMNPQR-".to_string(),
        "0123456789ABCDEFGHJKMNPQRé".to_string(),
        "é".repeat(13),
        "\n".repeat(26),
        "0".repeat(25) + "\u{FFFF}",
        format!("{}\u{0}", "0".repeat(25)),
    ];

    for text in &hostile {
        let by_parse = Id::parse(text);
        let by_from_str = text.parse::<Id>();
        assert_eq!(by_parse, by_from_str);
        let error = by_parse.unwrap_err();
        assert!(error.to_string().len() <= 200, "error message echoes the input");
    }

    // Valid controls still read.
    for text in ["0".repeat(26), format!("7{}", "Z".repeat(25)), format!("7{}", "z".repeat(25))] {
        assert!(Id::parse(&text).is_ok(), "{text}");
        assert!(text.parse::<Id>().is_ok(), "{text}");
    }
}

#[test]
fn hostile_order_keys_never_panic() {
    use notecraft_model::order::{self, MAX_KEY_CHARS};
    let huge = "z".repeat(64 * 1024);
    let edge = "z".repeat(MAX_KEY_CHARS - 1) + "1";
    let low = "0".repeat(MAX_KEY_CHARS - 1) + "1";
    let hostile = ["", "0", "a0", "-", "a b", "é", "😀", "\u{0}", "a\n", "V", "V", "z", "1", huge.as_str(), edge.as_str(), low.as_str()];
    for a in hostile {
        let _ = order::is_usable(a);
        let _ = order::after_all([a, a]);
        for b in hostile.iter().copied().map(Some).chain([None]) {
            for (lo, hi) in [(Some(a), b), (b, Some(a)), (None, b)] {
                if let Some(k) = order::between(lo, hi) {
                    assert!(order::is_usable(&k));
                    assert!(lo.is_none_or(|l| l < k.as_str()) && hi.is_none_or(|h| k.as_str() < h));
                }
            }
        }
    }
    // Many siblings with equal, huge or unusable keys: one linear pass per call, not one per sibling.
    for key in [Some("V"), Some(huge.as_str()), Some(edge.as_str()), Some("-"), None] {
        let siblings = vec![key; 20_000];
        for at in [0, 1, 10_000, 20_000, 20_001] {
            let _ = order::place(&siblings, at);
        }
    }
}
