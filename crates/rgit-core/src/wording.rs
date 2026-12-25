//! What helps with writing the message of a commit.

use crate::{GitCommand, Repo, Result};

/// Commits that are looked through for people.
const COMMITS: &str = "-n2000";
/// A bigger template is something else.
const MAX_TEMPLATE: u64 = 64 << 10;

/// Somebody who has committed here.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Colleague {
    pub name: String,
    pub email: String,
}

impl Colleague {
    /// The line that names them as an author, too.
    pub fn trailer(&self) -> String {
        format!("Co-authored-by: {} <{}>", self.name, self.email)
    }
}

impl Repo {
    /// Who has committed lately, the last one first and without the user.
    ///
    /// # Errors
    ///
    /// When Git cannot be started.
    pub fn colleagues(&self) -> Result<Vec<Colleague>> {
        let command = GitCommand::new(["log", "--all", COMMITS, "--format=%aN%x00%aE%x00"]);
        let said = command.run(&self.root())?;
        let said = String::from_utf8_lossy(&said);
        let mine = self.identity().email.unwrap_or_default().to_lowercase();
        let mut words = said.split('\0').map(str::trim);
        let mut found: Vec<Colleague> = Vec::new();
        while let (Some(name), Some(email)) = (words.next(), words.next()) {
            let is_known = |one: &Colleague| one.email.eq_ignore_ascii_case(email);
            let is_whole = !name.is_empty() && !email.is_empty();
            if is_whole && email.to_lowercase() != mine && !found.iter().any(is_known) {
                found.push(Colleague {
                    name: name.to_owned(),
                    email: email.to_owned(),
                });
            }
        }
        Ok(found)
    }

    /// The text that the settings of Git want every message to begin with.
    pub fn message_template(&self) -> Option<String> {
        let command = GitCommand::new(["config", "--type=path", "--get", "commit.template"]);
        let path = command.run(&self.root()).ok()?;
        let path = String::from_utf8_lossy(&path);
        let place = self.root().join(path.trim_end_matches(['\r', '\n']));
        let about = std::fs::metadata(&place).ok()?;
        if !about.is_file() || about.len() > MAX_TEMPLATE {
            return None;
        }
        let text = std::fs::read(&place).ok()?;
        let text = String::from_utf8_lossy(&text);
        let lines = text.lines().filter(|line| !line.starts_with('#'));
        let text = lines.collect::<Vec<_>>().join("\n").trim().to_owned();
        Some(text).filter(|text| !text.is_empty())
    }
}

/// The issue that a branch is about, as its name says: `ABC-12` or `#12`.
pub fn issue_of(branch: &str) -> Option<String> {
    let digits = |text: &str| -> usize { text.bytes().take_while(u8::is_ascii_digit).count() };
    // A project and a number, as in Jira.
    for (at, _) in branch.match_indices('-') {
        let key = branch[..at].rsplit(|letter: char| !letter.is_ascii_alphanumeric());
        let key = key.into_iter().next().unwrap_or_default();
        let count = digits(&branch[at + 1..]);
        let is_key = key.len() >= 2
            && key.starts_with(|letter: char| letter.is_ascii_uppercase())
            && key
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        let after = branch[at + 1 + count..].chars().next();
        if is_key && (1..=7).contains(&count) && !after.is_some_and(char::is_alphanumeric) {
            return Some(format!("{key}-{}", &branch[at + 1..=at + count]));
        }
    }
    // Only a number, at the beginning of a part.
    branch.split('/').find_map(|part| {
        let bare = ["issue", "issues", "gh", "bug"]
            .iter()
            .find_map(|word| part.strip_prefix(word)?.strip_prefix(['-', '_']))
            .unwrap_or(part);
        let bare = bare.strip_prefix('#').unwrap_or(bare);
        let count = digits(bare);
        let mut rest = bare[count..].chars();
        // `2024-05-01` is a day, and `2.4` a version.
        let is_end = match rest.next() {
            None => true,
            Some('-' | '_') => !rest.next().is_some_and(|next| next.is_ascii_digit()),
            Some(_) => false,
        };
        let is_version = part == bare && count == bare.len() && branch != part && count == 1;
        ((1..=7).contains(&count) && is_end && !is_version && !bare.starts_with('0'))
            .then(|| format!("#{}", &bare[..count]))
    })
}

#[cfg(test)]
mod tests {
    use super::issue_of;

    #[test]
    fn issues_are_found_in_names_of_branches() {
        let of = |name: &str| issue_of(name).unwrap_or_default();
        assert_eq!(of("ABC-123"), "ABC-123");
        assert_eq!(of("feature/ABC-123-login"), "ABC-123");
        assert_eq!(of("feature/login_W2P-7"), "W2P-7");
        assert_eq!(of("fix/123-login"), "#123");
        assert_eq!(of("123_login"), "#123");
        assert_eq!(of("issue-42"), "#42");
        assert_eq!(of("bug/#42"), "#42");
        for none in [
            "main",
            "release/2.4",
            "release/2",
            "backup/2024-05-01",
            "utf-8",
            "fix-login-2",
            "v1-ABC",
            "feature/ABC-12x",
            "ветка/задача",
        ] {
            assert_eq!(of(none), "", "{none}");
        }
    }
}
