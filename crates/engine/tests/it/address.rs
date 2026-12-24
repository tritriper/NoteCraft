//! Which addresses open (SPEC §5.1.5, AT-L1-09-f): one rule, on the address as a browser would
//! read it, so no spelling of a refused scheme gets through.

use notecraft_engine::{Address, address};

#[test]
fn web_mail_and_workspace_links_open_other_schemes_ask() {
    for dest in ["http://a.example", "https://a.example/x?y#z", " HTTPS://a.example ", "mailto:a@b.example"] {
        assert!(matches!(address(dest), Address::Open(_)), "{dest}");
    }
    for dest in ["tel:+3312", "other-app://do/it", "ftp://a.example", "a+b.c-d:x"] {
        assert_eq!(address(dest), Address::Ask(dest.to_string()), "{dest}");
    }
    for dest in ["b.md", "../x/data.csv", "#top", "www.a.example", "//a.example/x", "a b:c", "%68ttps://a.example"] {
        assert_eq!(address(dest), Address::Local, "{dest}");
    }
    assert_eq!(address("\u{1} ht\ttps://a.example\n"), Address::Open("https://a.example".to_string()));
}

#[test]
fn at_l1_09_f_no_spelling_of_a_refused_scheme_opens() {
    for dest in [
        "javascript:alert(1)",
        "JaVaScRiPt:alert(1)",
        "  javascript:alert(1)",
        "\u{1}\u{2}javascript:alert(1)",
        "java\tscr\nipt:alert(1)",
        "java script :alert(1)",
        "&#106;avascript:alert(1)",
        "&#x6A;avascript&colon;alert(1)",
        "javascript&#58alert(1)",
        "java&Tab;script:alert(1)",
        "%6Aavascript:alert(1)",
        "javascript%3Aalert(1)",
        "%256Aavascript:alert(1)",
        "vbscript:x",
        "data:text/html,<b>",
        "DATA:x",
        "file:///etc/passwd",
        "File:x",
        "%66ile:x",
        "C:\\Windows\\x.exe",
    ] {
        assert_eq!(address(dest), Address::Never, "{dest:?}");
    }
    // Hostile input is answered, however long.
    for dest in ["&#".repeat(10_000), "%".repeat(10_000), "&#99999999999999999999;:".to_string(), ":".to_string(), String::new()] {
        address(&dest);
    }
}
