//! US-L1-02: minimal rewrite of link destinations (file-format §4.6, gate 2.2). Only the bytes of
//! a destination change: inline links, inline images and reference definitions are offered;
//! autolinks, code and the front matter are left alone.

use notecraft_md::links::{TooManyLinks, destinations, retitle_links, rewrite_link_destinations, text_links};

/// Rewrites every destination `old` to `new`; `Ok(None)` when nothing changed.
fn swap(text: &str, old: &str, new: &str) -> Option<String> {
    rewrite_link_destinations(text, 1_000, &mut |d| (d == old).then(|| new.to_string())).unwrap()
}

fn seen(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    rewrite_link_destinations(text, 1_000, &mut |d| {
        out.push(d.to_string());
        None
    })
    .unwrap();
    out
}

#[test]
fn an_inline_link_changes_only_its_destination_bytes() {
    let text = "---\ntitle: T\n---\n\nSee [the *script*](a/b.md#top \"Title\") and [more](a/b.md).  \r\nEnd\n";
    let out = swap(text, "a/b.md#top", "c/b.md#top").unwrap();
    assert_eq!(out, text.replace("a/b.md#top", "c/b.md#top"));
    let out = swap(text, "a/b.md", "x.md").unwrap();
    assert_eq!(out, text.replace("(a/b.md)", "(x.md)"));
    assert_eq!(swap(text, "nothing.md", "x.md"), None, "no change reports None");
}

#[test]
fn links_in_every_block_are_seen_and_other_forms_are_not() {
    let text = "\
- item [in list](l.md)\n\
> quote [in quote](q.md)\n\n\
| h |\n|---|\n| [in table](t.md) |\n\n\
Empty [](e.md) and nested [a [b] c](n.md) and <u.md> and ![img](i.png) and ![](ie.png) and [ref][r].\n\n\
```\n[in code](c.md)\n```\n\n\
`[span](s.md)` and [angle](<sp ace.md>) and [paren](p(1).md) and [http](https://x.org/a.md).\n\n\
[r]: d.md\n";
    assert_eq!(seen(text), vec!["l.md", "q.md", "t.md", "e.md", "n.md", "i.png", "ie.png", "sp ace.md", "p(1).md", "https://x.org/a.md", "d.md"]);
}

#[test]
fn images_and_reference_definitions_change_only_their_destination_bytes() {
    let text = "![alt *x*](a.png \"cap\") and [![in link](b.png)](c.md) and ![ref img][r] and ![](empty.png)\n\n[r]: <d e.png> 'title'\n[s]:\n   f.md#frag\n\n```\n[t]: code.md\n```\n";
    assert_eq!(seen(text), vec!["a.png", "b.png", "c.md", "empty.png", "d e.png", "f.md#frag"]);
    let out = rewrite_link_destinations(text, 100, &mut |d| Some(format!("z/{d}"))).unwrap().unwrap();
    assert_eq!(
        out,
        "![alt *x*](z/a.png \"cap\") and [![in link](z/b.png)](z/c.md) and ![ref img][r] and ![](z/empty.png)\n\n[r]: <z/d e.png> 'title'\n[s]:\n   z/f.md#frag\n\n```\n[t]: code.md\n```\n"
    );
}

#[test]
fn a_destination_with_escapes_or_entities_is_offered_as_written_or_not_at_all() {
    // The callback is given the bytes of the file; a destination the parser reads differently
    // from its bytes (an entity, a backslash escape) is never offered, so it is never mangled.
    let text = "[a](x&amp;y.md) [b](x\\_y.md) [c](ok.md)\n";
    assert_eq!(seen(text), vec!["ok.md"]);
}

#[test]
fn front_matter_and_a_bom_do_not_confuse_the_offsets() {
    let text = "\u{feff}---\nlink: [no](fm.md)\n---\n[yes](a.md)\n";
    assert_eq!(seen(text), vec!["a.md"]);
    assert_eq!(swap(text, "a.md", "b.md").unwrap(), text.replace("(a.md)", "(b.md)"));
}

#[test]
fn several_links_on_one_line_are_all_rewritten_with_multibyte_text_around() {
    let text = "é [x](a.md) 日本 [y](a.md#f) 😀 [z](keep.md)\n";
    let out = rewrite_link_destinations(text, 100, &mut |d| d.strip_prefix("a.md").map(|rest| format!("sub/a.md{rest}"))).unwrap().unwrap();
    assert_eq!(out, "é [x](sub/a.md) 日本 [y](sub/a.md#f) 😀 [z](keep.md)\n");
}

#[test]
fn a_new_destination_is_fitted_to_where_it_stands() {
    let text = "[a](x.md) [b](<y z.md>) [c](p(1).md)\n";
    assert_eq!(swap(text, "x.md", "with space.md").unwrap(), "[a](<with space.md>) [b](<y z.md>) [c](p(1).md)\n", "brackets are added when needed");
    assert_eq!(swap(text, "y z.md", "other name.md").unwrap(), text.replace("y z.md", "other name.md"));
    assert_eq!(swap(text, "p(1).md", "q(2).md").unwrap(), text.replace("p(1).md", "q(2).md"), "balanced parentheses stand");
    assert_eq!(swap(text, "x.md", "a>b.md"), None, "a destination that cannot be written is not written");
    assert_eq!(swap(text, "x.md", "a\nb.md"), None);
}

#[test]
fn too_many_links_are_refused_not_truncated() {
    let text = "[a](a.md) ".repeat(11);
    assert_eq!(rewrite_link_destinations(&text, 10, &mut |_| None), Err(TooManyLinks));
    assert!(rewrite_link_destinations(&text, 11, &mut |_| None).is_ok());
}

