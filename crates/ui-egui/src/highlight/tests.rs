use craft_theme::{Appearance, ColorToken, Contrast, Mode, Size, TextSize, builtins, contrast_ratio, resolve, text_contrast_min};

use super::*;

/// The words coloured as `kind` in `code`.
fn of(language: &str, code: &str, kind: Kind) -> Vec<String> {
    let language = Language::named(language).unwrap();
    spans(language, code).into_iter().filter(|s| s.1 == kind).map(|s| code[s.0].to_owned()).collect()
}

#[track_caller]
fn has(language: &str, code: &str, kind: Kind, words: &[&str]) {
    assert_eq!(of(language, code, kind), words, "{language} {kind:?} in {code:?}");
}

#[test]
fn rust_tells_comments_strings_characters_numbers_and_keywords_apart() {
    let code = "fn f<'a>(x: &'a str) -> u8 { /* a /* b */ c */ let c = '\\''; r#\"q\"q\"#; b\"z\"; 'x'; 1.5e-3; 0..2 } // end";
    has("rs", code, Kind::Keyword, &["fn", "let"]);
    has("rust", code, Kind::Comment, &["/* a /* b */ c */", "// end"]);
    has("rust", code, Kind::Text, &["'\\''", "r#\"q\"q\"#", "\"z\"", "'x'"]);
    has("rust", code, Kind::Number, &["1.5e-3", "0", "2"]);
}

#[test]
fn python_has_long_strings_and_string_prefixes() {
    let code = "def f():  # c\n    \"\"\"doc\n# not a comment\"\"\"\n    return rb'a\\'b' or None";
    has("py", code, Kind::Keyword, &["def", "return", "or", "None"]);
    has("python", code, Kind::Comment, &["# c"]);
    has("python", code, Kind::Text, &["\"\"\"doc\n# not a comment\"\"\"", "rb'a\\'b'"]);
}

#[test]
fn javascript_and_typescript_read_templates_and_regular_expressions() {
    let code = "const a = `x\n${y}`; let r = /['\"]\\//g, d = a / 2 / 1; // c";
    has("js", code, Kind::Keyword, &["const", "let"]);
    has("javascript", code, Kind::Text, &["`x\n${y}`", "/['\"]\\//g"]);
    has("javascript", code, Kind::Number, &["2", "1"]);
    has("javascript", code, Kind::Comment, &["// c"]);
    has("ts", "interface A { b: string }", Kind::Keyword, &["interface", "string"]);
    has("js", "interface", Kind::Keyword, &[]);
}

#[test]
fn json_tells_names_from_values() {
    let code = "{\"a\": [\"b\", -1.5, true, null]}";
    has("json", code, Kind::Key, &["\"a\""]);
    has("json", code, Kind::Text, &["\"b\""]);
    has("json", code, Kind::Number, &["1.5"]);
    has("json", code, Kind::Keyword, &["true", "null"]);
}

#[test]
fn yaml_has_keys_and_an_apostrophe_in_a_plain_value_opens_nothing() {
    let code = "a: don't # c\n- b c: \"d\"\n\"e\": http://x#y\nf: [ 'g', true, 2 ]";
    has("yml", code, Kind::Key, &["a", "b c", "\"e\"", "f"]);
    has("yaml", code, Kind::Comment, &["# c"]);
    has("yaml", code, Kind::Text, &["\"d\"", "'g'"]);
    has("yaml", code, Kind::Keyword, &["true"]);
    has("yaml", code, Kind::Number, &["2"]);
}

#[test]
fn toml_has_tables_keys_and_long_strings() {
    let code = "[a.b] # c\nk-1 = '''x\ny''' \n\"q k\" = 1979-05-27\nz = false";
    has("toml", code, Kind::Heading, &["[a.b]"]);
    has("toml", code, Kind::Key, &["k-1", "\"q k\"", "z"]);
    has("toml", code, Kind::Text, &["'''x\ny'''"]);
    has("toml", code, Kind::Keyword, &["false"]);
    has("toml", code, Kind::Comment, &["# c"]);
}

