use gix::{ObjectId, bstr::ByteSlice as _};

use crate::{Repo, Result, error::read};

/// Changes that were put aside.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Stash {
    /// Its place in the list. Changes when another one is added or dropped, so [`Stash::id`] is
    /// checked before anything happens.
    pub index: usize,
    #[serde(with = "crate::hex")]
    pub id: ObjectId,
    pub message: String,
    pub time: i64,
}

impl Stash {
    /// What the user wrote, or what Git put there instead: the message without `On main: `.
    pub fn title(&self) -> &str {
        title(&self.message)
    }
}

pub(crate) fn title(message: &str) -> &str {
    message.split_once(": ").map_or(message, |(_, title)| title)
}

impl Repo {
    /// Newest first. Git keeps them as the log of one name, which is read without starting it.
    pub fn stashes(&self) -> Result<Vec<Stash>> {
        let repo = self.gix();
        let Some(reference) = repo.try_find_reference("refs/stash").map_err(read)? else {
            return Ok(Vec::new());
        };
        let mut log = reference.log_iter();
        let Some(lines) = log.rev().map_err(read)? else {
            return Ok(Vec::new());
        };
        lines
            .enumerate()
            .map(|(index, line)| {
                let line = line.map_err(read)?;
                Ok(Stash {
                    index,
                    id: line.new_oid,
                    message: line.message.to_str_lossy().into_owned(),
                    time: line.signature.time.seconds,
                })
            })
            .collect()
    }

    /// The commits Git makes only to store a stash: what was staged, and the new files. They are
    /// no part of the history.
    pub(crate) fn stash_parts(&self, stash: ObjectId) -> Option<Vec<ObjectId>> {
        let repo = self.gix();
        let parents = |id| -> Option<Vec<ObjectId>> {
            let commit = repo.find_commit(id).ok()?;
            Some(commit.parent_ids().map(gix::Id::detach).collect())
        };
        let all = parents(stash)?;
        let (base, parts) = all.split_first()?;
        // `git stash store` takes any commit, also a real merge. Its parents have to stay.
        let (index, new_files) = parts.split_first()?;
        let staged = repo.find_commit(*index).ok()?;
        let is_stash = parents(*index)? == [*base]
            && staged.message_raw().ok()?.starts_with(b"index on ")
            && new_files.len() < 2
            && new_files
                .iter()
                .all(|id| parents(*id).is_some_and(|parents| parents.is_empty()));
        is_stash.then(|| parts.to_vec())
    }
}
