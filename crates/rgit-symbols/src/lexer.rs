//! Splits a whole file into words, texts, comments and signs.

use crate::{Family, Language};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    /// A name or a keyword. In PHP with its namespace: `App\Models\User`.
    Word,
    /// `$name` in PHP.
    Variable,
    /// Something in quotes, or a number.
    Text,
    Comment,
    /// One sign, or one of `::`, `->`, `?->`, `?.`, `=>`, `:=`, `...`.
    Sign,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lexeme {
    pub token: Token,
    pub start: usize,
    pub end: usize,
    /// The first line is 1.
    pub line: u32,
}

const SIGNS: [&str; 7] = ["?->", "...", "::", "->", "?.", "=>", ":="];

pub fn is_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

struct Lexer<'a> {
    text: &'a str,
    family: Family,
    at: usize,
    line: u32,
    found: Vec<Lexeme>,
}

/// `is_fragment`: a single line of code, without the tags that begin code in some files.
pub fn lex(text: &str, language: Language, is_fragment: bool) -> Vec<Lexeme> {
    let mut lexer = Lexer {
        text,
        family: language.family,
        at: 0,
        line: 1,
        found: Vec::new(),
    };
    if is_fragment {
        lexer.code(text.len());
    } else if language.is_component {
        while let Some(begin) = lexer.rest().find("<script") {
            let Some(open) = lexer.rest()[begin..].find('>') else {
                break;
            };
            lexer.skip(begin + open + 1);
            let end = lexer.rest().find("</script").unwrap_or(lexer.rest().len());
            lexer.code(lexer.at + end);
        }
    } else if language.family == Family::Php {
        while let Some(begin) = lexer.rest().find("<?") {
            lexer.skip(begin + 2);
            if lexer.rest().starts_with("php") {
                lexer.skip(3);
            }
            lexer.code(text.len());
        }
    } else {
        lexer.code(text.len());
    }
    lexer.found
}

