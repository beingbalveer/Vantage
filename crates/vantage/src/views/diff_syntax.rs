//! Lightweight, dependency-free syntax highlighting for diff lines.
//!
//! The diff viewer only needs line-local colouring: comments, strings,
//! numbers, keywords and type-like identifiers for the common source
//! languages. This is deliberately not a parser — no cross-line state — so it
//! stays fast on large patches and cannot swallow a whole diff when a file has
//! an unterminated string.

use std::collections::BTreeSet;
use std::ops::Range;

use crate::views::diff_search::{highlight_runs, DiffMatch, Highlight};

/// What a stretch of a line represents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    String,
    Comment,
    Number,
    Type,
}

/// A contiguous token span inside one line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenSpan {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

/// A rendered run: syntax colour plus an optional search-hit background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyledSpan {
    pub range: Range<usize>,
    pub token: TokenKind,
    pub highlight: Option<Highlight>,
}

/// Languages with a pragmatic keyword/comment set. Everything else renders
/// plain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Rust,
    JavaScript,
    TypeScript,
    Python,
    Json,
    Toml,
    Go,
    C,
    CSharp,
    Java,
    Shell,
    Css,
    Html,
    Yaml,
    Other,
}

impl Language {
    /// Pick a language from a file path's extension.
    pub fn from_path(path: &str) -> Self {
        let ext = path
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "rs" => Self::Rust,
            "js" | "jsx" | "mjs" | "cjs" => Self::JavaScript,
            "ts" | "tsx" | "mts" | "cts" => Self::TypeScript,
            "py" | "pyi" => Self::Python,
            "json" | "jsonc" => Self::Json,
            "toml" => Self::Toml,
            "go" => Self::Go,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "m" | "mm" => Self::C,
            "cs" => Self::CSharp,
            "java" | "kt" | "kts" => Self::Java,
            "sh" | "bash" | "zsh" | "fish" => Self::Shell,
            "css" | "scss" | "less" => Self::Css,
            "html" | "htm" | "xml" | "svg" | "vue" | "svelte" => Self::Html,
            "yaml" | "yml" => Self::Yaml,
            _ => Self::Other,
        }
    }

    fn spec(self) -> LangSpec {
        match self {
            Self::Rust => LangSpec {
                line_comments: &["//"],
                block_comment: Some(("/*", "*/")),
                keywords: RUST_KEYWORDS,
                types_uppercase: true,
                single_quote_lifetime: true,
            },
            Self::JavaScript => LangSpec {
                line_comments: &["//"],
                block_comment: Some(("/*", "*/")),
                keywords: JS_KEYWORDS,
                types_uppercase: true,
                single_quote_lifetime: false,
            },
            Self::TypeScript => LangSpec {
                line_comments: &["//"],
                block_comment: Some(("/*", "*/")),
                keywords: TS_KEYWORDS,
                types_uppercase: true,
                single_quote_lifetime: false,
            },
            Self::Python => LangSpec {
                line_comments: &["#"],
                block_comment: None,
                keywords: PYTHON_KEYWORDS,
                types_uppercase: true,
                single_quote_lifetime: false,
            },
            Self::Json => LangSpec {
                line_comments: &[],
                block_comment: None,
                keywords: JSON_KEYWORDS,
                types_uppercase: false,
                single_quote_lifetime: false,
            },
            Self::Toml => LangSpec {
                line_comments: &["#"],
                block_comment: None,
                keywords: TOML_KEYWORDS,
                types_uppercase: false,
                single_quote_lifetime: false,
            },
            Self::Go => LangSpec {
                line_comments: &["//"],
                block_comment: Some(("/*", "*/")),
                keywords: GO_KEYWORDS,
                types_uppercase: true,
                single_quote_lifetime: false,
            },
            Self::C => LangSpec {
                line_comments: &["//"],
                block_comment: Some(("/*", "*/")),
                keywords: C_KEYWORDS,
                types_uppercase: true,
                single_quote_lifetime: false,
            },
            Self::CSharp => LangSpec {
                line_comments: &["//"],
                block_comment: Some(("/*", "*/")),
                keywords: CSHARP_KEYWORDS,
                types_uppercase: true,
                single_quote_lifetime: false,
            },
            Self::Java => LangSpec {
                line_comments: &["//"],
                block_comment: Some(("/*", "*/")),
                keywords: JAVA_KEYWORDS,
                types_uppercase: true,
                single_quote_lifetime: false,
            },
            Self::Shell => LangSpec {
                line_comments: &["#"],
                block_comment: None,
                keywords: SHELL_KEYWORDS,
                types_uppercase: false,
                single_quote_lifetime: false,
            },
            Self::Css => LangSpec {
                line_comments: &[],
                block_comment: Some(("/*", "*/")),
                keywords: CSS_KEYWORDS,
                types_uppercase: false,
                single_quote_lifetime: false,
            },
            Self::Html => LangSpec {
                line_comments: &[],
                block_comment: Some(("<!--", "-->")),
                keywords: &[],
                types_uppercase: false,
                single_quote_lifetime: false,
            },
            Self::Yaml => LangSpec {
                line_comments: &["#"],
                block_comment: None,
                keywords: YAML_KEYWORDS,
                types_uppercase: false,
                single_quote_lifetime: false,
            },
            Self::Other => LangSpec {
                line_comments: &[],
                block_comment: None,
                keywords: &[],
                types_uppercase: false,
                single_quote_lifetime: false,
            },
        }
    }
}

