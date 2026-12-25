//! Copies of the uncommitted files, taken now and then. The undo only knows what was done with
//! RGit. This is for what an editor, a script or a command in a terminal has overwritten.
//!
//! The contents are Git trees that nothing points to, like those of the undo: Git cleans them up
//! after two weeks, and the list here forgets them before that.

use std::sync::{Mutex, PoisonError};

use gix::ObjectId;
use serde::{Deserialize, Serialize};

use crate::{
    Change, Comparison, Error, FileDiff, GitCommand, Repo, Result,
    diff::parse_diff,
    error::read,
    index::id,
    journal::now,
    undo::{replace, skip_refusals},
};

/// Bigger files are not copied again and again.
const MAX_FILE: u64 = 10 << 20;
/// So many files are copied at most: more of them are made by a program and not by hand.
const FILES: usize = 1_000;
/// So many names are remembered for each copy.
const NAMES: usize = 200;
const INDEX: &str = "rgit/snapshot-index";
const LIST: &str = "rgit/snapshots.json";

/// Two at once would write into the same index.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

const HOUR: i64 = 3_600;
const DAY: i64 = 24 * HOUR;
/// Git keeps the contents for two weeks.
const OLDEST: i64 = 7 * DAY;
const MOST: usize = 400;

/// The uncommitted files at some moment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// In seconds since 1970.
    pub time: i64,
    #[serde(with = "crate::hex")]
    pub tree: ObjectId,
    /// The files of the last commit at that time.
    #[serde(with = "crate::hex")]
    base: ObjectId,
    /// Empty when no branch was checked out.
    pub branch: String,
    /// What was changed, without those that are too many or too big.
    pub files: Vec<String>,
    pub count: usize,
}

impl Repo {
    /// Copies the uncommitted files, unless nothing has changed since the last copy. The index
    /// and the files are left alone. Says whether there is a new copy.
    ///
    /// # Errors
    ///
    /// When Git cannot be started or the copy cannot be written.
    pub fn take_snapshot(&self) -> Result<bool> {
        let status = self.status()?;
        if status.is_clean() || self.gix().workdir().is_none() {
            return Ok(false);
        }
        let (tree, base) = (self.files_now(&status)?, self.last_files()?);
        let mut list = self.listed();
        if tree == base || list.last().is_some_and(|last| last.tree == tree) {
            return Ok(false);
        }
        let names = self.names_between(base, tree)?;
        let branch = match self.refs()?.head {
            crate::Head::Branch { name, .. } | crate::Head::Unborn { name } => name,
            crate::Head::Detached { .. } => String::new(),
        };
        list.push(Snapshot {
            time: now(),
            tree,
            base,
            branch: branch.to_string(),
            count: names.len(),
            files: names.into_iter().take(NAMES).collect(),
        });
        let list = thinned(list, now());
        let place = self.gix().git_dir().join(LIST);
        replace(&place, &serde_json::to_vec(&list).map_err(read)?)?;
        Ok(true)
    }

    /// The copies that are still there, the newest first.
    pub fn snapshots(&self) -> Vec<Snapshot> {
        let mut list = self.listed();
        list.retain(|one| self.gix().has_object(one.tree));
        list.reverse();
        list
    }

    fn listed(&self) -> Vec<Snapshot> {
        let saved = std::fs::read(self.gix().git_dir().join(LIST)).ok();
        let list = saved.and_then(|saved| serde_json::from_slice(&saved).ok());
        list.unwrap_or_default()
    }

    /// The files that were changed then and are different now, with what bringing them back would
    /// do to them. New files that were not there yet are left out: they stay.
    ///
    /// # Errors
    ///
    /// When Git has cleaned up the copy.
    pub fn changes_since(&self, then: &Snapshot) -> Result<Vec<(String, FileDiff)>> {
        if !self.gix().has_object(then.tree) {
            return Err(Error::CleanedUp);
        }
        let now = self.files_now(&self.status()?)?;
        let was_changed = self.names_between(then.base, then.tree)?;
        let command = GitCommand::literal(["diff", "--diff-filter=d", "--no-renames"]);
        let command = command.args(["--no-color", "--no-ext-diff", "--no-textconv"]);
        let command = command.args(["--src-prefix=a/", "--dst-prefix=b/", "-p", "-U2"]);
        let patch = command
            .arg(now.to_string())
            .arg(then.tree.to_string())
            .run(&self.root())?;
        let parts = crate::diff::split_files(&patch).into_iter();
        Ok(parts
            .filter(|(path, _)| was_changed.contains(path))
            .map(|(path, part)| (path, parse_diff(part)))
            .collect())
    }

