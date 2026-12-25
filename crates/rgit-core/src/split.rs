//! Makes several commits out of one heap of changes. The files on disk are not touched: every
//! commit gets an index of its own, made of the last commit and the pieces up to there.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use gix::ObjectId;

use crate::{
    Change, Error, GitCommand, Hunk, LineKind, Repo, Result, Watch,
    diff::{Working, exact_diffs, fingerprint},
    error::read,
};

/// So many files are divided into their parts. The others go as a whole.
const FILES: usize = 2_000;
/// So many new files are read, to be shown and to find out what they belong to.
const NEW_FILES: usize = 200;

/// A change that can go into a commit without the others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub share: Share,
    pub change: Change,
    /// What it changes. Empty when there is nothing to show, as with a picture.
    pub hunks: Vec<Hunk>,
}

/// What a commit takes from a file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Share {
    pub path: String,
    /// The old path of a renamed file.
    pub from: Option<String>,
    /// Line numbers in the file on disk, and in the last commit. Without any it is all of it.
    pub added: Vec<u32>,
    pub removed: Vec<u32>,
    /// [`crate::FileDiff::seen`] of the picture these numbers come from.
    pub seen: u64,
}

impl Share {
    fn whole(path: String, from: Option<String>) -> Self {
        Self {
            path,
            from,
            added: Vec::new(),
            removed: Vec::new(),
            seen: 0,
        }
    }

    pub fn is_whole(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }
}

/// One of the commits to make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Portion {
    pub message: String,
    pub shares: Vec<Share>,
}

/// What a commit changes in the index.
#[derive(Default)]
struct Turn {
    whole: BTreeSet<String>,
    /// Mode, content and path.
    partial: Vec<(String, Vec<u8>, String)>,
}

impl Repo {
    /// Everything that is not committed, in pieces that can be told apart.
    ///
    /// # Errors
    ///
    /// When Git cannot be started or refuses.
    pub fn pieces(&self) -> Result<Vec<Piece>> {
        let status = self.status()?;
        let differing = self.differing()?;
        let mut diffs: HashMap<_, _> = if status.files.len() <= FILES {
            self.working_diffs(3)?.into_iter().collect()
        } else {
            HashMap::new()
        };
        let mut new_files = 0;
        let mut pieces = Vec::new();
        for file in &status.files {
            let path = file.name();
            let change = file.change();
            if change == Change::Conflicted || path.ends_with('/') {
                continue;
            }
            // Staged and then taken back on disk: there is nothing to commit.
            if change != Change::Untracked && !differing.contains(&path) {
                continue;
            }
            let from = file.from.as_ref().map(ToString::to_string);
            let from = from.filter(|_| change == Change::Renamed);
            let diff = diffs.remove(&path).unwrap_or_default();
            if change == Change::Modified && from.is_none() && diff.hunks.len() > 1 {
                let seen = diff.seen;
                pieces.extend(diff.hunks.into_iter().map(|hunk| {
                    let of = |kind| hunk.lines.iter().filter(move |line| line.kind == kind);
                    Piece {
                        share: Share {
                            path: path.clone(),
                            from: None,
                            added: of(LineKind::Added).filter_map(|line| line.new).collect(),
                            removed: of(LineKind::Removed).filter_map(|line| line.old).collect(),
                            seen,
                        },
                        change,
                        hunks: vec![hunk],
                    }
                }));
                continue;
            }
            let hunks = if change == Change::Untracked && new_files < NEW_FILES {
                new_files += 1;
                self.sketch_untracked(&path).hunks
            } else {
                diff.hunks
            };
            pieces.push(Piece {
                share: Share::whole(path, from),
                change,
                hunks,
            });
        }
        Ok(pieces)
    }

    /// Files that Git knows and that differ from the last commit on disk.
    fn differing(&self) -> Result<HashSet<String>> {
        self.names(&["--no-renames", &self.head_tree()?])
    }

    fn names(&self, options: &[&str]) -> Result<HashSet<String>> {
        let command = GitCommand::literal(["--no-optional-locks", "diff", "--name-only", "-z"]);
        let names = command.args(options.iter().copied()).run(&self.root())?;
        let names = names.split(|&byte| byte == 0);
        Ok(names
            .filter(|name| !name.is_empty())
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect())
    }

