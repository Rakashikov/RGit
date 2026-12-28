use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::ControlFlow,
    sync::Arc,
};

use gix::{
    ObjectId,
    revision::walk::{Info, Sorting},
    traverse::commit::simple::CommitTimeOrder,
};
use rgit_graph::{Layout, Rows};

use crate::{GitCommand, Refs, Repo, Result, error::read};

/// Rows per page. Every page but the last is full, so row N is in page N / `PAGE_ROWS`.
pub const PAGE_ROWS: usize = 512;

/// One row of the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: ObjectId,
    pub parents: Box<[ObjectId]>,
    pub summary: Box<str>,
    /// Shared by all commits of the same author.
    pub author: Arc<str>,
    /// Commit time in seconds since the Unix epoch.
    pub time: i64,
    /// Whether a remote branch contains it.
    pub is_published: bool,
    /// Whether the current branch contains it.
    pub is_current: bool,
    /// Changes that were put aside. Its only parent is the commit they were made on.
    pub is_stash: bool,
}

/// A piece of the history with its part of the graph. Never changes once it was read.
#[derive(Debug, Default)]
pub struct Page {
    pub commits: Vec<Commit>,
    pub graph: Rows,
}

impl Repo {
    /// How many files each of the newest `limit` commits has changed.
    pub fn sizes(&self, limit: usize) -> Result<HashMap<ObjectId, u16>> {
        let output = GitCommand::literal([
            "log",
            "--all",
            "--format=commit %H",
            "--name-only",
            "--no-renames",
            "--diff-merges=first-parent",
        ])
        .arg(format!("--max-count={limit}"))
        .run(&self.root())?;
        let mut sizes = HashMap::new();
        let mut last = None;
        for line in output.split(|byte| *byte == b'\n') {
            // A path is never written with a space after "commit" and 40 digits only.
            let id = line
                .strip_prefix(b"commit ")
                .and_then(|id| ObjectId::from_hex(id).ok());
            if id.is_some() {
                last = id;
            } else if let Some(id) = last.filter(|_| !line.is_empty()) {
                let count: &mut u16 = sizes.entry(id).or_default();
                *count = count.saturating_add(1);
            }
        }
        Ok(sizes)
    }

    /// Reads the commits reachable from `tips`, newest first, and hands them out page by page.
    /// [`Refs::tips`] is everything.
    ///
    /// `each` decides whether to go on, so a reader that is no longer needed stops within a page.
    pub fn read_history(
        &self,
        refs: &Refs,
        tips: Vec<ObjectId>,
        mut each: impl FnMut(Page) -> ControlFlow<()>,
    ) -> Result<()> {
        let mut repo = self.gix();
        repo.object_cache_size_if_unset(16 * 1024 * 1024);
        let mut published = self.published(refs, &tips)?;
        let mut stashes = HashSet::new();
        let mut hidden = HashSet::new();
        for stash in &refs.stashes {
            if let Some(parts) = self.stash_parts(stash.id) {
                stashes.insert(stash.id);
                hidden.extend(parts);
            }
        }
        let mut authors: HashMap<Vec<u8>, Arc<str>> = HashMap::new();
        let mut layout = Layout::new(refs.head.id().map(short));
        let mut page = Page::default();
        // Commits that are known to be in the current branch and were not reached yet.
        let mut current: HashSet<_> = refs.head.id().into_iter().collect();

        let walk = repo
            .rev_walk(tips)
            .sorting(Sorting::ByCommitTime(CommitTimeOrder::NewestFirst))
            .all()
            .map_err(read)?;
        // The walk knows times only to the second. Within one second a parent may come first, and
        // the graph needs it below its child.
        let mut walk = walk.peekable();
        let mut second = VecDeque::new();
        loop {
            if second.is_empty() {
                let Some(first) = walk.next().transpose().map_err(read)? else {
                    break;
                };
                let time = first.commit_time();
                second.push_back(first);
                while let Some(info) =
                    walk.next_if(|info| info.as_ref().is_ok_and(|info| info.commit_time() == time))
                {
                    second.push_back(info.map_err(read)?);
                }
                if second.len() > 1 {
                    second = children_first(second);
                }
            }
            let Some(info) = second.pop_front() else {
                break;
            };
            if hidden.contains(&info.id) {
                continue;
            }
            let is_stash = stashes.contains(&info.id);
            let object = info.object().map_err(read)?;
            let name = object.author().map_err(read)?.name;
            let author = match authors.get::<[u8]>(name) {
                Some(author) => author.clone(),
                None => authors
                    .entry(name.to_vec())
                    .or_insert_with(|| name.to_string().into())
                    .clone(),
            };
            let is_published = !is_stash && published.reach(&repo, &info, &mut page);
            let shown = if is_stash { 1 } else { usize::MAX };
            let parents: Box<[_]> = info.parent_ids.iter().copied().take(shown).collect();
            let lanes: Vec<_> = parents.iter().copied().map(short).collect();
            layout.push(&mut page.graph, short(info.id), &lanes);
            let is_current = current.remove(&info.id);
            if is_current {
                current.extend(parents.iter().copied());
            }
            let mut summary = object.message().map_err(read)?.summary().to_string();
            if is_stash {
                summary = crate::stash::title(&summary).to_owned();
            }
            page.commits.push(Commit {
                id: info.id,
                parents,
                summary: summary.into(),
                author,
                time: info.commit_time(),
                is_published,
                is_current,
                is_stash,
            });
            if page.commits.len() == PAGE_ROWS && each(std::mem::take(&mut page)).is_break() {
                return Ok(());
            }
        }
        if !page.commits.is_empty() {
            let _ = each(page);
        }
        Ok(())
    }

