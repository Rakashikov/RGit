use gix::ObjectId;

use crate::{Branch, Error, GitCommand, Head, Operation, Refs, Result, Tag};

/// A finished change that can be taken back.
///
/// It stores where the local names were before and after. That is enough to revert any operation,
/// also one that is added later: there is no undo code per operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    title: String,
    before: Local,
    after: Local,
    rewind: Rewind,
    /// Set when the operation was about files. Then no name has moved.
    index: Option<Trees>,
    files: Option<Files>,
}

/// How the current branch goes back to where it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rewind {
    /// The files go back, too. What is not committed stays, or Git refuses.
    Files,
    /// Files and index stay: a commit goes back into the index instead of being thrown away.
    Name,
    /// Only the files stay.
    Index,
}

/// Contents before and after, stored as Git trees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Trees {
    pub before: ObjectId,
    pub after: ObjectId,
}

impl Trees {
    fn reversed(self) -> Self {
        Self {
            before: self.after,
            after: self.before,
        }
    }
}

/// Files on disk that the operation has changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Files {
    pub paths: Vec<String>,
    /// Those of them that exist before or after.
    pub found: Vec<String>,
    pub trees: Trees,
}

/// An operation that waits for the user, and the names from before it began: the undo of the
/// whole thing goes back there, however many steps it takes to finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unfinished {
    pub title: String,
    pub(crate) before: Refs,
}

/// The part of [`Refs`] that belongs to the user. Remote branches move with the server.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Local {
    head: Head,
    branches: Vec<Branch>,
    tags: Vec<Tag>,
}

impl From<Refs> for Local {
    fn from(refs: Refs) -> Self {
        Self {
            head: refs.head,
            branches: refs.branches,
            tags: refs.tags,
        }
    }
}

impl Local {
    fn id(&self, name: &str) -> Option<ObjectId> {
        self.branches
            .iter()
            .find(|branch| branch.name == name)
            .map(|branch| branch.id)
    }

    fn tag(&self, name: &str) -> Option<&Tag> {
        self.tags.iter().find(|tag| tag.name == name)
    }

    /// Whether every branch points where it does in `other`. Upstreams do not matter: a fetch must
    /// not make the last commit irreversible.
    fn same_places(&self, other: &Self) -> bool {
        self.head == other.head
            && self.branches.len() == other.branches.len()
            && self
                .branches
                .iter()
                .all(|branch| other.id(&branch.name) == Some(branch.id))
    }
}

impl Step {
    pub(crate) fn between(
        title: String,
        rewind: Rewind,
        before: Refs,
        after: Refs,
    ) -> Option<Self> {
        let (before, after) = (Local::from(before), Local::from(after));
        // The very first commit has nothing to go back to.
        let is_same = before.same_places(&after) && before.tags == after.tags;
        if is_same || before.head.id().is_none() {
            return None;
        }
        Some(Self {
            title,
            before,
            after,
            rewind,
            index: None,
            files: None,
        })
    }

    pub(crate) fn of_files(
        operation: &Operation,
        index: Trees,
        files: Option<Files>,
    ) -> Option<Self> {
        let is_empty = |trees: &Trees| trees.before == trees.after;
        if is_empty(&index) && files.as_ref().is_none_or(|files| is_empty(&files.trees)) {
            return None;
        }
        let nowhere = Local {
            head: Head::Unborn {
                name: String::new(),
            },
            branches: Vec::new(),
            tags: Vec::new(),
        };
        Some(Self {
            title: operation.title(),
            before: nowhere.clone(),
            after: nowhere,
            rewind: Rewind::Files,
            index: Some(index),
            files,
        })
    }

