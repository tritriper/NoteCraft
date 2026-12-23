//! Hostile text in pages and queries never panics, and offsets stay inside the snippet.

use notecraft_search::{Doc, Index, Options, Query, fold};

#[test]
fn hostile_text_and_queries_never_panic_and_ranges_stay_inside_the_snippet() {
    let long = "x".repeat(200_000);
    let cases = [
        String::new(),
        "\u{0}\u{1}\u{202e}".into(),
        "\"".into(),
        "\"\"\"\"".into(),
        "](](](](".repeat(20_000),
        "[".repeat(100_000),
        "<!--".repeat(20_000),
        "> ".repeat(2_000),
        "\u{301}\u{301}\u{301}".into(),
        "İ\u{212A}ǅ ﬁ ß".into(),
        "日本語のテキスト".repeat(100),
        "&nbsp;&nbsp;&".into(),
        "\\".repeat(1_000),
        "` `` ``` ".repeat(20_000),
        (1..600).map(|n| "`".repeat(n) + " ").collect(),
        long.clone(),
        format!("{long} {long}"),
    ];
    let mut ix = Index::new();
    for (i, c) in cases.iter().enumerate() {
        ix.upsert(&format!("p{i}"), Doc { title: c, body: c, modified: u64::MAX });
    }
    for (i, c) in cases.iter().enumerate() {
        let _ = fold(c);
        let head: String = c.chars().take(2_000).collect();
        for query in [head.clone(), format!("\"{head}"), "x".into(), "日本".into(), "ss".into()] {
            for hit in ix.search(&Query::parse(&query), Options { titles_only: false, limit: 200 }, &|_| true).hits {
                let n = hit.snippet.chars().count();
                assert!(hit.ranges.iter().all(|&(a, b)| a <= b && b <= n), "case {i}: {:?}", hit.ranges);
            }
        }
    }
    for i in 0..cases.len() {
        ix.remove(&format!("p{i}"));
    }
    assert!(ix.is_empty());
}

#[test]
fn a_word_written_without_spaces_is_found_inside_its_text() {
    let mut ix = Index::new();
    ix.upsert("p", Doc { title: "t", body: "東京都の天気\n", modified: 0 });
    let found = ix.search(&Query::parse("天気"), Options { titles_only: false, limit: 5 }, &|_| true).hits;
    assert_eq!(found.len(), 1);
}
