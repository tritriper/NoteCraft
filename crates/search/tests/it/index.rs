//! Matching, ranking, snippets and incremental updates (SPEC §8).

use notecraft_search::{Doc, Hit, Index, Options, Query};

fn index(docs: &[(&str, &str, &str)]) -> Index {
    let mut ix = Index::new();
    for (i, (key, title, body)) in docs.iter().enumerate() {
        ix.upsert(key, Doc { title, body, modified: i as u64 });
    }
    ix
}

fn find(ix: &Index, text: &str) -> Vec<Hit> {
    ix.search(&Query::parse(text), Options { titles_only: false, limit: 20 }, &|_| true).hits
}

fn keys(hits: &[Hit]) -> Vec<&str> {
    hits.iter().map(|h| h.key.as_str()).collect()
}

fn marked(hit: &Hit) -> Vec<String> {
    hit.ranges.iter().map(|&(a, b)| hit.snippet.chars().skip(a).take(b - a).collect()).collect()
}

#[test]
fn tiers_order_exact_title_then_prefix_then_title_then_heading_then_body() {
    let ix = index(&[
        ("body", "Zed", "some garden text\n"),
        ("heading", "Yod", "## The garden\n\ntext\n"),
        ("within", "My garden", ""),
        ("starts", "Garden plan", ""),
        ("exact", "Garden", ""),
    ]);
    assert_eq!(keys(&find(&ix, "garden")), ["exact", "starts", "within", "heading", "body"]);
}

#[test]
fn inside_a_tier_more_matches_come_first_then_the_more_recent() {
    let ix = index(&[("old", "A", "pear\n"), ("many", "B", "pear pear pear\n"), ("new", "C", "pear\n")]);
    assert_eq!(keys(&find(&ix, "pear")), ["many", "new", "old"]);
}

#[test]
fn every_term_must_match_and_the_last_one_is_a_prefix_while_typing() {
    let ix = index(&[("both", "A", "red apple\n"), ("one", "B", "red car\n")]);
    assert_eq!(keys(&find(&ix, "red app")), ["both"]);
    // A finished word (a space after it) is not a prefix.
    assert!(find(&ix, "red app ").is_empty());
    // Only the last term is a prefix.
    assert!(find(&ix, "re apple").is_empty());
}

#[test]
fn a_quoted_text_matches_a_phrase_within_one_block() {
    let ix = index(&[("phrase", "A", "the old oak tree\n"), ("apart", "B", "oak and old\n"), ("split", "C", "old\n\noak\n")]);
    assert_eq!(keys(&find(&ix, "\"old oak\"")), ["phrase"]);
}

#[test]
fn a_body_match_gives_a_short_snippet_with_the_match_marked() {
    let filler = "word ".repeat(100);
    let body = format!("# Intro\n\n{filler}the Étang is **deep** {filler}\n");
    let ix = index(&[("p", "A", &body)]);
    let hits = find(&ix, "etang");
    let hit = &hits[0];
    assert!(hit.snippet.chars().count() <= 160);
    assert_eq!(marked(hit), ["Étang"]);
    assert!(hit.snippet.contains("deep") && !hit.snippet.contains("**"), "{}", hit.snippet);
}

#[test]
fn a_title_match_gives_the_title_as_snippet_and_offsets_count_characters() {
    let ix = index(&[("p", "Été à l'ÉTANG", "")]);
    let hits = find(&ix, "eta");
    assert_eq!(hits[0].snippet, "Été à l'ÉTANG");
    assert_eq!(marked(&hits[0]), ["ÉTA"]);
}

#[test]
fn markup_and_link_targets_are_not_text_but_attachment_names_are() {
    let ix = index(&[("p", "A", "see [the report](attachments/x/budget.pdf) and [site](https://example.org/zebra)\n\n```\ncodeword\n```\n")]);
    assert_eq!(keys(&find(&ix, "report")), ["p"]);
    assert_eq!(keys(&find(&ix, "budget.pdf")), ["p"]);
    assert_eq!(keys(&find(&ix, "codeword")), ["p"]);
    assert!(find(&ix, "zebra").is_empty());
}

