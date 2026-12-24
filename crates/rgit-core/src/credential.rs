//! Sign-ins of the user, from the credential helper that Git uses for them.
//!
//! RGit has no store of its own: what works in a terminal works here. A token that the user gives
//! to RGit goes to the same helper, under a name of its own, so that Git never uses it.

use crate::{Error, GitCommand, Result};

/// The password or token for `host`, or `None` when there is none.
///
/// With `ask` the helper may open its own window or the browser to sign in. Without it the
/// answer comes at once. `user` narrows it down where one server knows us by several names.
pub fn credential(host: &str, user: Option<&str>, ask: bool) -> Result<Option<String>> {
    if !is_one_line(&[host]) || user.is_some_and(|user| !is_one_line(&[user])) {
        return Ok(None);
    }
    let command = if ask {
        GitCommand::new(["credential", "fill"])
    } else {
        GitCommand::new([
            "-c",
            "credential.interactive=false",
            "-c",
            "core.askPass=",
            "credential",
            "fill",
        ])
    };
    let user = user.map_or_else(String::new, |user| format!("username={user}\n"));
    let command = command.input(format!("protocol=https\nhost={host}\n{user}\n"));
    match command.run(&std::env::temp_dir()) {
        Ok(answer) => Ok(password(&String::from_utf8_lossy(&answer))),
        // Git fails when nobody could answer. That is an answer too.
        Err(Error::Command { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Makes the helper keep our tokens apart from the sign-ins of Git, and never ask for one.
const OURS: [&str; 8] = [
    "-c",
    "credential.namespace=rgit",
    "-c",
    "credential.provider=generic",
    "-c",
    "credential.interactive=false",
    "-c",
    "core.askPass=",
];

/// The token that was given to RGit for `host`.
pub fn token(host: &str) -> Result<Option<String>> {
    if !is_one_line(&[host]) {
        return Ok(None);
    }
    match ours("fill", &format!("protocol=https\nhost={host}\n\n")) {
        Ok(answer) => Ok(password(&String::from_utf8_lossy(&answer))),
        Err(Error::Command { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Gives a token to the helper. `false` when it did not keep it, for example without a helper.
pub fn keep_token(host: &str, user: &str, secret: &str) -> Result<bool> {
    if !is_one_line(&[host, user, secret]) {
        return Ok(false);
    }
    // An older one of another account would be found first.
    forget_token(host)?;
    ours(
        "approve",
        &format!("protocol=https\nhost={host}\nusername={user}\npassword={secret}\n\n"),
    )?;
    Ok(token(host)?.as_deref() == Some(secret))
}

pub fn forget_token(host: &str) -> Result<()> {
    if is_one_line(&[host]) {
        ours("reject", &format!("protocol=https\nhost={host}\n\n"))?;
    }
    Ok(())
}

fn ours(verb: &str, input: &str) -> Result<Vec<u8>> {
    GitCommand::new(OURS)
        .args(["credential", verb])
        .input(input)
        .run(&std::env::temp_dir())
}

/// The format is one `key=value` per line, so a line break would add keys.
fn is_one_line(values: &[&str]) -> bool {
    values
        .iter()
        .all(|value| !value.is_empty() && !value.contains(|c: char| c.is_control() || c == ' '))
}

fn password(answer: &str) -> Option<String> {
    let password = answer
        .lines()
        .find_map(|line| line.strip_prefix("password="))?;
    (!password.is_empty()).then(|| password.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_password_is_taken_from_the_answer() {
        let answer = "protocol=https\nhost=example.com\nusername=ada\npassword=a=b c\n";
        assert_eq!(password(answer).as_deref(), Some("a=b c"));
        assert_eq!(password("username=ada\npassword=\n"), None);
    }

    #[test]
    fn a_host_cannot_bring_lines_of_its_own() {
        let host = "example.com\npath=other";
        assert!(matches!(credential(host, None, false), Ok(None)));
        let user = Some("ada\nhost=b");
        assert!(matches!(credential("example.com", user, false), Ok(None)));
        assert!(matches!(token(host), Ok(None)));
        assert!(matches!(keep_token(host, "ada", "secret"), Ok(false)));
        assert!(matches!(
            keep_token("example.com", "ada", "a\nhost=b"),
            Ok(false)
        ));
    }
}
