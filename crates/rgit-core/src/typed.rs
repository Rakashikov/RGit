//! Commands that the user types. They run like in a terminal, but nothing can answer a question.

use std::fmt;

use crate::{
    GitCommand, Repo, Step, Stop,
    journal::{Kind, Moment, Pair, Rewind, ServerMove},
};

/// So much is kept of a command that only prints. Then it is stopped.
const PRINTED: usize = 2 << 20;
/// The end of what was said, for the command history.
const TAIL: usize = 4096;

/// The commands of Git that people type, and all that are told apart here.
const BUILT_IN: &[&str] = &[
    "add",
    "am",
    "annotate",
    "apply",
    "archive",
    "bisect",
    "blame",
    "branch",
    "bundle",
    "cat-file",
    "checkout",
    "checkout-index",
    "cherry",
    "cherry-pick",
    "clean",
    "clone",
    "commit",
    "commit-tree",
    "config",
    "describe",
    "diff",
    "difftool",
    "fetch",
    "for-each-ref",
    "format-patch",
    "fsck",
    "gc",
    "grep",
    "help",
    "init",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "maintenance",
    "merge",
    "merge-base",
    "mergetool",
    "mv",
    "notes",
    "prune",
    "pull",
    "push",
    "range-diff",
    "read-tree",
    "rebase",
    "reflog",
    "remote",
    "repack",
    "replace",
    "rerere",
    "reset",
    "restore",
    "rev-list",
    "rev-parse",
    "revert",
    "rm",
    "shortlog",
    "show",
    "show-ref",
    "sparse-checkout",
    "stash",
    "status",
    "submodule",
    "switch",
    "symbolic-ref",
    "tag",
    "update-index",
    "update-ref",
    "version",
    "whatchanged",
    "worktree",
    "write-tree",
];

/// A line of commands: one, or several with `&&` between them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typed {
    /// Without the `git` in front.
    commands: Vec<Vec<String>>,
}

/// Why a line cannot run here.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("There is nothing to run.")]
    Empty,
    #[error("A quotation mark is not closed.")]
    Unclosed,
    #[error("“{0}” needs a shell. Here run Git commands, one or several with && between them.")]
    Shell(String),
    #[error(
        "This command asks questions while it runs, and there is nobody to answer them here. \
         {0}"
    )]
    Asks(&'static str),
}

/// What a typed line has done.
#[derive(Debug, Default)]
pub struct Answer {
    /// What Git has returned. `None` when it was stopped or did not start.
    pub code: Option<i32>,
    pub was_stopped: bool,
    /// It printed more than anybody reads, and was ended.
    pub was_cut: bool,
    /// The end of what it said.
    pub said: Vec<u8>,
    /// What has changed, to be taken back.
    pub steps: Vec<Step>,
    /// Git waits for the user, usually with conflicts.
    pub is_paused: bool,
}

impl Answer {
    pub fn is_success(&self) -> bool {
        self.was_cut || self.code == Some(0)
    }
}

impl Typed {
    /// Reads a line as a shell would, as far as that makes sense without one. The word `git` may
    /// be left out.
    pub fn parse(line: &str) -> Result<Self, Refusal> {
        let mut commands = Vec::new();
        for mut words in split(line)? {
            if words
                .first()
                .is_some_and(|word| word == "git" || word == "git.exe")
            {
                words.remove(0);
            }
            if words.is_empty() && line.trim() != "git" {
                return Err(Refusal::Empty);
            }
            if let Some(instead) = asks(&words) {
                return Err(Refusal::Asks(instead));
            }
            commands.push(words);
        }
        Ok(Self { commands })
    }

    /// What is lost for good when this runs.
    pub fn loss(&self) -> Option<&'static str> {
        self.commands.iter().find_map(|words| loss(words))
    }
}

/// As it could be typed again.
impl fmt::Display for Typed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (ix, words) in self.commands.iter().enumerate() {
            let and = if ix == 0 { "" } else { " && " };
            write!(f, "{and}{}", GitCommand::new(words))?;
        }
        Ok(())
    }
}

