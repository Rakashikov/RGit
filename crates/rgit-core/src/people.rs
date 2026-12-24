//! Who commits here, and which commits nobody else has yet.

use std::collections::HashSet;

use gix::{ObjectId, config::Source};

use crate::{Repo, Result, error::read};

/// The name and the address the next commit will carry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    /// `None` when Git was never told.
    pub name: Option<String>,
    pub email: Option<String>,
    /// This repository has a name or an address of its own, others do not see it.
    pub has_own_name: bool,
    pub has_own_email: bool,
}

impl Identity {
    pub fn is_own(&self) -> bool {
        self.has_own_name || self.has_own_email
    }
}

/// Commits of a branch that are only on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsent {
    pub branch: String,
    pub count: usize,
    /// When the oldest of them was made, in seconds since 1970.
    pub since: i64,
    /// It followed a branch that was deleted on the server: often merged there in another form.
    pub is_gone: bool,
}

impl Repo {
    pub fn identity(&self) -> Identity {
        let repo = self.gix();
        let config = repo.config_snapshot();
        let value = |key: &str| {
            let value = config.string(key)?.to_string();
            Some(value.trim().to_owned()).filter(|value| !value.is_empty())
        };
        let is_own = |key: &str| {
            let sections = config.plumbing().sections_by_name("user");
            sections.into_iter().flatten().any(|section| {
                let source = section.meta().source;
                matches!(source, Source::Local | Source::Worktree) && section.value(key).is_some()
            })
        };
        Identity {
            name: value("user.name"),
            email: value("user.email"),
            has_own_name: is_own("name"),
            has_own_email: is_own("email"),
        }
    }

    /// The branches with commits that no server has, the oldest work first. Each commit counts for
    /// one branch only. Empty without a server: then there is nowhere to send them.
    pub fn unsent(&self) -> Result<Vec<Unsent>> {
        let refs = self.refs()?;
        let repo = self.gix();
        if refs.remotes.is_empty() {
            return Ok(Vec::new());
        }
        let known: Vec<ObjectId> = refs.remotes.iter().map(|remote| remote.id).collect();
        let mut branches: Vec<_> = refs.branches.iter().collect();
        // What is checked out is what people think of first.
        let head = refs.head.branch();
        branches.sort_by_key(|branch| (Some(&*branch.name) != head, branch.name.clone()));
        let mut counted: HashSet<ObjectId> = HashSet::new();
        let mut unsent = Vec::new();
        for branch in branches {
            let commits = self.reachable([branch.id], known.iter().copied())?;
            let mut count = 0;
            let mut since = i64::MAX;
            for id in commits {
                if counted.insert(id) {
                    count += 1;
                    let commit = repo.find_commit(id).map_err(read)?;
                    since = since.min(commit.time().map_err(read)?.seconds);
                }
            }
            if count > 0 {
                let upstream = branch.upstream.as_ref();
                unsent.push(Unsent {
                    branch: branch.name.clone(),
                    count,
                    since,
                    is_gone: upstream.is_some_and(|upstream| upstream.id.is_none()),
                });
            }
        }
        unsent.sort_by_key(|unsent| (unsent.is_gone, unsent.since));
        Ok(unsent)
    }
}
