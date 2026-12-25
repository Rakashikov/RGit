use std::fmt;

use crate::{GitCommand, Head, Operation, Repo, ResetMode, Result};

/// Something an operation would destroy. The user has to agree to it first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Risk {
    /// Uncommitted changes in this many files, that only the undo can bring back.
    DiscardsChanges { files: usize },
    /// A stash is not reachable any more.
    LosesStash,
    /// The branch disappears for everybody.
    DeletesOnServer { branch: String },
    /// Commits that no other name leads to.
    LosesCommits { count: usize },
    /// Commits that others may have are replaced by new ones.
    RewritesShared { count: usize },
    /// Files in a folder that Git ignores. It keeps no copy of them.
    LosesIgnored { count: usize },
    /// Commits in submodules that no name leads to.
    LeavesInModules { count: usize },
    /// Commits on the server that the push replaces.
    OverwritesRemote { count: usize },
}

impl fmt::Display for Risk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let plural = |count: usize| if count == 1 { "" } else { "s" };
        match self {
            Self::DiscardsChanges { files } => write!(
                f,
                "Changes in {files} file{} will be removed. Undo brings them back.",
                plural(*files)
            ),
            Self::LosesStash => {
                f.write_str("The changes in this stash will be gone. Undo brings them back.")
            }
            Self::DeletesOnServer { branch } => {
                write!(
                    f,
                    "{branch} will disappear for everybody who uses this server."
                )
            }
            Self::LosesCommits { count } => write!(
                f,
                "{count} commit{} will not belong to any branch. Undo brings the name back.",
                plural(*count)
            ),
            Self::RewritesShared { count } => write!(
                f,
                "{count} commit{} on the server will differ from yours. The next push has to be \
                 forced.",
                plural(*count)
            ),
            Self::LosesIgnored { count } => write!(
                f,
                "{count} ignored file{} or folder{} in there, such as builds and local settings, \
                 will be deleted for good.",
                plural(*count),
                plural(*count)
            ),
            Self::LeavesInModules { count } => write!(
                f,
                "{count} commit{} made in submodules will not belong to any branch. Undo does not \
                 reach into submodules.",
                plural(*count)
            ),
            Self::OverwritesRemote { count } => write!(
                f,
                "{count} commit{} on the server will be replaced.",
                plural(*count)
            ),
        }
    }
}

