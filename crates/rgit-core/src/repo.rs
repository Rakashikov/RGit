use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use gix::{ObjectId, bstr::ByteSlice as _, remote::Direction};

use crate::{
    Branch, Comparison, Error, GitCommand, Head, Operation, Progress, Refs, RemoteBranch, Result,
    Status, Step, Tag, Upstream,
    diff::count_untracked,
    error::read,
    journal::{Kind, Moment, Pair, Rewind, ServerMove},
    operation::apply_stash,
};

/// New files whose lines are counted. More of them are usually a folder that should be ignored.
const MAX_COUNTED: usize = 200;

/// A repository on disk. Cheap to clone and to send to another thread.
///
/// It holds no copy of the repository's state: every call reads what is there now.
#[derive(Clone)]
pub struct Repo {
    inner: gix::ThreadSafeRepository,
}

/// How far a branch and its upstream are apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Divergence {
    pub ahead: usize,
    pub behind: usize,
}

/// What a finished [`Operation`] left behind.
#[derive(Debug)]
pub enum Outcome {
    /// `None` when nothing has changed: there is nothing to take back.
    Done(Option<Box<Step>>),
    /// Git stopped half-way and waits for the user, usually to resolve conflicts.
    Paused {
        said: String,
        step: Option<Box<Step>>,
    },
    /// A later part of it has failed. What the first ones have done is there, and `step` takes
    /// it back.
    Failed { error: Error, step: Box<Step> },
}

impl Repo {
    /// Opens the repository that contains `path`.
    pub fn discover(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let inner =
            gix::ThreadSafeRepository::discover(path).map_err(|source| Error::NotARepository {
                path: path.to_owned(),
                source: source.into(),
            })?;
        Ok(Self { inner })
    }

    pub(crate) fn gix(&self) -> gix::Repository {
        self.inner.to_thread_local()
    }

    /// The working tree, or the Git directory of a bare repository.
    pub fn root(&self) -> PathBuf {
        let repo = self.gix();
        repo.workdir().unwrap_or_else(|| repo.git_dir()).to_owned()
    }

    /// `None` before the first commit.
    pub(crate) fn head_id(&self) -> Option<ObjectId> {
        self.gix().head_id().ok().map(gix::Id::detach)
    }

    pub fn refs(&self) -> Result<Refs> {
        let repo = self.gix();
        let head = repo.head().map_err(read)?;
        let name = head
            .referent_name()
            .map(|name| name.shorten().to_str_lossy().into_owned());
        let id = if head.is_unborn() {
            None
        } else {
            Some(repo.head_id().map_err(read)?.detach())
        };
        let head = match (name, id) {
            (Some(name), Some(id)) => Head::Branch { name, id },
            (None, Some(id)) => Head::Detached { id },
            (name, None) => Head::Unborn {
                name: name.unwrap_or_default(),
            },
        };

        let mut refs = Refs {
            head,
            branches: Vec::new(),
            remotes: Vec::new(),
            tags: Vec::new(),
            stashes: self.stashes()?,
        };
        let platform = repo.references().map_err(read)?;
        for reference in platform.local_branches().map_err(read)? {
            let mut reference = reference.map_err(read)?;
            let upstream = reference
                .remote_tracking_ref_name(Direction::Fetch)
                .and_then(|name| name.ok())
                .map(|name| Upstream {
                    name: name.shorten().to_str_lossy().into_owned(),
                    id: repo
                        .try_find_reference(name.as_ref())
                        .ok()
                        .flatten()
                        .and_then(|mut reference| reference.peel_to_id().ok())
                        .map(|id| id.detach()),
                });
            refs.branches.push(Branch {
                name: reference.name().shorten().to_str_lossy().into_owned(),
                id: reference.peel_to_id().map_err(read)?.detach(),
                upstream,
            });
        }
        for reference in platform.remote_branches().map_err(read)? {
            let mut reference = reference.map_err(read)?;
            // `origin/HEAD` only repeats another branch.
            if reference.target().try_name().is_some() {
                continue;
            }
            refs.remotes.push(RemoteBranch {
                name: reference.name().shorten().to_str_lossy().into_owned(),
                id: reference.peel_to_id().map_err(read)?.detach(),
            });
        }
        for reference in platform.tags().map_err(read)? {
            let mut reference = reference.map_err(read)?;
            let Some(object) = reference.target().try_id().map(ToOwned::to_owned) else {
                continue;
            };
            // Tags may also mark files and trees. Those have no place in the graph.
            if let Ok(commit) = reference.peel_to_commit() {
                refs.tags.push(Tag {
                    name: reference.name().shorten().to_str_lossy().into_owned(),
                    id: commit.id,
                    object,
                });
            }
        }
        Ok(refs)
    }

