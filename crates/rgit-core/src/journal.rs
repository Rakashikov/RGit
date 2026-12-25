use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
};

use gix::ObjectId;
use serde::{Deserialize, Serialize};

use crate::{Branch, Error, GitCommand, Head, Operation, Refs, RemoteBranch, Result, Stash, Tag};

/// So many steps are kept, and for so long: after two weeks Git may clean up what they need.
const MOST: usize = 100;
const KEPT: i64 = 13 * 24 * 60 * 60;

/// Something before and after a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pair<T> {
    pub before: T,
    pub after: T,
}

impl<T> Pair<T> {
    fn reversed(self) -> Self {
        Self {
            before: self.after,
            after: self.before,
        }
    }
}

impl<T: PartialEq> Pair<T> {
    /// `None` when nothing has changed.
    fn changed(before: T, after: T) -> Option<Self> {
        (before != after).then_some(Self { before, after })
    }

    /// This change and then `next`, as one.
    fn and(this: Option<Self>, next: Option<Self>) -> Option<Self> {
        match (this, next) {
            (Some(this), Some(next)) => Self::changed(this.before, next.after),
            (one, None) | (None, one) => one,
        }
    }
}

/// A finished change that can be taken back.
///
/// It stores what was different before and after. That is enough to revert any operation, also one
/// that is added later: there is no undo code per operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    title: String,
    /// In seconds since the Unix epoch.
    time: i64,
    pub(crate) names: Pair<Names>,
    branches: Vec<Moved<Branch>>,
    tags: Vec<Moved<Tag>>,
    /// Only for changes of the remotes themselves. Otherwise these names belong to the server.
    remotes: Vec<Moved<RemoteBranch>>,
    /// Goes with `remotes`. Steps of older versions do not have it.
    #[serde(default)]
    pointers: Vec<Moved<Pointer>>,
    pub(crate) stashes: Option<Pair<Vec<Stash>>>,
    /// Folders that came or went.
    #[serde(default)]
    pub(crate) worktrees: Vec<Moved<Place>>,
    /// The settings file of the repository: remotes, and which branch follows which.
    pub(crate) config: Option<Pair<Vec<u8>>>,
    rewind: Rewind,
    /// Set when names alone do not lead back: something uncommitted has changed.
    pub(crate) state: Option<Pair<State>>,
    /// Set when the operation was about files. Then no name has moved.
    #[serde(with = "crate::hex")]
    index: Option<Trees>,
    files: Option<Files>,
    pub(crate) server: Vec<ServerMove>,
    /// Whether Git waited for the user, as with conflicts.
    pub(crate) paused: Pair<bool>,
    /// It brings what was paused to its end. Both together are one step then.
    finishes: bool,
}

/// How the current branch goes back to where it was, when nothing uncommitted has changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Rewind {
    /// The files go back, too. What is not committed stays, or Git refuses.
    Files,
    /// Files and index stay: a commit goes back into the index instead of being thrown away.
    Name,
}

/// Contents before and after, stored as Git trees.
pub(crate) type Trees = Pair<ObjectId>;

/// Files on disk that the operation has changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Files {
    pub paths: Vec<String>,
    /// Those of them that exist before or after.
    pub found: Vec<String>,
    #[serde(with = "crate::hex")]
    pub trees: Trees,
}

/// Everything that is not committed, kept as Git objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct State {
    /// The index file as it was, with its conflicts. `None` when there was none.
    #[serde(with = "crate::hex")]
    pub index: Option<ObjectId>,
    /// What the index says, without the dates of the files.
    pub entries: u64,
    /// All files on disk that are not ignored.
    #[serde(with = "crate::hex")]
    pub tree: ObjectId,
    /// What Git has noted about a merge or rebase in progress.
    #[serde(with = "crate::hex")]
    pub notes: ObjectId,
}

