use gix::ObjectId;

use crate::{Comparison, GitCommand, Repo, Result, error::read};

/// What has come to a branch since somebody has looked at it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Since {
    /// What was looked at.
    pub seen: ObjectId,
    /// The branch as it is now.
    pub head: ObjectId,
    /// What to compare `head` with. It is `seen`, or its files as they would be on the ground on
    /// which the branch stands now.
    pub from: ObjectId,
    /// How many commits have come. `None` when the branch was written anew.
    pub commits: Option<usize>,
    /// The branch stands on newer ground, and what has changed there could not be told apart.
    pub is_mixed: bool,
    /// Nothing in the files is new.
    pub is_empty: bool,
}

impl Since {
    pub fn comparison(&self) -> Comparison {
        Comparison::Between(self.from, self.head)
    }
}

impl Repo {
    /// What has changed from `seen` to `head`, two versions of a branch that goes into `into`.
    ///
    /// What came from `into` meanwhile is no work of the branch, whether it was merged or the
    /// branch was rebased. So the old version is put onto the new ground first.
    pub fn since(&self, seen: ObjectId, head: ObjectId, into: ObjectId) -> Result<Since> {
        let old = self.merge_base(into, seen)?;
        let new = self.merge_base(into, head)?;
        let moved = match (old, new) {
            (Some(old), Some(new)) if old != new => Some(self.moved(seen, old, new)),
            _ => None,
        };
        let from = match &moved {
            Some(Some(tree)) => *tree,
            _ => seen,
        };
        let commits = if self.merge_base(seen, head)? == Some(seen) {
            Some(self.reachable([head], [seen, into])?.len())
        } else {
            None
        };
        let repo = self.gix();
        let tree = |id: ObjectId| -> Result<ObjectId> {
            let object = repo.find_object(id).map_err(read)?;
            Ok(object.peel_to_tree().map_err(read)?.id)
        };
        Ok(Since {
            seen,
            head,
            from,
            commits,
            is_mixed: moved == Some(None),
            is_empty: tree(from)? == tree(head)?,
        })
    }

    /// The files of `tip`, which stood on `old`, as they would be on `new`. `None` when both have
    /// changed the same lines, or when Git is too old to tell.
    ///
    /// The tree stays among the objects of the repository, where no name leads to it, until Git
    /// tidies up.
    fn moved(&self, tip: ObjectId, old: ObjectId, new: ObjectId) -> Option<ObjectId> {
        let command = GitCommand::new(["merge-tree", "--write-tree", "-z", "--no-messages"])
            .arg(format!("--merge-base={old}"))
            .arg(new.to_string())
            .arg(tip.to_string());
        let (is_clean, said) = self.unasked(command).answer(&self.root()).ok()?;
        let tree = said.split(|byte| *byte == 0).next()?;
        let tree = std::str::from_utf8(tree).ok()?.trim().parse().ok()?;
        is_clean.then_some(tree)
    }
}
