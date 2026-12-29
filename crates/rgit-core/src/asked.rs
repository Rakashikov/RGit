//! What somebody outside of the window may ask: only what Git knows, and without secrets.

use std::path::{Component, Path};

use gix::ObjectId;

use crate::{
    FileContent, GitCommand, NodeKind, Repo, Result,
    diff::MAX_FILE,
    error::read,
    inspect::{is_private_file, secret},
    tree::FileBody,
};

/// Which commits are looked for. Everything that is set has to fit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogFilter {
    /// A part of the name or the address.
    pub author: Option<String>,
    /// A part of the message.
    pub message: Option<String>,
    /// The commit adds or removes this text.
    pub code: Option<String>,
    /// A file or a folder.
    pub path: Option<String>,
    pub skip: usize,
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub id: ObjectId,
    pub author: String,
    /// In seconds since the Unix epoch.
    pub time: i64,
    pub subject: String,
}

impl Repo {
    /// The commit a name stands for: a branch, a tag, an id, or something like `HEAD~2`.
    pub fn resolve(&self, name: &str) -> Option<ObjectId> {
        let repo = self.gix();
        let id = repo.rev_parse_single(name.trim()).ok()?;
        Some(id.object().ok()?.peel_to_commit().ok()?.id)
    }

    /// The commits before `from` that fit, newest first.
    pub fn log(&self, from: ObjectId, filter: &LogFilter) -> Result<Vec<LogEntry>> {
        let mut command = GitCommand::literal([
            "log",
            "--format=%H%x00%an%x00%at%x00%s",
            "-z",
            "--regexp-ignore-case",
            "--fixed-strings",
        ])
        .arg(format!("--max-count={}", filter.limit))
        .arg(format!("--skip={}", filter.skip));
        if let Some(author) = &filter.author {
            command = command.arg(format!("--author={author}"));
        }
        if let Some(message) = &filter.message {
            command = command.arg(format!("--grep={message}"));
        }
        if let Some(code) = filter.code.as_ref().filter(|code| !code.is_empty()) {
            command = command.arg(format!("-S{code}"));
        }
        command = command.arg(from.to_string()).arg("--");
        if let Some(path) = &filter.path {
            command = command.arg(path);
        }
        let output = command.run(&self.root())?;
        let mut fields = output.split(|byte| *byte == 0).map(String::from_utf8_lossy);
        let mut entries = Vec::new();
        while let (Some(id), Some(author), Some(time), Some(subject)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        {
            let Ok(id) = id.trim().parse() else {
                break;
            };
            entries.push(LogEntry {
                id,
                author: author.into_owned(),
                time: time.parse().unwrap_or(0),
                subject: subject.into_owned(),
            });
        }
        Ok(entries)
    }

    /// A file as it is on the disk now. `None` when Git does not know it or ignores it, and for
    /// everything that is not in this folder, also by a link.
    pub fn file_now(&self, path: &str) -> Result<Option<FileContent>> {
        let is_plain = Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        if path.is_empty() || !is_plain {
            return Ok(None);
        }
        let root = self.root();
        let listed = GitCommand::literal(["ls-files", "-z", "--cached", "--others"])
            .args(["--exclude-standard", "--", path])
            .run(&root)?;
        // Exactly this one: a folder lists what is in it.
        let is_known = listed
            .split(|byte| *byte == 0)
            .any(|one| one == path.as_bytes());
        if !is_known {
            return Ok(None);
        }
        let file = root.join(path);
        let Ok(about) = file.symlink_metadata() else {
            return Ok(None);
        };
        let (Ok(real), Ok(real_root)) = (file.canonicalize(), root.canonicalize()) else {
            return Ok(None);
        };
        if !about.is_file() || !real.starts_with(real_root) {
            return Ok(None);
        }
        if about.len() > MAX_FILE {
            return Ok(Some(FileContent {
                size: about.len(),
                is_large: false,
                body: FileBody::TooBig,
            }));
        }
        let data = std::fs::read(&file).map_err(read)?;
        Ok(Some(self.content_of(data, NodeKind::File, false)))
    }
}

/// Whether a file usually holds passwords or keys, by its name.
pub fn is_private(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let lower = name.to_ascii_lowercase();
    let is_key = [".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".ppk"]
        .iter()
        .any(|end| lower.ends_with(end));
    let is_known = matches!(
        &*lower,
        "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519" | ".netrc" | ".git-credentials"
    );
    is_private_file(&lower) || is_key || is_known
}

/// The text with everything that looks like a password, a token or a key made unreadable. It
/// knows the usual ones, not all of them.
pub fn hide_secrets(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut is_in_key = false;
    for line in text.split_inclusive('\n') {
        let (words, end) = match line.strip_suffix('\n') {
            Some(words) => (words, "\n"),
            None => (line, ""),
        };
        if words.contains("-----BEGIN ") && words.contains("PRIVATE KEY") {
            is_in_key = !words.contains("-----END ");
            clean.push_str("[a private key]");
        } else if is_in_key {
            // The lines keep their numbers.
            is_in_key = !words.contains("-----END ");
            clean.push_str("[hidden]");
        } else if is_key_body(words) {
            clean.push_str("[hidden]");
        } else {
            let hidden = secret(words);
            clean.push_str(&without_password(hidden.as_deref().unwrap_or(words)));
        }
        clean.push_str(end);
    }
    clean
}

/// A line out of the middle of a key: only letters and digits, and as long as they always are.
fn is_key_body(line: &str) -> bool {
    let line = line.trim().trim_start_matches(['+', '-']);
    (63..=76).contains(&line.len())
        && line
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
        // A checksum is no secret.
        && !line.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// `https://name:password@host` without the name and the password.
fn without_password(line: &str) -> String {
    let mut clean = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        clean.push_str(before);
        let end = after
            .find(|letter: char| letter.is_whitespace() || "/'\"<>`".contains(letter))
            .unwrap_or(after.len());
        let (host, following) = after.split_at(end);
        match host.rsplit_once('@') {
            Some((user, host)) if user.contains(':') || !before.ends_with("ssh://") => {
                clean.push_str("***@");
                clean.push_str(host);
            }
            _ => clean.push_str(host),
        }
        rest = following;
    }
    clean.push_str(rest);
    clean
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_hidden_and_the_rest_stays() {
        let token = format!("ghp_{}", "a1B2".repeat(9));
        let text = format!(
            "one\nlet t = \"{token}\";\nurl = https://ada:hidden@host.com/a.git\n\
             -----BEGIN RSA PRIVATE KEY-----\nMIIhidden\n-----END RSA PRIVATE KEY-----\nlast"
        );
        let clean = hide_secrets(&text);
        assert!(!clean.contains(&token) && !clean.contains("hidden@"));
        assert!(!clean.contains("MIIhidden"));
        assert!(clean.starts_with("one\n") && clean.ends_with("\nlast"));
        assert!(clean.contains("https://***@host.com/a.git"));

        let body = "MIIEpAIBAAKCAQEAx5+/".repeat(4)[..64].to_owned();
        assert_eq!(hide_secrets(&body), "[hidden]");
        let sum = "0123456789abcdef".repeat(4);
        assert_eq!(hide_secrets(&sum), sum);
        assert_eq!(hide_secrets("a\r\nb\n"), "a\r\nb\n");
    }

    #[test]
    fn private_files_are_known_by_their_names() {
        for path in [".env", "app/.env.local", "a/server.key", "id_rsa", "x.PEM"] {
            assert!(is_private(path), "{path}");
        }
        for path in [".env.example", "src/env.rs", "keys.rs", "a/token.rs"] {
            assert!(!is_private(path), "{path}");
        }
    }
}
