//! From a wish to an [`Operation`], and what the user has to know before saying yes.

use rgit_core::{Operation, Portion, Repo, Risk, Rules, Share};
use serde::{Deserialize, Serialize};

use crate::{
    read::{commit, is_within, slashes, told},
    words::{count, short},
};

/// Files that are named in a question.
const NAMED: usize = 8;

/// What an assistant wants to change. There is nothing here that could run any command: every
/// question could be got around with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum Wish {
    Stage {
        paths: Vec<String>,
    },
    Unstage {
        paths: Vec<String>,
    },
    Commit {
        message: String,
        #[serde(default)]
        paths: Vec<String>,
    },
    CreateBranch {
        name: String,
        #[serde(default)]
        at: Option<String>,
        #[serde(default)]
        stay: bool,
    },
    SwitchBranch {
        name: String,
    },
    Stash {
        #[serde(default)]
        message: String,
    },
    CherryPick {
        commit: String,
    },
    Revert {
        commit: String,
    },
    AddToCommit {
        commit: String,
        #[serde(default)]
        paths: Vec<String>,
    },
    Fetch {},
    Push {},
    Undo {},
}

/// What would be done.
#[derive(Clone, Debug)]
pub struct Plan {
    /// `None` takes back the last step.
    pub operation: Option<Operation>,
    /// Like “Commit “Fix the menu””.
    pub title: String,
    /// What it is about, such as the files.
    pub details: String,
    pub risks: Vec<Risk>,
    /// Something others see, or that may not be the assistant's own: always a question.
    pub is_delicate: bool,
}

/// Works out what a wish means here, without doing it.
///
/// # Errors
///
/// Tells the assistant why it cannot be done. Also when a commit has something in it that `rules`
/// look for.
pub fn plan(repo: &Repo, wish: &Wish, rules: Option<Rules>) -> Result<Plan, String> {
    let mut details = String::new();
    let mut is_delicate = false;
    let operation = match wish {
        Wish::Stage { paths } => {
            let paths = changed(repo, paths, |file| file.unstaged.is_some())?;
            details = named(&paths);
            Operation::Stage { paths }
        }
        Wish::Unstage { paths } => {
            let paths = changed(repo, paths, |file| file.staged.is_some())?;
            details = named(&paths);
            Operation::Unstage { paths }
        }
        Wish::Commit { message, paths } => {
            let message = message.trim().to_owned();
            if message.is_empty() {
                return Err("A commit needs a message.".into());
            }
            if repo.progress().is_some() {
                return Err(
                    "A merge or rebase is not finished. The user has to end it in RGit first."
                        .into(),
                );
            }
            let files = if paths.is_empty() {
                let files = told(repo.status())?.files;
                let files: Vec<_> = files.iter().filter(|file| file.staged.is_some()).collect();
                files.iter().map(|file| file.name()).collect()
            } else {
                changed(repo, paths, |_| true)?
            };
            if files.is_empty() {
                return Err("Nothing is staged. Name the files in “paths”.".into());
            }
            if let Some(rules) = rules {
                look_through(repo, &files, !paths.is_empty(), rules)?;
            }
            details = named(&files);
            if let Some((_, body)) = message.split_once('\n') {
                let body: String = body.trim().chars().take(600).collect();
                details = format!("{body}\n\n{details}");
            }
            if paths.is_empty() {
                Operation::Commit {
                    message,
                    amend: false,
                    all: false,
                }
            } else {
                // Only these files, whatever else is staged.
                let status = told(repo.status())?;
                let shares = status
                    .files
                    .iter()
                    .filter(|file| files.contains(&file.name()));
                let shares = shares.map(|file| Share {
                    path: file.name(),
                    from: file.paths().into_iter().find(|path| *path != file.name()),
                    added: Vec::new(),
                    removed: Vec::new(),
                    seen: 0,
                });
                Operation::Split {
                    portions: vec![Portion {
                        message,
                        shares: shares.collect(),
                    }],
                }
            }
        }
        Wish::CreateBranch { name, at, stay } => {
            if told(repo.refs())?.branch(name).is_some() {
                return Err(format!("There is a branch {name} already."));
            }
            Operation::CreateBranch {
                name: name.clone(),
                at: commit(repo, at.as_deref())?,
                switch: !stay,
            }
        }
        Wish::SwitchBranch { name } => {
            let refs = told(repo.refs())?;
            if refs.branch(name).is_some() {
                Operation::Switch {
                    branch: name.clone(),
                }
            } else if refs.remotes.iter().any(|one| one.name == *name) {
                Operation::Track {
                    remote_branch: name.clone(),
                }
            } else {
                return Err(format!("There is no branch {name}."));
            }
        }
        Wish::Stash { message } => {
            let files = told(repo.status())?.files;
            if files.is_empty() {
                return Err("Nothing is uncommitted.".into());
            }
            let files: Vec<_> = files.iter().map(rgit_core::FileStatus::name).collect();
            details = named(&files);
            Operation::Stash {
                message: message.clone(),
            }
        }
        Wish::CherryPick { commit: name } => {
            let (id, is_merge) = one(repo, name, &mut details)?;
            Operation::CherryPick {
                commit: id,
                is_merge,
            }
        }
        Wish::Revert { commit: name } => {
            let (id, is_merge) = one(repo, name, &mut details)?;
            Operation::Revert {
                commit: id,
                is_merge,
            }
        }
        Wish::AddToCommit {
            commit: name,
            paths,
        } => {
            let (id, is_merge) = one(repo, name, &mut details)?;
            if is_merge {
                return Err("Nothing can be added to a merge.".into());
            }
            let is_staged = paths.is_empty();
            let files = if is_staged {
                let files = told(repo.status())?.files;
                let files: Vec<_> = files.iter().filter(|file| file.staged.is_some()).collect();
                files.iter().map(|file| file.name()).collect()
            } else {
                changed(repo, paths, |_| true)?
            };
            if files.is_empty() {
                return Err("Nothing is staged. Name the files in “paths”.".into());
            }
            if let Some(rules) = rules {
                look_through(repo, &files, !is_staged, rules)?;
            }
            details = format!("{details}\n{}", named(&files));
            Operation::AddTo {
                commit: id,
                base: told(repo.details(id))?.parents.first().copied(),
                paths: (!is_staged).then_some(files),
            }
        }
        Wish::Fetch {} => Operation::Fetch,
        Wish::Push {} => {
            is_delicate = true;
            push(repo, &mut details)?
        }
        Wish::Undo {} => {
            return Ok(Plan {
                operation: None,
                title: "Undo the last step".into(),
                details,
                risks: Vec::new(),
                is_delicate: true,
            });
        }
    };
    let subject = match wish {
        Wish::Commit { message, .. } => {
            let subject = message.trim().lines().next().unwrap_or_default();
            format!(" “{subject}”")
        }
        _ => String::new(),
    };
    Ok(Plan {
        title: format!("{}{subject}", operation.title()),
        risks: told(repo.risks(&operation))?,
        operation: Some(operation),
        details,
        is_delicate,
    })
}