/// The words of every command between `&&`.
fn split(line: &str) -> Result<Vec<Vec<String>>, Refusal> {
    let mut commands = vec![Vec::new()];
    // `Some("")` is an empty word in quotes.
    let mut word: Option<String> = None;
    let mut rest = line.trim().chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                if let (Some(word), Some(words)) = (word.take(), commands.last_mut()) {
                    words.push(word);
                }
            }
            '\'' | '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match rest.next().ok_or(Refusal::Unclosed)? {
                        end if end == c => break,
                        '\\' if c == '"' && matches!(rest.peek(), Some('"' | '\\')) => {
                            word.extend(rest.next());
                        }
                        other => word.push(other),
                    }
                }
            }
            // In a path of Windows it is just a character.
            '\\' if matches!(rest.peek(), Some(' ' | '"' | '\'')) => {
                word.get_or_insert_default().extend(rest.next());
            }
            '&' if rest.peek() == Some(&'&') => {
                rest.next();
                if let (Some(word), Some(words)) = (word.take(), commands.last_mut()) {
                    words.push(word);
                }
                commands.push(Vec::new());
            }
            '|' | '>' | '<' | ';' | '&' | '`' => return Err(Refusal::Shell(c.into())),
            '$' if rest.peek() == Some(&'(') => return Err(Refusal::Shell("$(…)".into())),
            _ => word.get_or_insert_default().push(c),
        }
    }
    if let (Some(word), Some(words)) = (word, commands.last_mut()) {
        words.push(word);
    }
    if commands.iter().any(Vec::is_empty) {
        return Err(Refusal::Empty);
    }
    Ok(commands)
}

/// The name of the command and what follows it, after the options of Git itself.
fn command(words: &[String]) -> Option<(&str, &[String])> {
    let mut ix = 0;
    while let Some(word) = words.get(ix) {
        match &**word {
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" => ix += 2,
            option if option.starts_with('-') => ix += 1,
            name => return Some((name, &words[ix + 1..])),
        }
    }
    None
}

/// Whether one of the options is there, before `--`. Short ones may be joined, like `-fd`. After
/// `-b`, `-c`, `-o` and `-s` follows the name of something.
fn has(args: &[String], options: &[&str]) -> bool {
    let args = args.iter().take_while(|arg| *arg != "--");
    let mut args = args.filter(|arg| arg.starts_with('-'));
    args.any(|arg| {
        options
            .iter()
            .any(|option| match option.strip_prefix("--") {
                Some(_) => {
                    arg == option
                        || arg
                            .strip_prefix(option)
                            .is_some_and(|rest| rest.starts_with('='))
                }
                None => {
                    let letter = option.trim_start_matches('-');
                    let letters = arg.split(['b', 'B', 'c', 'C', 'o', 's']).next();
                    !arg.starts_with("--") && letters.is_some_and(|all| all.contains(letter))
                }
            })
    })
}

fn asks(words: &[String]) -> Option<&'static str> {
    let (name, args) = command(words)?;
    let patch = "Select lines in the diff to stage or discard them.";
    match name {
        "add"
            if has(
                args,
                &["-p", "--patch", "-i", "--interactive", "-e", "--edit"],
            ) =>
        {
            Some(patch)
        }
        // `-m` takes the rest of its word, so only whole options count.
        "commit" | "checkout" | "restore" | "reset" | "stash"
            if args.iter().any(|arg| arg == "-p" || arg == "--patch") =>
        {
            Some(patch)
        }
        // In `-Xtheirs` the `i` belongs to the name of a strategy.
        "rebase"
            if has(args, &["--interactive", "--edit-todo"])
                || args.iter().any(|arg| {
                    let letters = arg.split(['X', 'x', 's', 'C', 'S']).next();
                    !arg.starts_with("--")
                        && arg.starts_with('-')
                        && letters.is_some_and(|all| all.contains('i'))
                }) =>
        {
            Some("Use “Rearrange commits” in the menu of a commit.")
        }
        "clean" if has(args, &["-i", "--interactive"]) => {
            Some("Look with clean -n first, then use clean -f with a path.")
        }
        "config"
            if has(args, &["-e", "--edit"]) || args.first().is_some_and(|arg| arg == "edit") =>
        {
            Some("Set a single value: config <name> <value>.")
        }
        _ => None,
    }
}

