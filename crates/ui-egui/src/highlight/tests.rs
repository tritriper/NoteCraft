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

/// A mebibyte of each thing that starts a token: a search started again at each of them would take
/// minutes, so a test that ends is the proof. One test for each language keeps each one short.
fn mebibytes(language: &str, starts: &[&str]) {
    for start in ["a ", "é"].iter().chain(starts) {
        sound(language, &start.repeat((1 << 20) / start.len()));
    }
}

macro_rules! sweeps {
    ($($name:ident: $language:literal, $starts:expr;)*) => {$(
        #[test]
        fn $name() {
            mebibytes($language, &$starts);
        }
    )*};
}

sweeps! {
    a_mebibyte_of_rust: "rust", ["//", "/*", "\"", "'", "'\\", "r#", "r\"", "br#\"", "1.", "0x"];
    a_mebibyte_of_python: "python", ["#", "\"\"\"", "'''", "\"", "'", "rb", "rb'", "1."];
    a_mebibyte_of_javascript: "js", ["//", "/*", "\"", "'", "`", "/", "= /[", "(/[", "return /[", "</", "/>", "\\/*", "$", "1.", "a/*", "(/>"];
    a_mebibyte_of_typescript: "ts", ["//", "/*", "\"", "'", "`", "(/[", "typeof /", "</a>", "$"];
    a_mebibyte_of_json: "json", ["\"", "\"a\"", "1e+", "{[", "true "];
    a_mebibyte_of_yaml: "yaml", ["- ", "- - ", "-\n", "\n- ", "k: ", ": ", "\"", "'", "\n'", "\"a\": ", "#", " #", "[", "{", ", ", "&a ", "!t "];
    a_mebibyte_of_toml: "toml", ["[", "[[", "]", "\n[", "\"\"\"", "'''", "\"", "'", "#", "=", "k=", "\"a\"", "{", "\\"];
    a_mebibyte_of_markdown: "md", ["#", "# ", "`", "``", "` `` ", "```", "\n```", "~~~", "<!--", "<!--\n-->", "\\"];
    a_mebibyte_of_shell: "sh", ["#", "\"", "'", "`", "$'", "<<E ", "<<E\n", "<<\\E\n", "<<'", "<<<", "((", "))", "$$", "$", "\\", "-"];
    a_mebibyte_of_html: "html", ["<", "</", "<!", "<!--", "<a ", "<a b=", "<a b='", "<a b=\"", "<a b='\n", "<script>", "<script></", "<style>", "="];
    a_mebibyte_of_css: "css", ["/*", "\"", "'", "@", "#", "{", "}", "a{b:", "{#", "{#a ", "{a ", "--", "-", "-1", "!"];
    a_mebibyte_of_sql: "sql", ["--", "/*", "'", "\"", "`", "'\\'", "\\'a"];
    a_mebibyte_of_c: "c", ["//", "/*", "\"", "'", "#", "\n#", "1'", "0x"];
    a_mebibyte_of_cpp: "cpp", ["//", "/*", "\"", "'", "#", "R\"", "R\"(", "R\"x(\n", "1'"];
}

#[test]
fn a_quote_in_yaml_opens_a_string_only_where_a_value_starts() {
    let code = "title: Best of the '90s\ncount: say \"hi\nok: true";
    has("yaml", code, Kind::Text, &[]);
    has("yaml", code, Kind::Key, &["title", "count", "ok"]);
    has("yaml", code, Kind::Keyword, &["true"]);
    let code = "- 'a'\n  \"b\"\nc: &x \"d\"\ne: [f, 'g', {h: 'i'}]\nj: k, 'l\nm:\n  'n'";
    has("yaml", code, Kind::Text, &["'a'", "\"b\"", "\"d\"", "'g'", "'i'", "'n'"]);
    // One left open colours its line only.
    let code = "a: 'open\nb: 1";
    has("yaml", code, Kind::Text, &["'open"]);
    has("yaml", code, Kind::Key, &["a", "b"]);
}

#[test]
fn shell_backslashed_here_documents_and_dollar_quotes_end_where_they_should() {
    let code = "cat <<\\EOF\nit's\nEOF\nexit $'it\\'s'\nexit";
    has("sh", code, Kind::Text, &["it's\n", "$'it\\'s'"]);
    has("sh", code, Kind::Keyword, &["exit", "exit"]);
    // A shift that looks like a here-document that never ends is not one.
    has("sh", "let x=1<<n\nexit 'a'", Kind::Keyword, &["exit"]);
    has("sh", "let x=1<<n\nexit 'a'", Kind::Text, &["'a'"]);
}