impl<'a> Lexer<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn skip(&mut self, length: usize) {
        let end = (self.at + length).min(self.text.len());
        let passed = self.text.as_bytes()[self.at..end].iter();
        let lines = passed.filter(|byte| **byte == b'\n').count();
        self.line += u32::try_from(lines).unwrap_or(0);
        self.at = end;
    }

    fn take(&mut self, token: Token, length: usize) {
        let (start, line) = (self.at, self.line);
        self.skip(length);
        self.found.push(Lexeme {
            token,
            start,
            end: self.at,
            line,
        });
    }

    /// Until `end`, or the end of a block of PHP.
    fn code(&mut self, end: usize) {
        use Family::{CSharp, Go, Java, Php, Python, Ruby, Rust, Script};
        while self.at < end {
            let rest = &self.text[self.at..end];
            let Some(first) = rest.chars().next() else {
                break;
            };
            let to_line_end = || rest.find('\n').unwrap_or(rest.len());
            let has_hashes = matches!(self.family, Python | Ruby)
                || self.family == Php && !rest.starts_with("#[");
            if first.is_whitespace() {
                self.skip(first.len_utf8());
            } else if self.family == Php && rest.starts_with("?>") {
                return self.skip(2);
            } else if first == '#' && has_hashes {
                self.take(Token::Comment, to_line_end());
            } else if rest.starts_with("//") && !matches!(self.family, Python | Ruby) {
                // A PHP tag also ends within a comment.
                let length = to_line_end();
                let tag = rest[..length].find("?>").filter(|_| self.family == Php);
                self.take(Token::Comment, tag.unwrap_or(length));
            } else if rest.starts_with("/*") {
                let length = rest.find("*/").map_or(rest.len(), |end| end + 2);
                self.take(Token::Comment, length);
            } else if self.family == Php && rest.starts_with("<<<") {
                self.take(Token::Text, heredoc(rest));
            } else if rest.starts_with("\"\"\"") || self.family == Python && rest.starts_with("'''")
            {
                let length = rest[3..].find(&rest[..3]).map_or(rest.len(), |end| end + 6);
                self.take(Token::Text, length);
            } else if first == '`' && matches!(self.family, Script | Go) {
                let length = if self.family == Go {
                    rest[1..].find('`').map_or(rest.len(), |end| end + 2)
                } else {
                    template(rest)
                };
                self.take(Token::Text, length);
            } else if first == '\'' && self.family == Rust {
                let mut next = rest[1..].chars();
                let is_letter = next.next() == Some('\\') || next.next() == Some('\'');
                if is_letter {
                    self.take(Token::Text, quoted(rest, '\'', false));
                } else {
                    // A lifetime: only its name would be of use.
                    self.skip(1 + rest[1..].find(|c| !is_name(c)).unwrap_or(0));
                }
            } else if first == '"' || first == '\'' {
                let has_lines = matches!(self.family, Php | Rust | Ruby);
                self.take(Token::Text, quoted(rest, first, has_lines));
            } else if self.family == Rust && raw(rest).is_some() {
                self.take(Token::Text, raw(rest).unwrap_or(1));
            } else if first == '/' && self.family == Script && self.expects_value() {
                self.take(Token::Text, regex(rest).unwrap_or(1));
            } else if first == '$' && self.family == Php {
                let name = &rest[1..];
                let length = name.find(|c| !is_name(c)).unwrap_or(name.len());
                self.take(Token::Variable, 1 + length);
            } else if first.is_ascii_digit() {
                // Not `1..n` and not `1.max(2)`.
                let length = rest.find(|c| !is_name(c)).unwrap_or(rest.len());
                self.take(Token::Text, length);
            } else if is_name(first)
                || first == '\\' && self.family == Php
                || first == '$' && matches!(self.family, Script | Java)
                || first == '@' && self.family == CSharp
            {
                let belongs = |c: char| {
                    is_name(c)
                        || c == '\\' && self.family == Php
                        || c == '$' && matches!(self.family, Script | Java)
                };
                let length = rest[first.len_utf8()..]
                    .find(|c| !belongs(c))
                    .map_or(rest.len(), |end| end + first.len_utf8());
                self.take(Token::Word, length);
            } else {
                let sign = SIGNS.iter().find(|sign| rest.starts_with(**sign));
                let is_known = |sign: &&&str| {
                    // `?.5` and `a ?.b : c` are rare enough. `:=` is one sign only in Go and Python.
                    **sign != ":=" || matches!(self.family, Go | Python)
                };
                let length = sign.filter(is_known).map_or(first.len_utf8(), |s| s.len());
                self.take(Token::Sign, length);
            }
        }
    }

    /// Whether a `/` here begins a pattern, and does not divide.
    fn expects_value(&self) -> bool {
        let Some(last) = self
            .found
            .iter()
            .rev()
            .find(|one| one.token != Token::Comment)
        else {
            return true;
        };
        let text = &self.text[last.start..last.end];
        match last.token {
            Token::Word => matches!(text, "return" | "typeof" | "case" | "in" | "of" | "await"),
            // `</b>` and `/>` belong to tags inside code.
            Token::Sign => !matches!(text, ")" | "]" | "}" | "<"),
            _ => false,
        }
    }
}

fn quoted(text: &str, quote: char, has_lines: bool) -> usize {
    let mut is_escaped = false;
    for (ix, c) in text.char_indices().skip(1) {
        if c == '\n' && !has_lines && !is_escaped {
            // Not closed. The next line is code again.
            return ix;
        }
        if is_escaped {
            is_escaped = false;
        } else if c == '\\' {
            is_escaped = true;
        } else if c == quote {
            return ix + 1;
        }
    }
    text.len()
}

/// `` `text ${code} text` ``, also with another one inside the code.
fn template(text: &str) -> usize {
    let bytes = text.as_bytes();
    // For every open `${` how many braces are open in it.
    let mut inside: Vec<usize> = Vec::new();
    let mut at = 1;
    let mut texts = 1;
    while let Some(byte) = bytes.get(at) {
        let is_text = texts > inside.len();
        match byte {
            b'\\' => at += 1,
            b'`' if is_text => {
                texts -= 1;
                if texts == 0 {
                    return at + 1;
                }
            }
            b'`' => texts += 1,
            b'$' if is_text && bytes.get(at + 1) == Some(&b'{') => {
                inside.push(0);
                at += 1;
            }
            b'{' if !is_text => {
                if let Some(open) = inside.last_mut() {
                    *open += 1;
                }
            }
            b'}' if !is_text => match inside.last_mut() {
                Some(open) if *open > 0 => *open -= 1,
                _ => {
                    inside.pop();
                }
            },
            _ => {}
        }
        at += 1;
    }
    text.len()
}

