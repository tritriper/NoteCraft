//! Changes to a block's text that keep its Markdown signs paired and what is shown as typed
//! (US-L1-14, AT-f, g).

use notecraft_md::{Marks, Typed, close_signs, erase, excerpt, join, shown, split, type_text};

use crate::Rng;

/// The shown text with the marks and link of each character.
fn seen(source: &str) -> Vec<(char, Marks, bool)> {
    let s = shown(source, "");
    let chars: Vec<char> = s.text().chars().collect();
    s.runs().iter().flat_map(|r| r.range.clone().map(move |i| (i, r.marks, r.link))).map(|(i, m, l)| (chars[i], m, l)).collect()
}

fn erased(source: &str, from: usize, to: usize) -> String {
    let s = shown(source, "");
    erase(source, "", s.to_source(from, notecraft_md::Side::After), s.to_source(to, notecraft_md::Side::Before)).unwrap().text
}

fn typed(source: &str, at: usize, text: &str) -> Typed {
    let at = shown(source, "").typing(at);
    type_text(source, "", at, at, text, &[]).unwrap()
}

#[test]
fn deleting_the_last_character_of_a_format_removes_its_signs() {
    for (source, from, to, left) in [
        ("**b**", 0, 1, ""),
        ("a **b** c", 2, 3, "a  c"),
        ("*b* ~~s~~ `c`", 0, 1, " ~~s~~ `c`"),
        ("*b* ~~s~~ `c`", 4, 5, "*b* ~~s~~ "),
        ("[w](u) x", 0, 1, " x"),
        ("[**w**](u) x", 0, 1, " x"),
        ("**a *b* c**", 2, 3, "**a  c**"),
        ("__abc__", 1, 2, "__ac__"),
        // Over a sign: never half a pair.
        ("**ab** cd", 1, 4, "**a**d"),
        ("ab **cd**", 1, 4, "a**d**"),
        ("[ab](u) `cd`", 1, 4, "[a](u)`d`"),
        ("\\* x", 0, 1, " x"),
        ("<https://a.example>", 16, 17, "<https://a.exampl>"),
    ] {
        assert_eq!(erased(source, from, to), left, "{source:?} {from}..{to}");
    }
}

#[test]
fn what_is_typed_is_shown_as_typed() {
    for (source, at, text) in [
        ("*a", 2, "*"),
        ("\\*\\*word\\*", 7, "x"),
        ("a ` b", 5, "`"),
        ("[a](u", 5, " "),
        ("&nbsp", 5, ";"),
        ("<https://a.example", 18, ">"),
        ("x", 1, "~y~"),
        ("", 0, "![i](a.png)"),
        ("see [w](u)", 5, "]"),
    ] {
        let before = shown(source, "").text().to_owned();
        let done = typed(source, at, text).text;
        let mut want: Vec<char> = before.chars().collect();
        want.splice(at..at, text.chars());
        assert_eq!(shown(&done, "").text(), want.iter().collect::<String>(), "{source:?} + {text:?} = {done:?}");
    }
}

#[test]
fn typing_at_the_edge_goes_on_with_bold_and_leaves_code_and_links() {
    for (source, at, want) in [
        ("**b**", 1, "**bx**"),
        ("**b**", 0, "**xb**"),
        ("a **b**", 2, "a x**b**"),
        ("*b*", 1, "*bx*"),
        ("~~b~~", 1, "~~bx~~"),
        ("`b`", 1, "`b`x"),
        ("`b`", 0, "x`b`"),
        ("`bc`", 1, "`bxc`"),
        ("[b](u)", 1, "[b](u)x"),
        ("[bc](u)", 1, "[bxc](u)"),
        ("**`b`**", 1, "**`b`x**"),
    ] {
        assert_eq!(typed(source, at, "x").text, want, "{source:?} at {at}");
    }
    // Bold goes on past a link, which the typed text leaves.
    assert_eq!(seen(&typed("[**b**](u)", 1, "x").text), seen("[**b**](u)**x**"));
    // Typing over a bold word keeps it bold; over a whole link, not a link.
    let over = |source: &str, from, to| {
        let s = shown(source, "");
        type_text(source, "", s.to_source(from, notecraft_md::Side::After), s.to_source(to, notecraft_md::Side::Before), "x", &[]).unwrap().text
    };
    assert_eq!(over("a **bc** d", 2, 4), "a **x** d");
    assert_eq!(over("[bc](u)", 0, 2), "x");
    assert_eq!(over("a**b**c", 0, 3), "x");
}

