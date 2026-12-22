//! Colours for code, one line at a time.
//!
//! A diff shows fragments, so a real parser has nothing to hold on to. Comments, strings, numbers
//! and keywords can be told from a single line, and that is what the eye needs in a review.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Comment,
    Text,
    Number,
    Keyword,
    /// Types and constants: names that begin with a capital letter.
    Type,
    Call,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    comment: &'static [&'static str],
    keywords: &'static [&'static str],
    quotes: &'static str,
}

const C_LIKE: &[&str] = &["//", "/*", "* "];
const HASH: &[&str] = &["#"];
const RUST: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use",
    "where", "while",
];
const SCRIPT: &[&str] = &[
    "abstract",
    "as",
    "async",
    "await",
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
    "of",
    "private",
    "protected",
    "public",
    "readonly",
    "return",
    "static",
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
];
const C_FAMILY: &[&str] = &[
    "abstract",
    "auto",
    "bool",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "constexpr",
    "continue",
    "default",
    "delete",
    "do",
    "double",
    "else",
    "enum",
    "explicit",
    "extends",
    "extern",
    "false",
    "final",
    "finally",
    "float",
    "for",
    "foreach",
    "goto",
    "if",
    "implements",
    "import",
    "in",
    "inline",
    "int",
    "interface",
    "internal",
    "is",
    "let",
    "long",
    "namespace",
    "new",
    "null",
    "nullptr",
    "override",
    "package",
    "private",
    "protected",
    "public",
    "readonly",
    "return",
    "sealed",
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
    "true",
    "try",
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
];
const GO: &[&str] = &[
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
const PYTHON: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "self", "try",
    "while", "with", "yield",
];
const RUBY: &[&str] = &[
    "begin", "break", "case", "class", "def", "do", "else", "elsif", "end", "ensure", "false",
    "for", "if", "in", "module", "next", "nil", "not", "or", "rescue", "return", "self", "super",
    "then", "true", "unless", "until", "when", "while", "yield",
];
const PHP: &[&str] = &[
    "abstract",
    "array",
    "as",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "declare",
    "default",
    "do",
    "echo",
    "else",
    "elseif",
    "enum",
    "extends",
    "false",
    "final",
    "finally",
    "fn",
    "for",
    "foreach",
    "function",
    "if",
    "implements",
    "instanceof",
    "interface",
    "match",
    "namespace",
    "new",
    "null",
    "private",
    "protected",
    "public",
    "readonly",
    "return",
    "static",
    "switch",
    "throw",
    "trait",
    "true",
    "try",
    "use",
    "var",
    "while",
    "yield",
];
const SHELL: &[&str] = &[
    "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if", "in",
    "local", "return", "set", "then", "until", "while",
];
const SQL: &[&str] = &[
    "ALTER", "AND", "AS", "BY", "CREATE", "DELETE", "DROP", "FROM", "GROUP", "HAVING", "INDEX",
    "INNER", "INSERT", "INTO", "IS", "JOIN", "LEFT", "LIMIT", "NOT", "NULL", "ON", "OR", "ORDER",
    "SELECT", "SET", "TABLE", "UNION", "UPDATE", "VALUES", "WHERE", "and", "as", "by", "create",
    "delete", "from", "group", "insert", "into", "is", "join", "left", "limit", "not", "null",
    "on", "or", "order", "select", "set", "table", "update", "values", "where",
];
const STYLE: &[&str] = &["auto", "important", "inherit", "initial", "none", "unset"];
const CONFIG: &[&str] = &["false", "no", "null", "off", "on", "true", "yes"];