/// A name on a server that a push has moved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ServerMove {
    pub remote: String,
    /// Complete, like `refs/heads/main`.
    pub name: String,
    /// `None` where it did not exist.
    #[serde(with = "crate::hex")]
    pub at: Pair<Option<ObjectId>>,
}

/// A name that leads to another name, like `refs/remotes/origin/HEAD`. Both are complete.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pointer {
    pub name: String,
    pub target: String,
}

/// A worktree, with what is needed to make it again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Place {
    pub path: String,
    pub head: Head,
    /// What was not committed in it when it was removed.
    pub state: Option<State>,
}

impl Place {
    fn all(refs: &Refs, state: Option<State>) -> Vec<Self> {
        // The main one is only on the list while there are others.
        let others = refs.worktrees.iter().filter(|one| !one.is_main);
        let all = others.map(|one| Self {
            path: one.path.to_string_lossy().into_owned(),
            head: one.head.clone(),
            state,
        });
        all.collect()
    }
}

/// The place of all local branches: where `HEAD` is, and a number that stands for the rest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Names {
    pub head: Head,
    mark: u64,
}

impl Names {
    /// Upstreams do not count: a fetch must not make the last commit irreversible.
    pub fn of(refs: &Refs) -> Self {
        let mut hasher = DefaultHasher::new();
        // Those that are checked out elsewhere move there, which is no reason to forget what can be
        // undone here.
        let mut branches: Vec<_> = refs
            .branches
            .iter()
            .filter(|branch| refs.elsewhere(&branch.name).is_none())
            .map(|branch| (&branch.name, branch.id))
            .collect();
        branches.sort();
        for (name, id) in branches {
            (name, id.as_slice()).hash(&mut hasher);
        }
        Self {
            head: refs.head.clone(),
            mark: hasher.finish(),
        }
    }
}

/// A name that is new, gone, or somewhere else.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Moved<T> {
    pub before: Option<T>,
    pub after: Option<T>,
}

pub(crate) trait Named: Clone {
    type Place: PartialEq;

    fn name(&self) -> &str;
    fn place(&self) -> Self::Place;
}

impl Named for Branch {
    type Place = ObjectId;

    fn name(&self) -> &str {
        &self.name
    }

    fn place(&self) -> ObjectId {
        self.id
    }
}

impl Named for RemoteBranch {
    type Place = ObjectId;

    fn name(&self) -> &str {
        &self.name
    }

    fn place(&self) -> ObjectId {
        self.id
    }
}

impl Named for Tag {
    type Place = ObjectId;

    fn name(&self) -> &str {
        &self.name
    }

    fn place(&self) -> ObjectId {
        self.object
    }
}

impl Named for Place {
    type Place = String;

    fn name(&self) -> &str {
        &self.path
    }

    fn place(&self) -> String {
        self.path.clone()
    }
}

impl Named for Pointer {
    type Place = String;

    fn name(&self) -> &str {
        &self.name
    }

    fn place(&self) -> String {
        self.target.clone()
    }
}

impl<T: Named> Moved<T> {
    fn between(before: &[T], after: &[T]) -> Vec<Self> {
        let find = |all: &[T], name: &str| all.iter().find(|one| one.name() == name).cloned();
        let old = before.iter().map(|one| Self {
            before: Some(one.clone()),
            after: find(after, one.name()),
        });
        let is_new = |one: &&T| find(before, one.name()).is_none();
        let new = after.iter().filter(is_new).map(|one| Self {
            before: None,
            after: Some(one.clone()),
        });
        old.chain(new).filter(Self::has_moved).collect()
    }

    fn has_moved(&self) -> bool {
        self.before.as_ref().map(T::place) != self.after.as_ref().map(T::place)
    }

    fn name(&self) -> &str {
        let one = self.before.as_ref().or(self.after.as_ref());
        one.map_or("", T::name)
    }

