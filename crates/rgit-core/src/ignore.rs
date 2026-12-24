//! Files that Git should not see.

use crate::{Repo, Result, error::read};

pub(crate) const FILE: &str = ".gitignore";

/// The line for exactly this file, or for everything in this folder when it ends with a slash.
pub fn pattern_for(path: &str) -> String {
    let mut pattern = String::from("/");
    for letter in path.chars() {
        if matches!(letter, '*' | '?' | '[' | '\\') {
            pattern.push('\\');
        }
        pattern.push(letter);
    }
    // Git drops spaces at the end of a line.
    if pattern.ends_with(' ') {
        pattern.insert(pattern.len() - 1, '\\');
    }
    pattern
}

impl Repo {
    /// Adds the lines that are not there yet to the `.gitignore` at the root.
    pub(crate) fn ignore(&self, patterns: &[String]) -> Result<()> {
        let place = self.root().join(FILE);
        let mut text = match std::fs::read(&place) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(read(error)),
        };
        let end: &[u8] = if text.windows(2).any(|pair| pair == b"\r\n") {
            b"\r\n"
        } else {
            b"\n"
        };
        for pattern in patterns {
            let is_known = text
                .split(|byte| *byte == b'\n')
                .any(|line| line.strip_suffix(b"\r").unwrap_or(line) == pattern.as_bytes());
            if is_known {
                continue;
            }
            if !text.is_empty() && !text.ends_with(b"\n") {
                text.extend_from_slice(end);
            }
            text.extend_from_slice(pattern.as_bytes());
            text.extend_from_slice(end);
        }
        std::fs::write(place, text).map_err(read)
    }
}

#[cfg(test)]
mod tests {
    use super::pattern_for;

    #[test]
    fn a_pattern_means_only_this_file() {
        assert_eq!(pattern_for("a b/ключ.txt"), "/a b/ключ.txt");
        assert_eq!(pattern_for("log[1]*.txt"), "/log\\[1]\\*.txt");
        assert_eq!(pattern_for("build/"), "/build/");
        assert_eq!(pattern_for("odd "), "/odd\\ ");
    }
}