    /// Changed files. Uses `git` and not `gix`: it honours fsmonitor and the untracked cache.
    pub fn status(&self) -> Result<Status> {
        if self.gix().workdir().is_none() {
            return Ok(Status::default());
        }
        // Without optional locks a background refresh never blocks the user's own git commands.
        let command = GitCommand::new([
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "-z",
            "--untracked-files=all",
        ]);
        let root = self.root();
        let has_commits = self.gix().head_id().is_ok();
        // Starting a program is the slow part on Windows: both start at once.
        let (status, changes) = std::thread::scope(|scope| {
            let changes = scope.spawn(|| {
                if has_commits {
                    self.changes(Comparison::Working)
                } else {
                    Ok(Vec::new())
                }
            });
            (command.run(&root), changes.join())
        });
        let mut status = Status::parse(&status?);
        if status.is_clean() {
            return Ok(status);
        }
        // Without the numbers the list is still right.
        let changes = changes.ok().and_then(Result::ok).unwrap_or_default();
        let mut counts: HashMap<_, _> = changes
            .into_iter()
            .map(|change| (change.path, change.counts))
            .collect();
        let mut budget = MAX_COUNTED;
        for file in &mut status.files {
            let name = file.name();
            file.counts = match counts.remove(&name) {
                Some(counts) => counts,
                None if budget > 0 => {
                    budget -= 1;
                    count_untracked(&root.join(name))
                }
                None => None,
            };
        }
        Ok(status)
    }

    /// `None` when the branch has no upstream to compare with.
    pub fn divergence(&self, branch: &Branch) -> Result<Option<Divergence>> {
        let Some(upstream) = branch.upstream.as_ref().and_then(|upstream| upstream.id) else {
            return Ok(None);
        };
        Ok(Some(Divergence {
            ahead: self.reachable([branch.id], [upstream])?.len(),
            behind: self.reachable([upstream], [branch.id])?.len(),
        }))
    }

    /// Commits that lead back from `tips` and not from `hidden`.
    pub(crate) fn reachable(
        &self,
        tips: impl IntoIterator<Item = ObjectId>,
        hidden: impl IntoIterator<Item = ObjectId>,
    ) -> Result<Vec<ObjectId>> {
        let hidden: Vec<_> = hidden.into_iter().collect();
        let tips: Vec<_> = tips.into_iter().filter(|id| !hidden.contains(id)).collect();
        if tips.is_empty() {
            return Ok(Vec::new());
        }
        self.gix()
            .rev_walk(tips)
            .with_hidden(hidden)
            .all()
            .map_err(read)?
            .map(|info| Ok(info.map_err(read)?.id))
            .collect()
    }