/// What disappears, and whether undo brings it back.
fn loss(words: &[String]) -> Option<&'static str> {
    const CHANGES: &str = "All uncommitted changes will be gone. Undo brings them back.";
    const FILES: &str = "The changes in these files will be gone. Undo brings them back.";
    let (name, args) = command(words)?;
    let first = args.first().map_or("", |arg| &**arg);
    match name {
        "reset" if has(args, &["--hard"]) => Some(CHANGES),
        "clean" if has(args, &["-f", "--force"]) && !has(args, &["-n", "--dry-run"]) => {
            Some(if has(args, &["-x", "-X"]) {
                "Ignored files will be deleted for good."
            } else {
                "Files that Git does not know will be deleted. Undo brings them back."
            })
        }
        "checkout" if has(args, &["-f", "--force"]) => Some(CHANGES),
        "checkout" if args.iter().any(|arg| arg == "--" || arg == ".") => Some(FILES),
        "switch" if has(args, &["-f", "--force", "--discard-changes"]) => Some(CHANGES),
        "restore" if !has(args, &["-S", "--staged"]) || has(args, &["-W", "--worktree"]) => {
            Some(FILES)
        }
        "rm" if has(args, &["-f", "--force"]) => Some(FILES),
        "stash" if first == "drop" || first == "clear" => {
            Some("Stashed changes will be gone. Undo brings them back.")
        }
        "push"
            if has(args, &["-d", "--delete", "--mirror", "--prune"])
                || args.iter().any(|arg| arg.len() > 1 && arg.starts_with(':')) =>
        {
            Some("Branches or tags will disappear for everybody who uses this server.")
        }
        "push"
            if has(args, &["-f", "--force", "--force-with-lease"])
                || args.iter().any(|arg| arg.starts_with('+')) =>
        {
            Some("Commits on the server will be replaced.")
        }
        "worktree" if first == "remove" && has(args, &["-f", "--force"]) => {
            Some("Uncommitted changes in that worktree will be deleted for good.")
        }
        "reflog" if first == "expire" || first == "delete" => {
            Some("Commits without a branch will not be found any more.")
        }
        "gc" | "prune" if name == "prune" || has(args, &["--prune"]) => {
            Some("Commits without a branch will be deleted for good, and undo needs them.")
        }
        _ => None,
    }
}

/// These only print. They can be ended at any time.
fn only_prints(name: &str) -> bool {
    matches!(
        name,
        "log"
            | "show"
            | "diff"
            | "grep"
            | "blame"
            | "annotate"
            | "shortlog"
            | "whatchanged"
            | "reflog"
            | "ls-files"
            | "ls-tree"
            | "rev-list"
            | "cat-file"
    )
}

/// Files that are not committed stay as they are, whatever comes after these.
fn leaves_files(name: &str, args: &[String]) -> bool {
    match name {
        "switch" => !has(
            args,
            &["-f", "--force", "--discard-changes", "-m", "--merge"],
        ),
        "commit" | "status" | "fetch" | "push" | "branch" | "tag" | "config" | "remote" | "gc"
        | "describe" | "rev-parse" | "for-each-ref" | "help" | "version" | "" => true,
        name => only_prints(name),
    }
}

/// These only make commits when nothing goes wrong.
fn only_commits(name: &str) -> bool {
    matches!(name, "merge" | "rebase" | "cherry-pick" | "revert" | "pull")
}