impl Repo {
    /// What `operation` would destroy right now. Empty means that it is safe to run.
    pub fn risks(&self, operation: &Operation) -> Result<Vec<Risk>> {
        let mut risks = Vec::new();
        match operation {
            Operation::DeleteBranch { name } => {
                let refs = self.refs()?;
                if let Some(branch) = refs.branch(name) {
                    let others = refs
                        .branches
                        .iter()
                        .filter(|other| other.name != *name)
                        .map(|other| other.id)
                        .chain(refs.remotes.iter().map(|branch| branch.id))
                        .chain(refs.tags.iter().map(|tag| tag.id));
                    lost_commits(&mut risks, self.reachable([branch.id], others)?.len());
                }
            }
            Operation::Reset { to, mode } => {
                let refs = self.refs()?;
                let current = refs.head.branch();
                let others = refs
                    .branches
                    .iter()
                    .filter(|other| Some(other.name.as_str()) != current)
                    .map(|other| other.id)
                    .chain(refs.remotes.iter().map(|branch| branch.id))
                    .chain(refs.tags.iter().map(|tag| tag.id))
                    .chain([*to]);
                lost_commits(&mut risks, self.reachable(refs.head.id(), others)?.len());
                if *mode == ResetMode::Hard {
                    let files = self.status()?.tracked().count();
                    if files > 0 {
                        risks.push(Risk::DiscardsChanges { files });
                    }
                }
            }
            Operation::Push {
                remote,
                branch,
                to,
                force: true,
                ..
            } => {
                let refs = self.refs()?;
                let there = format!("{remote}/{to}");
                let there = refs.remotes.iter().find(|remote| remote.name == there);
                if let (Some(here), Some(there)) = (refs.branch(branch), there) {
                    let count = self.reachable([there.id], [here.id])?.len();
                    if count > 0 {
                        risks.push(Risk::OverwritesRemote { count });
                    }
                }
            }
            Operation::SendStack { branches, .. } => {
                let refs = self.refs()?;
                let mut count = 0;
                for one in branches {
                    if let (Some(there), Some(here)) = (one.replaces, refs.branch(&one.branch)) {
                        count += self.reachable([there], [here.id])?.len();
                    }
                }
                if count > 0 {
                    risks.push(Risk::OverwritesRemote { count });
                }
            }
            Operation::Discard { paths } => {
                let status = self.status()?;
                // A renamed file has two paths.
                let named = status.files.iter();
                let named = named.filter(|file| paths.contains(&file.name()));
                let files = named.count().max(1);
                risks.push(Risk::DiscardsChanges { files });
            }
            Operation::RestoreFile { path, .. } => {
                let status = self.status()?;
                if status.files.iter().any(|file| file.name() == *path) {
                    risks.push(Risk::DiscardsChanges { files: 1 });
                }
            }
            Operation::DropStash { .. } => risks.push(Risk::LosesStash),
            Operation::DeleteRemoteBranch { remote, branch } => {
                risks.push(Risk::DeletesOnServer {
                    branch: format!("{remote}/{branch}"),
                });
            }
            Operation::Reopen { .. } => risks.push(Risk::DiscardsChanges { files: 1 }),
            // Conflicts that were already resolved have to be resolved again.
            Operation::Abort(_) => {
                let files = self.status()?.tracked().count();
                if files > 0 {
                    risks.push(Risk::DiscardsChanges { files });
                }
            }
            Operation::AddTo { base, .. } => {
                let refs = self.refs()?;
                let on_server = || refs.remotes.iter().map(|branch| branch.id);
                let all = self.reachable(refs.head.id(), *base)?.len();
                let own =
                    self.reachable(refs.head.id(), base.iter().copied().chain(on_server()))?;
                let count = all - own.len();
                if count > 0 {
                    risks.push(Risk::RewritesShared { count });
                }
            }
            Operation::RemoveWorktree { path } => {
                let refs = self.refs()?;
                let mut known = refs.worktrees.iter();
                let known = known.find(|one| one.path.to_string_lossy() == *path);
                if let Some(known) = known.filter(|one| !one.is_missing) {
                    let there = Self::discover(&known.path)?;
                    let files = there.status()?.files.len();
                    if files > 0 {
                        risks.push(Risk::DiscardsChanges { files });
                    }
                    let count = there.ignored()?;
                    if count > 0 {
                        risks.push(Risk::LosesIgnored { count });
                    }
                    if let Head::Detached { id } = known.head {
                        lost_commits(&mut risks, self.reachable([id], refs.tips())?.len());
                    }
                }
            }
            Operation::UpdateModules { paths } => {
                let count = self.left_in_modules(paths)?;
                if count > 0 {
                    risks.push(Risk::LeavesInModules { count });
                }
            }
            Operation::AddRemote { .. }
            | Operation::AddWorktree { .. }
            | Operation::ApplyStash { .. }
            | Operation::Checkout { .. }
            | Operation::CherryPick { .. }
            | Operation::Commit { .. }
            | Operation::Split { .. }
            | Operation::BringBack { .. }
            | Operation::Suggest(_)
            | Operation::Continue(_)
            | Operation::CreateBranch { .. }
            | Operation::CreateTag { .. }
            | Operation::DeleteTag { .. }
            | Operation::EndBisect
            | Operation::Fetch
            | Operation::Ignore { .. }
            | Operation::Judge { .. }
            | Operation::Merge { .. }
            | Operation::Pull { .. }
            | Operation::Push { force: false, .. }
            | Operation::PushTag { .. }
            | Operation::PullLarge
            | Operation::Rearrange { .. }
            | Operation::Rebase { .. }
            | Operation::Restack { .. }
            | Operation::StackBranch { .. }
            | Operation::Link { .. }
            | Operation::Tidy { .. }
            | Operation::RemoveRemote { .. }
            | Operation::RenameBranch { .. }
            | Operation::Revert { .. }
            | Operation::SetAuthor { .. }
            | Operation::UnsetAuthor { .. }
            | Operation::Settle { .. }
            | Operation::Skip(_)
            | Operation::Stage { .. }
            | Operation::StageLines(_)
            | Operation::StartBisect { .. }
            | Operation::Stash { .. }
            | Operation::StoreStash { .. }
            | Operation::Switch { .. }
            | Operation::TakeSide { .. }
            | Operation::Track { .. }
            | Operation::TrackLarge { .. }
            | Operation::Unstage { .. } => {}
        }
        Ok(risks)
    }

    /// How many files and whole folders Git ignores here.
    fn ignored(&self) -> Result<usize> {
        let command = GitCommand::new(["ls-files", "--others", "--ignored", "--directory"]);
        let output = command
            .args(["--exclude-standard", "-z"])
            .run(&self.root())?;
        Ok(output.iter().filter(|byte| **byte == 0).count())
    }
}

fn lost_commits(risks: &mut Vec<Risk>, count: usize) {
    if count > 0 {
        risks.push(Risk::LosesCommits { count });
    }
}
