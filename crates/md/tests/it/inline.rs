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
    assert_eq!(set_link(text, 7, 8, None, "").unwrap().unwrap().text, "__a__ b c d");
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

// Review of US-L1-14: what a change concerns, and nothing else, is written again.

fn linked(text: &str, from: usize, to: usize, dest: Option<&str>) -> Option<String> {
    set_link(text, from, to, dest, dest.unwrap_or("")).unwrap().map(|c| c.text)
}

#[test]
fn only_the_punctuation_that_would_read_as_markup_is_escaped() {
    let text = "Hi, Bob. Look here!";
    assert_eq!(linked(text, 19, 19, Some("https://a.example")).unwrap(), "Hi, Bob. Look here\\![https://a.example](https://a.example)");
}

#[test]
fn a_change_leaves_the_delimiters_of_the_rest_as_they_were() {
    let text = "__kept__, _too_ and ``co`de`` word";
    let at = text.chars().count();
    assert_eq!(toggle_mark(text, at - 4, at, B).unwrap().unwrap().text, "__kept__, _too_ and ``co`de`` **word**");
}

#[test]
fn a_selection_inside_a_link_or_its_address_acts_on_that_link() {
    let text = "[here](https://a.example \"t\") too";
    // `example` in the address, and a caret there.
    for (from, to) in [(17, 24), (20, 20)] {
        assert_eq!(linked(text, from, to, Some("https://b.example")).unwrap(), "[here](https://b.example \"t\") too");
        assert_eq!(linked(text, from, to, None).unwrap(), "here too");
        assert_eq!(notecraft_md::link_at(text, from, to).unwrap().dest, "https://a.example");
    }
    // The same address again writes nothing, so nothing of its form is lost.
    assert_eq!(linked("[a](<u> 't')", 1, 2, Some("u")), None);
}

#[test]
fn the_caret_goes_after_an_inserted_link() {
    let done = set_link("go", 2, 2, Some("u"), "u").unwrap().unwrap();
    assert_eq!((done.text.as_str(), done.from, done.to), ("go[u](u)", 8, 8));
}

#[test]
fn autolinks_and_reference_links_are_links() {
    let text = "see <https://a.example> now";
    assert_eq!(notecraft_md::link_at(text, 10, 10).unwrap().dest, "https://a.example");
    assert_eq!(linked(text, 10, 10, Some("https://b.example")).unwrap(), "see [https://b.example](https://b.example) now");
    assert_eq!(linked(text, 10, 10, None).unwrap(), "see https://a.example now");

    let defs = notecraft_md::reference_definitions("x\n\n[1]: https://d.example\n");
    let text = "read [docs][1] now";
    assert_eq!(notecraft_md::link_at_in(text, &defs, 8, 8).unwrap().dest, "https://d.example");
    let set = |dest| notecraft_md::set_link_in(text, &defs, 8, 8, dest, "").unwrap().map(|c| c.text);
    assert_eq!(set(Some("u")).unwrap(), "read [docs](u) now");
    assert_eq!(set(None).unwrap(), "read docs now");
    assert_eq!(set(Some("https://d.example")), None);
    assert!(notecraft_md::runs_in(text, &defs).iter().any(|r| r.link));
}

#[test]
fn a_block_that_would_make_a_link_or_an_image_literal_text_says_so() {
    use notecraft_md::{TextKind, block_holds};
    let holds = |t| block_holds(TextKind::Paragraph, t, "");
    assert!(holds("[report](https://example.com/attachments/report.pdf)"), "an address is no attachment");
    assert!(!holds("[report](../attachments/report.pdf)"));
    assert!(!holds("![i](a.png) caption"));
    assert!(holds("**![i](a.png) caption**"));
    assert!(holds("- [a](u) stays literal as typed, its link with it"));
}