    /// Makes the commits one after the other: all of them, or none.
    pub(crate) fn split(&self, portions: &[Portion], watch: &Watch) -> Result<()> {
        if self.progress().is_some() || portions.iter().any(|one| one.shares.is_empty()) {
            return Err(Error::Unfinished);
        }
        // With conflicts there is no such tree.
        let Some(staged) = self.index_tree()? else {
            return Err(Error::Unfinished);
        };
        let turns = self.turns(portions)?;
        let taken = portions.iter().flat_map(|one| &one.shares);
        let taken: HashSet<_> = taken
            .flat_map(|share| share.from.iter().chain([&share.path]))
            .collect();
        let was_staged = self.names(&["--no-renames", "--cached", &self.head_tree()?])?;
        let mut left: Vec<_> = was_staged
            .into_iter()
            .filter(|path| !taken.contains(path))
            .collect();
        left.sort();
        let head = self.head_id();
        let made = self.commit_turns(portions, &turns, watch).and_then(|()| {
            // What was staged and stays out of these commits is staged for the next one.
            if !left.is_empty() {
                GitCommand::literal(["restore", "--staged"])
                    .arg(format!("--source={staged}"))
                    .paths(&left)
                    .run(&self.root())?;
            }
            Ok(())
        });
        if made.is_err() {
            let back = match head {
                Some(head) => GitCommand::new(["reset", "--quiet", "--soft"]).arg(head.to_string()),
                None => GitCommand::new(["update-ref", "-d", "HEAD"]),
            };
            if self.head_id() != head {
                back.run(&self.root())?;
            }
            self.read_tree(staged)?;
        }
        made
    }

    fn commit_turns(&self, portions: &[Portion], turns: &[Turn], watch: &Watch) -> Result<()> {
        let (root, repo) = (self.root(), self.gix());
        self.read_tree(self.last_files()?)?;
        for (portion, turn) in portions.iter().zip(turns) {
            if !turn.whole.is_empty() {
                let paths: Vec<_> = turn.whole.iter().cloned().collect();
                self.add_all(&paths, "--force")?;
            }
            let mut entries = Vec::new();
            for (mode, content, path) in &turn.partial {
                let blob = repo.write_blob(content).map_err(read)?.detach();
                entries.extend_from_slice(format!("{mode} {blob}\t{path}\0").as_bytes());
            }
            if !entries.is_empty() {
                GitCommand::new(["update-index", "--add", "-z", "--index-info"])
                    .input(entries)
                    .run(&root)?;
            }
            commit(&portion.message).run_watched(&root, watch)?;
        }
        Ok(())
    }

    /// Everything is worked out before anything changes, from one look at the files.
    fn turns(&self, portions: &[Portion]) -> Result<Vec<Turn>> {
        let mut divided: Vec<String> = portions
            .iter()
            .flat_map(|one| &one.shares)
            .filter(|share| !share.is_whole())
            .map(|share| share.path.clone())
            .collect();
        divided.sort();
        divided.dedup();
        let patches = exact_diffs(self, &divided)?;
        let mut bases: HashMap<&str, (String, Vec<u8>)> = HashMap::new();
        for path in &divided {
            bases.insert(path, self.committed(path)?);
        }
        // What the commits up to here have taken from a file.
        let mut taken: BTreeMap<&str, (HashSet<u32>, HashSet<u32>)> = BTreeMap::new();
        let mut turns = Vec::new();
        for portion in portions {
            let mut turn = Turn::default();
            let mut touched = BTreeSet::new();
            for share in &portion.shares {
                if share.is_whole() {
                    turn.whole.extend(share.from.iter().cloned());
                    turn.whole.insert(share.path.clone());
                    continue;
                }
                let patch = patches.get(&share.path).ok_or(Error::Outdated)?;
                if fingerprint(patch) != share.seen {
                    return Err(Error::Outdated);
                }
                let (added, removed) = taken.entry(&share.path).or_default();
                added.extend(&share.added);
                removed.extend(&share.removed);
                touched.insert(&*share.path);
            }
            for path in touched {
                let (Some(patch), Some((mode, base)), Some((added, removed))) =
                    (patches.get(path), bases.get(path), taken.get(path))
                else {
                    return Err(Error::Outdated);
                };
                let partial =
                    Working::of(patch.clone()).apply(base, |_, old, new, _| match (old, new) {
                        (None, Some(new)) => added.contains(&new),
                        (Some(old), _) => removed.contains(&old),
                        (None, None) => false,
                    });
                if partial.left == 0 {
                    turn.whole.insert(path.to_owned());
                } else {
                    turn.partial
                        .push((mode.clone(), partial.content, path.to_owned()));
                }
            }
            turns.push(turn);
        }
        Ok(turns)
    }

    /// The files of the last commit, or none at all before the first one.
    pub(crate) fn last_files(&self) -> Result<ObjectId> {
        let Some(head) = self.head_id() else {
            return self.head_tree()?.parse().map_err(read);
        };
        let repo = self.gix();
        let commit = repo.find_commit(head).map_err(read)?;
        Ok(commit.tree_id().map_err(read)?.detach())
    }

    /// The mode and the content of a file in the last commit.
    fn committed(&self, path: &str) -> Result<(String, Vec<u8>)> {
        let repo = self.gix();
        let tree = repo.find_tree(self.last_files()?).map_err(read)?;
        let entry = tree.lookup_entry_by_path(path).map_err(read)?;
        let entry = entry.ok_or(Error::Outdated)?;
        let mode = format!("{:06o}", entry.mode().value());
        let content = entry.object().map_err(read)?.data.clone();
        Ok((mode, content))
    }
}

pub(crate) fn commit(message: &str) -> GitCommand {
    GitCommand::new(["commit", "--file=-"]).input(message)
}