    /// The commits that have changed a file or folder with `text` in its name.
    pub fn commits_touching(&self, text: &str) -> Result<Vec<ObjectId>> {
        let text: String = text
            .chars()
            .flat_map(|c| match c {
                '*' | '?' | '[' | ']' | '\\' => vec!['\\', c],
                c => vec![c],
            })
            .collect();
        let command = GitCommand::new(["log", "--all", "--format=%H", "--"])
            .arg(format!(":(top,icase,glob)**/*{text}*"))
            .arg(format!(":(top,icase,glob)**/*{text}*/**"));
        let output = command.run(&self.root())?;
        let output = String::from_utf8_lossy(&output);
        Ok(output.lines().filter_map(|id| id.parse().ok()).collect())
    }

    /// The commits of the current branch that have changed one of `paths`, newest first.
    pub fn changed_by(&self, paths: &[String], limit: usize) -> Result<Vec<ObjectId>> {
        if paths.is_empty() || self.head_id().is_none() {
            return Ok(Vec::new());
        }
        let output = GitCommand::literal(["log", "--format=%H", "--stdin"])
            .arg(format!("--max-count={limit}"))
            .input(format!("HEAD\n--\n{}\n", paths.join("\n")))
            .run(&self.root())?;
        let output = String::from_utf8_lossy(&output);
        Ok(output.lines().filter_map(|id| id.parse().ok()).collect())
    }

    fn published(&self, refs: &Refs, tips: &[ObjectId]) -> Result<Published> {
        if refs.remotes.is_empty() {
            return Ok(Published::Nothing);
        }
        let tips: HashSet<_> = tips.iter().collect();
        if refs.remotes.iter().all(|branch| tips.contains(&branch.id)) {
            // The walk comes along everything the servers have.
            return Ok(Published::Below {
                next: refs.remotes.iter().map(|branch| branch.id).collect(),
                missed: HashSet::new(),
            });
        }
        let local = refs
            .head
            .id()
            .into_iter()
            .chain(refs.branches.iter().map(|branch| branch.id));
        let remote = refs.remotes.iter().map(|branch| branch.id);
        Ok(Published::AllBut(
            self.reachable(local, remote)?.into_iter().collect(),
        ))
    }
}

/// Keeps the order, except that no commit comes before one of its children.
fn children_first(infos: VecDeque<Info<'_>>) -> VecDeque<Info<'_>> {
    let mut waiting_for: HashMap<ObjectId, usize> = infos.iter().map(|info| (info.id, 0)).collect();
    for parent in infos.iter().flat_map(|info| info.parent_ids.iter()) {
        if let Some(children) = waiting_for.get_mut(parent) {
            *children += 1;
        }
    }
    let mut held: HashMap<ObjectId, Info<'_>> = HashMap::new();
    let mut sorted = VecDeque::with_capacity(infos.len());
    for info in infos {
        if waiting_for
            .get(&info.id)
            .is_some_and(|children| *children > 0)
        {
            held.insert(info.id, info);
            continue;
        }
        let mut ready = vec![info];
        while let Some(info) = ready.pop() {
            for parent in info.parent_ids.iter().rev() {
                if let Some(children) = waiting_for.get_mut(parent) {
                    *children = children.saturating_sub(1);
                    if *children == 0 {
                        ready.extend(held.remove(parent));
                    }
                }
            }
            sorted.push_back(info);
        }
    }
    sorted
}

/// What the servers have.
enum Published {
    /// Without a remote nothing is published. Listing every commit would say the same, slowly.
    Nothing,
    AllBut(HashSet<ObjectId>),
    /// Found out on the way down, from the branches of the servers.
    Below {
        /// Published commits that were not reached yet.
        next: HashSet<ObjectId>,
        /// Those that were shown as not published.
        missed: HashSet<ObjectId>,
    },
}

impl Published {
    /// Whether the servers have this commit, the next one on the way down.
    fn reach(&mut self, repo: &gix::Repository, info: &Info<'_>, page: &mut Page) -> bool {
        let (next, missed) = match self {
            Self::Nothing => return false,
            Self::AllBut(ids) => return !ids.contains(&info.id),
            Self::Below { next, missed } => (next, missed),
        };
        if !next.remove(&info.id) {
            missed.insert(info.id);
            return false;
        }
        let mut below: Vec<_> = info.parent_ids.to_vec();
        while let Some(id) = below.pop() {
            if !missed.remove(&id) {
                next.insert(id);
                continue;
            }
            // By a wrong clock it is newer than its child, and was there first.
            if let Some(commit) = page.commits.iter_mut().find(|commit| commit.id == id) {
                commit.is_published = true;
            }
            if let Ok(commit) = repo.find_commit(id) {
                below.extend(commit.parent_ids().map(gix::Id::detach));
            }
        }
        true
    }
}

/// The layout keeps every id it has seen, and 8 bytes are enough to tell them apart: in a million
/// commits the chance of any two colliding is about 1 in 37 million, and it would misplace a line.
fn short(id: ObjectId) -> u64 {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&id.as_slice()[..8]);
    u64::from_be_bytes(bytes)
}