fn one(
    repo: &Repo,
    name: &str,
    details: &mut String,
) -> Result<(rgit_core::ObjectId, bool), String> {
    let id = commit(repo, Some(name))?;
    let about = told(repo.details(id))?;
    *details = format!("{} “{}” by {}", short(id), about.subject, about.author);
    Ok((id, about.parents.len() > 1))
}

/// Uncommitted files by their names or folders. A name that fits nothing is an error: then the
/// assistant means something else than what is here.
fn changed(
    repo: &Repo,
    paths: &[String],
    fits: impl Fn(&rgit_core::FileStatus) -> bool,
) -> Result<Vec<String>, String> {
    let status = told(repo.status())?;
    if paths.is_empty() {
        return Err("Name the files in “paths”.".into());
    }
    if let Some(file) = status.files.iter().find(|file| file.is_conflicted()) {
        return Err(format!(
            "{} is in conflict. The user has to settle it in RGit first.",
            file.name()
        ));
    }
    let mut found = Vec::new();
    for path in paths {
        let path = slashes(path);
        let before = found.len();
        let files = status
            .files
            .iter()
            .filter(|file| is_within(&file.name(), &path) && fits(file));
        found.extend(files.map(rgit_core::FileStatus::name));
        if found.len() == before {
            return Err(format!("There is no such change in {path}."));
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}

fn named(files: &[String]) -> String {
    let shown = files[..files.len().min(NAMED)].join(", ");
    let more = files.len().saturating_sub(NAMED);
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    format!("{}: {shown}{more}", count(files.len(), "file"))
}

/// What the user would be warned about before a commit, the assistant is told instead.
fn look_through(repo: &Repo, files: &[String], all: bool, rules: Rules) -> Result<(), String> {
    let found = told(repo.inspect(all, rules))?;
    let found = found.iter().filter(|one| files.contains(&one.path));
    let found: Vec<_> = found
        .take(20)
        .map(|one| {
            let line = one.line.map_or(String::new(), |line| format!(":{line}"));
            format!("- {}{line}: {:?}: {}", one.path, one.trouble, one.text)
        })
        .collect();
    if found.is_empty() {
        return Ok(());
    }
    Err(format!(
        "Nothing was committed. RGit found things that usually do not belong into a commit:\n{}\n\
         Take them out. If they are meant, only the user can commit them, in RGit.",
        found.join("\n")
    ))
}

fn push(repo: &Repo, details: &mut String) -> Result<Operation, String> {
    let refs = told(repo.refs())?;
    let branch = refs.current().ok_or("There is no branch to push.")?;
    let remotes: Vec<_> = told(repo.remotes())?
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let known = branch.upstream.as_ref().and_then(|upstream| {
        let of = remotes.iter().filter_map(|remote| {
            let name = upstream
                .name
                .strip_prefix(remote.as_str())?
                .strip_prefix('/')?;
            Some((remote.clone(), name.to_owned()))
        });
        of.max_by_key(|(remote, _)| remote.len())
    });
    let (remote, to) = match known {
        Some(known) => known,
        None => {
            let origin = remotes.iter().find(|name| *name == "origin");
            let remote = origin
                .or(remotes.first())
                .ok_or("There is no remote to push to.")?;
            (remote.clone(), branch.name.clone())
        }
    };
    let new = match told(repo.divergence(branch))? {
        Some(apart) if apart.behind > 0 => {
            return Err(
                "The server has commits that are not here. Pull them first, in RGit.".into(),
            );
        }
        Some(apart) if apart.ahead == 0 => return Err("Everything is pushed already.".into()),
        Some(apart) => count(apart.ahead, "commit"),
        None => "a new branch".to_owned(),
    };
    *details = format!(
        "{} at {} to {remote}/{to}, {new}. Others can see it then.",
        branch.name,
        short(branch.id)
    );
    Ok(Operation::Push {
        remote,
        branch: branch.name.clone(),
        to,
        force: false,
        tags: false,
    })
}
