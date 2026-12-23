use std::fmt;

use crate::{FileStatus, Operation, Repo, ResetMode, Result};

/// Something an operation would destroy. The user has to agree to it first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Risk {
    /// Uncommitted changes in this many files. Nothing can bring them back.
    LosesChanges { files: usize },
    /// Changes that only the undo of this window can bring back.
    DiscardsChanges { files: usize },
    /// A stash is not reachable any more.
    LosesStash,
    /// The branch disappears for everybody.
    DeletesOnServer { branch: String },
    /// Commits that no other name leads to.
    LosesCommits { count: usize },
    /// Commits on the server that the push replaces.
    OverwritesRemote { count: usize },
}

impl fmt::Display for Risk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let plural = |count: usize| if count == 1 { "" } else { "s" };
        match self {
            Self::LosesChanges { files } => write!(
                f,
                "Uncommitted changes in {files} file{} will be lost for good.",
                plural(*files)
            ),
            Self::DiscardsChanges { files } => write!(
                f,
                "Changes in {files} file{} will be removed. Undo brings them back while this \
                 repository stays open.",
                plural(*files)
            ),
            Self::LosesStash => f.write_str("The changes in this stash will be lost for good."),
            Self::DeletesOnServer { branch } => {
                write!(
                    f,
                    "{branch} will disappear for everybody who uses this server."
                )
            }
            Self::LosesCommits { count } => write!(
                f,
                "{count} commit{} will not belong to any branch.",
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
                        risks.push(Risk::LosesChanges { files });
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
            Operation::Discard { paths } => {
                let status = self.status()?;
                // A renamed file has two paths.
                let named = status.files.iter();
                let named = named.filter(|file| paths.contains(&file.name()));
                let files = named.count().max(1);
                // Git cannot store files in conflict as they are, so nothing leads back to them.
                risks.push(if status.files.iter().any(FileStatus::is_conflicted) {
                    Risk::LosesChanges { files }
                } else {
                    Risk::DiscardsChanges { files }
                });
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
            Operation::Reopen { .. } => risks.push(Risk::LosesChanges { files: 1 }),
            // Conflicts that were already resolved have to be resolved again.
            Operation::Abort(_) => {
                let files = self.status()?.tracked().count();
                if files > 0 {
                    risks.push(Risk::LosesChanges { files });
                }
            }
            Operation::AddRemote { .. }
            | Operation::ApplyStash { .. }
            | Operation::Checkout { .. }
            | Operation::CherryPick { .. }
            | Operation::Commit { .. }
            | Operation::Continue(_)
            | Operation::CreateBranch { .. }
            | Operation::CreateTag { .. }
            | Operation::DeleteTag { .. }
            | Operation::Fetch
            | Operation::Merge { .. }
            | Operation::Pull { .. }
            | Operation::Push { force: false, .. }
            | Operation::PushTag { .. }
            | Operation::Rearrange { .. }
            | Operation::Rebase { .. }
            | Operation::RemoveRemote { .. }
            | Operation::RenameBranch { .. }
            | Operation::Revert { .. }
            | Operation::Settle { .. }
            | Operation::Skip(_)
            | Operation::Stage { .. }
            | Operation::StageLines(_)
            | Operation::Stash { .. }
            | Operation::Switch { .. }
            | Operation::TakeSide { .. }
            | Operation::Track { .. }
            | Operation::Unstage { .. } => {}
        }
        Ok(risks)
    }
}

fn lost_commits(risks: &mut Vec<Risk>, count: usize) {
    if count > 0 {
        risks.push(Risk::LosesCommits { count });
    }
}
