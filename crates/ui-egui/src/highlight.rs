//! Colours of code blocks (SPEC §5.1.4, F-BL-07): a small tokenizer of our own, one table per
//! language, and the colour of each kind from the theme. Only the colour changes: the text, its
//! font and so its widths are those of the plain block, and nothing depends on the colour.
//!
//! The keyword lists are written from each language's own reference. The tokenizer is linear and
//! never panics, whatever the text: every position it keeps is a character border.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use craft_theme::{ColorToken, Contrast, Rgba, ensure_contrast, text_contrast_min};
use egui::{Color32, Galley, Pos2, Rect, Ui};

use crate::app::NotecraftApp;
use crate::editor::{Block, BlockType};

/// What a piece of code is. Text that is none of these stays in the block's own colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Comment,
    /// A string or a character.
    Text,
    Number,
    Keyword,
    /// The name of a value: JSON, YAML, TOML, a CSS property, an HTML attribute.
    Key,
    Tag,
    Heading,
}

const KINDS: [Kind; 7] = [Kind::Comment, Kind::Text, Kind::Number, Kind::Keyword, Kind::Key, Kind::Tag, Kind::Heading];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Language {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Json,
    Yaml,
    Toml,
    Markdown,
    Shell,
    Html,
    Css,
    Sql,
    C,
    Cpp,
}

impl Language {
    /// The language an info string names, by its first word; none is shown as plain text.
    pub(crate) fn named(info: &str) -> Option<Self> {
        let word = info.trim_start().split(|c: char| c.is_whitespace() || c == ',' || c == '{').next()?;
        if word.len() > 16 {
            return None;
        }
        Some(match word.to_ascii_lowercase().as_str() {
            "rust" | "rs" => Self::Rust,
            "python" | "py" | "python3" => Self::Python,
            "javascript" | "js" | "jsx" | "mjs" | "cjs" => Self::JavaScript,
            "typescript" | "ts" | "tsx" => Self::TypeScript,
            "json" => Self::Json,
            "yaml" | "yml" => Self::Yaml,
            "toml" => Self::Toml,
            "markdown" | "md" => Self::Markdown,
            "shell" | "sh" | "bash" | "zsh" => Self::Shell,
            "html" | "htm" => Self::Html,
            "css" => Self::Css,
            "sql" => Self::Sql,
            "c" | "h" => Self::C,
            "cpp" | "c++" | "cxx" | "cc" | "hpp" => Self::Cpp,
            _ => return None,
        })
    }

    fn table(self) -> &'static Table {
        match self {
            Self::Rust => &RUST,
            Self::Python => &PYTHON,
            Self::JavaScript => &JAVASCRIPT,
            Self::TypeScript => &TYPESCRIPT,
            Self::Json => &JSON,
            Self::Yaml => &YAML,
            Self::Toml => &TOML,
            Self::Markdown => &MARKDOWN,
            Self::Shell => &SHELL,
            Self::Html => &HTML,
            Self::Css => &CSS,
            Self::Sql => &SQL,
            Self::C => &C,
            Self::Cpp => &CPP,
        }
    }
}

/// A string: what opens it also closes it.
struct Quote {
    mark: &'static str,
    /// A backslash keeps the next character from closing it.
    escape: bool,
    /// It goes on over line ends; if not, a line end closes it.
    lines: bool,
}

const fn quote(mark: &'static str, escape: bool, lines: bool) -> Quote {
    Quote { mark, escape, lines }
}

/// The comment marks, string marks and keywords of a language. Longer marks come first.
struct Table {
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    /// Block comments hold block comments.
    nested: bool,
    quotes: &'static [Quote],
    keywords: &'static [&'static str],
    /// Keywords are read without regard to case.
    any_case: bool,
    /// Characters that are part of a word besides letters, digits and `_`.
    word: &'static [char],
    numbers: bool,
}

const PLAIN: Table = Table { line: &[], block: None, nested: false, quotes: &[], keywords: &[], any_case: false, word: &[], numbers: true };
const SLASHES: Table = Table { line: &["//"], block: Some(("/*", "*/")), ..PLAIN };

const RUST: Table = Table {
    nested: true,
    quotes: &[quote("\"", true, true)],
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in",
        "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
        "union", "unsafe", "use", "where", "while",
    ],
    ..SLASHES
};

const PYTHON: Table = Table {
    line: &["#"],
    quotes: &[quote("\"\"\"", true, true), quote("'''", true, true), quote("\"", true, false), quote("'", true, false)],
    keywords: &[
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "case", "class", "continue", "def", "del", "elif", "else",
        "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise",
        "return", "try", "while", "with", "yield",
    ],
    ..PLAIN
};

const JAVASCRIPT: Table = Table {
    quotes: &[quote("\"", true, false), quote("'", true, false), quote("`", true, true)],
    keywords: &[
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "debugger",
        "default",
        "delete",
        "do",
        "else",
        "export",
        "extends",
        "false",
        "finally",
        "for",
        "function",
        "if",
        "import",
        "in",
        "instanceof",
        "let",
        "new",
        "null",
        "of",
        "return",
        "static",
        "super",
        "switch",
        "this",
        "throw",
        "true",
        "try",
        "typeof",
        "undefined",
        "var",
        "void",
        "while",
        "with",
        "yield",
    ],
    word: &['$'],
    ..SLASHES
};

const TYPESCRIPT: Table = Table {
    keywords: &[
        "abstract",
        "any",
        "as",
        "asserts",
        "async",
        "await",
        "bigint",
        "boolean",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "debugger",
        "declare",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "false",
        "finally",
        "for",
        "function",
        "if",
        "implements",
        "import",
        "in",
        "infer",
        "instanceof",
        "interface",
        "is",
        "keyof",
        "let",
        "namespace",
        "never",
        "new",
        "null",
        "number",
        "object",
        "of",
        "private",
        "protected",
        "public",
        "readonly",
        "return",
        "satisfies",
        "static",
        "string",
        "super",
        "switch",
        "symbol",
        "this",
        "throw",
        "true",
        "try",
        "type",
        "typeof",
        "undefined",
        "unknown",
        "var",
        "void",
        "while",
        "with",
        "yield",
    ],
    ..JAVASCRIPT
};

