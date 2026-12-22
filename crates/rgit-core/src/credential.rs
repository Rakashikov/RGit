//! Sign-ins of the user, from the credential helper that Git uses for them.
//!
//! RGit has no store of its own: what works in a terminal works here, and nothing is kept twice.

use crate::{Error, GitCommand, Result};

/// The password or token for `host`, or `None` when there is none.
///
/// With `ask` the helper may open its own window or the browser to sign in. Without it the
/// answer comes at once.
pub fn credential(host: &str, ask: bool) -> Result<Option<String>> {
    // The format is one `key=value` per line, so a line break would add keys.
    if host.is_empty() || host.contains(|c: char| c.is_control() || c.is_whitespace()) {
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
    let command = command.input(format!("protocol=https\nhost={host}\n\n"));
    match command.run(&std::env::temp_dir()) {
        Ok(answer) => Ok(password(&String::from_utf8_lossy(&answer))),
        // Git fails when nobody could answer. That is an answer too.
        Err(Error::Command { .. }) => Ok(None),
        Err(error) => Err(error),
    }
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
        assert!(matches!(credential(host, false), Ok(None)));
    }
}