    pub(crate) fn about_files(&self) -> Option<(&Trees, Option<&Files>)> {
        Some((self.index.as_ref()?, self.files.as_ref()))
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// The same step the other way: reverting it is a redo.
    fn reversed(self) -> Self {
        Self {
            before: self.after,
            after: self.before,
            index: self.index.map(Trees::reversed),
            files: self.files.map(|files| Files {
                trees: files.trees.reversed(),
                ..files
            }),
            ..self
        }
    }

    pub(crate) fn revert_commands(&self, now: &Refs) -> Result<Vec<GitCommand>> {
        let (before, after) = (&self.before, &self.after);
        let now = Local::from(now.clone());
        // Tags also come with every fetch. Only those that the step has changed matter.
        let mut changed = before.tags.iter().chain(&after.tags);
        let has_moved_tags = changed.any(|tag| {
            let (was, is) = (before.tag(&tag.name), after.tag(&tag.name));
            was != is && now.tag(&tag.name) != is
        });
        if !after.same_places(&now) || has_moved_tags {
            return Err(Error::Outdated);
        }
        let mut commands = Vec::new();
        let current = before.head.branch();

        // 1. Bring back names that are gone or were moved, except the one `HEAD` ends up on.
        for branch in &before.branches {
            let was = after.id(&branch.name);
            let is_current = current == Some(&branch.name) && after.head.branch() == current;
            if was == Some(branch.id) || is_current {
                continue;
            }
            // The last argument makes Git check the old value, so nothing newer is overwritten.
            commands.push(
                GitCommand::new(["update-ref", "-m", "rgit: undo"])
                    .arg(format!("refs/heads/{}", branch.name))
                    .arg(branch.id.to_string())
                    .arg(was.map_or_else(
                        || "0".repeat(branch.id.as_slice().len() * 2),
                        |id| id.to_string(),
                    )),
            );
            if let (None, Some(upstream)) = (was, &branch.upstream)
                && upstream.id.is_some()
            {
                commands.push(
                    GitCommand::new(["branch", "--quiet"])
                        .arg(format!("--set-upstream-to={}", upstream.name))
                        .arg("--")
                        .arg(&branch.name),
                );
            }
        }

        for tag in before.tags.iter().filter(|tag| !after.tags.contains(tag)) {
            commands.push(
                GitCommand::new(["update-ref"])
                    .arg(format!("refs/tags/{}", tag.name))
                    .arg(tag.object.to_string()),
            );
        }

        // 2. Move `HEAD` back. Git refuses if that would overwrite uncommitted work.
        match &before.head {
            Head::Branch { name, id } if after.head.branch() == Some(name) => {
                if after.head.id() != Some(*id) {
                    let mode = match self.rewind {
                        Rewind::Files => "--keep",
                        Rewind::Name => "--soft",
                        Rewind::Index => "--mixed",
                    };
                    commands.push(GitCommand::new(["reset", "--quiet", mode]).arg(id.to_string()));
                }
            }
            Head::Branch { name, .. } | Head::Unborn { name } => {
                commands.push(GitCommand::new(["switch", "--quiet", "--no-guess"]).arg(name));
            }
            Head::Detached { id } => {
                if after.head != before.head {
                    commands.push(
                        GitCommand::new(["switch", "--quiet", "--detach"]).arg(id.to_string()),
                    );
                }
            }
        }

        // 3. Remove names that did not exist. `HEAD` has left them by now.
        for branch in &after.branches {
            if before.id(&branch.name).is_none() {
                // Its settings go with it, or the next branch of this name would inherit them.
                commands.push(GitCommand::new(["branch", "-D", "--quiet", "--"]).arg(&branch.name));
            }
        }
        for tag in &after.tags {
            if !before.tags.iter().any(|other| other.name == tag.name) {
                commands.push(
                    GitCommand::new(["update-ref", "-d"])
                        .arg(format!("refs/tags/{}", tag.name))
                        .arg(tag.object.to_string()),
                );
            }
        }
        Ok(commands)
    }
}

/// What can be undone and redone, newest last.
#[derive(Clone, Debug, Default)]
pub struct Journal {
    undo: Vec<Step>,
    redo: Vec<Step>,
}

impl Journal {
    /// A new change makes the undone ones unreachable, as in any editor.
    pub fn record(&mut self, step: Step) {
        self.redo.clear();
        self.undo.push(step);
    }

    pub fn next_undo(&self) -> Option<&Step> {
        self.undo.last()
    }

    pub fn next_redo(&self) -> Option<&Step> {
        self.redo.last()
    }

    /// Call after the step from [`Journal::next_undo`] was reverted.
    pub fn undone(&mut self) {
        self.redo.extend(self.undo.pop().map(Step::reversed));
    }

    /// Call after the step from [`Journal::next_redo`] was reverted.
    pub fn redone(&mut self) {
        self.undo.extend(self.redo.pop().map(Step::reversed));
    }
}