    fn names_between(&self, from: ObjectId, to: ObjectId) -> Result<Vec<String>> {
        let changes = self.changes(Comparison::Between(from, to))?;
        let changes = changes.into_iter();
        Ok(changes
            .flat_map(|one| {
                let old = one.from.filter(|_| one.change == Change::Renamed);
                old.into_iter().chain([one.path])
            })
            .collect())
    }

    /// All files as they are on disk, as a tree.
    fn files_now(&self, status: &crate::Status) -> Result<ObjectId> {
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let repo = self.gix();
        let own = std::path::absolute(repo.git_dir().join(INDEX)).map_err(read)?;
        if let Some(dir) = own.parent() {
            std::fs::create_dir_all(dir).map_err(read)?;
        }
        match std::fs::read(repo.index_path()) {
            Ok(index) => std::fs::write(&own, index).map_err(read)?,
            Err(_) => drop(std::fs::remove_file(&own)),
        }
        let root = self.root();
        let is_small = |path: &String| {
            let about = root.join(path).symlink_metadata();
            about.map_or(true, |about| about.len() <= MAX_FILE)
        };
        let paths: Vec<_> = status
            .files
            .iter()
            .flat_map(crate::FileStatus::paths)
            // One that ends with a slash is a repository of its own.
            .filter(|path| !path.ends_with('/') && is_small(path))
            .take(FILES)
            .collect();
        let own = own.to_string_lossy();
        let aside = |command: GitCommand| command.env("GIT_INDEX_FILE", &*own).run(&root);
        // One path that Git does not find would keep all others out.
        let (known, gone): (Vec<_>, Vec<_>) = paths
            .into_iter()
            .partition(|path| root.join(path).symlink_metadata().is_ok());
        if !known.is_empty() {
            let add = [
                "-c",
                "core.safecrlf=false",
                "add",
                "--ignore-errors",
                "--all",
            ];
            skip_refusals(aside(GitCommand::literal(add).paths(&known)))?;
        }
        if !gone.is_empty() {
            let mut names = gone.join("\0");
            names.push('\0');
            let remove = GitCommand::new(["update-index", "--force-remove", "-z", "--stdin"]);
            skip_refusals(aside(remove.input(names)))?;
        }
        let tree = aside(GitCommand::new(["write-tree"]))?;
        id(&tree).ok_or_else(|| read("Git returned no tree"))
    }
}

/// All copies of the last hours, and fewer of the days before.
fn thinned(list: Vec<Snapshot>, now: i64) -> Vec<Snapshot> {
    let mut kept: Vec<Snapshot> = Vec::new();
    for one in list {
        let age = now - one.time;
        if age > OLDEST {
            continue;
        }
        let apart = match age {
            ..14_400 => 0,
            14_400..=DAY => HOUR / 4,
            _ => HOUR,
        };
        // Of those that are close together the last one stays: it has the most work in it.
        if apart > 0
            && let Some(last) = kept.last()
            && last.time.div_euclid(apart) == one.time.div_euclid(apart)
        {
            kept.pop();
        }
        kept.push(one);
    }
    let more = kept.len().saturating_sub(MOST);
    kept.drain(..more);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(time: i64) -> Snapshot {
        let none = ObjectId::null(gix::hash::Kind::Sha1);
        Snapshot {
            time,
            tree: none,
            base: none,
            branch: String::new(),
            files: Vec::new(),
            count: 0,
        }
    }

    #[test]
    fn old_copies_become_fewer_and_new_ones_stay() {
        let now = 100 * DAY;
        let minutes = 0..9 * DAY / 300;
        let all: Vec<_> = minutes.rev().map(|ix| at(now - ix * 300)).collect();
        let kept = thinned(all, now);
        let count = |from: i64, to: i64| {
            let ages = kept.iter().map(|one| now - one.time);
            ages.filter(|age| (from..to).contains(age)).count()
        };
        assert_eq!(count(0, 4 * HOUR), 48);
        assert!((78..=82).contains(&count(4 * HOUR, DAY)));
        assert!((22..=26).contains(&count(2 * DAY, 3 * DAY)));
        assert_eq!(count(OLDEST + 1, 100 * DAY), 0);
        // Doing it again changes nothing.
        assert_eq!(thinned(kept.clone(), now), kept);
    }
}