    fn and(this: Vec<Self>, next: Vec<Self>) -> Vec<Self> {
        let mut all = this;
        for moved in next {
            match all.iter_mut().find(|known| known.name() == moved.name()) {
                Some(known) => known.after = moved.after,
                None => all.push(moved),
            }
        }
        all.retain(Self::has_moved);
        all
    }

    fn reversed(all: Vec<Self>) -> Vec<Self> {
        let turn = |moved: Self| Self {
            before: moved.after,
            after: moved.before,
        };
        all.into_iter().map(turn).collect()
    }
}

impl<T: Named<Place = ObjectId>> Moved<T> {
    /// Moves the names back. Git checks the old values, so nothing newer is overwritten.
    fn commands(all: &[Self], folder: &str) -> Vec<GitCommand> {
        let commands = all.iter().map(|moved| {
            let name = format!("refs/{folder}/{}", moved.name());
            let was = moved.after.as_ref().map(T::place);
            match &moved.before {
                Some(before) => set(&name, before.place(), was),
                None => delete(&name, was),
            }
        });
        commands.collect()
    }
}

impl Moved<Pointer> {
    fn turns(all: &[Self]) -> impl Iterator<Item = GitCommand> {
        all.iter().map(|moved| match &moved.before {
            Some(Pointer { name, target }) => GitCommand::new(["symbolic-ref", "-m", "rgit: undo"])
                .arg(name)
                .arg(target),
            None => GitCommand::new(["symbolic-ref", "--delete", "--quiet"]).arg(moved.name()),
        })
    }
}

fn set(name: &str, id: ObjectId, was: Option<ObjectId>) -> GitCommand {
    let nothing = || "0".repeat(id.as_slice().len() * 2);
    GitCommand::new(["update-ref", "-m", "rgit: undo"])
        .arg(name)
        .arg(id.to_string())
        .arg(was.map_or_else(nothing, |id| id.to_string()))
}

fn delete(name: &str, was: Option<ObjectId>) -> GitCommand {
    let command = GitCommand::new(["update-ref", "-d"]).arg(name);
    command.args(was.map(|id| id.to_string()))
}

/// The whole repository at one moment, as far as an operation can change it.
#[derive(Clone, Debug)]
pub(crate) struct Moment {
    pub refs: Refs,
    pub pointers: Vec<Pointer>,
    pub config: Vec<u8>,
    pub is_paused: bool,
    /// Only read when it may be needed: it costs more than the rest.
    pub state: Option<State>,
}

/// What has to be known about an operation to take it back.
#[derive(Clone, Debug)]
pub(crate) struct Kind {
    pub rewind: Rewind,
    /// New tags are the work of the user, and did not come from a server.
    pub has_tags: bool,
    pub has_remotes: bool,
    pub finishes: bool,
    pub server: Vec<ServerMove>,
    pub has_worktrees: bool,
    /// What was not committed in a worktree that goes.
    pub kept: Option<State>,
}

impl Default for Kind {
    fn default() -> Self {
        Self {
            rewind: Rewind::Files,
            has_tags: true,
            has_remotes: false,
            finishes: false,
            server: Vec::new(),
            has_worktrees: false,
            kept: None,
        }
    }
}

pub(crate) fn now() -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0, |now| i64::try_from(now.as_secs()).unwrap_or(i64::MAX))
}

