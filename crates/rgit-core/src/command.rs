use std::{
    ffi::OsString,
    fmt,
    io::{Read as _, Write as _},
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::{Arc, Mutex, PoisonError},
};

#[cfg(windows)]
use std::{ffi::OsStr, path::PathBuf, sync::LazyLock};

use crate::{Error, Result, Watch};

/// One call of the user's `git`, as data: it can be shown, compared and logged before it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitCommand {
    args: Vec<String>,
    input: Option<Vec<u8>>,
    /// Variables for this call only.
    env: Vec<(&'static str, String)>,
}

/// Ends a command that runs on another thread.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<Mutex<Running>>);

#[derive(Debug, Default)]
struct Running {
    /// The process, while there is one.
    id: Option<u32>,
    was_stopped: bool,
}

impl Stop {
    /// Ends the command and everything it has started. Blocks.
    pub fn stop(&self) {
        let mut running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        running.was_stopped = true;
        // The lock is held: until then the number belongs to our process.
        if let Some(id) = running.id {
            end(id);
        }
    }

    pub fn was_stopped(&self) -> bool {
        let running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        running.was_stopped
    }

    fn set(&self, id: Option<u32>) {
        let mut running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        running.id = id;
        // It was stopped before it could start.
        if let (true, Some(id)) = (running.was_stopped, id) {
            end(id);
        }
    }
}

/// Ends a process with its children: `git` starts others for the network and for hooks.
fn end(id: u32) {
    #[cfg(windows)]
    let mut ending = {
        let mut ending = Command::new("taskkill");
        ending.args(["/T", "/F", "/PID", &id.to_string()]);
        ending
    };
    #[cfg(not(windows))]
    let mut ending = {
        let mut ending = Command::new("kill");
        ending.args(["-TERM", "--", &format!("-{id}")]);
        ending
    };
    without_window(&mut ending);
    let ended = ending.stdout(Stdio::null()).stderr(Stdio::null()).status();
    if let Err(error) = ended {
        tracing::warn!(%error, "could not stop a command");
    }
}

/// The user's Git, without a detour.
#[cfg(not(windows))]
fn git() -> Command {
    Command::new("git")
}

/// The user's Git, without a detour. What stands in the search path on Windows is a small program
/// that prepares the surroundings and starts the real one. Every start costs time, so RGit does
/// both itself. Any other Git is started as it is.
#[cfg(windows)]
fn git() -> Command {
    static REAL: LazyLock<Option<RealGit>> =
        LazyLock::new(|| RealGit::find(&std::env::var_os("PATH")?));
    let Some(real) = &*REAL else {
        return Command::new("git");
    };
    let mut git = Command::new(&real.program);
    git.env("PATH", &real.path);
    for (name, value) in [("MSYSTEM", &*real.system), ("MSYS", "disable_pcon")] {
        if std::env::var_os(name).is_none() {
            git.env(name, value);
        }
    }
    git
}

#[cfg(windows)]
struct RealGit {
    program: PathBuf,
    /// The search path for hooks and helpers.
    path: OsString,
    system: String,
}

#[cfg(windows)]
impl RealGit {
    fn find(path: &OsStr) -> Option<Self> {
        let mut dirs = std::env::split_paths(path);
        let found = dirs.find(|dir| dir.join("git.exe").is_file())?;
        let root = found.parent()?;
        ["mingw64", "clangarm64", "mingw32"]
            .into_iter()
            .find_map(|system| {
                let bin = root.join(system).join("bin");
                let program = bin.join("git.exe");
                if !program.is_file() {
                    return None;
                }
                let own = [bin, root.join("usr").join("bin")];
                let path = std::env::join_paths(own.into_iter().chain(std::env::split_paths(path)));
                Some(Self {
                    program,
                    path: path.ok()?,
                    system: system.to_uppercase(),
                })
            })
    }
}

