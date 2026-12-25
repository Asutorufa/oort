//! A small syntax highlighter for shared pages.
//!
//! It knows comments, strings, numbers and keywords, not grammars: enough to read code by in any
//! common language, deterministic, and without megabytes of syntax definitions in the binary.

use crate::escape_html;

struct Lang {
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    quotes: &'static [char],
    /// Quotes that may span lines.
    multiline: &'static [char],
    keywords: &'static [&'static str],
}

const C_COMMENT: Option<(&str, &str)> = Some(("/*", "*/"));

const RUST: Lang = Lang {
    line_comments: &["//"],
    block_comment: C_COMMENT,
    quotes: &['"'],
    multiline: &['"'],
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
        "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true",
        "type", "unsafe", "use", "where", "while",
    ],
};
const SCRIPT: Lang = Lang {
    line_comments: &["//"],
    block_comment: C_COMMENT,
    quotes: &['"', '\'', '`'],
    multiline: &['`'],
    keywords: &[
        "abstract",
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
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "let",
        "new",
        "null",
        "number",
        "of",
        "private",
        "protected",
        "public",
        "readonly",
        "return",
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
        "var",
        "void",
        "while",
        "yield",
    ],
};
/// C, C++, C#, Go, Java, Kotlin, Swift, PHP and their like.
const BRACES: Lang = Lang {
    line_comments: &["//"],
    block_comment: C_COMMENT,
    quotes: &['"', '\''],
    multiline: &[],
    keywords: &[
        "abstract",
        "auto",
        "bool",
        "boolean",
        "break",
        "case",
        "catch",
        "chan",
        "char",
        "class",
        "const",
        "continue",
        "default",
        "defer",
        "delete",
        "do",
        "double",
        "else",
        "enum",
        "extends",
        "extern",
        "false",
        "final",
        "finally",
        "float",
        "for",
        "foreach",
        "fun",
        "func",
        "function",
        "go",
        "goto",
        "guard",
        "if",
        "implements",
        "import",
        "in",
        "include",
        "int",
        "interface",
        "internal",
        "let",
        "long",
        "map",
        "namespace",
        "new",
        "nil",
        "null",
        "nullptr",
        "override",
        "package",
        "private",
        "protected",
        "protocol",
        "public",
        "range",
        "return",
        "select",
        "short",
        "signed",
        "sizeof",
        "static",
        "string",
        "struct",
        "super",
        "switch",
        "template",
        "this",
        "throw",
        "throws",
        "true",
        "try",
        "type",
        "typedef",
        "typename",
        "union",
        "unsigned",
        "using",
        "val",
        "var",
        "virtual",
        "void",
        "volatile",
        "when",
        "while",
    ],
};
const PYTHON: Lang = Lang {
    line_comments: &["#"],
    block_comment: None,
    quotes: &['"', '\''],
    multiline: &[],
    keywords: &[
        "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
        "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import",
        "in", "is", "lambda", "match", "None", "nonlocal", "not", "or", "pass", "raise", "return",
        "self", "True", "try", "while", "with", "yield",
    ],
};
const RUBY: Lang = Lang {
    line_comments: &["#"],
    block_comment: None,
    quotes: &['"', '\''],
    multiline: &[],
    keywords: &[
        "and", "begin", "break", "case", "class", "def", "do", "else", "elsif", "end", "ensure",
        "false", "for", "if", "in", "module", "next", "nil", "not", "or", "require", "rescue",
        "return", "self", "super", "then", "true", "unless", "until", "when", "while", "yield",
    ],
};
const SHELL: Lang = Lang {
    line_comments: &["#"],
    block_comment: None,
    quotes: &['"', '\''],
    multiline: &['"', '\''],
    keywords: &[
        "case", "cd", "do", "done", "echo", "elif", "else", "esac", "exit", "export", "fi", "for",
        "function", "if", "in", "local", "return", "set", "source", "then", "until", "while",
    ],
};
const SQL: Lang = Lang {
    line_comments: &["--"],
    block_comment: C_COMMENT,
    quotes: &['\'', '"'],
    multiline: &['\''],
    keywords: &[
        "add",
        "all",
        "alter",
        "and",
        "as",
        "asc",
        "begin",
        "between",
        "by",
        "case",
        "check",
        "commit",
        "constraint",
        "create",
        "default",
        "delete",
        "desc",
        "distinct",
        "drop",
        "else",
        "end",
        "exists",
        "foreign",
        "from",
        "group",
        "having",
        "if",
        "in",
        "index",
        "inner",
        "insert",
        "integer",
        "into",
        "is",
        "join",
        "key",
        "left",
        "like",
        "limit",
        "not",
        "null",
        "on",
        "or",
        "order",
        "outer",
        "primary",
        "references",
        "returning",
        "right",
        "select",
        "set",
        "table",
        "text",
        "then",
        "trigger",
        "union",
        "unique",
        "update",
        "values",
        "view",
        "when",
        "where",
        "with",
    ],
};
/// JSON, YAML, TOML, INI, Dockerfile, Makefile.
const DATA: Lang = Lang {
    line_comments: &["#"],
    block_comment: None,
    quotes: &['"', '\''],
    multiline: &[],
    keywords: &["false", "no", "null", "on", "true", "yes"],
};
const CSS: Lang = Lang {
    line_comments: &[],
    block_comment: C_COMMENT,
    quotes: &['"', '\''],
    multiline: &[],
    keywords: &["and", "from", "important", "media", "not", "supports", "to"],
};
const MARKUP: Lang = Lang {
    line_comments: &[],
    block_comment: Some(("<!--", "-->")),
    quotes: &['"'],
    multiline: &['"'],
    keywords: &[],
};