const JSON: Table = Table { quotes: &[quote("\"", true, false)], keywords: &["false", "null", "true"], ..PLAIN };

const YAML: Table = Table {
    line: &["#"],
    quotes: &[quote("\"", true, true), quote("'", false, true)],
    keywords: &["false", "False", "FALSE", "null", "Null", "NULL", "true", "True", "TRUE"],
    word: &['-', '.'],
    ..PLAIN
};

const TOML: Table = Table {
    line: &["#"],
    quotes: &[quote("\"\"\"", true, true), quote("'''", false, true), quote("\"", true, false), quote("'", false, false)],
    keywords: &["false", "inf", "nan", "true"],
    word: &['-'],
    ..PLAIN
};

/// Headings, code and comments only: read line by line.
const MARKDOWN: Table = PLAIN;

const SHELL: Table = Table {
    line: &["#"],
    quotes: &[quote("\"", true, true), quote("'", false, true), quote("`", true, true)],
    keywords: &[
        "break", "case", "continue", "coproc", "declare", "do", "done", "elif", "else", "esac", "exit", "export", "fi", "for", "function", "if",
        "in", "local", "readonly", "return", "select", "shift", "then", "time", "trap", "unset", "until", "while",
    ],
    word: &['-'],
    ..PLAIN
};

/// Comments, tags, attributes and their values: read by its own walk.
const HTML: Table = PLAIN;

const CSS: Table = Table {
    block: Some(("/*", "*/")),
    quotes: &[quote("\"", true, false), quote("'", true, false)],
    keywords: &["auto", "important", "inherit", "initial", "none", "revert", "unset"],
    word: &['-'],
    ..PLAIN
};

const SQL: Table = Table {
    line: &["--"],
    block: Some(("/*", "*/")),
    // A doubled quote reads as two strings side by side.
    quotes: &[quote("'", false, true), quote("\"", false, true), quote("`", false, true)],
    keywords: &[
        "add",
        "all",
        "alter",
        "and",
        "any",
        "as",
        "asc",
        "begin",
        "between",
        "by",
        "case",
        "cast",
        "check",
        "column",
        "commit",
        "constraint",
        "create",
        "cross",
        "default",
        "delete",
        "desc",
        "distinct",
        "drop",
        "else",
        "end",
        "except",
        "exists",
        "false",
        "foreign",
        "from",
        "full",
        "grant",
        "group",
        "having",
        "in",
        "index",
        "inner",
        "insert",
        "intersect",
        "into",
        "is",
        "join",
        "key",
        "left",
        "like",
        "limit",
        "not",
        "null",
        "offset",
        "on",
        "or",
        "order",
        "outer",
        "primary",
        "references",
        "revoke",
        "right",
        "rollback",
        "select",
        "set",
        "table",
        "then",
        "true",
        "union",
        "unique",
        "update",
        "using",
        "values",
        "view",
        "when",
        "where",
        "with",
    ],
    any_case: true,
    ..PLAIN
};

const C: Table = Table {
    quotes: &[quote("\"", true, false), quote("'", true, false)],
    keywords: &[
        "alignas",
        "alignof",
        "auto",
        "bool",
        "break",
        "case",
        "char",
        "const",
        "constexpr",
        "continue",
        "default",
        "do",
        "double",
        "else",
        "enum",
        "extern",
        "false",
        "float",
        "for",
        "goto",
        "if",
        "inline",
        "int",
        "long",
        "nullptr",
        "register",
        "restrict",
        "return",
        "short",
        "signed",
        "sizeof",
        "static",
        "static_assert",
        "struct",
        "switch",
        "thread_local",
        "true",
        "typedef",
        "typeof",
        "union",
        "unsigned",
        "void",
        "volatile",
        "while",
    ],
    ..SLASHES
};

const CPP: Table = Table {
    keywords: &[
        "alignas",
        "alignof",
        "and",
        "asm",
        "auto",
        "bool",
        "break",
        "case",
        "catch",
        "char",
        "char8_t",
        "char16_t",
        "char32_t",
        "class",
        "co_await",
        "co_return",
        "co_yield",
        "concept",
        "const",
        "const_cast",
        "consteval",
        "constexpr",
        "constinit",
        "continue",
        "decltype",
        "default",
        "delete",
        "do",
        "double",
        "dynamic_cast",
        "else",
        "enum",
        "explicit",
        "export",
        "extern",
        "false",
        "final",
        "float",
        "for",
        "friend",
        "goto",
        "if",
        "inline",
        "int",
        "long",
        "mutable",
        "namespace",
        "new",
        "noexcept",
        "not",
        "nullptr",
        "operator",
        "or",
        "override",
        "private",
        "protected",
        "public",
        "register",
        "reinterpret_cast",
        "requires",
        "return",
        "short",
        "signed",
        "sizeof",
        "static",
        "static_assert",
        "static_cast",
        "struct",
        "switch",
        "template",
        "this",
        "thread_local",
        "throw",
        "true",
        "try",
        "typedef",
        "typeid",
        "typename",
        "union",
        "unsigned",
        "using",
        "virtual",
        "void",
        "volatile",
        "wchar_t",
        "while",
    ],
    ..C
};

/// The coloured pieces of `code`: in order, apart from each other, on character borders.
pub(crate) fn spans(language: Language, code: &str) -> Vec<(Range<usize>, Kind)> {
    let mut scan = Scan { code, at: 0, found: Vec::new(), unclosed: Vec::new(), sql: language == Language::Sql };
    match language {
        Language::Markdown => scan.markdown(),
        Language::Html => scan.html(),
        _ => scan.program(language),
    }
    scan.found
}