    /// Runs `operation`. Ask [`Repo::risks`] first, and never run two at the same time.
    pub fn perform(&self, operation: &Operation) -> Result<Outcome> {
        // It moves no name of the user, only those of the server.
        if *operation == Operation::Fetch {
            for command in operation.commands()? {
                command.run(&self.root())?;
            }
            return Ok(Outcome::Done(None));
        }
        let was_paused = self.progress().is_some();
        if operation.is_about_files() {
            // The usual case, and the quick one. With conflicts there is no such tree.
            if let Some(tree) = self.index_tree()? {
                let step = self.perform_on_files(operation, Some(tree))?;
                return Ok(Outcome::Done(step.map(Box::new)));
            }
            let before = self.moment(true)?;
            self.perform_on_files(operation, None)?;
            return Ok(Outcome::Done(self.step(
                operation.title(),
                Kind::default(),
                before,
                true,
            )?));
        }
        let commands = operation.commands()?;
        let before = self.moment(was_paused || operation.touches_files())?;
        match operation {
            Operation::Rearrange { plan, .. } => self.write_plan(plan)?,
            Operation::Settle {
                path,
                seen,
                choices,
            } => self.settle(path, *seen, choices)?,
            Operation::ApplyStash { index, id, .. } | Operation::DropStash { index, id }
                if before.refs.stashes.get(*index).map(|stash| stash.id) != Some(*id) =>
            {
                return Err(Error::Outdated);
            }
            _ => {}
        }
        let goes_on = matches!(operation, Operation::Continue(_) | Operation::Skip(_));
        let mut kind = Kind {
            rewind: match operation {
                Operation::Commit { .. } => Rewind::Name,
                _ => Rewind::Files,
            },
            has_tags: !matches!(
                operation,
                Operation::Pull { .. } | Operation::AddRemote { .. }
            ),
            has_remotes: matches!(
                operation,
                Operation::AddRemote { .. } | Operation::RemoveRemote { .. }
            ),
            finishes: goes_on || matches!(operation, Operation::Commit { .. }),
            server: Vec::new(),
        };
        let is_deep = was_paused || !operation.only_commits();
        // Staging comes first here. Without the commit it was not asked for.
        let staged = match operation {
            Operation::Commit { all: true, .. } => self.index_tree()?,
            _ => None,
        };
        for (ix, command) in commands.into_iter().enumerate() {
            let mut result = command.run(&self.root());
            // What was staged does not fit into this index any more. The files still may.
            if let (Err(Error::Command { .. }), Operation::ApplyStash { index, drop, .. }) =
                (&result, operation)
                && !self.has_conflicts()?
            {
                result = apply_stash(*index, *drop, &[]).run(&self.root());
            }
            match result {
                Ok(said) => {
                    if let Operation::Push { remote, .. }
                    | Operation::PushTag { remote, .. }
                    | Operation::DeleteRemoteBranch { remote, .. } = operation
                    {
                        kind.server
                            .extend(self.pushed(remote, &said, &before.refs.remotes));
                    }
                }
                Err(Error::Command { said, command }) => {
                    let is_waiting = self.progress().is_some()
                        && (!was_paused || goes_on && self.has_conflicts()?);
                    // A stash that does not fit leaves conflicts without a state of its own.
                    let is_stash = matches!(operation, Operation::ApplyStash { .. })
                        && self.has_conflicts()?;
                    if is_waiting || is_stash {
                        let step = self.step(operation.title(), kind, before, true)?;
                        return Ok(Outcome::Paused { said, step });
                    }
                    let error = Error::Command { said, command };
                    if let Some(staged) = staged {
                        self.read_tree(staged)?;
                    } else if ix > 0
                        && let Some(step) = self.step(operation.title(), kind, before, is_deep)?
                    {
                        return Ok(Outcome::Failed { error, step });
                    }
                    return Err(error);
                }
                Err(error) => return Err(error),
            }
        }
        let step = self.step(operation.title(), kind, before, is_deep)?;
        Ok(Outcome::Done(step))
    }

    /// The way back from now to `before`. Files are only compared when they may have changed.
    pub(crate) fn step(
        &self,
        title: String,
        kind: Kind,
        before: Moment,
        is_deep: bool,
    ) -> Result<Option<Box<Step>>> {
        let is_deep = before.state.is_some()
            && (is_deep || self.progress().is_some() || self.has_conflicts()?);
        let after = self.moment(is_deep)?;
        Ok(Step::between(title, kind, before, after).map(Box::new))
    }

    /// What a push has moved, from what `git push --porcelain` says about each name.
    fn pushed(&self, remote: &str, said: &[u8], known: &[RemoteBranch]) -> Vec<ServerMove> {
        let repo = self.gix();
        let find = |name: &str| {
            let id = repo.rev_parse_single(name).ok()?;
            Some(id.detach())
        };
        let said = String::from_utf8_lossy(said);
        let moves = said.lines().filter_map(|line| {
            let mut columns = line.split('\t');
            let (flag, names, summary) = (columns.next()?, columns.next()?, columns.next()?);
            let (from, name) = names.split_once(':')?;
            let (before, after) = match flag {
                "*" => (None, Some(find(from)?)),
                " " | "+" => {
                    let (old, _) = summary.split_once("..")?;
                    (Some(find(old)?), Some(find(from)?))
                }
                "-" => {
                    let branch = name.strip_prefix("refs/heads/")?;
                    let branch = format!("{remote}/{branch}");
                    let known = known.iter().find(|known| known.name == branch)?;
                    (Some(known.id), None)
                }
                _ => return None,
            };
            Some(ServerMove {
                remote: remote.to_owned(),
                name: name.to_owned(),
                at: Pair { before, after },
            })
        });
        moves.collect()
    }

