use std::path::PathBuf;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not a Git repository: {path}")]
    NotARepository {
        path: PathBuf,
        #[source]
        source: Source,
    },
    #[error("could not read the repository: {0}")]
    Read(#[source] Source),
    #[error("Git was not found. Install it and make sure that it is on PATH")]
    GitMissing(#[source] std::io::Error),
    /// Git ran and refused. `said` is meant for the user as it is.
    #[error("{said}")]
    Command { command: String, said: String },
    /// The folder belongs to somebody else. Git runs there only after [`crate::Repo::trust`].
    /// `path` is written the way Git wants to have it.
    #[error("Git does not trust this folder, because it belongs to another user: {path}")]
    NotTrusted { path: String },
    #[error("a name cannot start with a dash: {0}")]
    UnsafeName(String),
    #[error("this is not a valid pattern: {0}")]
    BadPattern(String),
    #[error("these commits contain a merge, so they cannot be rearranged")]
    HasMerges,
    #[error("finish or abort what Git has begun first")]
    Unfinished,
    #[error("this worktree is open here. Remove it from another one")]
    InsideWorktree,
    #[error("there is new work in {path}, so this worktree stays")]
    WorktreeInUse { path: String },
    #[error("{branch} is checked out in {}, so it cannot be moved from here", path.display())]
    OpenElsewhere { branch: String, path: PathBuf },
    #[error("the repository has changed since then, so this can no longer be done safely")]
    Outdated,
    #[error("Git has cleaned up what this needs, so it cannot be brought back any more")]
    CleanedUp,
    #[error("stopped")]
    Stopped,
    #[error("another Git command is working in this repository. Try again in a moment")]
    Busy,
}

/// `gix` has an error type per operation. Callers never tell them apart.
pub type Source = Box<dyn std::error::Error + Send + Sync>;

pub(crate) fn read(error: impl Into<Source>) -> Error {
    Error::Read(error.into())
}