/// What a walk through a program remembers from one token to the next.
#[derive(Default)]
struct Walk<'a> {
    /// The last character that was neither blank nor in a comment: it tells a value from a
    /// division, a key, a property.
    last: Option<char>,
    /// Where the line ends on which an unclosed regular expression was tried.
    no_regex: usize,
    /// Braces open (CSS), arrays and inline tables open (TOML, YAML).
    depth: usize,
    /// `((` open and here-documents waiting for their lines (shell).
    sums: usize,
    heredocs: Vec<&'a str>,
    /// Whether a value of YAML may start here: only there does a quote open a string.
    value: bool,
}

/// The walk through a text. `at` only ever grows, by whole characters.
struct Scan<'a> {
    code: &'a str,
    at: usize,
    found: Vec<(Range<usize>, Kind)>,
    /// Closing marks already searched for up to the end of the text, and not found there: no
    /// search for them is started again, which keeps the walk linear.
    unclosed: Vec<&'a str>,
    /// `\'` before a letter or a digit does not close a string (one SQL dialect's escape).
    sql: bool,
}

/// Whether `c` is drawn as part of the character before it.
fn extends(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{200c}' | '\u{200d}' | '\u{20d0}'..='\u{20ff}'
        | '\u{fe00}'..='\u{fe0f}' | '\u{fe20}'..='\u{fe2f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e007f}' | '\u{e0100}'..='\u{e01ef}')
}

/// After this many words whose here-document never ended, no other one is looked for.
const HEREDOCS_LOST: usize = 8;

impl<'a> Scan<'a> {
    fn rest(&self) -> &'a str {
        self.code.get(self.at..).unwrap_or("")
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn next_is(&self, mark: &str) -> bool {
        self.rest().starts_with(mark)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += c.len_utf8();
        Some(c)
    }

    /// Moves past `mark`, which is next.
    fn skip(&mut self, mark: &str) {
        if self.next_is(mark) {
            self.at += mark.len();
        }
    }