impl Repo {
    /// Runs what the user has typed, and tells with `say` what Git prints, while it prints it.
    /// The commands after one that has failed do not run.
    pub fn type_in(
        &self,
        typed: &Typed,
        columns: usize,
        stop: &Stop,
        say: &mut dyn FnMut(&[u8]),
    ) -> Answer {
        let mut answer = Answer::default();
        for words in &typed.commands {
            let title = GitCommand::new(words).to_string();
            let done = self.type_one(words, title, columns, stop, &mut |text| {
                answer.said.extend_from_slice(text);
                let surplus = answer.said.len().saturating_sub(TAIL);
                answer.said.drain(..surplus);
                say(text);
            });
            let (end, step) = match done {
                Ok(done) => done,
                Err(error) => {
                    let said = format!("{error}\n");
                    say(said.as_bytes());
                    answer.said = said.into_bytes();
                    answer.code = None;
                    return answer;
                }
            };
            answer.code = end.code;
            answer.was_stopped = end.was_stopped;
            answer.was_cut = end.was_cut;
            answer.steps.extend(step);
            if !answer.is_success() {
                break;
            }
        }
        answer.is_paused = self.progress().is_some();
        answer
    }

    fn type_one(
        &self,
        words: &[String],
        title: String,
        columns: usize,
        stop: &Stop,
        say: &mut dyn FnMut(&[u8]),
    ) -> crate::Result<(crate::command::End, Option<Step>)> {
        let real = self.without_alias(words);
        let (name, args) = command(real.as_deref().unwrap_or(words)).unwrap_or(("", &[]));
        let was_paused = self.progress().is_some();
        let prints = only_prints(name) || name == "status";
        let is_deep = !prints && (was_paused || !leaves_files(name, args));
        let before = self.moment(is_deep)?;
        let mut run = words.to_vec();
        // Without a terminal Git keeps quiet about how far it is.
        if matches!(name, "fetch" | "pull" | "push")
            && real.is_none()
            && !has(args, &["-q", "--quiet", "--progress", "--no-progress"])
            && let Some(at) = words.iter().position(|word| word == name)
        {
            run.insert(at + 1, "--progress".into());
        }
        let limit = only_prints(name).then_some(PRINTED);
        let end = GitCommand::new(run).stream(&self.root(), columns, limit, stop, say)?;
        let ends = has(args, &["--abort", "--quit"]);
        let kind = Kind {
            rewind: match name {
                "commit" => Rewind::Name,
                _ => Rewind::Files,
            },
            // Tags that came from the server are not the work of the user.
            has_tags: !matches!(name, "fetch" | "pull" | "remote"),
            has_remotes: name == "remote",
            finishes: !ends && (name == "commit" || only_commits(name)),
            server: if name == "push" {
                self.moved_on_server(&before)?
            } else {
                Vec::new()
            },
            has_worktrees: true,
            kept: None,
        };
        self.note_bases()?;
        let is_deep = was_paused || !only_commits(name);
        let step = self.step(title, kind, before, is_deep)?;
        Ok((end, step.map(|step| *step)))
    }

    /// Branches on servers that are not where they were. New ones are left out: without having
    /// fetched them nobody knows whether they are really new.
    fn moved_on_server(&self, before: &Moment) -> crate::Result<Vec<ServerMove>> {
        let after = self.refs()?.remotes;
        let servers = self.remotes()?;
        let moves = before.refs.remotes.iter().filter_map(|old| {
            let new = after.iter().find(|new| new.name == old.name);
            let new = new.map(|new| new.id);
            if new == Some(old.id) {
                return None;
            }
            let (remote, branch) = servers.iter().find_map(|(remote, _)| {
                let branch = old.name.strip_prefix(&**remote)?.strip_prefix('/')?;
                Some((remote, branch))
            })?;
            Some(ServerMove {
                remote: remote.clone(),
                name: format!("refs/heads/{branch}"),
                at: Pair {
                    before: Some(old.id),
                    after: new,
                },
            })
        });
        Ok(moves.collect())
    }

