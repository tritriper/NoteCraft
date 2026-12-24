//! US-L1-14: the inline model of a block's text, read and written back.

use notecraft_md::{Changed, Link, Marks, Piece, pieces, set_link, toggle_mark, write};

use crate::Rng;

const B: Marks = Marks::BOLD;
const I: Marks = Marks::ITALIC;
const S: Marks = Marks::STRIKE;
const C: Marks = Marks::CODE;

fn p(text: &str, marks: Marks) -> Piece {
    Piece { text: text.to_string(), marks, link: None }
}

fn l(text: &str, marks: Marks, dest: &str) -> Piece {
    Piece { link: Some(Link { dest: dest.to_string(), title: String::new() }), ..p(text, marks) }
}

/// What a reader sees: neighbours that look alike joined, bold, italic and strike of white space
/// not told apart.
fn seen(pieces: &[Piece]) -> Vec<(char, Marks, Option<Link>)> {
    pieces
        .iter()
        .flat_map(|p| {
            p.text.chars().map(move |c| {
                let marks = if c.is_whitespace() && !p.marks.has(C) { p.marks.without(B).without(I).without(S) } else { p.marks };
                (c, marks, p.link.clone())
            })
        })
        .collect()
}

fn round(want: &[Piece]) -> String {
    let md = write(want).unwrap_or_else(|_| panic!("cannot write {want:?}"));
    assert_eq!(seen(&pieces(&md)), seen(want), "{md:?}");
    md
}

#[test]
fn marks_are_written_with_the_simplest_delimiters() {
    assert_eq!(round(&[p("a ", Marks::NONE), p("b", B), p(" ", Marks::NONE), p("c", I), p(" ", Marks::NONE), p("d", S)]), "a **b** *c* ~~d~~");
    assert_eq!(round(&[p("x", C), p(" y", Marks::NONE)]), "`x` y");
    assert_eq!(round(&[l("here", Marks::NONE, "https://a.example/(x)")]), "[here](https://a.example/(x))");
}

#[test]
fn nested_overlapping_and_adjacent_marks_read_back() {
    round(&[p("one ", I), p("two", I.with(B)), p(" three", I)]);
    round(&[p("one ", B), p("two", B.with(I)), p(" three", I)]);
    round(&[p("all", B.with(I).with(S).with(C))]);
    round(&[p("foo", Marks::NONE), p("bar", B), p("baz", Marks::NONE)]);
    round(&[p("a", B), p("b", I)]);
    round(&[p("see ", B), l("the", B, "u"), l(" site", Marks::NONE, "u"), p(" now", Marks::NONE)]);
    round(&[l("a", Marks::NONE, "u"), l("b", Marks::NONE, "v")]);
    round(&[p("x ", Marks::NONE), p("(y)", B), p(", z.", Marks::NONE)]);
}

#[test]
fn literal_punctuation_and_backticks_read_back() {
    round(&[p("2*3*4 = 24", Marks::NONE)]);
    round(&[p("2 * 3", B)]);
    round(&[p("snake_case_name and a_b", I)]);
    round(&[p("a ` b `` c", C)]);
    round(&[p("`", C), p(" [x](y) <b> &amp; \\", Marks::NONE)]);
    round(&[p(" padded ", C)]);
    round(&[p("a*", B), p(" b", Marks::NONE)]);
}

/// The delimiters of a change are added around the text as it was written.
#[test]
fn a_change_keeps_escapes_entities_and_constructs_as_written() {
    let bold = |text: &str| toggle_mark(text, 0, text.chars().count(), B).unwrap().unwrap().text;
    assert_eq!(bold("2\\*3 &amp; 4"), "**2\\*3 &amp; 4**");
    assert_eq!(bold("x <br> ![i](a.png) <https://a.example>"), "**x <br> ![i](a.png) <https://a.example>**");
    assert_eq!(bold("a  \nb\\\nc"), "**a  \nb\\\nc**");
    assert_eq!(bold("- not a list\n# nor this"), "**- not a list\n# nor this**");
}

#[test]
fn a_selection_is_counted_in_characters_and_follows_the_text() {
    let text = "\u{e9}t\u{e9} \u{1f600} fin";
    let Changed { text, from, to } = toggle_mark(text, 4, 5, I).unwrap().unwrap();
    assert_eq!((text.as_str(), from, to), ("\u{e9}t\u{e9} *\u{1f600}* fin", 5, 6));
    // Delimiters or white space alone hold nothing to mark.
    assert_eq!(toggle_mark("**a**", 0, 2, I), Ok(None));
    assert_eq!(toggle_mark("a  b", 1, 3, B), Ok(None));
}

#[test]
fn a_link_is_taken_whole_and_an_untouched_text_is_not_rewritten() {
    let text = "__a__ [b c](u \"t\") d";
    assert_eq!(set_link(text, 7, 8, None, "").unwrap().unwrap().text, "**a** b c d");
    assert_eq!(set_link(text, 0, 1, None, ""), Ok(None));
}

#[test]
fn random_spans_read_back_as_the_same_spans() {
    let mut rng = Rng(0x1414);
    let words = ["a", "word", " ", "  ", "*", "_", "`", "~", "[", "]", "(", ")", "\\", "&", "<", "!", ".", "#", "\u{e9}", "1"];
    let sets = [Marks::NONE, Marks::NONE, B, I, S, C, B.with(I), B.with(S)];
    let (mut written, mut total) = (0, 0);
    for _ in 0..1500 {
        let mut want = vec![p("start ", Marks::NONE)];
        for _ in 0..1 + rng.below(5) {
            let text: String = (0..1 + rng.below(4)).map(|_| words[rng.below(words.len())]).collect();
            let marks = sets[rng.below(sets.len())];
            want.push(if rng.below(6) == 0 { l(&text, marks, "https://a.example/?q=1&r=2") } else { p(&text, marks) });
            // Words apart: Markdown cannot nest every overlap inside a word.
            want.push(p(" ", Marks::NONE));
        }
        want.push(p("end", Marks::NONE));
        total += 1;
        // What cannot be written is refused; what is written is the same.
        if let Ok(md) = write(&want) {
            written += 1;
            assert_eq!(seen(&pieces(&md)), seen(&want), "{md:?}");
        }
    }
    assert!(written * 100 >= total * 95, "only {written} of {total} could be written");
}

#[test]
fn hostile_texts_stay_linear_and_never_panic() {
    for unit in ["*", "_", "`", "~", "[", "](", "<", "&", "\\", "**a", "a** ", "[a](", "![", "`a", "\n", "\r\n", "*a **b "] {
        let text = unit.repeat(100_000 / unit.len());
        let n = text.chars().count();
        let _ = toggle_mark(&text, 0, n, B);
        let _ = toggle_mark(&text, n / 2, n / 2 + 1, C);
        let _ = set_link(&text, 1, n.min(9), Some("u"), "u");
        let _ = notecraft_md::runs(&text);
    }
    for text in ["", "\n", "`", "[](u)", "[![a](b)](c)", "x\u{0}y", "\u{feff}a", "a\n\n\nb"] {
        for from in 0..4 {
            let _ = toggle_mark(text, from, from + 9, I);
            let _ = set_link(text, from, from, Some(""), "");
        }
    }
}