struct LangSpec {
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    keywords: &'static [&'static str],
    types_uppercase: bool,
    single_quote_lifetime: bool,
}

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while",
];

const JS_KEYWORDS: &[&str] = &[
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
    "from",
    "function",
    "get",
    "if",
    "import",
    "in",
    "instanceof",
    "let",
    "new",
    "null",
    "of",
    "return",
    "set",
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
];

const TS_KEYWORDS: &[&str] = &[
    "abstract",
    "any",
    "as",
    "async",
    "await",
    "boolean",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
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
    "from",
    "function",
    "get",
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
    "of",
    "private",
    "protected",
    "public",
    "readonly",
    "return",
    "set",
    "static",
    "string",
    "super",
    "switch",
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
    "yield",
];

const PYTHON_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

const JSON_KEYWORDS: &[&str] = &["true", "false", "null"];
const TOML_KEYWORDS: &[&str] = &["true", "false"];

const GO_KEYWORDS: &[&str] = &[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "false",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "nil",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "true",
    "type",
    "var",
];

const C_KEYWORDS: &[&str] = &[
    "auto", "break", "case", "char", "const", "continue", "default", "do", "double", "else",
    "enum", "extern", "false", "float", "for", "goto", "if", "inline", "int", "long", "nullptr",
    "register", "return", "short", "signed", "sizeof", "static", "struct", "switch", "true",
    "typedef", "union", "unsigned", "void", "volatile", "while",
];

const CSHARP_KEYWORDS: &[&str] = &[
    "abstract",
    "as",
    "async",
    "await",
    "base",
    "bool",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "checked",
    "class",
    "const",
    "continue",
    "decimal",
    "default",
    "delegate",
    "do",
    "double",
    "else",
    "enum",
    "event",
    "explicit",
    "extern",
    "false",
    "finally",
    "fixed",
    "float",
    "for",
    "foreach",
    "get",
    "goto",
    "if",
    "implicit",
    "in",
    "int",
    "interface",
    "internal",
    "is",
    "lock",
    "long",
    "namespace",
    "new",
    "null",
    "object",
    "operator",
    "out",
    "override",
    "params",
    "private",
    "protected",
    "public",
    "readonly",
    "ref",
    "return",
    "sbyte",
    "sealed",
    "set",
    "short",
    "sizeof",
    "static",
    "string",
    "struct",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "uint",
    "ulong",
    "unchecked",
    "unsafe",
    "ushort",
    "using",
    "var",
    "virtual",
    "void",
    "volatile",
    "while",
];

