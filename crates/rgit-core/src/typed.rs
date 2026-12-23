//! Commands that the user types. They run like in a terminal, but nothing can answer a question.

use std::fmt;

use crate::{GitCommand, Refs, Repo, Step, Stop, Unfinished, journal::Rewind};

/// So much is kept of a command that only prints. Then it is stopped.
const PRINTED: usize = 2 << 20;
/// The end of what was said, for the command history.
const TAIL: usize = 4096;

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
    /// Moved names, to be taken back.
    pub steps: Vec<Step>,
    /// Set while Git waits for the user, usually with conflicts.
    pub unfinished: Option<Unfinished>,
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

/// Whether one of the options is there, before `--`. Short ones may be joined, like `-fd`.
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
                    !arg.starts_with("--") && arg.contains(letter)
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
        "rebase" if has(args, &["-i", "--interactive", "--edit-todo"]) => {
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

fn loss(words: &[String]) -> Option<&'static str> {
    let (name, args) = command(words)?;
    let first = args.first().map_or("", |arg| &**arg);
    match name {
        "reset" if has(args, &["--hard"]) => Some("All uncommitted changes will be lost."),
        "clean" if has(args, &["-f", "--force"]) && !has(args, &["-n", "--dry-run"]) => {
            Some("Files that Git does not know will be deleted for good.")
        }
        "checkout" if has(args, &["-f", "--force"]) => {
            Some("All uncommitted changes will be lost.")
        }
        "checkout" if args.iter().any(|arg| arg == "--" || arg == ".") => {
            Some("The changes in these files will be lost.")
        }
        "switch" if has(args, &["-f", "--force", "--discard-changes"]) => {
            Some("All uncommitted changes will be lost.")
        }
        "restore" if !has(args, &["-S", "--staged"]) || has(args, &["-W", "--worktree"]) => {
            Some("The changes in these files will be lost.")
        }
        "rm" if has(args, &["-f", "--force"]) => Some("The changes in these files will be lost."),
        "stash" if first == "drop" || first == "clear" => {
            Some("Stashed changes will be deleted for good.")
        }
        "push" if has(args, &["-d", "--delete", "--mirror", "--prune"]) => {
            Some("Branches or tags will be deleted on the server. Undo cannot bring them back.")
        }
        "push"
            if has(args, &["-f", "--force", "--force-with-lease"])
                || args.iter().any(|arg| arg.starts_with('+')) =>
        {
            Some("Commits on the server will be replaced. Undo cannot bring them back.")
        }
        "reflog" if first == "expire" || first == "delete" => {
            Some("Commits without a branch will not be found any more.")
        }
        "gc" | "prune" if name == "prune" || has(args, &["--prune"]) => {
            Some("Commits without a branch will be deleted for good.")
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

/// How far the undo of a command goes back.
fn rewind(name: &str, args: &[String]) -> Rewind {
    match name {
        "commit" => Rewind::Name,
        "reset" if has(args, &["--soft"]) => Rewind::Name,
        "reset" if !has(args, &["--hard", "--keep", "--merge"]) => Rewind::Index,
        _ => Rewind::Files,
    }
}

impl Repo {
    /// Runs what the user has typed, and tells with `say` what Git prints, while it prints it.
    /// The commands after one that has failed do not run.
    pub fn type_in(
        &self,
        typed: &Typed,
        mut unfinished: Option<Unfinished>,
        columns: usize,
        stop: &Stop,
        say: &mut dyn FnMut(&[u8]),
    ) -> Answer {
        let mut answer = Answer::default();
        for words in &typed.commands {
            let title = GitCommand::new(words).to_string();
            let done = self.type_one(
                words,
                title,
                unfinished.take(),
                columns,
                stop,
                &mut |text| {
                    answer.said.extend_from_slice(text);
                    let surplus = answer.said.len().saturating_sub(TAIL);
                    answer.said.drain(..surplus);
                    say(text);
                },
            );
            let (end, step, left) = match done {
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
            unfinished = left;
            if !answer.is_success() {
                break;
            }
        }
        answer.unfinished = unfinished;
        answer
    }

    fn type_one(
        &self,
        words: &[String],
        title: String,
        unfinished: Option<Unfinished>,
        columns: usize,
        stop: &Stop,
        say: &mut dyn FnMut(&[u8]),
    ) -> crate::Result<(crate::command::End, Option<Step>, Option<Unfinished>)> {
        let real = self.without_alias(words);
        let (name, args) = command(real.as_deref().unwrap_or(words)).unwrap_or(("", &[]));
        let was_paused = self.progress().is_some();
        let before: Refs = self.refs()?;
        let mut unfinished = unfinished
            .filter(|_| was_paused)
            .unwrap_or(Unfinished { title, before });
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
        let after = self.refs()?;
        if self.progress().is_some() {
            return Ok((end, None, Some(unfinished)));
        }
        // Tags that came from the server are not the work of the user.
        if matches!(name, "fetch" | "pull" | "remote") {
            unfinished.before.tags.clone_from(&after.tags);
        }
        // An alias for the shell can do anything, and nobody knows how far to go back.
        if name.starts_with('!') {
            return Ok((end, None, None));
        }
        let rewind = if was_paused {
            Rewind::Files
        } else {
            rewind(name, args)
        };
        let step = Step::between(unfinished.title, rewind, unfinished.before, after);
        Ok((end, step, None))
    }

    /// What an alias stands for. `None` when it is none.
    fn without_alias(&self, words: &[String]) -> Option<Vec<String>> {
        let (name, args) = command(words)?;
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
    }

    #[test]
    fn losses_are_known_before() {
        for line in [
            "reset --hard HEAD~1",
            "clean -fd",
            "checkout -- a",
            "checkout .",
            "restore a",
            "push --force-with-lease=main",
            "push origin +main",
            "push origin --delete x",
            "stash drop",
            "-C . reset --hard",
            "status && stash clear",
        ] {
            assert!(Typed::parse(line).unwrap().loss().is_some(), "{line}");
        }
        for line in [
            "reset HEAD~1",
            "clean -nfd",
            "checkout main",
            "restore --staged a",
            "push",
            "push --follow-tags",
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