#[test]
fn an_update_replaces_and_a_removal_forgets() {
    let mut ix = index(&[("p", "Alpha", "first\n")]);
    ix.upsert("p", Doc { title: "Beta", body: "second\n", modified: 1 });
    assert!(find(&ix, "alpha").is_empty() && find(&ix, "first").is_empty());
    assert_eq!(keys(&find(&ix, "second")), ["p"]);
    assert!(ix.remove("p"));
    assert!(find(&ix, "beta").is_empty() && ix.is_empty());
}

#[test]
fn titles_only_ignores_bodies_and_the_limit_and_the_filter_hold() {
    let ix = index(&[("a", "Kiwi", ""), ("b", "Other", "kiwi\n"), ("c", "Kiwi two", "")]);
    let titles = ix.search(&Query::parse("kiwi"), Options { titles_only: true, limit: 20 }, &|_| true).hits;
    assert_eq!(keys(&titles), ["a", "c"]);
    let one = ix.search(&Query::parse("kiwi"), Options { titles_only: false, limit: 1 }, &|_| true).hits;
    assert_eq!(keys(&one), ["a"]);
    let kept = ix.search(&Query::parse("kiwi"), Options { titles_only: true, limit: 20 }, &|k| k != "a").hits;
    assert_eq!(keys(&kept), ["c"]);
}

#[test]
fn inline_code_is_text_as_it_is_written() {
    let body = "see `arr[i]`, `Vec<String>`, `a*b` and ``x ` y`` then **bold**\n";
    let ix = index(&[("p", "A", body)]);
    let hit = &find(&ix, "see")[0];
    for code in ["arr[i]", "Vec<String>", "a*b", "x ` y"] {
        assert!(hit.snippet.contains(code), "{code} not in {}", hit.snippet);
    }
    assert!(!hit.snippet.contains("**"), "{}", hit.snippet);
    assert_eq!(keys(&find(&ix, "string")), ["p"]);
}

/// AT-L1-10-d, the part a test can hold without a clock: on ten times as many pages, the text
/// read to build the results stays that of the results asked for. `cargo xtask bench --search`
/// prints the time on 10,000 pages.
#[test]
fn at_l1_10_d_the_text_read_for_results_does_not_grow_with_the_number_of_pages() {
    let scanned = |pages: usize| {
        let mut ix = Index::new();
        for i in 0..pages {
            ix.upsert(&format!("p{i:05}"), Doc { title: "Note", body: "a common word here\n", modified: 0 });
        }
        let out = ix.search(&Query::parse("common"), Options { titles_only: false, limit: 20 }, &|_| true);
        assert_eq!(out.hits.len(), 20);
        out.work.text_bytes
    };
    let (small, large) = (scanned(1_000), scanned(10_000));
    assert!(large <= small, "{small} -> {large}");
}

#[test]
fn text_in_each_kind_of_container_is_found_code_as_written_headings_as_headings() {
    let code = "```rust\nlet v: Vec<String> = a[0];\n```";
    let quoted = |s: &str| s.replace('\n', "\n> ");
    let toggle = |s: &str| format!("<details>\n<summary>t</summary>\n\n{s}\n\n</details>\n");
    for (name, body) in [
        ("toggle", toggle(code)),
        ("quote", format!("> {}\n", quoted(code))),
        ("callout", format!("> [!NOTE]\n> {}\n", quoted(code))),
        ("toggle in quote in toggle", toggle(&format!("> {}", quoted(&toggle(code))))),
        ("item", format!("- a\n\n  {}\n", code.replace('\n', "\n  "))),
    ] {
        let ix = index(&[("p", "P", &body)]);
        for word in ["String", "a[0]"] {
            assert_eq!(keys(&find(&ix, word)), ["p"], "{name}: {word}");
        }
    }
    for body in [toggle("## garden\n\nx"), "> ## garden\n".to_string(), "> [!TIP]\n> ## garden\n".to_string(), toggle(&toggle("## garden"))] {
        let ix = index(&[("body", "Zed", "garden\n"), ("heading", "Yod", &body)]);
        assert_eq!(keys(&find(&ix, "garden")), ["heading", "body"], "{body:?}");
    }
    // A body that starts with two rules is all text: it has no front matter.
    let ix = index(&[("p", "P", "---\nalpha\n---\n\nbeta\n")]);
    assert_eq!(keys(&find(&ix, "alpha")), ["p"]);
}