const JAVA_KEYWORDS: &[&str] = &[
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "false",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "true",
    "try",
    "void",
    "volatile",
    "while",
];

const SHELL_KEYWORDS: &[&str] = &[
    "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if", "in",
    "local", "return", "select", "then", "until", "while",
];

const CSS_KEYWORDS: &[&str] = &["important", "inherit", "initial", "none", "unset"];
const YAML_KEYWORDS: &[&str] = &["false", "null", "true"];

/// Tokenize one line of source. Returns contiguous spans covering the whole
/// line (or an empty vector for an empty line).
pub fn highlight_line(language: Language, text: &str) -> Vec<TokenSpan> {
    if language == Language::Other {
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![TokenSpan {
                range: 0..text.len(),
                kind: TokenKind::Plain,
            }]
        };
    }
    let spec = language.spec();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut spans = Vec::new();
    let mut plain_start = 0usize;
    let mut index = 0usize;

    let flush_plain = |spans: &mut Vec<TokenSpan>, start: usize, end: usize| {
        if start < end {
            push_span(
                spans,
                TokenSpan {
                    range: start..end,
                    kind: TokenKind::Plain,
                },
            );
        }
    };

    while index < len {
        let rest = &text[index..];

        // Comments win over everything else.
        if spec
            .line_comments
            .iter()
            .any(|marker| rest.starts_with(marker))
        {
            flush_plain(&mut spans, plain_start, index);
            push_span(
                &mut spans,
                TokenSpan {
                    range: index..len,
                    kind: TokenKind::Comment,
                },
            );
            return spans;
        }
        if let Some((open, close)) = spec.block_comment {
            if rest.starts_with(open) {
                flush_plain(&mut spans, plain_start, index);
                let end = text[index + open.len()..]
                    .find(close)
                    .map(|offset| index + open.len() + offset + close.len())
                    .unwrap_or(len);
                push_span(
                    &mut spans,
                    TokenSpan {
                        range: index..end,
                        kind: TokenKind::Comment,
                    },
                );
                index = end;
                plain_start = index;
                continue;
            }
        }

        let ch = rest.chars().next().unwrap_or_default();
        if spec.single_quote_lifetime && ch == '\'' && is_rust_lifetime(rest) {
            index += ch.len_utf8();
            continue;
        }
        if is_string_quote(language, ch) {
            flush_plain(&mut spans, plain_start, index);
            let end = string_end(text, index, language);
            push_span(
                &mut spans,
                TokenSpan {
                    range: index..end,
                    kind: TokenKind::String,
                },
            );
            index = end;
            plain_start = index;
            continue;
        }
        if ch.is_ascii_digit() {
            flush_plain(&mut spans, plain_start, index);
            let end = number_end(text, index);
            push_span(
                &mut spans,
                TokenSpan {
                    range: index..end,
                    kind: TokenKind::Number,
                },
            );
            index = end;
            plain_start = index;
            continue;
        }
        if is_ident_start(ch) {
            let end = ident_end(text, index);
            let word = &text[index..end];
            if spec.keywords.contains(&word) {
                flush_plain(&mut spans, plain_start, index);
                push_span(
                    &mut spans,
                    TokenSpan {
                        range: index..end,
                        kind: TokenKind::Keyword,
                    },
                );
                plain_start = end;
            } else if spec.types_uppercase && ch.is_uppercase() {
                flush_plain(&mut spans, plain_start, index);
                push_span(
                    &mut spans,
                    TokenSpan {
                        range: index..end,
                        kind: TokenKind::Type,
                    },
                );
                plain_start = end;
            }
            index = end;
            continue;
        }

        index += ch.len_utf8();
    }
    flush_plain(&mut spans, plain_start, len);
    spans
}

fn push_span(spans: &mut Vec<TokenSpan>, span: TokenSpan) {
    if let Some(last) = spans.last_mut() {
        if last.kind == span.kind && last.range.end == span.range.start {
            last.range.end = span.range.end;
            return;
        }
    }
    spans.push(span);
}