impl Step {
    /// `None` when nothing has changed.
    pub(crate) fn between(
        title: String,
        kind: Kind,
        before: Moment,
        after: Moment,
    ) -> Option<Self> {
        let state = before.state.zip(after.state);
        let is_paused = after.is_paused;
        let step = Self {
            title,
            time: now(),
            names: Pair {
                before: Names::of(&before.refs),
                after: Names::of(&after.refs),
            },
            branches: Moved::between(&before.refs.branches, &after.refs.branches),
            tags: if kind.has_tags {
                Moved::between(&before.refs.tags, &after.refs.tags)
            } else {
                Vec::new()
            },
            remotes: if kind.has_remotes {
                Moved::between(&before.refs.remotes, &after.refs.remotes)
            } else {
                Vec::new()
            },
            pointers: if kind.has_remotes {
                Moved::between(&before.pointers, &after.pointers)
            } else {
                Vec::new()
            },
            worktrees: if kind.has_worktrees {
                let after = Place::all(&after.refs, None);
                Moved::between(&Place::all(&before.refs, kind.kept), &after)
            } else {
                Vec::new()
            },
            stashes: Pair::changed(before.refs.stashes, after.refs.stashes),
            config: Pair::changed(before.config, after.config),
            rewind: kind.rewind,
            state: state.map(|(before, after)| Pair { before, after }),
            index: None,
            files: None,
            server: kind.server,
            paused: Pair {
                before: before.is_paused,
                after: is_paused,
            },
            finishes: kind.finishes && before.is_paused && !is_paused,
        };
        (!step.is_empty()).then_some(step)
    }

    fn is_empty(&self) -> bool {
        let is_same_state = self.state.is_none_or(|state| {
            let known = |state: State| (state.entries, state.tree, state.notes);
            known(state.before) == known(state.after)
        });
        self.index.is_none()
            && self.names.before == self.names.after
            && self.tags.is_empty()
            && self.remotes.is_empty()
            && self.pointers.is_empty()
            && self.worktrees.is_empty()
            && self.stashes.is_none()
            && self.config.is_none()
            && self.server.is_empty()
            && is_same_state
    }

    pub(crate) fn of_files(
        operation: &Operation,
        index: Trees,
        files: Option<Files>,
        is_paused: bool,
    ) -> Option<Self> {
        let is_same = |trees: &Trees| trees.before == trees.after;
        if is_same(&index) && files.as_ref().is_none_or(|files| is_same(&files.trees)) {
            return None;
        }
        let nowhere = Names {
            head: Head::Unborn {
                name: String::new(),
            },
            mark: 0,
        };
        Some(Self {
            title: operation.title(),
            time: now(),
            names: Pair {
                before: nowhere.clone(),
                after: nowhere,
            },
            branches: Vec::new(),
            tags: Vec::new(),
            remotes: Vec::new(),
            pointers: Vec::new(),
            worktrees: Vec::new(),
            stashes: None,
            config: None,
            rewind: Rewind::Files,
            state: None,
            index: Some(index),
            files,
            server: Vec::new(),
            paused: Pair {
                before: is_paused,
                after: is_paused,
            },
            finishes: false,
        })
    }