impl Language {
    /// Guessed from the file name. `None` leaves the text as it is.
    pub fn of(path: &str) -> Option<Self> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let extension = name
            .rsplit_once('.')
            .map_or(name, |(_, extension)| extension);
        let new = |comment, keywords, quotes| {
            Some(Self {
                comment,
                keywords,
                quotes,
            })
        };
        match extension.to_ascii_lowercase().as_str() {
            "rs" => new(C_LIKE, RUST, "\""),
            "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "vue" | "svelte" => {
                new(C_LIKE, SCRIPT, "\"'`")
            }
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "cs" | "java" | "kt" | "kts" | "swift"
            | "scala" | "dart" | "glsl" | "wgsl" | "hlsl" | "m" => new(C_LIKE, C_FAMILY, "\"'"),
            "go" => new(C_LIKE, GO, "\"'`"),
            "php" => new(&["//", "/*", "* ", "#"], PHP, "\"'"),
            "py" | "pyi" => new(HASH, PYTHON, "\"'"),
            "rb" | "rake" | "gemfile" => new(HASH, RUBY, "\"'"),
            "sh" | "bash" | "zsh" | "ps1" | "psm1" | "dockerfile" | "makefile" | "justfile" => {
                new(HASH, SHELL, "\"'")
            }
            "sql" => new(&["--", "/*"], SQL, "'\""),
            "css" | "scss" | "less" => new(C_LIKE, STYLE, "\"'"),
            "json" | "jsonc" => new(&["//"], CONFIG, "\""),
            "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "env" | "properties"
            | "gitignore" | "editorconfig" => new(HASH, CONFIG, "\"'"),
            "html" | "htm" | "xml" | "svg" => new(&["<!--"], &[], "\"'"),
            _ => None,
        }
    }

    /// Coloured parts of `line`, from left to right.
    pub fn tokens(self, line: &str) -> Vec<(Range<usize>, Token)> {
        let mut tokens = Vec::new();
        let bytes = line.as_bytes();
        let mut at = line.len() - line.trim_start().len();
        // The middle of a block comment: `* text`.
        let is_inside = self.comment.contains(&"* ")
            && (line[at..].starts_with("* ") || line[at..].starts_with("*/") || &line[at..] == "*");
        if is_inside {
            return vec![(at..line.len(), Token::Comment)];
        }
        while at < line.len() {
            let rest = &line[at..];
            let Some(first) = rest.chars().next() else {
                break;
            };
            let begins_comment = self.comment.iter().any(|start| {
                // `#` in `a#b` or `$#` is not a comment, and `//` in `http://` is not one either.
                let is_free = match bytes.get(at.wrapping_sub(1)) {
                    None | Some(b' ' | b';' | b'{' | b'}' | b')' | b',') => true,
                    Some(_) => *start != "#" && bytes.get(at.wrapping_sub(1)) != Some(&b':'),
                };
                *start != "* " && is_free && rest.starts_with(start)
            });
            if begins_comment {
                let end = rest
                    .starts_with("/*")
                    .then(|| rest.find("*/").map(|end| at + end + 2))
                    .flatten()
                    .unwrap_or(line.len());
                tokens.push((at..end, Token::Comment));
                at = end;
            } else if self.quotes.contains(first) {
                let end = at + quoted(rest, first);
                tokens.push((at..end, Token::Text));
                at = end;
            } else if first.is_ascii_digit() {
                let length = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_'))
                    .unwrap_or(rest.len());
                tokens.push((at..at + length, Token::Number));
                at += length;
            } else if first.is_alphabetic() || first == '_' {
                let length = rest
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                let word = &rest[..length];
                let token = if self.keywords.contains(&word) {
                    Some(Token::Keyword)
                } else if rest[length..].starts_with(['(', '!']) && !self.keywords.is_empty() {
                    Some(Token::Call)
                } else if first.is_uppercase() && !self.keywords.is_empty() {
                    Some(Token::Type)
                } else {
                    None
                };
                tokens.extend(token.map(|token| (at..at + length, token)));
                at += length;
            } else {
                at += first.len_utf8();
            }
        }
        tokens
    }
}

/// The length of the text in quotes at the start of `text`, or all of it when it is not closed.
fn quoted(text: &str, quote: char) -> usize {
    let mut is_escaped = false;
    for (ix, c) in text.char_indices().skip(1) {
        if is_escaped {
            is_escaped = false;
        } else if c == '\\' {
            is_escaped = true;
        } else if c == quote {
            return ix + c.len_utf8();
        }
    }
    text.len()
}

/// The part in the middle in which two versions of a line differ, as byte ranges. `None` when
/// they have too little in common for that to help.
pub fn difference(old: &str, new: &str) -> Option<(Range<usize>, Range<usize>)> {
    let same = |(a, b): &(char, char)| a == b;
    let start: usize = old
        .chars()
        .zip(new.chars())
        .take_while(same)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let end: usize = old[start..]
        .chars()
        .rev()
        .zip(new[start..].chars().rev())
        .take_while(same)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let common = old[..start].trim().len() + old[old.len() - end..].trim().len();
    (common * 3 >= old.trim().len().max(new.trim().len()))
        .then(|| (start..old.len() - end, start..new.len() - end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &str, line: &str) -> Vec<(String, Token)> {
        let tokens = Language::of(path).unwrap().tokens(line);
        tokens
            .into_iter()
            .map(|(range, token)| (line[range].to_owned(), token))
            .collect()
    }

    #[test]
    fn a_line_is_split_into_tokens() {
        let tokens = read("src/a.rs", r#"let x = Some("a // \" б"); // done"#);
        let expected = [
            ("let", Token::Keyword),
            ("Some", Token::Call),
            (r#""a // \" б""#, Token::Text),
            ("// done", Token::Comment),
        ];
        assert_eq!(
            tokens,
            expected.map(|(text, token)| (text.to_owned(), token))
        );
        assert_eq!(read("x.py", "url # http").len(), 1);
        assert!(read("x.js", "http://a").is_empty());
    }

    #[test]
    fn only_the_changed_middle_is_marked() {
        let (old, new) = difference("run(шаг);", "run(шаг, 2);").unwrap();
        assert_eq!((old.len(), &"run(шаг, 2);"[new]), (0, ", 2"));
        assert!(difference("alpha", "omega 5").is_none());
    }
}
