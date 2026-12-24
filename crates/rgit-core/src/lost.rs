//! Commits that nothing leads to any more: thrown away by a reset, left behind by a rebase, or
//! on a branch that was deleted. Git keeps them for a while.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gix::{ObjectId, bstr::ByteSlice as _};

use crate::{
    GitCommand, Repo, Result, Stop,
    error::{Source, read},
};

/// The newest of some commits that belong together and that no name leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lost {
    pub id: ObjectId,
    pub parents: Vec<ObjectId>,
    pub summary: String,
    pub author: String,
    /// When it was written.
    pub time: i64,
    /// So many commits are lost with it, itself included.
    pub commits: usize,
    /// When and how it was left. `None` when no log says so.
    pub left: Option<Left>,
    /// Changes that were put aside, and then deleted from the list.
    pub is_stash: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Left {
    pub time: i64,
    /// What Git has noted, like `reset: moving to HEAD~2`.
    pub how: String,
}

impl Left {
    /// The branch that was left with it, when it was one.
    pub fn branch(&self) -> Option<&str> {
        let rest = self.how.strip_prefix("checkout: moving from ")?;
        let (from, _) = rest.split_once(" to ")?;
        // Without a branch there is the hash of a commit.
        let is_hash = from.len() >= 40 && from.bytes().all(|byte| byte.is_ascii_hexdigit());
        (!is_hash).then_some(from)
    }
}

/// The logs are read back so far.
const MOST_NOTES: usize = 50_000;
/// Nobody looks through a longer list.
const MOST: usize = 1_000;
/// Longer lines of commits are not counted to their end.
const LONGEST: usize = 10_000;

/// What is known about a commit that was read.
struct Read {
    parents: Vec<ObjectId>,
    summary: String,
    author: Arc<str>,
    time: i64,
}

impl Repo {
    /// What the logs of the names still know, the last loss first. Quick.
    ///
    /// # Errors
    ///
    /// When the names cannot be read.
    pub fn lost(&self) -> Result<Vec<Lost>> {
        let left = self.left()?;
        let ids = left.keys().copied().collect();
        self.heads_of(ids, &left)
    }

    /// The same with everything that is not in a log either, like deleted stashes. Git looks
    /// through all its objects for that, which can take minutes. `None` when it was stopped.
    ///
    /// # Errors
    ///
    /// When Git cannot be started or the names cannot be read.
    pub fn lost_anywhere(&self, stop: &Stop) -> Result<Option<Vec<Lost>>> {
        let left = self.left()?;
        let mut ids: HashSet<_> = left.keys().copied().collect();
        let command = GitCommand::literal([
            "fsck",
            "--unreachable",
            "--no-reflogs",
            "--connectivity-only",
            "--no-progress",
        ]);
        let mut rest = Vec::new();
        // Errors about broken objects stand between the lines, and do not matter here.
        command.stream(&self.root(), 80, None, stop, &mut |said| {
            rest.extend_from_slice(said);
            let whole = rest.rfind_byte(b'\n').map_or(0, |end| end + 1);
            ids.extend(rest[..whole].lines().filter_map(unreachable));
            rest.drain(..whole);
        })?;
        if stop.was_stopped() {
            return Ok(None);
        }
        self.heads_of(ids, &left).map(Some)
    }