    fn take_while(&mut self, keep: impl Fn(char) -> bool) -> &'a str {
        let from = self.at;
        let rest = self.rest();
        self.at += rest.find(|c| !keep(c)).unwrap_or(rest.len());
        self.code.get(from..self.at).unwrap_or("")
    }

    /// Up to the end of the line, which stays.
    fn line(&mut self) -> &'a str {
        self.take_while(|c| c != '\n')
    }

    /// Past the next `end`, or to the end of the text.
    fn past(&mut self, end: &str) {
        let rest = self.rest();
        self.at += rest.find(end).map_or(rest.len(), |i| i + end.len());
    }

    /// Records what was walked from `from`.
    fn mark(&mut self, from: usize, kind: Kind) {
        // A piece does not end inside a character as drawn.
        while self.at > from
            && let Some(c) = self.peek().filter(|c| extends(*c))
        {
            self.at += c.len_utf8();
            if c == '\u{200d}' {
                self.bump();
            }
        }
        if self.at > from && self.found.last().is_none_or(|(r, _)| r.end <= from) {
            self.found.push((from..self.at, kind));
        }
    }

    /// A block comment, which is next.
    fn comment(&mut self, open: &str, close: &str, nested: bool) {
        let from = self.at;
        self.skip(open);
        let mut depth = 1_usize;
        while depth > 0 && self.at < self.code.len() {
            if self.next_is(close) {
                self.skip(close);
                depth -= 1;
            } else if nested && self.next_is(open) {
                self.skip(open);
                depth += 1;
            } else {
                self.bump();
            }
        }
        self.mark(from, Kind::Comment);
    }

    /// The rest of a string whose opening mark was walked. False when nothing closed it.
    fn string(&mut self, q: &Quote) -> bool {
        while self.at < self.code.len() {
            if self.next_is(q.mark) {
                self.skip(q.mark);
                return true;
            }
            if !q.lines && self.next_is("\n") {
                return false;
            }
            match self.bump() {
                Some('\\') if q.escape && (q.lines || !self.next_is("\n")) => {
                    self.bump();
                }
                Some('\\') if self.sql && q.mark == "'" => {
                    let mut ahead = self.rest().chars();
                    if ahead.next() == Some('\'') && ahead.next().is_some_and(char::is_alphanumeric) {
                        self.bump();
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// The same for a string that, left open, is coloured to the end of its line only.
    fn string_or_line(&mut self, q: &Quote) {
        let start = self.at;
        let line = Quote { lines: false, ..*q };
        if self.unclosed.contains(&q.mark) {
            self.string(&line);
        } else if !self.string(q) {
            self.unclosed.push(q.mark);
            self.at = start;
            self.string(&line);
        }
    }

    /// The languages made of comments, strings, numbers and words.
    fn program(&mut self, language: Language) {
        let table = language.table();
        let mut walk = Walk { value: true, ..Walk::default() };
        // Whether only blanks precede on this line.
        let mut line_start = true;
        while let Some(c) = self.peek() {
            let from = self.at;
            if c == '\n' {
                self.bump();
                line_start = true;
                walk.value = true;
                if !walk.heredocs.is_empty() {
                    self.heredocs(&walk.heredocs);
                    walk.heredocs.clear();
                }
                continue;
            }
            if c.is_whitespace() {
                self.bump();
                continue;
            }
            let first = line_start;
            line_start = false;
            // A key opens a line of YAML or TOML.
            if first && (language == Language::Yaml || language == Language::Toml && walk.depth == 0) && self.key(language) {
                line_start = language == Language::Yaml && self.code.get(from..self.at) == Some("-");
                walk.last = self.code.get(from..self.at).and_then(|s| s.chars().next_back());
                continue;
            }
            if self.comment_here(language, walk.last) {
                continue;
            }
            let starts_value = std::mem::take(&mut walk.value);
            if self.string_here(language, c, starts_value, &mut walk.last) {
                continue;
            }
            let joins = table.word.contains(&c) && !self.rest().chars().nth(1).is_some_and(|d| d.is_ascii_digit() || d == '.');
            if c.is_alphabetic() || c == '_' || joins {
                walk.last = Some(self.word(language, from, first, walk.last, walk.depth));
                continue;
            }
            // A number, not one stuck in a word such as `-1` in CSS.
            let fraction = c == '.' && walk.last != Some('.') && self.rest().chars().nth(1).is_some_and(|d| d.is_ascii_digit());
            if table.numbers && (c.is_ascii_digit() || fraction) {
                self.number();
                self.mark(from, Kind::Number);
                walk.last = Some('0');
                continue;
            }
            self.sign(language, c, first, starts_value, &mut walk);
        }
    }

    /// Walks the comment that is next, if one is.
    fn comment_here(&mut self, language: Language, last: Option<char>) -> bool {
        let table = language.table();
        let from = self.at;
        let spaced = self.code.get(..from).and_then(|s| s.chars().next_back()).is_none_or(char::is_whitespace);
        let not_here = match language {
            // `#` opens a comment in YAML and the shell only at the start of a word.
            Language::Yaml => !spaced,
            Language::Shell => !spaced && !matches!(last, Some(';' | '(' | '&' | '|')),
            // `\/*` and `\//` belong to a regular expression that was not told apart.
            Language::JavaScript | Language::TypeScript => last == Some('\\'),
            _ => false,
        };
        if not_here {
            return false;
        }
        if table.line.iter().any(|m| self.next_is(m)) {
            self.line();
            self.mark(from, Kind::Comment);
            return true;
        }
        if let Some((open, close)) = table.block
            && self.next_is(open)
            && !self.in_a_path(from, open, close)
        {
            self.comment(open, close, table.nested);
            return true;
        }
        false
    }

    /// Whether the `/*` at `from` is part of a path in the text of a page (`src/*.ts`): it follows a
    /// letter, and nothing closes it.
    fn in_a_path(&mut self, from: usize, open: &str, close: &'a str) -> bool {
        if open != "/*" || !self.code.get(..from).and_then(|s| s.chars().next_back()).is_some_and(char::is_alphanumeric) {
            return false;
        }
        // Looked for once: what does not close here does not close further on.
        if !self.unclosed.contains(&close) && !self.rest().contains(close) {
            self.unclosed.push(close);
        }
        self.unclosed.contains(&close)
    }

    /// Walks the string or character that is next, if one is.
    fn string_here(&mut self, language: Language, c: char, starts_value: bool, last: &mut Option<char>) -> bool {
        let from = self.at;
        if language == Language::Shell && c == '$' {
            // `$$` is a name; `$'…'` is a string with escapes.
            if self.next_is("$$") {
                self.skip("$$");
                *last = Some('0');
                return true;
            }
            if self.next_is("$'") {
                self.skip("$'");
                self.string(&quote("'", true, true));
                self.mark(from, Kind::Text);
                *last = Some('"');
                return true;
            }
        }
        // A quote in a plain YAML value is a letter of it.
        let letter = language == Language::Yaml && !starts_value;
        if !letter && let Some(q) = language.table().quotes.iter().find(|q| self.next_is(q.mark)) {
            self.skip(q.mark);
            if language == Language::Yaml {
                self.string_or_line(q);
            } else {
                self.string(q);
            }
            let is_key = language == Language::Json && self.code.get(self.at..).is_some_and(|r| r.trim_start().starts_with(':'));
            self.mark(from, if is_key { Kind::Key } else { Kind::Text });
            *last = Some('"');
            return true;
        }
        if language == Language::Rust && c == '\'' {
            self.character();
            *last = Some('\'');
            return true;
        }
        false
    }

    /// Walks what is neither blank, comment, string, word nor number: the sign that is next, and
    /// what it opens.
    fn sign(&mut self, language: Language, c: char, first: bool, starts_value: bool, walk: &mut Walk<'a>) {
        use Language as L;
        let from = self.at;
        match (language, c) {
            // Not after `<`, nor before `>` where a tag of JSX ends: after a value in braces or a
            // name. After `(` or `,` a regular expression can start with `>`.
            (L::JavaScript | L::TypeScript, '/')
                if from >= walk.no_regex
                    && !(self.next_is("/>") && walk.last.is_none_or(|p| !"(,=:[!&|?".contains(p)))
                    && walk.last.is_none_or(|p| "(,=:[!&|?{};+-*%>~^".contains(p)) =>
            {
                if !self.regex() {
                    walk.no_regex = from + self.code.get(from..).map_or(0, |r| r.find('\n').unwrap_or(r.len()));
                }
                walk.last = Some('/');
                return;
            }
            (L::C | L::Cpp, '#') if first => {
                self.bump();
                self.take_while(|c| c == ' ' || c == '\t');
                self.take_while(|c| c.is_ascii_alphabetic());
                self.mark(from, Kind::Keyword);
                walk.last = Some('#');
                return;
            }
            (L::Css, '@') => {
                self.bump();
                self.take_while(|c| c.is_ascii_alphabetic() || c == '-');
                self.mark(from, Kind::Keyword);
                walk.last = Some('@');
                return;
            }
            (L::Css, '#') if walk.depth > 0 && !matches!(walk.last, Some('{' | ';' | '}')) && self.hex_colour() => {
                self.bump();
                self.take_while(|c| c.is_ascii_alphanumeric());
                self.mark(from, Kind::Number);
                walk.last = Some('0');
                return;
            }
            (L::Css, '{') => walk.depth = walk.depth.saturating_add(1),
            (L::Css, '}') => walk.depth = walk.depth.saturating_sub(1),
            // The lines of a TOML array are no tables and hold no keys.
            (L::Toml, '[' | '{') => walk.depth = walk.depth.saturating_add(1),
            (L::Toml, ']' | '}') => walk.depth = walk.depth.saturating_sub(1),
            (L::Yaml, '[' | '{') if starts_value || walk.depth > 0 => {
                walk.depth = walk.depth.saturating_add(1);
                walk.value = true;
            }
            (L::Yaml, ']' | '}') => walk.depth = walk.depth.saturating_sub(1),
            (L::Yaml, ',') => walk.value = walk.depth > 0,
            (L::Yaml, ':') => walk.value = walk.depth > 0 || self.rest().chars().nth(1).is_none_or(char::is_whitespace),
            // A tag or an anchor before the value.
            (L::Yaml, '&' | '!') if starts_value => {
                self.take_while(|c| !c.is_whitespace() && !matches!(c, ',' | '[' | ']' | '{' | '}'));
                walk.value = true;
                return;
            }
            // `\'` and the like outside quotes open nothing.
            (L::Shell, '\\') => {
                self.bump();
                self.bump();
                walk.last = Some('\\');
                return;
            }
            (L::Shell, '(') if self.next_is("((") => walk.sums = walk.sums.saturating_add(1),
            (L::Shell, ')') if self.next_is("))") => walk.sums = walk.sums.saturating_sub(1),
            (L::Shell, '<') if self.next_is("<<") => {
                if let Some(end) = self.heredoc()
                    && walk.sums == 0
                    && self.unclosed.len() < HEREDOCS_LOST
                    && !self.unclosed.contains(&end)
                {
                    walk.heredocs.push(end);
                }
                walk.last = Some('<');
                return;
            }
            _ => {}
        }
        self.bump();
        walk.last = Some(c);
    }

    /// A word: a keyword, the prefix of a string, or a name. Returns its last character.
    fn word(&mut self, language: Language, from: usize, first: bool, last: Option<char>, depth: usize) -> char {
        use Language as L;
        let table = language.table();
        let word = self.take_while(|c| c.is_alphanumeric() || c == '_' || table.word.contains(&c));
        let end = word.chars().next_back().unwrap_or('a');
        match language {
            L::Rust if matches!(word, "r" | "br" | "cr") && self.raw_string() => {
                self.mark(from, Kind::Text);
                return '"';
            }
            L::Cpp if matches!(word, "R" | "LR" | "uR" | "UR" | "u8R") && self.cpp_raw_string() => {
                self.mark(from, Kind::Text);
                return '"';
            }
            // The letter before a string is part of it.
            L::Python if word.len() <= 2 && word.chars().all(|c| "rRbBuUfF".contains(c)) && matches!(self.peek(), Some('"' | '\'')) => {
                if let Some(q) = table.quotes.iter().find(|q| self.next_is(q.mark)) {
                    self.skip(q.mark);
                    self.string(q);
                    self.mark(from, Kind::Text);
                    return '"';
                }
            }
            // In braces, a name before `:` is a property, unless it starts a selector.
            L::Css if depth > 0 && (first || matches!(last, Some('{' | ';'))) && self.rest().trim_start().starts_with(':') && !self.opens_block() => {
                self.mark(from, Kind::Key);
                return end;
            }
            _ => {}
        }
        let keyword = if table.any_case { table.keywords.iter().any(|k| k.eq_ignore_ascii_case(word)) } else { table.keywords.contains(&word) };
        // `$time` and `${local}` are names.
        let named = language == L::Shell && self.code.get(..from).is_some_and(|b| b.ends_with('$') || b.ends_with("${"));
        if keyword && !named {
            self.mark(from, Kind::Keyword);
            // After these words an expression starts, so a `/` opens a regular expression.
            let opens = ["await", "case", "delete", "do", "else", "in", "instanceof", "new", "of", "return", "throw", "typeof", "void", "yield"];
            if matches!(language, L::JavaScript | L::TypeScript) && opens.contains(&word) && last != Some('.') {
                return '(';
            }
        }
        end
    }

    /// Whether a `{` comes before the next `;` or `}`, close by: what was read is of a selector.
    fn opens_block(&self) -> bool {
        self.rest().bytes().take(200).find(|b| matches!(b, b'{' | b';' | b'}' | b'\n')) == Some(b'{')
    }

    /// Whether the `#` that is next starts a colour: 3, 4, 6 or 8 hexadecimal digits, and no rule
    /// opens after them.
    fn hex_colour(&self) -> bool {
        let after = self.rest().get(1..).unwrap_or("");
        let name = after.find(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_')).unwrap_or(after.len());
        matches!(name, 3 | 4 | 6 | 8) && after.bytes().take(name).all(|b| b.is_ascii_hexdigit()) && !self.opens_block()
    }

    fn number(&mut self) {
        let hex = self.next_is("0x") || self.next_is("0X");
        let mut before = ' ';
        while let Some(c) = self.peek() {
            let after = self.rest().chars().nth(1);
            let part = c.is_alphanumeric()
                || c == '_'
                // A range or a method does not continue a number.
                || c == '.' && after.is_none_or(|a| a.is_ascii_digit() || a != '.' && !a.is_alphabetic())
                // Digit separators (C and C++).
                || c == '\'' && after.is_some_and(|a| a.is_ascii_hexdigit())
                || matches!(c, '+' | '-') && !hex && matches!(before, 'e' | 'E') && after.is_some_and(|a| a.is_ascii_digit());
            if !part {
                break;
            }
            before = c;
            self.bump();
        }
    }

    /// After `r`: a raw string closed by a quote and as many `#` as opened it.
    fn raw_string(&mut self) -> bool {
        let hashes = self.rest().len() - self.rest().trim_start_matches('#').len();
        if !self.rest().get(hashes..).is_some_and(|r| r.starts_with('"')) {
            return false;
        }
        self.at += hashes + 1;
        self.past(&format!("\"{}", "#".repeat(hashes)));
        true
    }

    /// After `R`: `"delimiter( … )delimiter"`.
    fn cpp_raw_string(&mut self) -> bool {
        let Some(rest) = self.rest().strip_prefix('"') else { return false };
        // The standard allows 16 characters.
        let Some(open) = rest.bytes().take(17).position(|b| b == b'(') else { return false };
        let Some(delimiter) = rest.get(..open) else { return false };
        self.at += open + 2;
        self.past(&format!("){delimiter}\""));
        true
    }

    /// A Rust `'`: a character, or else a lifetime, which is left as it is.
    fn character(&mut self) {
        let from = self.at;
        let mut ahead = self.rest().chars().skip(1);
        let (first, second) = (ahead.next(), ahead.next());
        if first == Some('\\') {
            self.at += 2;
            self.bump();
            // The longest escape is `\u{10FFFF}`.
            for _ in 0..9 {
                if matches!(self.peek(), None | Some('\'' | '\n')) {
                    break;
                }
                self.bump();
            }
            self.skip("'");
            self.mark(from, Kind::Text);
        } else if second == Some('\'') && first != Some('\n') {
            self.bump();
            self.bump();
            self.bump();
            self.mark(from, Kind::Text);
        } else {
            self.bump();
        }
    }

    /// A JavaScript regular expression, coloured as a string. False when the line does not close it.
    fn regex(&mut self) -> bool {
        let from = self.at;
        let mut ahead = self.rest().char_indices().skip(1);
        let mut class = false;
        while let Some((i, c)) = ahead.next() {
            match c {
                '\n' => break,
                '\\' => {
                    if ahead.next().is_none_or(|(_, c)| c == '\n') {
                        break;
                    }
                }
                '[' => class = true,
                ']' => class = false,
                '/' if !class => {
                    self.at += i + 1;
                    self.take_while(|c| c.is_ascii_alphabetic());
                    self.mark(from, Kind::Text);
                    return true;
                }
                _ => {}
            }
        }
        self.bump();
        false
    }

    /// At `<<` in a shell: the word that ends the here-document, if one is opened.
    fn heredoc(&mut self) -> Option<&'a str> {
        if self.next_is("<<<") {
            self.skip("<<<");
            return None;
        }
        self.skip("<<");
        self.skip("-");
        self.take_while(|c| c == ' ' || c == '\t');
        // `<<\EOF` quotes the word too.
        self.skip("\\");
        let quote = self.peek().filter(|c| matches!(c, '"' | '\''));
        if quote.is_some() {
            self.bump();
        }
        if !self.peek().is_some_and(|c| c.is_alphabetic() || c == '_') {
            return None;
        }
        let word = self.take_while(|c| c.is_alphanumeric() || c == '_' || c == '-');
        if quote.is_some() && self.peek() == quote {
            self.bump();
        }
        Some(word)
    }

    /// The lines of the here-documents, one after the other, up to each closing word. One whose word
    /// never comes is no here-document (`1<<n`): its lines are read as the shell's own.
    fn heredocs(&mut self, ends: &[&'a str]) {
        for end in ends {
            let from = self.at;
            loop {
                if self.at == self.code.len() {
                    self.unclosed.push(end);
                    self.at = from;
                    return;
                }
                let body = self.at;
                if self.line().trim() == *end {
                    let after = self.at;
                    self.at = body;
                    self.mark(from, Kind::Text);
                    self.at = after;
                    self.skip("\n");
                    break;
                }
                self.skip("\n");
            }
        }
    }

    /// The start of a YAML or TOML line: a table header, a list mark or a key. False when the line
    /// holds none of them, and nothing was walked.
    fn key(&mut self, language: Language) -> bool {
        let from = self.at;
        let rest = self.rest();
        // A list mark is told from its first characters: a line of them is not read again for each.
        if language == Language::Yaml && rest.strip_prefix('-').is_some_and(|r| r.is_empty() || r.starts_with([' ', '\n', '\r'])) {
            self.at += 1;
            return true;
        }
        let line = rest.split('\n').next().unwrap_or("");
        if language == Language::Toml && line.starts_with('[') {
            let end = line.rfind(']').map_or(line.len(), |i| i + 1);
            self.at += end;
            self.mark(from, Kind::Heading);
            return true;
        }
        if language == Language::Yaml && line.starts_with(['#', '[', '{']) {
            return false;
        }
        // Past a quoted key, then the sign that ends it.
        let quoted = line.chars().next().filter(|c| matches!(c, '"' | '\''));
        let skipped = quoted.and_then(|q| line.get(1..).and_then(|l| l.find(q))).map_or(0, |i| i + 2);
        let Some(tail) = line.get(skipped..) else { return false };
        let sign = if language == Language::Toml {
            tail.find(['=', '#', '"', '\'']).filter(|i| tail.get(*i..).is_some_and(|t| t.starts_with('=')))
        } else if quoted.is_some() {
            Some(tail.len() - tail.trim_start().len()).filter(|i| tail.get(*i..).is_some_and(|t| t.starts_with(':')))
        } else {
            let colon =
                tail.match_indices(':').map(|(i, _)| i).find(|i| tail.get(i + 1..).is_some_and(|t| t.is_empty() || t.starts_with([' ', '\t', '\r'])));
            colon.filter(|i| tail.get(..*i).is_some_and(|k| !k.contains(" #")))
        };
        let Some(sign) = sign else { return false };
        let Some(key) = line.get(..skipped + sign) else { return false };
        self.at += key.trim_end().len();
        self.mark(from, Kind::Key);
        self.at = from + skipped + sign + 1;
        true
    }

    fn markdown(&mut self) {
        // The fence that opened the code we are in.
        let mut fence: Option<(char, usize)> = None;
        while self.at < self.code.len() {
            let from = self.at;
            let line = self.rest().split('\n').next().unwrap_or("");
            let bare = line.trim_start();
            let run = bare.chars().next().filter(|c| matches!(c, '`' | '~')).map(|c| (c, bare.chars().take_while(|d| *d == c).count()));
            // What follows a comment that ran over lines is not the start of a line.
            let starts_line = self.code.get(..from).is_none_or(|b| b.is_empty() || b.ends_with('\n'));
            if !starts_line && fence.is_none() {
                self.inline_markdown(from + line.len());
            } else if let Some((mark, count)) = fence {
                self.at += line.len();
                self.mark(from, Kind::Text);
                if run.is_some_and(|(c, n)| c == mark && n >= count) && bare.trim_end().chars().all(|c| c == mark) {
                    fence = None;
                }
            // A fence of backticks holds no backtick after them.
            } else if let Some(opened) = run.filter(|r| r.1 >= 3 && (r.0 != '`' || !bare.get(r.1..).is_some_and(|t| t.contains('`')))) {
                fence = Some(opened);
                self.at += line.len();
                self.mark(from, Kind::Text);
            } else {
                let level = bare.len() - bare.trim_start_matches('#').len();
                if (1..=6).contains(&level) && bare.get(level..).is_some_and(|t| t.is_empty() || t.starts_with([' ', '\t'])) {
                    self.at += line.len();
                    self.mark(from, Kind::Heading);
                } else {
                    self.inline_markdown(from + line.len());
                }
            }
            self.skip("\n");
        }
    }

    /// Code spans and comments of a line that ends at `end`; a comment may go past it.
    fn inline_markdown(&mut self, end: usize) {
        // Lengths of backtick runs that found no closing run on this line.
        let mut unclosed: Vec<usize> = Vec::new();
        while self.at < end {
            let from = self.at;
            if self.next_is("<!--") && self.comment_closes() {
                self.comment("<!--", "-->", false);
            } else if self.next_is("\\") {
                self.bump();
                self.bump();
            } else if self.next_is("`") {
                let count = self.take_while(|c| c == '`').len();
                if unclosed.contains(&count) {
                    continue;
                }
                let tail = self.code.get(self.at..end).unwrap_or("");
                match closing_run(tail, count) {
                    Some(n) => {
                        self.at += n;
                        self.mark(from, Kind::Text);
                    }
                    // Few lengths are kept, so that the search stays short.
                    None if unclosed.len() < 8 => unclosed.push(count),
                    None => self.at = end,
                }
            } else {
                self.bump();
            }
        }
    }

    /// In Markdown, a `<!--` that nothing closes is text.
    fn comment_closes(&mut self) -> bool {
        if self.unclosed.contains(&"-->") {
            return false;
        }
        let closes = self.rest().get(4..).is_some_and(|r| r.contains("-->"));
        if !closes {
            self.unclosed.push("-->");
        }
        closes
    }

    fn html(&mut self) {
        while self.at < self.code.len() {
            if self.next_is("<!--") {
                self.comment("<!--", "-->", false);
                continue;
            }
            let from = self.at;
            let tag = self
                .rest()
                .strip_prefix('<')
                .and_then(|r| r.strip_prefix(['/', '!']).unwrap_or(r).chars().next())
                .is_some_and(|c| c.is_ascii_alphabetic());
            if !tag {
                self.bump();
                continue;
            }
            self.bump();
            let closing = self.next_is("/");
            if closing || self.next_is("!") {
                self.bump();
            }
            let name = self.take_while(|c| !c.is_whitespace() && !matches!(c, '>' | '/' | '<'));
            self.mark(from, Kind::Tag);
            self.attributes();
            // The text of a script or a style is not markup.
            if !closing && (name.eq_ignore_ascii_case("script") || name.eq_ignore_ascii_case("style")) {
                let mut ahead = self.rest().match_indices("</");
                let end = ahead
                    .find(|(i, _)| self.rest().as_bytes().get(i + 2..i + 2 + name.len()).is_some_and(|n| n.eq_ignore_ascii_case(name.as_bytes())));
                self.at += end.map_or(self.rest().len(), |e| e.0);
            }
        }
    }

    /// The inside of a tag, up to and with its `>`.
    fn attributes(&mut self) {
        while let Some(c) = self.peek() {
            let from = self.at;
            match c {
                '>' => {
                    self.bump();
                    return;
                }
                '<' => return,
                '=' => {
                    self.bump();
                    self.take_while(char::is_whitespace);
                    let value = self.at;
                    match self.peek() {
                        Some(q @ ('"' | '\'')) => {
                            self.bump();
                            self.string_or_line(&quote(if q == '"' { "\"" } else { "'" }, false, true));
                        }
                        _ => {
                            self.take_while(|c| !c.is_whitespace() && c != '>' && c != '<');
                        }
                    }
                    self.mark(value, Kind::Text);
                }
                c if c.is_whitespace() || matches!(c, '/' | '"' | '\'') => {
                    self.bump();
                }
                _ => {
                    self.take_while(|c| !c.is_whitespace() && !matches!(c, '=' | '>' | '<' | '/' | '"' | '\''));
                    self.mark(from, Kind::Key);
                }
            }
        }
    }
}

/// The bytes of `tail` up to the end of a run of exactly `count` backticks.
fn closing_run(tail: &str, count: usize) -> Option<usize> {
    let mut run = 0;
    for (i, b) in tail.bytes().enumerate() {
        if b == b'`' {
            run += 1;
        } else if run == count {
            return Some(i);
        } else {
            run = 0;
        }
    }
    (run == count).then_some(tail.len())
}

/// The pieces and galleys of the code blocks drawn: what was not asked for since the last frame is
/// forgotten. A text is read once for as long as it stays, and a galley built once for as long as
/// its plain galley (text and width) and its colours stay.
#[derive(Debug, Default)]
pub(crate) struct Cache {
    read: HashMap<Language, HashMap<String, (Pieces, bool)>>,
    /// By the address of the plain galley, which is held so that the address stays its own.
    drawn: HashMap<(Language, usize), Drawn>,
}

#[derive(Debug)]
struct Drawn {
    plain: Arc<Galley>,
    inks: [Color32; 7],
    /// The rows that have their colours: those in sight.
    rows: Range<usize>,
    galley: Arc<Galley>,
    /// Held so that a change of width does not read the text again.
    _pieces: Pieces,
    used: bool,
}

type Pieces = Arc<[(Range<usize>, Kind)]>;

impl Cache {
    fn of(&mut self, language: Language, code: &str) -> Pieces {
        let read = self.read.entry(language).or_default();
        if let Some((found, used)) = read.get_mut(code) {
            *used = true;
            return Arc::clone(found);
        }
        let mut found = spans(language, code);
        if found.len() > SPANS_MAX {
            found = Vec::new();
        }
        let found: Pieces = found.into();
        read.insert(code.to_owned(), (Arc::clone(&found), true));
        found
    }

    fn drawn(
        &mut self,
        language: Language,
        plain: &Arc<Galley>,
        inks: [Color32; 7],
        rows: Range<usize>,
        build: impl FnOnce(&[(Range<usize>, Kind)]) -> Arc<Galley>,
    ) -> Arc<Galley> {
        let key = (language, Arc::as_ptr(plain).addr());
        if let Some(drawn) = self.drawn.get_mut(&key).filter(|d| d.inks == inks && d.rows == rows && Arc::ptr_eq(&d.plain, plain)) {
            drawn.used = true;
            return Arc::clone(&drawn.galley);
        }
        let pieces = self.of(language, &plain.job.text);
        let galley = build(&pieces);
        self.drawn.insert(key, Drawn { plain: Arc::clone(plain), inks, rows, galley: Arc::clone(&galley), _pieces: pieces, used: true });
        galley
    }

    pub(crate) fn next_frame(&mut self) {
        self.drawn.retain(|_, d| std::mem::take(&mut d.used));
        for read in self.read.values_mut() {
            read.retain(|_, (pieces, used)| std::mem::take(used) || Arc::strong_count(pieces) > 1);
        }
    }
}

/// A longer block is drawn without colours.
const DRAWN_MAX: usize = 512 * 1024;
const SPANS_MAX: usize = 50_000;

/// The colour of each kind, in the order of [`KINDS`], with the contrast of text on the
/// background of code.
fn inks(token: impl Fn(ColorToken) -> Rgba, contrast: Contrast) -> [Color32; 7] {
    let surface = token(ColorToken::SurfaceSunken);
    KINDS.map(|kind| {
        let name = match kind {
            Kind::Comment => ColorToken::TextMuted,
            Kind::Text => ColorToken::StatusGoodFg,
            Kind::Number => ColorToken::StatusWarnFg,
            Kind::Key => ColorToken::StatusInfoFg,
            Kind::Keyword | Kind::Tag | Kind::Heading => ColorToken::AccentText,
        };
        let [r, g, b, _] = ensure_contrast(token(name), surface, text_contrast_min(contrast)).0;
        Color32::from_rgb(r, g, b)
    })
}

/// The block's galley with its colours: `plain` itself when there is nothing to colour or the
/// block is out of sight. The geometry is that of `plain`: only the colours of its text differ.
pub(crate) fn coloured(app: &NotecraftApp, ui: &Ui, block: Option<&Block>, origin: Pos2, plain: Arc<Galley>) -> Arc<Galley> {
    let Some(block) = block.filter(|b| b.kind == BlockType::Code && b.text.len() <= DRAWN_MAX) else { return plain };
    let Some(language) = Language::named(&block.info).filter(|_| ui.is_rect_visible(Rect::from_min_size(origin, plain.size()))) else { return plain };
    if plain.job.text != block.text {
        return plain;
    }
    let inks = inks(
        |t| {
            let [r, g, b, _] = app.colour(t, Color32::GRAY).to_array();
            Rgba::rgb(r, g, b)
        },
        Contrast::Standard,
    );
    // Only the rows in sight get their colours, so that a key in a long block stays quick.
    let top = origin.y;
    let sight = ui.clip_rect().y_range();
    let first = plain.rows.partition_point(|r| top + r.rect().max.y < sight.min);
    let rows = first..plain.rows.partition_point(|r| top + r.rect().min.y <= sight.max).max(first);
    app.editor.colours.borrow_mut().drawn(language, &plain, inks, rows.clone(), |found| painted(&plain, found, inks, rows))
}

/// `plain` with each piece that meets `rows` in the colour of its kind. Nothing is laid out again:
/// the glyphs are those of `plain`, painted in another colour.
fn painted(plain: &Arc<Galley>, found: &[(Range<usize>, Kind)], inks: [Color32; 7], rows: Range<usize>) -> Arc<Galley> {
    if found.is_empty() || rows.is_empty() {
        return Arc::clone(plain);
    }
    let mut galley = (**plain).clone();
    // Where the row starts in the text, in bytes.
    let mut byte = 0;
    for (n, placed) in galley.rows.iter_mut().enumerate().take(rows.end) {
        let len = placed.glyphs.iter().map(|g| g.chr.len_utf8()).sum::<usize>() + usize::from(placed.ends_with_newline);
        let start = byte;
        byte += len;
        if n < rows.start {
            continue;
        }
        let mut pieces = found.get(found.partition_point(|f| f.0.end <= start)..).unwrap_or(&[]).iter().peekable();
        if pieces.peek().is_none_or(|f| f.0.start >= byte) {
            continue;
        }
        let row = Arc::make_mut(&mut placed.row);
        let mut at = start;
        for (i, glyph) in row.glyphs.iter().enumerate() {
            while pieces.next_if(|f| f.0.end <= at).is_some() {}
            let kind = pieces.peek().filter(|f| f.0.start <= at).map(|f| f.1);
            at += glyph.chr.len_utf8();
            let Some((_, ink)) = KINDS.iter().zip(inks).find(|(k, _)| Some(**k) == kind) else { continue };
            let from = glyph.first_vertex as usize;
            let to = row.glyphs.get(i + 1).map_or(row.visuals.glyph_vertex_range.end, |g| g.first_vertex as usize);
            for vertex in row.visuals.mesh.vertices.get_mut(from..to).unwrap_or(&mut []) {
                vertex.color = ink;
            }
        }
    }
    Arc::new(galley)
}

#[cfg(test)]
mod tests;