fn language(name: &str) -> Option<&'static Lang> {
    Some(match name.to_ascii_lowercase().as_str() {
        "rust" | "rs" => &RUST,
        "js" | "javascript" | "jsx" | "mjs" | "ts" | "typescript" | "tsx" => &SCRIPT,
        "c" | "h" | "cpp" | "c++" | "cc" | "hpp" | "cs" | "csharp" | "go" | "java" | "kotlin"
        | "kt" | "swift" | "php" | "scala" | "dart" | "groovy" | "zig" | "proto" => &BRACES,
        "py" | "python" => &PYTHON,
        "rb" | "ruby" | "elixir" | "ex" => &RUBY,
        "sh" | "bash" | "zsh" | "shell" | "console" | "fish" => &SHELL,
        "sql" | "sqlite" | "postgres" | "postgresql" | "mysql" => &SQL,
        "json" | "jsonc" | "yaml" | "yml" | "toml" | "ini" | "conf" | "dockerfile" | "make"
        | "makefile" | "env" => &DATA,
        "css" | "scss" | "less" => &CSS,
        "html" | "xml" | "svg" | "vue" | "svelte" => &MARKUP,
        _ => return None,
    })
}

/// `code` as HTML with `hljs-*` spans; just escaped when the language is not known.
pub fn to_html(code: &str, lang: &str) -> String {
    let Some(lang) = language(lang) else {
        return escape_html(code);
    };
    let sql = std::ptr::eq(lang, &SQL);
    let mut out = String::with_capacity(code.len() * 2);
    let mut rest = code;
    let mut prev = '\n';
    while let Some(ch) = rest.chars().next() {
        let (len, class) = if let Some((open, close)) = lang.block_comment
            && let Some(body) = rest.strip_prefix(open)
        {
            let end = body
                .find(close)
                .map_or(rest.len(), |i| open.len() + i + close.len());
            (end, "comment")
        } else if starts_comment(lang, rest, prev) {
            (rest.find('\n').unwrap_or(rest.len()), "comment")
        } else if lang.quotes.contains(&ch) {
            match string_len(rest, ch, lang.multiline.contains(&ch)) {
                Some(len) => (len, "string"),
                None => (ch.len_utf8(), ""),
            }
        } else if ch.is_alphabetic() || ch == '_' {
            let len = word_len(rest);
            let word = &rest[..len];
            let known = if sql {
                lang.keywords.contains(&word.to_ascii_lowercase().as_str())
            } else {
                lang.keywords.contains(&word)
            };
            let after = &rest[len..];
            // Rust's macros: `println!(…)`, `vec![…]`.
            let call = ["!(", "![", "!{", "! {"]
                .iter()
                .any(|m| after.starts_with(m));
            let class = if known {
                "keyword"
            } else if call {
                "built_in"
            } else if after.starts_with('(') {
                "title"
            } else {
                ""
            };
            (len + usize::from(class == "built_in"), class)
        } else if ch.is_ascii_digit() {
            (word_len(rest), "number")
        } else {
            (ch.len_utf8(), "")
        };
        let token = &rest[..len];
        if class.is_empty() {
            out.push_str(&escape_html(token));
        } else {
            out.push_str(&format!(
                "<span class=\"hljs-{class}\">{}</span>",
                escape_html(token)
            ));
        }
        prev = token.chars().next_back().unwrap_or(prev);
        rest = &rest[len..];
    }
    out
}

/// `#` starts a comment only where a word could (`$#`, `a#b` and `#fff;` do not).
fn starts_comment(lang: &Lang, rest: &str, prev: char) -> bool {
    lang.line_comments
        .iter()
        .any(|c| rest.starts_with(c) && (*c != "#" || prev.is_whitespace()))
}

fn word_len(s: &str) -> usize {
    s.find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(s.len())
}

/// The length of the string literal `s` starts with, or `None` if it does not end.
fn string_len(s: &str, quote: char, multiline: bool) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in s.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '\n' if !multiline => return None,
            c if c == quote => return Some(i + c.len_utf8()),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(html: &str) -> String {
        regex::Regex::new("<[^>]+>")
            .unwrap()
            .replace_all(html, "")
            .into_owned()
    }

    #[test]
    fn marks_the_parts_and_loses_nothing() {
        let code = "// a <b>\nfn main() { let x = \"q\\\"z\"; 42 }";
        let html = to_html(code, "rust");
        assert!(html.contains("<span class=\"hljs-comment\">// a &lt;b&gt;</span>\n"));
        assert!(html.contains(
            "<span class=\"hljs-keyword\">fn</span> <span class=\"hljs-title\">main</span>"
        ));
        assert!(html.contains("<span class=\"hljs-number\">42</span>"));
        assert_eq!(text(&html), escape_html(code));
        assert!(
            to_html("dbg!(a != b)", "rust")
                .starts_with("<span class=\"hljs-built_in\">dbg!</span>(a !=")
        );
    }

    #[test]
    fn awkward_input_is_only_escaped() {
        for (lang, code) in [
            ("python", "it's not \"closed"),
            ("bash", "echo $# a#b"),
            ("c", "/* never closed é"),
            ("nope", "<script>"),
            ("sql", "SELECT 'a\nb' -- é"),
        ] {
            assert_eq!(text(&to_html(code, lang)), escape_html(code), "{lang}");
        }
        assert!(!to_html("echo $# a#b", "bash").contains("comment"));
        assert!(to_html("select 1", "sql").contains("keyword"));
    }
}