    /// What Git has begun and not finished.
    pub fn progress(&self) -> Option<Progress> {
        use gix::state::InProgress;
        Some(match self.gix().state()? {
            InProgress::Merge => Progress::Merge,
            InProgress::Rebase | InProgress::RebaseInteractive | InProgress::ApplyMailboxRebase => {
                Progress::Rebase
            }
            InProgress::CherryPick | InProgress::CherryPickSequence => Progress::CherryPick,
            InProgress::Revert | InProgress::RevertSequence => Progress::Revert,
            InProgress::ApplyMailbox | InProgress::Bisect => return None,
        })
    }

    /// What Git suggests to call the merge it has begun.
    pub fn prepared_message(&self) -> Option<String> {
        let text = std::fs::read(self.gix().git_dir().join("MERGE_MSG")).ok()?;
        let text = String::from_utf8_lossy(&text);
        let lines = text.lines().filter(|line| !line.starts_with('#'));
        let message = lines.collect::<Vec<_>>().join("\n").trim().to_owned();
        Some(message).filter(|message| !message.is_empty())
    }

    /// The commits from `first` to `HEAD`, oldest first, if they form a line.
    pub fn line_from(&self, first: ObjectId) -> Result<Vec<(ObjectId, String)>> {
        let output = GitCommand::new([
            "log",
            "--reverse",
            "--topo-order",
            "--format=%H %P%x01%B%x02",
        ])
        .arg("HEAD")
        .arg(format!("^{first}"))
        .run(&self.root())?;
        let output = String::from_utf8_lossy(&output);
        let details = self.details(first)?;
        let mut line = vec![(
            first,
            [details.subject, details.body]
                .join("\n\n")
                .trim()
                .to_owned(),
        )];
        for record in output.split('\u{2}') {
            let Some((ids, message)) = record.trim_start().split_once('\u{1}') else {
                continue;
            };
            let mut ids = ids.split_whitespace().map(str::parse::<ObjectId>);
            let (Some(Ok(id)), Some(Ok(parent)), None) = (ids.next(), ids.next(), ids.next())
            else {
                return Err(Error::HasMerges);
            };
            if line.last().is_none_or(|(last, _)| *last != parent) {
                return Err(Error::HasMerges);
            }
            line.push((id, message.trim().to_owned()));
        }
        Ok(line)
    }

    /// Where two lines of history have parted. `None` when they never met.
    pub fn merge_base(&self, one: ObjectId, other: ObjectId) -> Result<Option<ObjectId>> {
        let repo = self.gix();
        let base = repo.merge_base(one, other).map_err(read)?;
        Ok(base.map(gix::Id::detach))
    }

    /// Names and addresses of the servers. One with several addresses is known by its first.
    pub fn remotes(&self) -> Result<Vec<(String, String)>> {
        let command = GitCommand::new(["config", "-z", "--get-regexp", r"^remote\..*\.url$"]);
        let output = match command.run(&self.root()) {
            Ok(output) => output,
            // Git reports "nothing found" as a failure without words.
            Err(Error::Command { said, .. }) if said.is_empty() => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let output = String::from_utf8_lossy(&output);
        let mut remotes: Vec<(String, String)> = Vec::new();
        for record in output.split('\0') {
            let Some((key, url)) = record.split_once('\n') else {
                continue;
            };
            let name = key.strip_prefix("remote.");
            let Some(name) = name.and_then(|name| name.strip_suffix(".url")) else {
                continue;
            };
            if remotes.iter().all(|(known, _)| known != name) {
                remotes.push((name.to_owned(), url.to_owned()));
            }
        }
        Ok(remotes)
    }

    /// Lets Git work in a folder of another user, for all programs of this user.
    /// `path` comes from [`crate::Error::NotTrusted`].
    pub fn trust(path: &str) -> Result<()> {
        // Not in the folder itself: Git would refuse once more.
        Self::trust_command(path).run(&std::env::temp_dir())?;
        Ok(())
    }

    pub fn trust_command(path: &str) -> GitCommand {
        GitCommand::new(["config", "--global", "--add", "safe.directory", path])
    }

    /// Creates an empty repository in `path`.
    pub fn init(path: &Path) -> Result<Self> {
        std::fs::create_dir_all(path).map_err(read)?;
        GitCommand::new(["init", "--quiet"]).run(path)?;
        Self::discover(path)
    }

    /// Copies a repository from a server into the new folder `into`.
    pub fn clone_from(url: &str, into: &Path) -> Result<Self> {
        let parent = into.parent().unwrap_or(into);
        std::fs::create_dir_all(parent).map_err(read)?;
        GitCommand::new(["clone", "--quiet", "--"])
            .arg(url)
            .arg(into.to_string_lossy())
            .run(parent)?;
        Self::discover(into)
    }
}
