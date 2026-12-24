use std::path::PathBuf;

use gix::ObjectId;
use serde::{Deserialize, Serialize};

use crate::Stash;

/// Where all names point at one moment. Two equal values mean that the graph is the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refs {
    pub head: Head,
    pub branches: Vec<Branch>,
    pub remotes: Vec<RemoteBranch>,
    pub tags: Vec<Tag>,
    /// Newest first.
    pub stashes: Vec<Stash>,
    /// All folders of this repository, the main one first. Empty when there is only this one.
    pub worktrees: Vec<Worktree>,
}

/// A folder with files of the repository, on a branch of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: Head,
    /// The one that was opened.
    pub is_current: bool,
    /// The one the others were made from. It cannot be removed.
    pub is_main: bool,
    /// Its folder was deleted or moved without telling Git.
    pub is_missing: bool,
}

impl Worktree {
    /// The name of its folder.
    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str());
        name.to_string_lossy().into_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Head {
    Branch {
        name: String,
        #[serde(with = "crate::hex")]
        id: ObjectId,
    },
    Detached {
        #[serde(with = "crate::hex")]
        id: ObjectId,
    },
    /// A branch without commits: a repository that was just created.
    Unborn { name: String },
}

impl Head {
    pub fn id(&self) -> Option<ObjectId> {
        match self {
            Self::Branch { id, .. } | Self::Detached { id } => Some(*id),
            Self::Unborn { .. } => None,
        }
    }

    pub fn branch(&self) -> Option<&str> {
        match self {
            Self::Branch { name, .. } | Self::Unborn { name } => Some(name),
            Self::Detached { .. } => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    /// Without `refs/heads/`.
    pub name: String,
    #[serde(with = "crate::hex")]
    pub id: ObjectId,
    pub upstream: Option<Upstream>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upstream {
    /// Like `origin/main`.
    pub name: String,
    /// `None` when the branch was deleted on the server.
    #[serde(with = "crate::hex")]
    pub id: Option<ObjectId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteBranch {
    /// Like `origin/main`.
    pub name: String,
    #[serde(with = "crate::hex")]
    pub id: ObjectId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tag {
    pub name: String,
    /// The tagged commit, also for annotated tags.
    #[serde(with = "crate::hex")]
    pub id: ObjectId,
    /// The tag itself: the commit again, or an object with a message.
    #[serde(with = "crate::hex")]
    pub object: ObjectId,
}

impl Refs {
    pub fn branch(&self, name: &str) -> Option<&Branch> {
        self.branches.iter().find(|branch| branch.name == name)
    }

    /// The other folder that has this branch checked out. Git lets nobody else change it then.
    pub fn elsewhere(&self, branch: &str) -> Option<&Worktree> {
        let mut others = self.worktrees.iter().filter(|one| !one.is_current);
        others.find(|one| one.head.branch() == Some(branch))
    }

    pub fn current(&self) -> Option<&Branch> {
        self.branch(self.head.branch()?)
    }

    /// The commits every name points at: where the graph starts.
    pub fn tips(&self) -> Vec<ObjectId> {
        let mut tips: Vec<_> = self
            .head
            .id()
            .into_iter()
            .chain(self.branches.iter().map(|branch| branch.id))
            .chain(self.remotes.iter().map(|branch| branch.id))
            .chain(self.tags.iter().map(|tag| tag.id))
            .chain(self.stashes.iter().map(|stash| stash.id))
            .collect();
        tips.sort_unstable();
        tips.dedup();
        tips
    }
}
