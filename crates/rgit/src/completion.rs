//! What a typed Git command could go on with.

/// The names in the repository, by kind.
#[derive(Clone, Debug, Default)]
pub struct Names {
    pub branches: Vec<String>,
    /// As in `origin/main`.
    pub remote_branches: Vec<String>,
    pub tags: Vec<String>,
    pub remotes: Vec<String>,
    /// Those with changes.
    pub files: Vec<String>,
}

/// Often used ones first: the first that fits is offered.
const COMMANDS: &[(&str, &[&str])] = &[
    ("status", &["--short", "--branch", "--ignored"]),
    ("add", &["--all", "--update", "--dry-run"]),
    (
        "commit",
        &[
            "-m",
            "--amend",
            "--no-edit",
            "--all",
            "--allow-empty",
            "--fixup",
            "--no-verify",
            "--signoff",
        ],
    ),
    (
        "push",
        &[
            "--set-upstream",
            "--force-with-lease",
            "--tags",
            "--delete",
            "--dry-run",
            "--no-verify",
        ],
    ),
    (
        "pull",
        &["--rebase", "--ff-only", "--no-rebase", "--autostash"],
    ),
    (
        "switch",
        &["--create", "--detach", "--discard-changes", "--track"],
    ),
    (
        "checkout",
        &["-b", "--track", "--detach", "--ours", "--theirs"],
    ),
    (
        "log",
        &[
            "--oneline",
            "--graph",
            "--all",
            "--stat",
            "--patch",
            "--author=",
            "--since=",
            "--grep=",
            "--follow",
            "--first-parent",
        ],
    ),
    (
        "diff",
        &[
            "--stat",
            "--cached",
            "--staged",
            "--name-only",
            "--word-diff",
            "--ignore-all-space",
        ],
    ),
    (
        "branch",
        &[
            "--all",
            "--list",
            "--merged",
            "--no-merged",
            "--move",
            "--delete",
            "-vv",
            "--show-current",
        ],
    ),
    (
        "merge",
        &[
            "--no-ff",
            "--ff-only",
            "--squash",
            "--abort",
            "--continue",
            "--no-commit",
        ],
    ),
    (
        "rebase",
        &["--onto", "--continue", "--skip", "--abort", "--autostash"],
    ),
    ("reset", &["--soft", "--mixed", "--hard", "--keep"]),
    ("restore", &["--staged", "--source=", "--worktree"]),
    (
        "revert",
        &["--no-edit", "--no-commit", "--continue", "--abort", "-m"],
    ),
    (
        "stash",
        &["--include-untracked", "--keep-index", "--staged", "-m"],
    ),
    ("show", &["--stat", "--name-only", "--format="]),
    ("fetch", &["--all", "--prune", "--tags", "--depth="]),
    (
        "cherry-pick",
        &["--no-commit", "--continue", "--abort", "--skip", "-x"],
    ),
    ("tag", &["--annotate", "--delete", "--list", "-m"]),
    ("remote", &["--verbose"]),
    ("rm", &["--cached", "-r"]),
    ("mv", &[]),
    ("clean", &["--dry-run", "-fd"]),
    ("config", &["--list", "--get", "--global", "--show-origin"]),
    ("reflog", &["--all"]),
    ("blame", &["-L", "-w"]),
    ("bisect", &[]),
    ("worktree", &[]),
    ("submodule", &["--recursive"]),
    ("describe", &["--tags", "--always", "--dirty"]),
    ("shortlog", &["--summary", "--numbered", "--email"]),
    ("grep", &["--line-number", "--ignore-case", "--count"]),
    ("ls-files", &["--others", "--exclude-standard", "--deleted"]),
    ("rev-parse", &["--short", "--show-toplevel", "--abbrev-ref"]),
    ("gc", &["--auto"]),
    ("fsck", &["--lost-found"]),
    ("help", &[]),
    ("version", &[]),
];

fn second_words(name: &str) -> &'static [&'static str] {
    match name {
        "stash" => &[
            "push", "pop", "apply", "list", "show", "drop", "branch", "clear",
        ],
        "remote" => &[
            "add", "remove", "rename", "set-url", "get-url", "show", "prune",
        ],
        "bisect" => &["start", "good", "bad", "skip", "reset", "log"],
        "worktree" => &["add", "list", "remove", "prune"],
        "submodule" => &["update", "init", "status", "add", "sync"],
        _ => &[],
    }
}