fn is_rust_lifetime(rest: &str) -> bool {
    let mut chars = rest.chars();
    chars.next(); // '
    match chars.next() {
        Some(ch) if ch.is_alphabetic() || ch == '_' => {}
        _ => return false,
    }
    // A char literal closes quickly (`'a'`, `'\n'`); a lifetime has no closing
    // quote on the same identifier.
    let mut saw_close = false;
    for ch in rest.chars().skip(1).take(8) {
        if ch == '\'' {
            saw_close = true;
            break;
        }
        if !(ch.is_alphanumeric() || ch == '_' || ch == '\\') {
            break;
        }
    }
    !saw_close
}

fn is_string_quote(language: Language, ch: char) -> bool {
    match ch {
        '"' | '\'' => true,
        '`' => matches!(
            language,
            Language::JavaScript | Language::TypeScript | Language::Go | Language::Shell
        ),
        _ => false,
    }
}

fn string_end(text: &str, start: usize, language: Language) -> usize {
    let bytes = text.as_bytes();
    let quote = bytes[start] as char;
    let triple =
        matches!(quote, '"' | '\'') && text[start..].starts_with(&format!("{quote}{quote}{quote}"));
    let opener_len = if triple { 3 } else { 1 };
    let mut index = start + opener_len;
    while index < bytes.len() {
        let ch = text[index..].chars().next().unwrap_or_default();
        if ch == '\\' && language != Language::Go && !triple {
            index += 1;
            if index < bytes.len() {
                index += text[index..].chars().next().unwrap_or_default().len_utf8();
            }
            continue;
        }
        if triple {
            if text[index..].starts_with(&format!("{quote}{quote}{quote}")) {
                return index + 3;
            }
        } else if ch == quote {
            return index + ch.len_utf8();
        }
        index += ch.len_utf8();
    }
    bytes.len()
}

fn number_end(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut end = start;
    if bytes[start] == b'0'
        && matches!(
            bytes.get(start + 1).copied(),
            Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
        )
    {
        end += 2;
        while end < bytes.len() && (bytes[end].is_ascii_hexdigit() || bytes[end] == b'_') {
            end += 1;
        }
        return end;
    }
    while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'_') {
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b'.' && bytes.get(end + 1).is_some_and(u8::is_ascii_digit)
    {
        end += 1;
        while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'_') {
            end += 1;
        }
    }
    if end < bytes.len() && matches!(bytes[end], b'e' | b'E') {
        let mut probe = end + 1;
        if matches!(bytes.get(probe).copied(), Some(b'+' | b'-')) {
            probe += 1;
        }
        if bytes.get(probe).is_some_and(u8::is_ascii_digit) {
            end = probe;
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'_') {
                end += 1;
            }
        }
    }
    end
}

fn is_ident_start(ch: char) -> bool {
    ch.is_alphabetic() || ch == '_' || ch == '$'
}

fn ident_end(text: &str, start: usize) -> usize {
    let mut end = start;
    for ch in text[start..].chars() {
        if is_ident_start(ch) || ch.is_alphanumeric() {
            end += ch.len_utf8();
        } else {
            break;
        }
    }
    end
}