    pub(crate) fn about_files(&self) -> Option<(&Trees, Option<&Files>)> {
        Some((self.index.as_ref()?, self.files.as_ref()))
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// When it was made, in seconds since the Unix epoch.
    pub fn time(&self) -> i64 {
        self.time
    }

    /// What going back changes on servers, one sentence for each name. Others may notice that, so
    /// ask first.
    pub fn on_server(&self) -> Vec<String> {
        let moves = self.server.iter().map(|moved| {
            let name = moved.name.splitn(3, '/').nth(2).unwrap_or(&moved.name);
            let what = if moved.name.starts_with("refs/tags/") {
                format!("The tag {name}")
            } else {
                format!("{}/{name}", moved.remote)
            };
            match (moved.at.before, moved.at.after) {
                (Some(id), Some(_)) => {
                    format!("{what} moves to {}.", id.to_hex_with_len(7))
                }
                (Some(_), None) => format!("{what} is created again."),
                (None, _) => format!("{what} is deleted on {}.", moved.remote),
            }
        });
        moves.collect()
    }

    /// The worktrees whose folders go when this step is taken back.
    pub fn leaves(&self) -> Vec<PathBuf> {
        let gone = self.worktrees.iter().filter(|one| one.before.is_none());
        gone.filter_map(|one| Some(PathBuf::from(&one.after.as_ref()?.path)))
            .collect()
    }

    /// Everything that has to exist for the way back.
    pub(crate) fn needed(&self) -> Vec<ObjectId> {
        let state = self.state.map(|state| state.before);
        let places = self
            .worktrees
            .iter()
            .filter_map(|moved| moved.before.as_ref());
        let state = state
            .into_iter()
            .chain(places.filter_map(|place| place.state))
            .flat_map(|state| [state.index, Some(state.tree), Some(state.notes)]);
        let branches = self.branches.iter().filter_map(|moved| {
            let before = moved.before.as_ref()?;
            Some(before.id)
        });
        let tags = self.tags.iter().filter_map(|moved| {
            let before = moved.before.as_ref()?;
            Some(before.object)
        });
        let stashes = self.stashes.iter().flat_map(|stashes| &stashes.before);
        let stashes = stashes.map(|stash| stash.id);
        let server = self.server.iter().filter_map(|moved| moved.at.before);
        let head = self.names.before.head.id();
        state
            .flatten()
            .chain(head)
            .chain(branches)
            .chain(tags)
            .chain(stashes)
            .chain(server)
            .collect()
    }

    /// The same step the other way: reverting it is a redo.
    fn reversed(self) -> Self {
        Self {
            names: self.names.reversed(),
            branches: Moved::reversed(self.branches),
            tags: Moved::reversed(self.tags),
            remotes: Moved::reversed(self.remotes),
            pointers: Moved::reversed(self.pointers),
            worktrees: Moved::reversed(self.worktrees),
            stashes: self.stashes.map(Pair::reversed),
            config: self.config.map(Pair::reversed),
            state: self.state.map(Pair::reversed),
            index: self.index.map(Pair::reversed),
            files: self.files.map(|files| Files {
                trees: files.trees.reversed(),
                ..files
            }),
            server: self
                .server
                .into_iter()
                .map(|moved| ServerMove {
                    at: moved.at.reversed(),
                    ..moved
                })
                .collect(),
            paused: self.paused.reversed(),
            ..self
        }
    }

    /// This step and then `next`, under the name of this one.
    fn and(self, next: Self) -> Self {
        let state = self.state.zip(next.state).map(|(this, next)| Pair {
            before: this.before,
            after: next.after,
        });
        Self {
            title: self.title,
            time: next.time,
            names: Pair {
                before: self.names.before,
                after: next.names.after,
            },
            branches: Moved::and(self.branches, next.branches),
            tags: Moved::and(self.tags, next.tags),
            remotes: Moved::and(self.remotes, next.remotes),
            pointers: Moved::and(self.pointers, next.pointers),
            worktrees: Moved::and(self.worktrees, next.worktrees),
            stashes: Pair::and(self.stashes, next.stashes),
            config: Pair::and(self.config, next.config),
            rewind: Rewind::Files,
            state,
            index: None,
            files: None,
            server: self.server.into_iter().chain(next.server).collect(),
            paused: Pair {
                before: self.paused.before,
                after: next.paused.after,
            },
            finishes: false,
        }
    }

    /// Whether the names this step is about are still where it has left them.
    pub(crate) fn is_current(&self, now: &Refs) -> bool {
        if self.index.is_some() {
            return true;
        }
        // Tags also come with every fetch. Only those that the step has changed matter.
        let has_tags = self.tags.iter().all(|moved| {
            let mut tags = now.tags.iter();
            let tag = tags.find(|tag| tag.name == moved.name());
            tag.map(|tag| tag.object) == moved.after.as_ref().map(|tag| tag.object)
        });
        let ids = |stashes: &[Stash]| stashes.iter().map(|stash| stash.id).collect::<Vec<_>>();
        let has_stashes = self
            .stashes
            .as_ref()
            .is_none_or(|stashes| ids(&stashes.after) == ids(&now.stashes));
        // Also those that are checked out elsewhere, which the names do not tell about.
        let has_branches = self.branches.iter().all(|moved| {
            let now = now.branch(moved.name()).map(|branch| branch.id);
            now == moved.after.as_ref().map(|branch| branch.id)
        });
        self.names.after == Names::of(now) && has_branches && has_tags && has_stashes
    }

    /// Puts the remote branches back that went with their remote, or came with it.
    pub(crate) fn remote_commands(&self) -> Vec<GitCommand> {
        let mut commands = Moved::commands(&self.remotes, "remotes");
        commands.extend(Moved::turns(&self.pointers));
        commands
    }

    /// Moves names only. The files and the index are restored separately.
    pub(crate) fn name_commands(&self) -> Vec<GitCommand> {
        let Pair { before, after } = &self.names;
        let mut commands = Vec::new();
        // First of all: the branch it is on now may have to go.
        if before.head != after.head {
            match &before.head {
                Head::Branch { name, .. } | Head::Unborn { name } => {
                    if after.head.branch() != Some(name) {
                        commands.push(
                            GitCommand::new(["symbolic-ref", "-m", "rgit: undo", "HEAD"])
                                .arg(format!("refs/heads/{name}")),
                        );
                    }
                }
                Head::Detached { id } => commands.push(
                    GitCommand::new(["update-ref", "-m", "rgit: undo", "--no-deref", "HEAD"])
                        .arg(id.to_string()),
                ),
            }
        }
        commands.extend(Moved::commands(&self.branches, "heads"));
        commands.extend(Moved::commands(&self.tags, "tags"));
        commands
    }

    /// Moves names and the files with them, by commands that refuse to overwrite anything that is
    /// not committed.
    pub(crate) fn careful_commands(&self) -> Result<Vec<GitCommand>> {
        let Pair { before, after } = &self.names;
        let mut commands = Vec::new();
        let current = before.head.branch();

        // 1. Bring back names that are gone or were moved, except the one `HEAD` ends up on.
        for moved in &self.branches {
            let Some(branch) = &moved.before else {
                continue;
            };
            if current == Some(&branch.name) && after.head.branch() == current {
                continue;
            }
            let was = moved.after.as_ref().map(|branch| branch.id);
            commands.push(set(&format!("refs/heads/{}", branch.name), branch.id, was));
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
        commands.extend(Moved::commands(&self.tags, "tags"));

        // 2. Move `HEAD` back. Git refuses if that would overwrite uncommitted work.
        match &before.head {
            Head::Branch { name, id } if after.head.branch() == Some(name) => {
                if after.head.id() != Some(*id) {
                    let mode = match self.rewind {
                        Rewind::Files => "--keep",
                        Rewind::Name => "--soft",
                    };
                    commands.push(GitCommand::new(["reset", "--quiet", mode]).arg(id.to_string()));
                }
            }
            // Before the very first commit. What was in it stays staged.
            Head::Unborn { name } if after.head.branch() == Some(name) => {
                if after.head.id().is_some() {
                    commands.push(delete(&format!("refs/heads/{name}"), after.head.id()));
                }
            }
            Head::Branch { name, .. } => {
                commands.push(GitCommand::new(["switch", "--quiet", "--no-guess"]).arg(name));
            }
            Head::Unborn { .. } => return Err(Error::Outdated),
            Head::Detached { id } => {
                if after.head != before.head {
                    commands.push(
                        GitCommand::new(["switch", "--quiet", "--detach"]).arg(id.to_string()),
                    );
                }
            }
        }

        // 3. Remove names that did not exist. `HEAD` has left them by now.
        for moved in self.branches.iter().filter(|moved| moved.before.is_none()) {
            if current != Some(moved.name()) {
                // Its settings go with it, or the next branch of this name would inherit them.
                commands.push(GitCommand::new(["branch", "-D", "--quiet", "--"]).arg(moved.name()));
            }
        }
        Ok(commands)
    }

    /// Moves names on servers back, unless somebody else has moved them since.
    pub(crate) fn server_commands(&self) -> Vec<GitCommand> {
        let commands = self.server.iter().map(|moved| {
            let id = |id: Option<ObjectId>| id.map(|id| id.to_string()).unwrap_or_default();
            let ServerMove { remote, name, at } = moved;
            GitCommand::new(["push", "--quiet"])
                .arg(format!("--force-with-lease={name}:{}", id(at.after)))
                .arg("--")
                .arg(remote)
                .arg(format!("{}:{name}", id(at.before)))
        });
        commands.collect()
    }
}

/// What can be undone and redone, newest last.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Journal {
    undo: VecDeque<Step>,
    redo: Vec<Step>,
}

impl Journal {
    /// A new change makes the undone ones unreachable, as in any editor.
    ///
    /// The end of a merge or rebase with conflicts becomes one step with all that led to it.
    pub fn record(&mut self, step: Step) {
        self.redo.clear();
        let step = match self.beginning().filter(|_| step.finishes) {
            Some(first) if self.leads_to(first, &step) => {
                let steps = self.undo.drain(first..).filter(|step| step.index.is_none());
                steps.chain([step]).reduce(Step::and)
            }
            _ => Some(step),
        };
        self.undo.extend(step.filter(|step| !step.is_empty()));
        while self.undo.len() > MOST {
            self.undo.pop_front();
        }
    }