/// Where the last word begins, and what it could be. Empty while a text in quotes is written.
pub fn complete(line: &str, names: &Names) -> (usize, Vec<String>) {
    let start = line.rfind([' ', '\t']).map_or(0, |ix| ix + 1);
    let is_open = |quote| line.matches(quote).count() % 2 == 1;
    if is_open('"') || is_open('\'') {
        return (start, Vec::new());
    }
    let word = &line[start..];
    let before = line[..start].rsplit("&&").next().unwrap_or_default();
    let mut words: Vec<_> = before.split_whitespace().collect();
    if words.first() == Some(&"git") {
        words.remove(0);
    }
    let Some(name) = words.first() else {
        let all = COMMANDS.iter().map(|(name, _)| *name);
        return (start, fitting(word, all));
    };
    if word.starts_with('-') {
        let options = COMMANDS.iter().find(|(command, _)| command == name);
        let options = options.map_or(&[][..], |(_, options)| options);
        return (start, fitting(word, options.iter().copied()));
    }
    let is_first = words.len() == 1;
    let branches = names.branches.iter();
    let remote_branches = names.remote_branches.iter();
    let places = || {
        let own = branches.clone().chain(&names.tags);
        own.chain(remote_branches.clone()).map(String::as_str)
    };
    let files = || names.files.iter().map(String::as_str);
    let found = match *name {
        "add" | "restore" | "rm" | "mv" | "commit" | "blame" | "clean" => fitting(word, files()),
        "switch" => {
            // A branch of the server is named without it: Git makes one that follows it.
            let others = names.remote_branches.iter();
            let others = others.filter_map(|name| Some(name.split_once('/')?.1));
            let others = others.filter(|name| {
                *name != "HEAD" && !names.branches.iter().any(|branch| branch == name)
            });
            fitting(word, branches.map(String::as_str).chain(others))
        }
        "merge" | "rebase" | "branch" | "cherry-pick" | "revert" | "tag" | "describe" => {
            fitting(word, places())
        }
        "log" | "diff" | "show" | "checkout" | "reset" => fitting(word, places().chain(files())),
        "push" | "pull" | "fetch" if is_first => {
            fitting(word, names.remotes.iter().map(String::as_str))
        }
        "push" | "pull" | "fetch" => fitting(word, branches.map(String::as_str)),
        "stash" | "remote" | "bisect" | "worktree" | "submodule" if is_first => {
            fitting(word, second_words(name).iter().copied())
        }
        "remote" => fitting(word, names.remotes.iter().map(String::as_str)),
        "help" => fitting(word, COMMANDS.iter().map(|(name, _)| *name)),
        _ => Vec::new(),
    };
    (start, found)
}

/// Those that begin with `word`, without itself.
fn fitting<'a>(word: &str, all: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut found = Vec::new();
    for name in all {
        if name.len() > word.len() && name.starts_with(word) {
            let name = if name.contains(' ') {
                format!("\"{name}\"")
            } else {
                name.to_owned()
            };
            if !found.contains(&name) {
                found.push(name);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        let list = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        Names {
            branches: list(&["main", "side"]),
            remote_branches: list(&["origin/main", "origin/new"]),
            tags: list(&["v1"]),
            remotes: list(&["origin"]),
            files: list(&["src/main.rs", "my file"]),
        }
    }

    #[test]
    fn it_goes_on_with_what_fits_there() {
        for (line, start, expected) in [
            ("git st", 4, &["status", "stash"][..]),
            ("st", 0, &["status", "stash"]),
            ("add . && git pus", 13, &["push"]),
            ("commit --am", 7, &["--amend"]),
            ("switch ", 7, &["main", "side", "new"]),
            ("merge or", 6, &["origin/main", "origin/new"]),
            ("push o", 5, &["origin"]),
            ("push origin s", 12, &["side"]),
            ("add my", 4, &["\"my file\""]),
            ("stash p", 6, &["push", "pop"]),
            ("commit -m \"fix ma", 15, &[]),
            ("nonsense x", 9, &[]),
        ] {
            let (at, found) = complete(line, &names());
            assert_eq!(
                (at, &found[..]),
                (
                    start,
                    &expected.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>()[..]
                ),
                "{line}"
            );
        }
    }
}