/// Split a line into syntax-coloured runs with search hits layered on top.
///
/// Search highlighting always wins for the background; syntax colour is kept
/// for the glyphs, so a match inside a string still looks like a string.
pub fn highlighted_runs(
    text: &str,
    language: Language,
    matches: &[DiffMatch],
    active: Option<DiffMatch>,
) -> Vec<StyledSpan> {
    if text.is_empty() {
        return Vec::new();
    }
    let tokens = highlight_line(language, text);
    let search = highlight_runs(text, matches, active);
    let mut boundaries = BTreeSet::new();
    boundaries.insert(0);
    boundaries.insert(text.len());
    for token in &tokens {
        boundaries.insert(token.range.start);
        boundaries.insert(token.range.end);
    }
    for (range, _) in &search {
        boundaries.insert(range.start);
        boundaries.insert(range.end);
    }
    let points: Vec<usize> = boundaries.into_iter().collect();
    let mut runs: Vec<StyledSpan> = Vec::new();
    let mut token_index = 0usize;
    let mut search_index = 0usize;
    for window in points.windows(2) {
        let start = window[0];
        let end = window[1];
        if start >= end {
            continue;
        }
        while token_index < tokens.len() && tokens[token_index].range.end <= start {
            token_index += 1;
        }
        while search_index < search.len() && search[search_index].0.end <= start {
            search_index += 1;
        }
        let token = tokens
            .get(token_index)
            .map(|span| span.kind)
            .unwrap_or(TokenKind::Plain);
        let highlight = search
            .get(search_index)
            .and_then(|(_, kind)| (*kind != Highlight::Plain).then_some(*kind));
        if let Some(last) = runs.last_mut() {
            if last.token == token && last.highlight == highlight && last.range.end == start {
                last.range.end = end;
                continue;
            }
        }
        runs.push(StyledSpan {
            range: start..end,
            token,
            highlight,
        });
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str, language: Language) -> Vec<(String, TokenKind)> {
        highlight_line(language, text)
            .into_iter()
            .map(|span| (text[span.range].to_string(), span.kind))
            .collect()
    }

    #[test]
    fn rust_line_splits_keywords_strings_comments_and_numbers() {
        let spans = kinds("fn main() { let x = \"hi\"; // note", Language::Rust);
        assert!(spans.contains(&("fn".to_string(), TokenKind::Keyword)));
        assert!(spans.contains(&("let".to_string(), TokenKind::Keyword)));
        assert!(spans.contains(&("\"hi\"".to_string(), TokenKind::String)));
        assert!(spans.contains(&("// note".to_string(), TokenKind::Comment)));

        let spans = kinds("let n = 0xff + 42;", Language::Rust);
        assert!(spans.contains(&("0xff".to_string(), TokenKind::Number)));
        assert!(spans.contains(&("42".to_string(), TokenKind::Number)));

        let spans = kinds("let v: Vec<String> = Vec::new();", Language::Rust);
        assert!(spans.contains(&("Vec".to_string(), TokenKind::Type)));
        assert!(spans.contains(&("String".to_string(), TokenKind::Type)));
    }

    #[test]
    fn rust_lifetimes_are_plain_but_char_literals_are_strings() {
        let spans = kinds("fn f<'a>(x: &'a str)", Language::Rust);
        assert!(
            spans.iter().all(|(_, kind)| *kind != TokenKind::String),
            "lifetimes must not start a string: {spans:?}"
        );
        let spans = kinds("let c = 'x';", Language::Rust);
        assert!(spans.contains(&("'x'".to_string(), TokenKind::String)));
    }

    #[test]
    fn python_and_json_use_their_own_comments_and_keywords() {
        let spans = kinds("def f(x): # comment", Language::Python);
        assert!(spans.contains(&("def".to_string(), TokenKind::Keyword)));
        assert!(spans.contains(&("# comment".to_string(), TokenKind::Comment)));
        let spans = kinds("{\"ok\": true, \"n\": 12}", Language::Json);
        assert!(spans.contains(&("\"ok\"".to_string(), TokenKind::String)));
        assert!(spans.contains(&("true".to_string(), TokenKind::Keyword)));
        assert!(spans.contains(&("12".to_string(), TokenKind::Number)));
    }

    #[test]
    fn tokens_cover_the_whole_line_without_gaps_or_overlaps() {
        let text = "  let msg = \"a\\\"b\"; /* tail */ 42  ";
        let tokens = highlight_line(Language::Rust, text);
        let mut cursor = 0;
        for token in &tokens {
            assert_eq!(token.range.start, cursor);
            assert!(token.range.end > token.range.start);
            assert!(text.is_char_boundary(token.range.start));
            assert!(text.is_char_boundary(token.range.end));
            cursor = token.range.end;
        }
        assert_eq!(cursor, text.len());
        assert!(highlight_line(Language::Other, "").is_empty());
    }

    #[test]
    fn unknown_languages_and_unterminated_strings_stay_bounded() {
        let spans = kinds("whatever 123", Language::Other);
        assert_eq!(spans, vec![("whatever 123".to_string(), TokenKind::Plain)]);
        let spans = kinds("let x = \"unterminated", Language::Rust);
        assert_eq!(
            spans.last().unwrap(),
            &("\"unterminated".to_string(), TokenKind::String)
        );
        let spans = kinds("/* open forever", Language::C);
        assert_eq!(
            spans.last().unwrap(),
            &("/* open forever".to_string(), TokenKind::Comment)
        );
    }

    #[test]
    fn highlight_runs_keep_syntax_colour_and_layer_search_hits() {
        let text = "let foo = foo;";
        let matches = vec![
            DiffMatch {
                line: 0,
                start: 4,
                end: 7,
            },
            DiffMatch {
                line: 0,
                start: 11,
                end: 14,
            },
        ];
        let runs = highlighted_runs(text, Language::Rust, &matches, Some(matches[0]));
        // "let" stays a keyword even though search highlights start later.
        assert_eq!(
            &text[runs[0].range.clone()],
            "let",
            "first run is the keyword"
        );
        assert_eq!(runs[0].token, TokenKind::Keyword);
        assert_eq!(runs[0].highlight, None);

        let first_hit = runs
            .iter()
            .find(|run| run.range == (4..7))
            .expect("first match run");
        assert_eq!(first_hit.token, TokenKind::Plain);
        assert_eq!(first_hit.highlight, Some(Highlight::ActiveMatch));

        let second_hit = runs
            .iter()
            .find(|run| run.range == (11..14))
            .expect("second match run");
        assert_eq!(second_hit.highlight, Some(Highlight::Match));

        // Runs remain contiguous and cover the entire line.
        let mut cursor = 0;
        for run in &runs {
            assert_eq!(run.range.start, cursor);
            cursor = run.range.end;
        }
        assert_eq!(cursor, text.len());
    }

    #[test]
    fn search_hits_inside_syntax_tokens_keep_the_token_kind() {
        let text = "let s = \"hello\";";
        let matches = vec![DiffMatch {
            line: 0,
            start: 9,
            end: 14,
        }];
        let runs = highlighted_runs(text, Language::Rust, &matches, None);
        assert_eq!(runs[0].token, TokenKind::Keyword);
        assert_eq!(runs[0].highlight, None);
        let hit = runs
            .iter()
            .find(|run| run.range == (9..14))
            .expect("match run");
        assert_eq!(hit.token, TokenKind::String, "string colour survives a hit");
        assert_eq!(hit.highlight, Some(Highlight::Match));

        let keyword = vec![DiffMatch {
            line: 0,
            start: 0,
            end: 3,
        }];
        let runs = highlighted_runs(text, Language::Rust, &keyword, Some(keyword[0]));
        let hit = runs
            .iter()
            .find(|run| run.range == (0..3))
            .expect("keyword hit");
        assert_eq!(hit.token, TokenKind::Keyword);
        assert_eq!(hit.highlight, Some(Highlight::ActiveMatch));
    }

    #[test]
    fn highlight_runs_work_without_search_matches() {
        let runs = highlighted_runs("let x = 1;", Language::Rust, &[], None);
        assert!(runs.iter().all(|run| run.highlight.is_none()));
        assert!(runs.iter().any(|run| run.token == TokenKind::Keyword));
        assert!(runs.iter().any(|run| run.token == TokenKind::Number));
    }

    #[test]
    fn language_detection_knows_common_extensions() {
        assert_eq!(Language::from_path("src/main.rs"), Language::Rust);
        assert_eq!(Language::from_path("web/app.tsx"), Language::TypeScript);
        assert_eq!(Language::from_path("README.md"), Language::Other);
        assert_eq!(Language::from_path("Cargo.toml"), Language::Toml);
    }
}
