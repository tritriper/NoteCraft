//! US-L1-23: HTML of the clipboard to Markdown, and Markdown to HTML for other programs.
use std::time::{Duration, Instant};

use notecraft_md::{Document, from_html, to_html};

fn md(html: &str) -> String {
    from_html(html, &|address| address.contains("refused"))
}

#[test]
fn each_element_becomes_the_block_it_is() {
    for (html, markdown) in [
        ("<h1>One</h1><h3>Three</h3><h5>Five</h5>", "# One\n\n### Three\n\n### Five"),
        ("<p>a <b>b</b> <em>c</em> <s>d</s> <code>e*f</code></p><p>g</p>", "a **b** *c* ~~d~~ `e*f`\n\ng"),
        ("<a href='https://example.org/a_(b)'>x</a> <a href='#top'>y</a> <a href='refused:z'>z</a>", "[x](https://example.org/a_%28b%29) y z"),
        ("<ul><li>a<ul><li>b</li></ul></li><li>c</ul>", "- a\n  - b\n- c"),
        ("<ol><li><p>a</p><p>more</p></li><li>b</li></ol>", "1. a\n\n   more\n1. b"),
        ("<ul><li><input type=checkbox checked> done<li><input type='checkbox'> not</ul>", "- [x] done\n- [ ] not"),
        ("<blockquote><p>a</p><ul><li>b</li></ul></blockquote>", "> a\n>\n> - b"),
        ("<pre><code class='hljs language-rust'>\nlet a = 1 &lt; 2;\n\n  b\n</code></pre>", "```rust\nlet a = 1 < 2;\n\n  b\n```"),
        ("a<hr>b", "a\n\n---\n\nb"),
        ("<table><thead><tr><th>A<th>B|</thead><tr><td>1<td><p>x</p><p>y</p></table>", "| A | B\\| |\n| --- | --- |\n| 1 | x y |"),
        ("<table><tr><td><p>only</p><p>layout</p></td></tr></table>", "only layout"),
        ("one<br>two<br><br>three", "one\ntwo\n\nthree"),
        ("<img src='https://example.org/a.png' alt='A plan'><img src='data:x' alt='B'><img src='c.png'>", "[A plan](https://example.org/a.png)B"),
        ("<div>a</div><div>b<span style='font-weight:700'>c</span></div>", "a\n\nb**c**"),
        ("<b style='font-weight:normal'><p>plain</p></b>", "plain"),
        ("<style>p{}</style><script>x</script><!-- c --><p hidden>h</p><p style='display: none'>n<p>i</p></p>shown", "shown"),
        ("  a \n\n b&nbsp;&amp;&lt;i&gt; ", "a b\u{a0}&amp;\\<i>"),
        ("# not a heading<p>1. nor a list</p><p>*x* [y](z)</p>", "\\# not a heading\n\n1\\. nor a list\n\n\\*x\\* \\[y\\](z)"),
        ("<li>alone</li>", "- alone"),
        ("", ""),
    ] {
        let got = md(html);
        // What counts is what it says: compared as HTML, for the writer has a choice of escapes.
        assert_eq!(to_html(&got), to_html(markdown), "{html}\n{got}");
    }
}

#[test]
fn what_is_copied_as_html_comes_back_as_it_was() {
    let page = "# Head **one**\n\nText *it* ~~s~~ `c` [w](https://example.org)\n\n- a\n  - b\n- [x] c\n\n1. n\n\n> q\n>\n> r\n\n```rust\nlet x;\n```\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n---\n\nlast";
    assert_eq!(to_html(&md(&to_html(page))), to_html(page));
    let other = to_html(
        "[in](../page.md) ![alt](x.png) <b onclick='x'>raw</b>\n\n<script>alert(1)</script>\n\n<details>\n<summary>title</summary>\n\nbody\n\n</details>",
    );
    for gone in ["page.md", "x.png", "onclick", "script", "alert"] {
        assert!(!other.contains(gone), "{gone}: {other}");
    }
    for kept in ["in", "alt", "raw", "title", "body"] {
        assert!(other.contains(kept), "{kept}: {other}");
    }
}

#[test]
fn hostile_html_costs_its_size_and_gives_markdown_that_reads() {
    let big = 200_000;
    let start = Instant::now();
    for part in [
        "<",
        "<a",
        "<b>",
        "</b>",
        "<div>",
        "<ul><li>",
        "<blockquote>",
        "<table><tr><td>",
        "<li>",
        "<td>",
        "<pre>",
        "&",
        "&amp;",
        "<br>",
        "<i><b></i>",
        "<a href='https://e.org'>x",
        "<!--",
        "<p hidden>",
        "*",
        "`",
        "\\",
        "[",
        "|",
        "<h1>",
        "<input type=checkbox>",
        "a ",
        "\u{0}",
        "é",
        "<img src=https://e.org alt=x>",
    ] {
        let html = part.repeat(big / part.len());
        let got = md(&html);
        assert!(got.len() <= 8 * big, "{part}: {}", got.len());
        Document::parse(&got);
    }
    assert!(start.elapsed() < Duration::from_secs(60), "{:?}", start.elapsed());
}