fn regex(text: &str) -> Option<usize> {
    let (mut is_escaped, mut is_set) = (false, false);
    for (ix, c) in text.char_indices().skip(1) {
        match c {
            '\n' => return None,
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '[' => is_set = true,
            ']' => is_set = false,
            '/' if !is_set => {
                let flags = &text[ix + 1..];
                return Some(ix + 1 + flags.find(|c| !is_name(c)).unwrap_or(flags.len()));
            }
            _ => {}
        }
    }
    None
}

/// `r"…"`, `r#"…"#` and the same with a `b` before it.
fn raw(text: &str) -> Option<usize> {
    let inside = text.strip_prefix('b').unwrap_or(text).strip_prefix('r')?;
    let hashes = inside.len() - inside.trim_start_matches('#').len();
    let body = inside[hashes..].strip_prefix('"')?;
    let close = format!("\"{}", "#".repeat(hashes));
    let before = text.len() - body.len();
    Some(
        body.find(&close)
            .map_or(text.len(), |end| before + end + close.len()),
    )
}

fn heredoc(text: &str) -> usize {
    let name = text[3..].trim_start_matches([' ', '\t', '"', '\'']);
    let name = &name[..name.find(|c| !is_name(c)).unwrap_or(name.len())];
    if name.is_empty() {
        return 3;
    }
    let mut at = text.find('\n').map_or(text.len(), |end| end + 1);
    while at < text.len() {
        let line = &text[at..];
        let inside = line.trim_start_matches([' ', '\t']);
        if let Some(rest) = inside.strip_prefix(name)
            && !rest.starts_with(is_name)
        {
            return text.len() - rest.len();
        }
        at += line.find('\n').map_or(line.len(), |end| end + 1);
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(path: &str, text: &str) -> Vec<(String, u32)> {
        let found = lex(text, Language::of(path).unwrap(), false);
        let names = found
            .iter()
            .filter(|one| matches!(one.token, Token::Word | Token::Variable));
        names
            .map(|one| (text[one.start..one.end].to_owned(), one.line))
            .collect()
    }

    fn only(path: &str, text: &str) -> Vec<String> {
        words(path, text)
            .into_iter()
            .map(|(word, _)| word)
            .collect()
    }

    #[test]
    fn php_is_read_between_its_tags() {
        let text = "<b>no</b>\n<?php # x\n/* y\n */ $a->b(\"c $d\", 'e\\'');\n$x = <<<END\n  no {$no}\n  END;\nApp\\B::c(); // z ?>no<?= $f ?>";
        let expected = [
            ("$a", 4),
            ("b", 4),
            ("$x", 5),
            ("App\\B", 8),
            ("c", 8),
            ("$f", 8),
        ];
        assert_eq!(
            words("a.php", text),
            expected.map(|(word, line)| (word.to_owned(), line))
        );
    }

    #[test]
    fn scripts_have_templates_and_patterns() {
        let text = "a(`x ${b ? `y ${c}` : '}'} z`, /[/'\"]+/g, d / e) \n f";
        assert_eq!(only("a.ts", text), ["a", "d", "e", "f"]);
        assert_eq!(
            only("a.vue", "<p>it's</p>\n<script setup>\nlet a\n</script>"),
            ["let", "a"]
        );
        assert_eq!(only("a.jsx", "<p>it's</p>\nnext"), ["p", "it", "next"]);
    }

    #[test]
    fn rust_has_lifetimes_and_raw_texts() {
        let text = "fn a<'b>(c: &'b str) { d('e', '\\'', r#\"f \" g\"#, \"h\n\") }";
        assert_eq!(only("a.rs", text), ["fn", "a", "c", "str", "d"]);
    }
}