#[test]
fn destinations_lists_what_the_rewrite_would_offer_and_what_it_leaves_alone() {
    let text = "[a](a.md) ![i](img.png) [r][ref] [e](a&amp;b.md)\n\n```\n[code](c.md)\n```\n\n[ref]: d.md\n";
    let found = notecraft_md::links::destinations(text, 100).unwrap();
    let offered: Vec<&str> = found.iter().filter(|d| d.offered).map(|d| d.dest.as_str()).collect();
    let left: Vec<&str> = found.iter().filter(|d| !d.offered).map(|d| d.dest.as_str()).collect();
    assert_eq!(offered, ["a.md", "img.png", "d.md"], "inline links, images and definitions");
    assert_eq!(left, ["a&b.md"], "a destination read differently from its bytes");
    assert!(!left.contains(&"c.md"), "code is not a link");
    assert_eq!(notecraft_md::links::destinations(&"[a](a.md) ".repeat(11), 10), Err(TooManyLinks));
}

#[test]
fn hostile_text_never_panics() {
    for text in ["[", "[](", "[a](", "[a](<", "[a](<b", "[a]( b", "[a](b \"", "](x.md)", "[[[[[[[[a](b.md)", "\u{feff}", "[a](\u{0}.md)", "[é](é.md)"]
    {
        let _ = rewrite_link_destinations(text, 100, &mut |d| Some(format!("{d}x")));
    }
    let deep = "[".repeat(10_000) + "a" + &"](b.md)".repeat(10_000);
    let _ = rewrite_link_destinations(&deep, 100_000, &mut |_| None);
}

#[test]
fn links_after_rule_lines_in_a_quote_are_seen_and_rewritten() {
    // A `---` pair further down was read as metadata and hid what stood between.
    for source in ["> ---\n>\n> [B](b.md)\n\n---\n", "---\ntitle: t\n---\n\n> ---\n>\n> [B](b.md)\n\n---\n", "a\n\n---\n[B](b.md)\n---\n"] {
        assert_eq!(text_links(source, 10).unwrap().len(), 1, "{source:?}");
        assert_eq!(destinations(source, 10).unwrap().len(), 1, "{source:?}");
        let moved = rewrite_link_destinations(source, 10, &mut |_| Some("c.md".to_string())).unwrap();
        assert_eq!(moved, Some(source.replace("b.md", "c.md")), "{source:?}");
    }
    // The front matter at the head is still no text.
    assert_eq!(text_links("---\nx: \"[B](b.md)\"\n---\n", 10).unwrap(), []);
}

#[test]
fn links_in_a_toggle_title_are_links() {
    let toggle = |title: &str| format!("<details>\n<summary>{title}</summary>\n\n</details>\n");
    for (title, dest) in [
        ("[B](b.md)", "b.md"),
        ("see [B](b.md) &lt;now> & then", "b.md"),
        ("[B](&lt;b c.md>)", "b c.md"),
        ("- [B](b.md)", "b.md"),
        ("    [B](b.md)", "b.md"),
    ] {
        for source in
            [toggle(title), format!("> {}", toggle(title).replace('\n', "\n> ")), format!("- a\n\n  {}", toggle(title).replace('\n', "\n  "))]
        {
            let links = text_links(&source, 10).unwrap();
            assert_eq!(links.iter().map(|l| (l.dest.as_str(), l.text.as_deref())).collect::<Vec<_>>(), [(dest, Some("B"))], "{source:?}");
            assert_eq!(destinations(&source, 10).unwrap().iter().map(|d| (d.dest.as_str(), d.offered)).collect::<Vec<_>>(), [(dest, true)]);
            let moved = rewrite_link_destinations(&source, 10, &mut |_| Some("d/e.md".to_string())).unwrap().unwrap();
            assert_eq!(moved, source.replace(if dest == "b c.md" { "b c.md" } else { "b.md" }, "d/e.md"), "{source:?}");
            let renamed = retitle_links(&source, 10, "A < B &amp; C", &mut |_| true).unwrap();
            let renamed = renamed.text.unwrap();
            assert_eq!(text_links(&renamed, 10).unwrap()[0].text.as_deref(), Some("A < B &amp; C"), "{renamed:?}");
            // The title stays a title: the block is still a toggle.
            let at = renamed.find("<details>").unwrap();
            let summary = renamed[at..].lines().nth(1).unwrap();
            assert!(
                !summary.trim_start_matches([' ', '>']).trim_start_matches("<summary>").trim_end_matches("</summary>").contains('<'),
                "{renamed:?}"
            );
        }
    }
    // A reference link in a title finds its definition further down.
    let source = format!("{}\n[r]: b.md\n", toggle("[B][r]"));
    assert_eq!(text_links(&source, 10).unwrap().iter().map(|l| l.dest.as_str()).collect::<Vec<_>>(), ["b.md"]);
}

/// A toggle title is HTML: what a rewrite puts there is written so that the title still reads as
/// one, and a destination with a character reference is rewritten like any other.
#[test]
fn a_link_in_a_toggle_title_is_rewritten_as_a_title_is_written() {
    let toggle = |dest: &str| format!("<details>\n<summary>see [B]({dest}) now</summary>\n\nx\n\n</details>\n");
    let out = swap(&toggle("b.md"), "b.md", "My notes/b.md").unwrap();
    assert_eq!(out, toggle("&lt;My notes/b.md>"));
    assert_eq!(swap(&out, "My notes/b.md", "b.md").unwrap(), toggle("&lt;b.md>"));
    let out = swap(&toggle("b.md"), "b.md", "R&D/b.md").unwrap();
    assert_eq!(destinations(&out, 10).unwrap()[0].dest, "R&D/b.md", "{out}");
    assert_eq!(swap(&toggle("R&amp;D/b.md"), "R&D/b.md", "b.md").unwrap(), toggle("b.md"));
}