    /// Every commit a name has pointed to, with the moment it stopped.
    fn left(&self) -> Result<HashMap<ObjectId, Left>> {
        let repo = self.gix();
        let mut left: HashMap<ObjectId, Left> = HashMap::new();
        let mut note = |reference: gix::Reference<'_>| -> Result<(), Source> {
            let mut log = reference.log_iter();
            let Some(lines) = log.rev()? else {
                return Ok(());
            };
            for line in lines.take(MOST_NOTES) {
                // A line that was cut off by a crash says nothing about the others.
                let Ok(line) = line else { continue };
                let time = line.signature.time.seconds;
                let how = || line.message.to_str_lossy().trim().to_owned();
                if !line.previous_oid.is_null() && line.previous_oid != line.new_oid {
                    let known = left.get(&line.previous_oid);
                    // Of the same moment the first one read is the last one written.
                    if known.is_none_or(|known| known.time < time || known.how.is_empty()) {
                        left.insert(line.previous_oid, Left { time, how: how() });
                    }
                }
                // The last place of a name whose log goes on elsewhere.
                left.entry(line.new_oid).or_insert_with(|| Left {
                    time,
                    how: String::new(),
                });
            }
            Ok(())
        };
        for folder in self.folders()? {
            // Of the current branch HEAD knows more: also what came before it.
            if let Some(head) = folder.try_find_reference("HEAD").map_err(read)? {
                note(head).map_err(read)?;
            }
        }
        let names = repo.references().map_err(read)?;
        for reference in names.all().map_err(read)? {
            let Ok(reference) = reference else { continue };
            // Its log is the list of stashes, and they are not lost.
            if reference.name().as_bstr() != "refs/stash" {
                note(reference).map_err(read)?;
            }
        }
        left.remove(&repo.object_hash().null());
        Ok(left)
    }

    /// This one, and all worktrees that belong to it.
    fn folders(&self) -> Result<Vec<gix::Repository>> {
        let repo = self.gix();
        let mut folders = Vec::new();
        for worktree in repo.worktrees().map_err(read)? {
            // Its folder may be gone.
            if let Ok(repo) = worktree.into_repo_with_possibly_inaccessible_worktree() {
                folders.push(repo);
            }
        }
        if let Ok(main) = repo.main_repo() {
            folders.push(main);
        }
        folders.push(repo);
        Ok(folders)
    }

    /// Those of the commits that are lost and not a part of another lost one.
    fn heads_of(
        &self,
        ids: HashSet<ObjectId>,
        left: &HashMap<ObjectId, Left>,
    ) -> Result<Vec<Lost>> {
        let repo = self.gix();
        let refs = self.refs()?;
        let mut kept = refs.tips();
        for reference in repo.references().map_err(read)?.all().map_err(read)? {
            let id = reference.ok().and_then(|mut one| one.peel_to_id().ok());
            kept.extend(id.map(gix::Id::detach));
        }
        for folder in self.folders()? {
            kept.extend(folder.head_id().ok().map(gix::Id::detach));
        }
        for stash in &refs.stashes {
            kept.extend(self.stash_parts(stash.id).unwrap_or_default());
        }
        // Names can lead to anything, and only commits can be walked.
        kept.retain(|id| repo.find_commit(*id).is_ok());
        kept.sort_unstable();
        kept.dedup();
        let kept_set: HashSet<_> = kept.iter().copied().collect();
        // What Git has cleaned up cannot be brought back.
        let ids: Vec<_> = ids
            .into_iter()
            .filter(|id| !kept_set.contains(id) && repo.find_commit(*id).is_ok())
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let mut commits: HashMap<ObjectId, Read> = HashMap::new();
        let mut authors: HashMap<String, Arc<str>> = HashMap::new();
        let walk = repo.rev_walk(ids).with_hidden(kept).all().map_err(read)?;
        for info in walk {
            // Behind a commit whose parents are gone the walk cannot go on.
            let Ok(info) = info else { continue };
            let Ok(commit) = info.object() else { continue };
            let Ok(message) = commit.message() else {
                continue;
            };
            let author = commit
                .author()
                .map_or_else(|_| String::new(), |author| author.name.to_string());
            let author = authors
                .entry(author)
                .or_insert_with_key(|name| name.as_str().into())
                .clone();
            let read = Read {
                parents: info.parent_ids().map(gix::Id::detach).collect(),
                summary: message.summary().to_string(),
                author,
                time: commit.time().map_or(0, |time| time.seconds),
            };
            commits.insert(info.id, read);
        }

        // What Git makes only to store a stash is a part of it.
        let mut stashes = HashSet::new();
        let mut parts = HashSet::new();
        for (id, commit) in &commits {
            if commit.parents.len() > 1
                && let Some(of_stash) = self.stash_parts(*id)
            {
                stashes.insert(*id);
                parts.extend(of_stash);
            }
        }
        let inner: HashSet<_> = commits
            .values()
            .flat_map(|commit| &commit.parents)
            .chain(&parts)
            .copied()
            .collect();
        let mut lost: Vec<_> = commits
            .iter()
            .filter(|(id, _)| !inner.contains(*id))
            .map(|(id, commit)| Lost {
                id: *id,
                parents: commit.parents.clone(),
                summary: commit.summary.clone(),
                author: commit.author.to_string(),
                time: commit.time,
                commits: 1,
                left: left.get(id).filter(|left| !left.how.is_empty()).cloned(),
                is_stash: stashes.contains(id),
            })
            .collect();
        lost.sort_by_key(|lost| {
            let time = lost.left.as_ref().map_or(lost.time, |left| left.time);
            (std::cmp::Reverse(time), lost.id)
        });
        lost.truncate(MOST);
        for lost in &mut lost {
            lost.commits = count(lost.id, &commits, &parts);
        }
        Ok(lost)
    }
}

/// `unreachable commit 1234…`
fn unreachable(line: &[u8]) -> Option<ObjectId> {
    let id = line.strip_prefix(b"unreachable commit ")?;
    ObjectId::from_hex(id.trim()).ok()
}

/// How many commits are lost with this one.
fn count(head: ObjectId, commits: &HashMap<ObjectId, Read>, parts: &HashSet<ObjectId>) -> usize {
    let mut seen = HashSet::from([head]);
    let mut next = vec![head];
    while let Some(id) = next.pop() {
        if seen.len() >= LONGEST {
            break;
        }
        for parent in commits.get(&id).into_iter().flat_map(|one| &one.parents) {
            if commits.contains_key(parent) && !parts.contains(parent) && seen.insert(*parent) {
                next.push(*parent);
            }
        }
    }
    seen.len()
}

#[cfg(test)]
mod tests {
    use super::Left;

    #[test]
    fn a_branch_is_known_by_the_way_it_was_left() {
        let left = |how: &str| Left {
            time: 0,
            how: how.to_owned(),
        };
        let from = left("checkout: moving from feature/a to main");
        assert_eq!(from.branch(), Some("feature/a"));
        assert_eq!(left("reset: moving to HEAD~1").branch(), None);
        let hash = "a".repeat(40);
        let from = left(&format!("checkout: moving from {hash} to main"));
        assert_eq!(from.branch(), None);
    }
}