#[test]
fn marks_chosen_before_typing_change_what_is_typed_and_wait_for_the_word() {
    let at = |source: &str, p| shown(source, "").typing(p);
    let off = type_text("**b**", "", at("**b**", 1), at("**b**", 1), "x", &[(Marks::BOLD, false)]).unwrap();
    assert_eq!(off.text, "**b**x");
    assert!(off.waiting.is_empty());
    let space = type_text("a ", "", 2, 2, " ", &[(Marks::BOLD, true)]).unwrap();
    assert_eq!((space.text.as_str(), space.waiting), ("a  ", vec![(Marks::BOLD, true)]));
    // A space typed at the end of bold text: the next word is still bold, in one span.
    let space = type_text("**ab**", "", 4, 4, " ", &[]).unwrap();
    assert_eq!((space.text.as_str(), &space.waiting), ("**ab** ", &vec![(Marks::BOLD, true)]));
    let word = type_text(&space.text, "", space.to, space.to, "c", &space.waiting).unwrap();
    assert_eq!(word.text, "**ab c**");
}

#[test]
fn closing_signs_apply_their_format() {
    let address = |url: &str| (!url.starts_with("javascript:")).then(|| url.to_string());
    let closed = |source: &str| close_signs(source, "", shown(source, "").typing(shown(source, "").len()), &address).map(|c| c.text);
    for (typed, formatted) in [
        ("\\*\\*word\\**", "**word**"),
        ("\\*word*", "*word*"),
        ("a \\~\\~two words\\~~", "a ~~two words~~"),
        ("\\`a * b`", "`a * b`"),
        ("\\[text\\](https://a.example)", "[text](https://a.example)"),
        ("\\[t](u/(1))", "[t](u/(1))"),
    ] {
        // As the file holds it after each keystroke, or as written: the last character closes it.
        let source = typed.to_string();
        if seen(&source).iter().all(|c| c.1 == Marks::NONE && !c.2) {
            assert_eq!(closed(&source).as_deref(), Some(formatted), "{typed:?}");
        }
    }
    for none in ["2 * 3 *", "\\*\\*\\*", "**", "a\\_b\\_", "\\*\\*a\\*", "\\[a\\](javascript:x)", "!\\[a\\](u)", "[a] (u)", "\\` `", "word)"] {
        assert_eq!(closed(none), None, "{none:?}");
    }
}

#[test]
fn split_join_and_copy_keep_pairs() {
    assert_eq!(split("**abcd**", "", 4, 4), ("**ab**".to_string(), "**cd**".to_string()));
    assert_eq!(split("**ab**", "", 4, 4), ("**ab**".to_string(), String::new()));
    assert_eq!(split("x [abcd](u)", "", 5, 5), ("x [ab](u)".to_string(), "[cd](u)".to_string()));
    assert_eq!(join("**a**", "**b**", ""), "**ab**");
    assert_eq!(join("*a", "b*", ""), "*ab\\*");
    assert_eq!(excerpt("a **bcd** e", "", 5, 6), "**c**");
}

const UNITS: &[&str] = &[
    "a",
    "bc ",
    " ",
    "**d**",
    "*e*",
    "~~f~~",
    "`g`",
    "[h](u)",
    "**i *j* k**",
    "\\*",
    "*",
    "_",
    "`",
    "[",
    "]",
    "&amp;",
    "<https://a.example>",
    "\u{e9}",
];

#[test]
fn a_random_change_shows_exactly_that_change() {
    let mut rng = Rng(0x0314);
    for _ in 0..3000 {
        let source: String = (0..1 + rng.below(5)).map(|_| UNITS[rng.below(UNITS.len())]).collect();
        let s = shown(&source, "");
        let n = s.len();
        let from = rng.below(n + 1);
        let to = if rng.below(2) == 0 { from } else { from + rng.below(n - from + 1) };
        let (a, b) = if from == to {
            (s.typing(from), s.typing(from))
        } else {
            (s.to_source(from, notecraft_md::Side::After), s.to_source(to, notecraft_md::Side::Before))
        };
        let text = ["x", "*", "`", "]", " ", ""][rng.below(6)];
        let done = type_text(&source, "", a, b, text, &[]).unwrap_or_else(|| panic!("{source:?} {from}..{to} + {text:?}"));
        let mut want: Vec<char> = s.text().chars().collect();
        want.splice(from..to, text.chars());
        let got = shown(&done.text, "");
        assert_eq!(got.text(), want.iter().collect::<String>(), "{source:?} {from}..{to} + {text:?} = {:?}", done.text);
        assert_eq!(got.to_shown(done.to), from + text.chars().count(), "{source:?} {from}..{to} + {text:?} = {:?}", done.text);
    }
}

#[test]
fn hostile_texts_never_panic() {
    for unit in ["*", "_", "`", "~", "[", "](", "<", "&", "\\", "**a", "a** ", "[a](", "![", "`a", "\n", "*a **b "] {
        let text = unit.repeat(2_000 / unit.len());
        let n = text.chars().count();
        for at in [0, 1, n / 2, n, n + 9] {
            let _ = type_text(&text, "", at, at, "*", &[]);
            let _ = erase(&text, "", at, at + 3);
            let _ = close_signs(&text, "", at, &|u| Some(u.to_string()));
            let _ = split(&text, "", at, at);
            let _ = excerpt(&text, "", 0, at);
        }
        let _ = join(&text, &text, "");
    }
}