    /// What an alias stands for. `None` when it is none.
    fn without_alias(&self, words: &[String]) -> Option<Vec<String>> {
        let (name, args) = command(words)?;
        // Git does not let an alias replace one of its own commands.
        if BUILT_IN.contains(&name) {
            return None;
        }
        let value = GitCommand::new(["config", "--get", &format!("alias.{name}")]);
        let value = value.run(&self.root()).ok()?;
        let value = String::from_utf8_lossy(&value);
        let value = value.trim();
        let mut real = if value.starts_with('!') {
            vec!["!".to_owned()]
        } else {
            split(value).ok()?.into_iter().next()?
        };
        real.extend_from_slice(args);
        Some(real)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<Vec<String>> {
        Typed::parse(line).unwrap().commands
    }

    #[test]
    fn a_line_is_read_like_in_a_shell() {
        for (line, expected) in [
            ("git status", &["status"][..]),
            ("  status  -s ", &["status", "-s"]),
            (r#"commit -m "two words""#, &["commit", "-m", "two words"]),
            (r#"commit -m "say \"hi\"""#, &["commit", "-m", "say \"hi\""]),
            ("commit -m 'a && b; c'", &["commit", "-m", "a && b; c"]),
            (r"add src\main.rs", &["add", r"src\main.rs"]),
            (r"add my\ file", &["add", "my file"]),
            ("commit -m ''", &["commit", "-m", ""]),
            ("show HEAD@{1}^", &["show", "HEAD@{1}^"]),
        ] {
            assert_eq!(words(line), [expected], "{line}");
        }
        assert_eq!(
            words("git add . && git commit -m x"),
            [&["add", "."][..], &["commit", "-m", "x"]]
        );
    }

    #[test]
    fn what_needs_a_shell_or_an_answer_is_refused() {
        for line in [
            "log | head",
            "diff > x",
            "status; push",
            "show $(x)",
            "fetch &",
        ] {
            assert!(
                matches!(Typed::parse(line), Err(Refusal::Shell(_))),
                "{line}"
            );
        }
        for line in [
            "add -p",
            "rebase -i HEAD~2",
            "commit -p",
            "clean -i",
            "config -e",
        ] {
            assert!(
                matches!(Typed::parse(line), Err(Refusal::Asks(_))),
                "{line}"
            );
        }
        for line in ["", "add . &&", "&& status"] {
            assert_eq!(Typed::parse(line), Err(Refusal::Empty), "{line}");
        }
        assert_eq!(Typed::parse("commit -m \"x"), Err(Refusal::Unclosed));
        for line in ["rebase -Xtheirs main", "rebase --autostash main"] {
            assert!(Typed::parse(line).is_ok(), "{line}");
        }
    }

    #[test]
    fn losses_are_known_before() {
        for line in [
            "reset --hard HEAD~1",
            "clean -fd",
            "clean -fdx",
            "checkout -- a",
            "checkout .",
            "restore a",
            "push --force-with-lease=main",
            "push origin +main",
            "push origin --delete x",
            "push origin :x",
            "worktree remove --force ../x",
            "stash drop",
            "-C . reset --hard",
            "status && stash clear",
            "-C . reflog expire --all",
            "status && gc --prune=now",
        ] {
            assert!(Typed::parse(line).unwrap().loss().is_some(), "{line}");
        }
        for line in [
            "clean -nfd",
            "checkout main",
            "restore --staged a",
            "push",
            "push --follow-tags",
            "push origin :",
            "worktree remove ../x",
            "stash",
            "commit -m '--hard'",
            "log --format=%h",
        ] {
            assert_eq!(Typed::parse(line).unwrap().loss(), None, "{line}");
        }
    }

    #[test]
    fn a_line_is_shown_as_it_can_be_typed_again() {
        let line = "git add . && git commit -m 'two words'";
        assert_eq!(Typed::parse(line).unwrap().to_string(), line);
    }
}