/// Words and constructs with a space between them: a change inside some of them leaves the bytes
/// and the reading of the others.
#[test]
fn a_change_keeps_every_byte_and_reading_outside_what_it_concerns() {
    let tokens = [
        "word",
        "a!",
        "(b)",
        "c.",
        "2*3",
        "snake_case",
        "__bold__",
        "_it_",
        "**b**!",
        "~~s~~",
        "``co`de``",
        "`x`",
        "[l](u)",
        "[l2](<v> 't')",
        "![i](a.png)",
        "<https://a.example>",
        "<br>",
        "&amp;",
        "\\*",
        "!",
        "[",
        "]",
        "*",
    ];
    let mut rng = Rng(0x0114);
    let mut done = 0;
    for _ in 0..1200 {
        let parts: Vec<&str> = (0..2 + rng.below(5)).map(|_| tokens[rng.below(tokens.len())]).collect();
        let text = parts.join(" ");
        // The characters where each token starts and ends.
        let mut ends = Vec::new();
        let mut at = 0;
        for p in &parts {
            ends.push((at, at + p.chars().count()));
            at += p.chars().count() + 1;
        }
        let first = rng.below(parts.len());
        let last = first + rng.below(parts.len() - first);
        let from = ends[first].0 + rng.below(ends[first].1 - ends[first].0);
        let to = if rng.below(4) == 0 { from } else { (from + 1).max(ends[last].0 + 1 + rng.below(ends[last].1 - ends[last].0)) };
        let change = match rng.below(6) {
            0 => set_link(&text, from, to, Some("https://n.example"), "new"),
            1 => set_link(&text, from, to, None, ""),
            k => toggle_mark(&text, from, to, [B, I, S, C][k - 2]),
        };
        let Ok(Some(change)) = change else { continue };
        done += 1;
        // Stray brackets and stars pair up across tokens: only the other texts are cut at spaces.
        if parts.iter().any(|p| matches!(*p, "[" | "]" | "*")) {
            continue;
        }
        let head: String = text.chars().take(ends[first].0).collect();
        let tail: String = text.chars().skip(ends[last].1).collect();
        assert!(change.text.starts_with(&head), "{text:?} {from}..{to} became {:?}", change.text);
        assert!(change.text.ends_with(&tail), "{text:?} {from}..{to} became {:?}", change.text);
        for kept in [&head, &tail] {
            let looks = |t: &str| seen(&pieces(t));
            let whole = looks(&change.text);
            let part = looks(kept.trim());
            assert!(part.is_empty() || whole.windows(part.len()).any(|w| w == part), "{text:?} {from}..{to} became {:?}", change.text);
        }
    }
    assert!(done > 500, "only {done} changes were made");
}

#[test]
fn a_link_is_inserted_right_after_any_mark_code_span_or_link() {
    for before in ["**this**", "_this_", "~~this~~", "`this`", "[this](a)", "**a** *b*"] {
        let text = format!("see {before}");
        let at = text.chars().count();
        assert_eq!(linked(&text, at, at, Some("u")).unwrap(), format!("{text}[u](u)"));
    }
}

#[test]
fn code_wrapped_over_two_lines_comes_off_and_a_lone_backtick_does_not_stop_code() {
    let code = |text: &str, from, to| toggle_mark(text, from, to, C).map(|c| c.map(|c| c.text));
    assert_eq!(code("x `foo\nbar` y", 3, 10), Ok(Some("x foo\nbar y".to_string())));
    let text = "use the ` key, then run ls";
    let at = text.chars().count();
    assert_eq!(code(text, at - 2, at), Ok(Some("use the ` key, then run ``ls``".to_string())));
}

#[test]
fn a_definition_whose_address_ends_with_a_backslash_leaves_the_page_marks_working() {
    let defs = notecraft_md::reference_definitions("[s]: C:\\docs\\\n");
    let done = notecraft_md::toggle_mark_in("see [it][s]", &defs, 0, 3, B).unwrap().unwrap();
    assert_eq!(done.text, "**see** [it][s]");
    assert_eq!(notecraft_md::link_at_in("see [it][s]", &defs, 6, 6).unwrap().dest, "C:\\docs\\");
}