fn without_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// Starts a program of the user and leaves it alone.
pub(crate) fn launch(program: &Path, args: &[OsString], dir: &Path) -> std::io::Result<()> {
    tracing::debug!(program = %program.display(), "launch");
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(dir)
        // Left behind by an editor that has started RGit from its terminal. With it others built
        // like that one take a file for a script and run it.
        .env_remove("ELECTRON_RUN_AS_NODE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    without_window(&mut command);
    let mut child = command.spawn()?;
    // Some systems keep a process that has ended until somebody asks about it.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// How a typed command has ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct End {
    pub code: Option<i32>,
    pub was_stopped: bool,
    pub was_cut: bool,
}

/// Settings of the user that would change what the commands print. Names stay readable, and
/// nothing is added between the lines.
const PRINT_PLAINLY: [&str; 6] = [
    "fetch.output=full",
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
            env: Vec::new(),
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

    #[must_use]
    pub(crate) fn env(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.env.push((name, value.into()));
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

    /// Like [`Self::run`] for commands that say with 1 that they have found nothing. Reads no more
    /// than `limit` bytes.
    pub(crate) fn search(&self, dir: &Path, limit: usize) -> Result<Vec<u8>> {
        let mut child = self.start(dir, Stdio::null())?;
        let mut output = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            let most = u64::try_from(limit).unwrap_or(u64::MAX);
            let read = stdout.take(most).read_to_end(&mut output);
            read.map_err(crate::error::read)?;
        }
        if output.len() >= limit {
            // It may have ended in this moment.
            let _ = child.kill();
        }
        let status = child.wait().map_err(crate::error::read)?;
        if output.is_empty() && status.code() != Some(1) && !status.success() {
            return Err(Error::Command {
                command: self.to_string(),
                said: String::new(),
            });
        }
        Ok(output)
    }

    /// Runs in `dir` and returns stdout. No shell is involved: arguments arrive as they are.
    pub fn run(&self, dir: &Path) -> Result<Vec<u8>> {
        let child = self.start(dir, Stdio::piped())?;
        let output = child.wait_with_output().map_err(crate::error::read)?;
        self.judge(output)
    }

    /// Like [`Self::run`], and lets `watch` see how far it is.
    pub(crate) fn run_watched(&self, dir: &Path, watch: &Watch) -> Result<Vec<u8>> {
        let mut told = self.clone();
        let place = match self.args.first().map(String::as_str) {
            Some("fetch" | "pull" | "push") => Some(1),
            Some("submodule") if self.args.get(1).is_some_and(|arg| arg == "update") => Some(2),
            _ => None,
        };
        // Without a terminal Git is silent until it is asked.
        if let Some(place) = place {
            told.args.insert(place, "--progress".into());
        }
        let mut child = told.start(dir, Stdio::piped())?;
        watch.stop.set(Some(child.id()));
        // Both have to be read at once: Git waits when one of them is full.
        let (errors, output) = (child.stderr.take(), child.stdout.take());
        let listening = watch.clone();
        let errors = std::thread::spawn(move || errors.map(|errors| listening.listen(errors)));
        let output = std::thread::spawn(move || {
            let mut read = Vec::new();
            output.map(|mut output| output.read_to_end(&mut read));
            read
        });
        let status = child.wait();
        watch.stop.set(None);
        let status = status.map_err(crate::error::read)?;
        // It may have come to its end in the same moment. What a hook has started may live on and
        // keep the pipes open, so nobody waits for them here.
        if watch.stop.was_stopped() && !status.success() {
            return Err(Error::Stopped);
        }
        let output = Output {
            status,
            stdout: output.join().unwrap_or_default(),
            stderr: errors.join().ok().flatten().unwrap_or_default(),
        };
        self.judge(output)
    }

    fn judge(&self, output: Output) -> Result<Vec<u8>> {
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

    /// For commands that answer a question: whether they said yes, and what they printed. Git says
    /// no with 1, and anything above is an error.
    pub(crate) fn answer(&self, dir: &Path) -> Result<(bool, Vec<u8>)> {
        let output = self.start(dir, Stdio::piped())?;
        let output = output.wait_with_output().map_err(crate::error::read)?;
        match output.status.code() {
            Some(code @ (0 | 1)) => Ok((code == 0, output.stdout)),
            _ => Err(Error::Command {
                command: self.to_string(),
                said: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            }),
        }
    }

    /// Runs in `dir` like in a terminal with so many `columns`, in colour, and passes on what it
    /// prints as soon as it comes. Beyond `limit` bytes the command is ended.
    pub(crate) fn stream(
        &self,
        dir: &Path,
        columns: usize,
        limit: Option<usize>,
        stop: &Stop,
        say: &mut dyn FnMut(&[u8]),
    ) -> Result<End> {
        // One pipe for both, so errors stand between the lines they belong to.
        let (mut output, writer) = std::io::pipe().map_err(crate::error::read)?;
        let mut git = self.prepare(dir, &["core.quotePath=false", "color.ui=always"]);
        git.stdin(Stdio::null())
            .stderr(writer.try_clone().map_err(crate::error::read)?)
            .stdout(writer)
            .env("COLUMNS", columns.to_string())
            // A list of steps that nobody could edit must not simply run.
            .env("GIT_SEQUENCE_EDITOR", "false");
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            git.process_group(0);
        }
        let mut child = git.spawn().map_err(Error::GitMissing)?;
        // It holds the other ends of the pipe: the output would never end.
        drop(git);
        stop.set(Some(child.id()));
        let (mut buffer, mut read, mut was_cut) = ([0; 8192], 0, false);
        loop {
            let count = match output.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            if stop.was_stopped() {
                break;
            }
            say(&buffer[..count]);
            read += count;
            if limit.is_some_and(|limit| read >= limit) {
                was_cut = true;
                // It may have ended in this moment.
                let _ = child.kill();
                break;
            }
        }
        // With the pipe closed also a child of the child ends.
        drop(output);
        let status = child.wait().map_err(crate::error::read);
        stop.set(None);
        let was_stopped = stop.was_stopped();
        Ok(End {
            code: status?.code().filter(|_| !was_stopped && !was_cut),
            was_stopped,
            was_cut,
        })
    }

    fn prepare(&self, dir: &Path, settings: &[&str]) -> Command {
        tracing::debug!(command = %self, "run");
        let mut git = git();
        git.current_dir(dir)
            .args(settings.iter().flat_map(|setting| ["-c", setting]))
            .args(&self.args)
            // Without a terminal git must fail instead of waiting for a password or an editor.
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true")
            // Messages do not depend on the system language.
            .env("LC_ALL", "C")
            .envs(self.env.iter().map(|(name, value)| (name, value)));
        without_window(&mut git);
        git
    }

    fn start(&self, dir: &Path, errors: Stdio) -> Result<Child> {
        let mut git = self.prepare(dir, &PRINT_PLAINLY);
        git.stdin(if self.input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(errors);
        #[cfg(unix)]
        {
            // So it can be ended with everything it has started.
            use std::os::unix::process::CommandExt as _;
            git.process_group(0);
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