#[test]
fn a_word_that_only_holds_a_keyword_is_not_one() {
    has("sh", "echo $time ${local}\ngit config --local", Kind::Keyword, &[]);
    has("js", "let $this = a$if", Kind::Keyword, &["let"]);
}

#[test]
fn javascript_regular_expressions_after_keywords_and_jsx_tags() {
    let code = "return /[`~]/.test(s); // c";
    has("js", code, Kind::Text, &["/[`~]/"]);
    has("js", code, Kind::Comment, &["// c"]);
    let code = "return /\\/*$/.test(p);\nif (a) /\\/*/;\nlet b";
    has("js", code, Kind::Comment, &[]);
    has("js", code, Kind::Keyword, &["return", "if", "let"]);
    has("tsx", "<li>{a}</li><li>{b}</li>\n<A x={1} /> <B y={2} />", Kind::Text, &[]);
}

#[test]
fn toml_array_lines_are_not_table_headers() {
    let code = "a = [\n  [1, 2],\n  [3, 4],\n]\n[t]";
    has("toml", code, Kind::Heading, &["[t]"]);
    has("toml", code, Kind::Number, &["1", "2", "3", "4"]);
}

#[test]
fn css_custom_and_prefixed_properties_are_keys_and_an_id_is_not_a_colour() {
    let code = ":root { --main-color: red; -webkit-box-shadow: none }";
    has("css", code, Kind::Key, &["--main-color", "-webkit-box-shadow"]);
    let code = "@media print {\n #main {}\n #add,\n a { color: #add; margin: -2px }\n}";
    has("css", code, Kind::Number, &["#add", "2px"]);
}

#[test]
fn doubtful_openings_do_not_colour_the_rest_of_the_block() {
    has("md", "```x``` is inline\n# T", Kind::Heading, &["# T"]);
    has("md", "a <!-- b\n# T", Kind::Heading, &["# T"]);
    has("md", "a <!-- b\n# T", Kind::Comment, &[]);
    has("sql", "'O\\'Brien' from 'C:\\' as", Kind::Text, &["'O\\'Brien'", "'C:\\'"]);
    has("html", "<a b='x>\n<p>", Kind::Tag, &["<a", "<p"]);
}

#[test]
fn a_span_does_not_end_inside_a_character_as_drawn() {
    has("yaml", "a: 1\u{fe0f}\u{20e3} x", Kind::Number, &["1\u{fe0f}\u{20e3}"]);
}

#[test]
fn too_many_pieces_are_drawn_plain_and_a_galley_is_built_once() {
    let mut cache = Cache::default();
    assert!(!cache.of(Language::Rust, &"1 ".repeat(SPANS_MAX)).is_empty());
    assert!(cache.of(Language::Rust, &"1 ".repeat(SPANS_MAX + 1)).is_empty());
    let ctx = egui::Context::default();
    let mut galleys = Vec::new();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        for text in ["1", "2"] {
            galleys.push(ui.painter().layout_no_wrap(text.to_owned(), egui::FontId::monospace(10.0), Color32::WHITE));
        }
    });
    output.textures_delta.clear();
    let (plain, other) = (galleys.first().unwrap(), galleys.last().unwrap());
    let mut builds = 0;
    let mut draw = |plain: &Arc<Galley>, ink| {
        cache.drawn(Language::Rust, plain, [ink; 7], 0..1, |_| {
            builds += 1;
            Arc::clone(plain)
        });
        cache.next_frame();
    };
    draw(plain, Color32::RED);
    draw(plain, Color32::RED);
    draw(plain, Color32::BLUE);
    draw(other, Color32::BLUE);
    assert_eq!(builds, 3, "once, then for a new theme and a new text");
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
    let kept = Arc::downgrade(&first);
    drop(first);
    cache.next_frame();
    cache.next_frame();
    assert!(kept.upgrade().is_none(), "what is no longer drawn is forgotten");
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
                    assert!(ratio >= text_contrast_min(contrast), "{kind:?} {ratio} {mode:?} {contrast:?} {}", theme.id.as_str());
                }
            }
        }
    }
}

#[test]
fn a_regular_expression_can_start_with_a_closing_angle_and_a_path_opens_no_comment() {
    has("js", "s.replace(/>/g, '&gt;').replace(/</g, `</b>`);", Kind::Text, &["/>/g", "'&gt;'", "/</g", "`</b>`"]);
    has("tsx", "<A x={1} /> <B/>", Kind::Text, &[]);
    has("tsx", "<p>Edit src/*.ts</p>\nconst a = 1;", Kind::Comment, &[]);
    has("tsx", "<p>Edit src/*.ts</p>\nconst a = 1;", Kind::Keyword, &["const"]);
    has("js", "a/* b */ + c /* open", Kind::Comment, &["/* b */", "/* open"]);
}