    /// The step that has begun what Git waits with now.
    fn beginning(&self) -> Option<usize> {
        let paused = self.undo.iter().rev().take_while(|step| step.paused.after);
        let first = self.undo.len() - paused.count();
        let step = self.undo.get(first)?;
        (!step.paused.before).then_some(first)
    }

    fn leads_to(&self, first: usize, step: &Step) -> bool {
        let mut names = self.undo.iter().skip(first).rev();
        let last = names.find(|step| step.index.is_none());
        last.is_some_and(|last| last.names.after == step.names.before)
    }

    /// What Git waits with, by the name of the step that has begun it.
    pub fn unfinished(&self) -> Option<&str> {
        Some(self.undo.get(self.beginning()?)?.title())
    }

    pub fn next_undo(&self) -> Option<&Step> {
        self.undo.back()
    }

    pub fn next_redo(&self) -> Option<&Step> {
        self.redo.last()
    }

    /// What can be undone, newest first.
    pub fn undoable(&self) -> impl Iterator<Item = &Step> {
        self.undo.iter().rev()
    }

    /// What can be done again, the next one first.
    pub fn redoable(&self) -> impl Iterator<Item = &Step> {
        self.redo.iter().rev()
    }

    /// Call after the step from [`Journal::next_undo`] was reverted.
    pub fn undone(&mut self) {
        self.redo.extend(self.undo.pop_back().map(Step::reversed));
    }

    /// Call after the step from [`Journal::next_redo`] was reverted.
    pub fn redone(&mut self) {
        self.undo.extend(self.redo.pop().map(Step::reversed));
    }

    /// Leaves the next step as it is, for good. The ones before it can be undone then.
    pub fn forget_next(&mut self) {
        let step = self.undo.pop_back();
        // What was only on a server is no step on the way to the others.
        if step.is_some_and(|step| step.server.is_empty()) {
            self.redo.clear();
        }
    }

    /// Without steps that are too old, and empty when the repository has moved on.
    pub(crate) fn checked(mut self, now_is: &Refs) -> Self {
        let oldest = now() - KEPT;
        self.undo.retain(|step| step.time >= oldest);
        self.redo.retain(|step| step.time >= oldest);
        let names = self.undo.iter().rev().find(|step| step.index.is_none());
        if names.is_some_and(|step| !step.is_current(now_is)) {
            return Self::default();
        }
        if self
            .next_redo()
            .is_some_and(|step| !step.is_current(now_is))
        {
            self.redo.clear();
        }
        self
    }
}