#[test]
fn markdown_has_headings_code_and_comments() {
    let code = "# Title `x`\ntext `a``b` and \\` not <!-- c\nd -->\n```\n# in code\n```\n## Two";
    has("md", code, Kind::Heading, &["# Title `x`", "## Two"]);
    has("markdown", code, Kind::Text, &["`a``b`", "```", "# in code", "```"]);
    has("markdown", code, Kind::Comment, &["<!-- c\nd -->"]);
}

#[test]
fn shell_has_quotes_comments_and_here_documents() {
    let code = "if [ $# -gt 0 ]; then echo \"a # b\" 'c\\' \\' # d\ncat <<-EOF >f\nit's text\n\tEOF\nfi; x=$((1<<y))\necho done-it";
    has("sh", code, Kind::Keyword, &["if", "then", "fi"]);
    has("bash", code, Kind::Comment, &["# d"]);
    has("shell", code, Kind::Text, &["\"a # b\"", "'c\\'", "it's text\n"]);
}

#[test]
fn html_has_tags_attributes_values_comments_and_leaves_script_text_alone() {
    let code = "<a href=\"x\" id=y>don't < 2</a><!-- c --><script>if (a<b) x='<p>'</script>";
    has("htm", code, Kind::Tag, &["<a", "</a", "<script", "</script"]);
    has("html", code, Kind::Key, &["href", "id"]);
    has("html", code, Kind::Text, &["\"x\"", "y"]);
    has("html", code, Kind::Comment, &["<!-- c -->"]);
}

#[test]
fn css_has_at_rules_properties_colours_and_units() {
    let code = "@media print { a:hover { color: #fff; margin-top: -2px !important } } /* c */ // not one";
    has("css", code, Kind::Keyword, &["@media", "important"]);
    has("css", code, Kind::Key, &["color", "margin-top"]);
    has("css", code, Kind::Number, &["#fff", "2px"]);
    has("css", code, Kind::Comment, &["/* c */"]);
}

#[test]
fn sql_keywords_are_read_in_any_case() {
    let code = "SELECT a FROM t where b = 'it''s -- no' -- yes";
    has("sql", code, Kind::Keyword, &["SELECT", "FROM", "where"]);
    has("sql", code, Kind::Text, &["'it'", "'s -- no'"]);
    has("sql", code, Kind::Comment, &["-- yes"]);
}

#[test]
fn c_and_cpp_have_directives_raw_strings_and_digit_separators() {
    let code = "#include <a.h>\nint x = 'c'; /* y */ class";
    has("c", code, Kind::Keyword, &["#include", "int"]);
    has("h", code, Kind::Text, &["'c'"]);
    has("c", code, Kind::Comment, &["/* y */"]);
    let code = "class A { auto s = R\"d(a)\" )d\"; int n = 1'000'000; };";
    has("c++", code, Kind::Keyword, &["class", "auto", "int"]);
    has("cpp", code, Kind::Text, &["R\"d(a)\" )d\""]);
    has("cpp", code, Kind::Number, &["1'000'000"]);
}

#[test]
fn an_info_string_names_its_language_by_its_first_word_and_others_are_plain() {
    assert_eq!(Language::named("Rust ignore"), Some(Language::Rust));
    assert_eq!(Language::named("py,linenos"), Some(Language::Python));
    for info in ["", "   ", "klingon", "rustic", &"r".repeat(10_000)] {
        assert_eq!(Language::named(info), None, "{info}");
    }
}

const LANGUAGES: [&str; 14] = ["rust", "python", "js", "ts", "json", "yaml", "toml", "md", "sh", "html", "css", "sql", "c", "cpp"];

#[track_caller]
fn sound(language: &str, code: &str) {
    let mut at = 0;
    for (range, _) in spans(Language::named(language).unwrap(), code) {
        assert!(range.start >= at && range.end > range.start, "{language}: {range:?} after {at} in {:?}", code.get(..80));
        assert!(code.get(range.clone()).is_some(), "{language}: {range:?} is not on character borders");
        at = range.end;
    }
}

