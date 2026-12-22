use gix::ObjectId;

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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Head {
    Branch {
        name: String,
        id: ObjectId,
    },
    Detached {
        id: ObjectId,
    },
    /// A branch without commits: a repository that was just created.
    Unborn {
        name: String,
    },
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    /// Without `refs/heads/`.
    pub name: String,
    pub id: ObjectId,
    pub upstream: Option<Upstream>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    /// Like `origin/main`.
    pub name: String,
    /// `None` when the branch was deleted on the server.
    pub id: Option<ObjectId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteBranch {
    /// Like `origin/main`.
    pub name: String,
    pub id: ObjectId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    /// The tagged commit, also for annotated tags.
    pub id: ObjectId,
    /// The tag itself: the commit again, or an object with a message.
    pub object: ObjectId,
}

impl Refs {
    pub fn branch(&self, name: &str) -> Option<&Branch> {
        self.branches.iter().find(|branch| branch.name == name)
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