#[test]
fn a_selection_is_in_code_only_when_the_whole_of_it_is() {
    let text = "the `ls -l` and `x`";
    assert!(notecraft_md::in_code(text, 5, 7));
    assert!(!notecraft_md::in_code(text, 0, 19), "the selection merely holds code");
    assert!(!notecraft_md::in_code(text, 5, 18), "two spans");
    assert!(!notecraft_md::in_code(text, 4, 11), "the backticks are selected too");
}

/// Why the sweep accepts that a change is refused.
fn may_refuse(text: &str, from: usize, to: usize, what: &str) -> Option<&'static str> {
    let chosen: String = text.chars().skip(from).take(to - from).collect();
    let kept_as_written = ["![i](a.png)", "<https://a.example>", "<br>"];
    if what == "code" && kept_as_written.iter().any(|k| chosen.contains(k)) {
        return Some("an image, an autolink or HTML cannot stand inside a code span");
    }
    None
}

/// The caret and both ends of the selection at every token boundary; marks put on and taken off,
/// links made, replaced and removed. No refusal goes unnoticed.
#[test]
fn at_every_token_boundary_a_change_is_made_and_keeps_what_it_does_not_concern() {
    let tokens = [
        "word",
        "**bold**",
        "_it_",
        "~~s~~",
        "`x`",
        "[l](u)",
        "![i](a.png)",
        "<https://a.example>",
        "<br>",
        "a!",
        "*",
        "`",
        "[",
        "snake_case",
        "&amp;",
    ];
    let mut refused = Vec::new();
    for first in tokens {
        for second in tokens {
            let text = format!("{first} {second}");
            let a = first.chars().count();
            let ends = [0, a, a + 1, text.chars().count()];
            for (i, &from) in ends.iter().enumerate() {
                for &to in &ends[i..] {
                    let mut check = |what: &str, on: &str, from: usize, to: usize, change: Result<Option<Changed>, _>| match change {
                        Ok(change) => change,
                        Err(e) => {
                            let _: notecraft_md::Unrepresentable = e;
                            if may_refuse(on, from, to, what).is_none() {
                                refused.push(format!("{what} on {on:?} {from}..{to}"));
                            }
                            None
                        }
                    };
                    for (name, mark) in [("bold", B), ("italic", I), ("strike", S), ("code", C)] {
                        if let Some(c) = check(name, &text, from, to, toggle_mark(&text, from, to, mark)) {
                            untouched(&text, from, to, &c.text);
                            check(name, &c.text, c.from, c.to, toggle_mark(&c.text, c.from, c.to, mark));
                        }
                    }
                    let set = check("link", &text, from, to, set_link(&text, from, to, Some("https://n.example"), "new"));
                    check("unlink", &text, from, to, set_link(&text, from, to, None, ""));
                    if from == to && i == ends.len() - 1 {
                        assert!(set.is_some(), "a link at the end of {text:?}");
                    }
                    if let Some(c) = set {
                        untouched(&text, from, to, &c.text);
                        // With a selection the link stands there; with a caret it is just before.
                        let inside = if c.from == c.to { c.from - 2 } else { c.from };
                        check("replace", &c.text, inside, inside, set_link(&c.text, inside, inside, Some("https://r.example"), "new"));
                        check("remove", &c.text, inside, inside, set_link(&c.text, inside, inside, None, ""));
                    }
                }
            }
        }
    }
    assert!(refused.is_empty(), "{} refusals:\n{}", refused.len(), refused.join("\n"));
}

/// The token the selection does not reach keeps its bytes (a backslash apart, where it touches
/// the change).
fn untouched(text: &str, from: usize, to: usize, now: &str) {
    let Some((first, second)) = text.split_once(' ') else { return };
    let a = first.chars().count();
    let plain = |s: &str| s.replace('\\', "");
    if from > a {
        assert!(plain(now).starts_with(&plain(first)), "{text:?} {from}..{to} became {now:?}");
    }
    if to < a + 1 {
        assert!(plain(now).ends_with(&plain(second)), "{text:?} {from}..{to} became {now:?}");
    }
}