#[test]
fn hostile_texts_give_ordered_spans_on_character_borders() {
    // Every class of byte, and the openings of everything, never closed.
    let bits = [
        "\0", "\u{1}", "\r", "\n", "\t", " ", "a", "Z", "0", "9", ".", "é", "€", "𝄞", "\u{2028}", "\u{202e}", "\"", "'", "`", "\\", "/", "*", "#",
        "-", "<", ">", "!", "=", ":", "[", "]", "{", "}", "(", ")", "@", "$", "&", "|", "~", "_", ";", ",", "?", "%", "^", "+", "/*", "*/", "//",
        "<!--", "-->", "\"\"\"", "'''", "r#\"", "R\"x(", "<<E", "<<'", "$((", "0x", "1e+", "```", "<a ", "</", "<script>", "'\\u{", "= /[", "- ",
    ];
    for language in LANGUAGES {
        for a in bits {
            sound(language, &a.repeat(64));
            for b in bits {
                sound(language, &format!("{a}{b}{a}é{b}"));
                sound(language, &format!("x: {a}\n{b}<<E\n{a}"));
            }
        }
    }
}

#[test]
fn a_mebibyte_on_one_line_is_read_in_one_pass() {
    // Each of these would take minutes if a failed search were started again at each position.
    // Each text in the language whose search it would start again.
    let texts = [
        ("rust", "a "),
        ("rust", "r#"),
        ("rust", "/*"),
        ("rust", "'"),
        ("js", "= /["),
        ("js", "(/["),
        ("md", "`"),
        ("md", "` `` "),
        ("sh", "<<E "),
        ("sh", "\""),
        ("html", "<a b='"),
        ("html", "<"),
        ("html", "<script></"),
        ("yaml", "k: "),
        ("toml", "\\"),
        ("cpp", "R\""),
        ("css", "a{b:"),
        ("json", "\"a\""),
        ("sql", "é"),
    ];
    for (language, bit) in texts {
        sound(language, &bit.repeat((1 << 20) / bit.len()));
    }
}

#[test]
fn a_text_is_read_once_for_as_long_as_it_is_drawn() {
    let mut cache = Cache::default();
    let (a, b) = ("fn a() {}\n".repeat(5_000), "fn b() {}");
    let first = cache.of(Language::Rust, &a);
    cache.of(Language::Rust, b);
    cache.next_frame();
    // Another block is edited: the long one is not read again.
    cache.of(Language::Rust, "fn b2() {}");
    assert!(Arc::ptr_eq(&first, &cache.of(Language::Rust, &a)));
    assert!(!Arc::ptr_eq(&first, &cache.of(Language::Cpp, &a)), "the language is part of the key");
    cache.next_frame();
    cache.next_frame();
    assert!(!Arc::ptr_eq(&first, &cache.of(Language::Rust, &a)), "what is no longer drawn is forgotten");
}

#[test]
fn every_kind_has_the_contrast_of_text_on_the_background_of_code_in_every_appearance() {
    for theme in builtins() {
        for mode in [Mode::Light, Mode::Dark] {
            for contrast in [Contrast::Standard, Contrast::High] {
                let appearance = Appearance { mode, contrast, size: Size::Compact, text_size: TextSize::Small, reduced_motion: false };
                let tokens = resolve(theme, appearance, None).tokens;
                let surface = tokens.color(ColorToken::SurfaceSunken);
                for (kind, colour) in KINDS.iter().zip(inks(|t| tokens.color(t), contrast)) {
                    let ratio = contrast_ratio(Rgba::rgb(colour.r(), colour.g(), colour.b()), surface);
                    assert!(ratio >= text_contrast_min(contrast) - 0.05, "{kind:?} {ratio} {mode:?} {contrast:?} {}", theme.id.as_str());
                }
            }
        }
    }
}
