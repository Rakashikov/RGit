use std::{
    fmt,
    io::{Read as _, Write as _},
    path::Path,
    process::{Child, Command, Stdio},
};

use crate::{Error, Result};

/// One call of the user's `git`, as data: it can be shown, compared and logged before it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitCommand {
    args: Vec<String>,
    input: Option<Vec<u8>>,
}

/// Settings of the user that would change what the commands print. Names stay readable, and
/// nothing is added between the lines.
const PRINT_PLAINLY: [&str; 5] = [
    "core.quotePath=false",
    "log.showSignature=false",
    "diff.suppressBlankEmpty=false",
    "diff.interHunkContext=0",
    "diff.submodule=short",
];

impl GitCommand {
    pub fn new<A: Into<String>>(args: impl IntoIterator<Item = A>) -> Self {
        Self {
            args: args.into_iter().map(Into::into).collect(),
            input: None,
        }
    }

    /// For commands that take paths: `*` and `:` in a file name mean themselves.
    pub fn literal<A: Into<String>>(args: impl IntoIterator<Item = A>) -> Self {
        Self::new(["--literal-pathspecs"]).args(args)
    }

    #[must_use]
    pub fn args<A: Into<String>>(mut self, args: impl IntoIterator<Item = A>) -> Self {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    #[must_use]
    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Text for stdin. Used for messages, which may be longer than a command line allows.
    #[must_use]
    pub fn input(mut self, input: impl Into<Vec<u8>>) -> Self {
        self.input = Some(input.into());
        self
    }

    /// Any number of paths, through stdin.
    #[must_use]
    pub(crate) fn paths(self, paths: &[String]) -> Self {
        self.args(["--pathspec-from-file=-", "--pathspec-file-nul"])
            .input(paths.join("\0"))
    }

    /// Which Git does the work, as in `2.51.0.windows.1`. Blocks.
    pub fn version() -> Result<String> {
        let said = Self::new(["version"]).run(&std::env::temp_dir())?;
        let said = String::from_utf8_lossy(&said);
        Ok(said.trim().trim_start_matches("git version ").to_owned())
    }

    /// Runs in `dir` and reads no more than `limit` bytes. Says whether that was all.
    pub(crate) fn run_up_to(&self, dir: &Path, limit: usize) -> Result<(Vec<u8>, bool)> {
        let mut child = self.start(dir, Stdio::null())?;
        let mut output = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            let most = u64::try_from(limit).unwrap_or(u64::MAX);
            let read = stdout.take(most).read_to_end(&mut output);
            read.map_err(crate::error::read)?;
        }
        let is_whole = output.len() < limit;
        if !is_whole {
            // It may have ended in this moment.
            let _ = child.kill();
        }
        let status = child.wait().map_err(crate::error::read)?;
        if is_whole && !status.success() {
            return Err(Error::Command {
                command: self.to_string(),
                said: String::new(),
            });
        }
        Ok((output, is_whole))
    }

    /// Runs in `dir` and returns stdout. No shell is involved: arguments arrive as they are.
    pub fn run(&self, dir: &Path) -> Result<Vec<u8>> {
        let child = self.start(dir, Stdio::piped())?;
        let output = child.wait_with_output().map_err(crate::error::read)?;
        if output.status.success() {
            return Ok(output.stdout);
        }
        // `git merge` reports conflicts on stdout.
        let said = [&output.stderr, &output.stdout]
            .map(|bytes| String::from_utf8_lossy(bytes).trim().to_owned())
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if let Some(path) = distrusted(&said) {
            return Err(Error::NotTrusted { path });
        }
        Err(Error::Command {
            command: self.to_string(),
            said,
        })
    }

    fn start(&self, dir: &Path, errors: Stdio) -> Result<Child> {
        tracing::debug!(command = %self, "run");
        let mut git = Command::new("git");
        git.current_dir(dir)
            .args(PRINT_PLAINLY.iter().flat_map(|setting| ["-c", setting]))
            .args(&self.args)
            .stdin(if self.input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(errors)
            // Without a terminal git must fail instead of waiting for a password or an editor.
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true")
            // Messages do not depend on the system language.
            .env("LC_ALL", "C");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            git.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = git.spawn().map_err(Error::GitMissing)?;
        if let (Some(input), Some(mut stdin)) = (&self.input, child.stdin.take()) {
            // A git that exits early closes the pipe. Its exit code explains why.
            let _ = stdin.write_all(input);
        }
        Ok(child)
    }
}

/// The folder Git refuses to work in, taken from the command it suggests.
fn distrusted(said: &str) -> Option<String> {
    if !said.contains("detected dubious ownership") {
        return None;
    }
    let (_, path) = said.split_once("--add safe.directory ")?;
    let path = path.lines().next()?.trim();
    // Quoted for a shell when it has spaces or other special characters.
    let bare = path
        .strip_prefix('\'')
        .and_then(|path| path.strip_suffix('\''));
    Some(bare.map_or_else(|| path.to_owned(), |path| path.replace(r"'\''", "'")))
}

/// The command as it would be typed in a terminal.
impl fmt::Display for GitCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("git")?;
        // Only a safeguard. In the log it would hide the command itself.
        for arg in self.args.iter().filter(|arg| *arg != "--literal-pathspecs") {
            let plain = !arg.is_empty()
                && arg
                    .chars()
                    .all(|c| c.is_alphanumeric() || "-_./:=@^~+%,".contains(c));
            if plain {
                write!(f, " {arg}")?;
            } else {
                write!(f, " '{}'", arg.replace('\'', r"'\''"))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_distrusted_folder_is_found_in_what_git_says() {
        let said = |path: &str| {
            format!(
                "fatal: detected dubious ownership in repository at 'D:/x'\n\
                 'D:/x' is owned by:\n\tother\nbut the current user is:\n\tme\n\
                 To add an exception for this directory, call:\n\n\
                 \tgit config --global --add safe.directory {path}\n"
            )
        };
        for (path, expected) in [
            ("D:/work/project", "D:/work/project"),
            ("'D:/my work/project'", "D:/my work/project"),
            (r"'D:/it'\''s'", "D:/it's"),
            (
                "'%(prefix)///server/share/project'",
                "%(prefix)///server/share/project",
            ),
        ] {
            assert_eq!(distrusted(&said(path)).as_deref(), Some(expected));
        }
        assert_eq!(distrusted("fatal: not a git repository"), None);
    }
}
