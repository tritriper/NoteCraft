//! AT-L1-20-b: the folding rules as properties.

use notecraft_search::fold;

/// Every Unicode scalar value: folding what was folded changes nothing.
#[test]
fn at_l1_20_b_folding_is_idempotent_for_every_character() {
    let mut buffer = [0u8; 4];
    for c in (0..=0x10_FFFF).filter_map(char::from_u32) {
        let once = fold(c.encode_utf8(&mut buffer));
        assert_eq!(fold(&once), once, "U+{:04X}", u32::from(c));
    }
}

/// Random strings, where a mark can follow any base.
#[test]
fn at_l1_20_b_folding_is_idempotent_for_random_strings() {
    let pool: Vec<char> = "aAzZéÉßœŒİıǅΆΐЙЁかがﾊﾟ한글กิन्दिעָبَ \u{301}\u{345}\u{3099}\u{212A}\u{212B}\u{1E9E}𝄞🙂-_'\"".chars().collect();
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..5_000 {
        let mut text = String::new();
        for _ in 0..12 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            text.extend(pool.get((state % pool.len() as u64) as usize));
        }
        let once = fold(&text);
        assert_eq!(fold(&once), once, "{text:?}");
    }
}

#[test]
fn at_l1_20_b_folding_preserves_non_latin_scripts() {
    // Marks that are part of a letter outside Latin and Greek stay.
    for text in ["日本語", "かがぱ", "한글", "ภาษาไทยกิน", "हिन्दी", "עברית", "العربية", "чай", "🙂"]
    {
        assert_eq!(fold(text), text, "{text}");
    }
}

#[test]
fn folding_ignores_case_and_accents() {
    for (a, b) in [("étang", "ETANG"), ("Étang", "etang"), ("E\u{301}tang", "étang"), ("Straße", "STRASSE"), ("Œuvre", "oeuvre"), ("Ἀθήνα", "αθηνα")]
    {
        assert_eq!(fold(a), fold(b), "{a} / {b}");
    }
}

/// Gate-2.12 (D-61): the accents of Latin, Greek and Cyrillic fold; the marks of other scripts stay.
#[test]
fn cyrillic_accents_fold_and_arabic_and_hebrew_points_are_kept() {
    for (accented, plain) in [("замо\u{301}к", "замок"), ("ѝ", "и"), ("Ёлка", "елка"), ("ά", "α")] {
        assert_eq!(fold(accented), fold(plain), "{accented}");
    }
    // Letters of their own, though they decompose into a letter and a mark.
    for (letter, other) in [("й", "и"), ("ї", "і"), ("ѓ", "г"), ("ќ", "к")] {
        assert_ne!(fold(letter), fold(other), "{letter}");
    }
    for (pointed, bare) in [("שָׁלוֹם", "שלום"), ("كَتَبَ", "كتب")] {
        assert_ne!(fold(pointed), fold(bare), "{pointed}");
    }
}
