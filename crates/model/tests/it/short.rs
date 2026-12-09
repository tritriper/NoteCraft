//! Short ids as parameters (commands.md §1): 8 to 26 characters of the alphabet, any case, matched
//! against the end of an id.

use notecraft_model::{Id, is_short_id_text};

const ID: &str = "01JDX3Q5A0Z9V8K3F9X2AB0000";

#[test]
fn eight_to_twenty_six_characters_of_the_alphabet_in_any_case_read_as_a_short_id() {
    for n in 8..=26 {
        let tail = &ID[ID.len() - n..];
        assert!(is_short_id_text(tail), "{n}");
        assert!(is_short_id_text(&tail.to_ascii_lowercase()), "{n}");
    }
}

#[test]
fn anything_else_does_not() {
    for bad in ["", "abcdefg", "abcdefgh!", "ILOUILOU", "é".repeat(8).as_str(), &"a".repeat(27), "k3f9 x2ab", "k3f9\0x2ab"] {
        assert!(!is_short_id_text(bad), "{bad:?}");
    }
}

#[test]
fn an_id_matches_the_short_ids_that_end_it_in_any_case_and_no_other() {
    let id = Id::parse(ID).unwrap();
    for n in 8..=26 {
        let tail = &ID[ID.len() - n..];
        assert!(id.ends_with_short(tail) && id.ends_with_short(&tail.to_ascii_lowercase()), "{n}");
    }
    assert!(!id.ends_with_short("f9x2ab00"), "the end, not the middle");
    assert!(!id.ends_with_short("K3F9X2AB"));
    assert!(!id.ends_with_short("short"), "shorter than 8 never matches");
}
