//! Keeps the repository as it is at one moment, and leads back to it.
//!
//! What is not committed is written into Git's own storage: files as a tree, the index and the
//! notes about a merge as they are. Nothing points there, so Git cleans it up after two weeks.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::Write as _,
    path::{Path, PathBuf},
};

use gix::ObjectId;

use crate::{
    Error, GitCommand, Head, Journal, Repo, Result, Stash, Step,
    error::read,
    index::id,
    journal::{Moment, Place, Pointer, State},
};

/// Bigger new files are not kept. Reading gigabytes before every reset helps nobody.
const MAX_NEW_FILE: u64 = 100 << 20;

/// Where Git notes, in its directory, what it has begun and not finished.
const NOTES: [&str; 22] = [
    "MERGE_HEAD",
    "MERGE_MSG",
    "MERGE_MODE",
    "MERGE_RR",
    "MERGE_AUTOSTASH",
    "AUTO_MERGE",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "REBASE_HEAD",
    "SQUASH_MSG",
    "rebase-merge",
    "rebase-apply",
    "sequencer",
    "BISECT_ANCESTORS_OK",
    "BISECT_EXPECTED_REV",
    "BISECT_FIRST_PARENT",
    "BISECT_HEAD",
    "BISECT_LOG",
    "BISECT_NAMES",
    "BISECT_START",
    "BISECT_TERMS",
    // Names, but each worktree has its own.
    "refs/bisect",
];

/// An index of our own, so the real one is not touched.
const INDEX: &str = "rgit/index";
const JOURNAL: &str = "rgit/undo.json";

impl Repo {
    /// Everything as it is now. `is_deep` includes what is not committed.
    pub(crate) fn moment(&self, is_deep: bool) -> Result<Moment> {
        let has_files = self.gix().workdir().is_some();
        Ok(Moment {
            refs: self.refs()?,
            pointers: self.pointers()?,
            config: self.config()?,
            is_paused: self.progress().is_some(),
            state: if is_deep && has_files {
                Some(self.state()?)
            } else {
                None
            },
        })
    }

    /// Such as `origin/HEAD`, which says what the server's main branch is.
    fn pointers(&self) -> Result<Vec<Pointer>> {
        let mut pointers = Vec::new();
        let repo = self.gix();
        let platform = repo.references().map_err(read)?;
        for reference in platform.remote_branches().map_err(read)? {
            let reference = reference.map_err(read)?;
            if let Some(target) = reference.target().try_name() {
                pointers.push(Pointer {
                    name: reference.name().as_bstr().to_string(),
                    target: target.as_bstr().to_string(),
                });
            }
        }
        Ok(pointers)
    }

    pub(crate) fn config(&self) -> Result<Vec<u8>> {
        std::fs::read(self.gix().common_dir().join("config")).map_err(read)
    }

    fn state(&self) -> Result<State> {
        let repo = self.gix();
        let index = match std::fs::read(repo.index_path()) {
            Ok(index) => Some(index),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(read(error)),
        };
        let mut notes = Vec::new();
        for name in NOTES {
            collect(repo.git_dir(), Path::new(name), &mut notes)?;
        }
        let keep = |bytes: Vec<u8>| repo.write_blob(bytes).map(gix::Id::detach).map_err(read);
        Ok(State {
            entries: self.entries()?,
            tree: self.files_as_tree(index.as_deref())?,
            index: index.map(keep).transpose()?,
            notes: keep(packed(&notes))?,
        })
    }

    /// A number for what the index says, whatever the dates of the files are.
    fn entries(&self) -> Result<u64> {
        let repo = self.gix();
        let mut hasher = DefaultHasher::new();
        if repo.index_path().exists() {
            let index = repo.open_index().map_err(read)?;
            for entry in index.entries() {
                let path: &[u8] = entry.path(&index);
                path.hash(&mut hasher);
                entry.id.as_slice().hash(&mut hasher);
                (entry.mode.bits(), entry.stage_raw()).hash(&mut hasher);
            }
        }
        Ok(hasher.finish())
    }

    /// Whether files are left in the index in more than one version.
    pub(crate) fn has_conflicts(&self) -> Result<bool> {
        let repo = self.gix();
        if !repo.index_path().exists() {
            return Ok(false);
        }
        let index = repo.open_index().map_err(read)?;
        Ok(index.entries().iter().any(|entry| entry.stage_raw() != 0))
    }

    /// Runs `command` with our own index.
    fn aside(&self, command: GitCommand) -> Result<Vec<u8>> {
        let index = self.gix().git_dir().join(INDEX);
        let index = std::path::absolute(index).map_err(read)?;
        command
            .env("GIT_INDEX_FILE", index.to_string_lossy())
            .run(&self.root())
    }

    /// All files on disk as a tree. Our own index matches them afterwards.
    fn files_as_tree(&self, index: Option<&[u8]>) -> Result<ObjectId> {
        let own = self.gix().git_dir().join(INDEX);
        if let Some(dir) = own.parent() {
            std::fs::create_dir_all(dir).map_err(read)?;
        }
        match index {
            // It knows the dates of the files, so only changed ones are read.
            Some(index) => std::fs::write(&own, index).map_err(read)?,
            None => remove(&own)?,
        }
        let root = self.root();
        let add = |how: &str| {
            GitCommand::literal(["-c", "core.safecrlf=false", "add", "--ignore-errors", how])
        };
        // Starting a program is the slow part on Windows: both start at once.
        let (known, new) = std::thread::scope(|scope| {
            // A file that another program holds is left out. It cannot be changed either.
            let known = scope.spawn(|| {
                if index.is_some() {
                    skip_refusals(self.aside(add("--update").arg("--").arg(".")))
                } else {
                    Ok(())
                }
            });
            let new = GitCommand::new(["ls-files", "--others", "--exclude-standard", "-z"]);
            (known.join(), new.run(&root))
        });
        known.map_err(|_| read("a thread has failed"))??;
        let new = new?;
        let new = String::from_utf8_lossy(&new);
        let new = new.split('\0').filter(|path| {
            // One that ends with a slash is a repository of its own.
            let is_file = !path.is_empty() && !path.ends_with('/');
            let size = || root.join(path).symlink_metadata().map(|about| about.len());
            is_file && size().is_ok_and(|size| size <= MAX_NEW_FILE)
        });
        let new: Vec<String> = new.map(ToOwned::to_owned).collect();
        if !new.is_empty() {
            skip_refusals(self.aside(add("--all").paths(&new)))?;
        }
        let tree = self.aside(GitCommand::new(["write-tree"]))?;
        id(&tree).ok_or_else(|| read("Git returned no tree"))
    }

    /// Takes `step` back, or returns [`Error::Outdated`] and changes nothing when the repository
    /// is not where the step has left it.
    pub fn revert(&self, step: &Step) -> Result<()> {
        if let Some((index, files)) = step.about_files() {
            return self.revert_files(index, files);
        }
        let repo = self.gix();
        if !step.is_current(&self.refs()?) || self.progress().is_some() != step.paused.after {
            return Err(Error::Outdated);
        }
        if step.needed().iter().any(|id| !repo.has_object(id)) {
            return Err(Error::CleanedUp);
        }
        // When settings were changed since, the commands below still bring back what matters.
        let has_config = match &step.config {
            Some(config) => self.config()? == config.after,
            None => false,
        };
        let is_only_config = step.names.before == step.names.after
            && step.server.is_empty()
            && step.stashes.is_none()
            && step.state.is_none();
        if step.config.is_some() && !has_config && is_only_config {
            return Err(Error::Outdated);
        }

        let run = |commands: Vec<GitCommand>| -> Result<()> {
            for command in commands {
                command.run(&self.root())?;
            }
            Ok(())
        };
        // A server can refuse, so it comes first.
        run(step.server_commands())?;
        // Before the branches: one that is checked out cannot go.
        for place in step.worktrees.iter().filter(|one| one.before.is_none()) {
            if let Some(place) = &place.after {
                self.remove_worktree(place)?;
            }
        }
        match &step.state {
            Some(state) => {
                self.restore_files(&state.after, &state.before)?;
                run(step.name_commands())?;
                self.restore_notes(state.before.notes)?;
            }
            None => run(step.careful_commands()?)?,
        }
        run(step.remote_commands())?;
        for place in step.worktrees.iter().filter(|one| one.after.is_none()) {
            if let Some(place) = &place.before {
                self.restore_worktree(place)?;
            }
        }
        if let Some(stashes) = &step.stashes {
            self.restore_stashes(&stashes.after, &stashes.before)?;
        }
        if let Some(config) = step.config.as_ref().filter(|_| has_config) {
            replace(&repo.common_dir().join("config"), &config.before)?;
        }
        Ok(())
    }

    /// Only when nothing is in there that would be lost, except what the step knows about.
    fn remove_worktree(&self, place: &Place) -> Result<()> {
        let command = GitCommand::new(["worktree", "remove"]);
        let path = Path::new(&place.path);
        if !path.is_dir() || Self::discover(path)?.status()?.is_clean() {
            command.arg(&place.path).run(&self.root())?;
            return Ok(());
        }
        let now = Self::discover(path)?.state()?;
        let is_known = place
            .state
            .is_some_and(|known| (known.entries, known.tree) == (now.entries, now.tree));
        if !is_known {
            let path = place.path.clone();
            return Err(Error::WorktreeInUse { path });
        }
        command.arg("--force").arg(&place.path).run(&self.root())?;
        Ok(())
    }

    fn restore_worktree(&self, place: &Place) -> Result<()> {
        let command = GitCommand::new(["worktree", "add", "--quiet"]);
        let command = match &place.head {
            Head::Branch { name, .. } => command.arg(&place.path).arg(name),
            Head::Detached { id } => command.arg("--detach").arg(&place.path).arg(id.to_string()),
            Head::Unborn { name } => command.args(["--orphan", "-b", name, &place.path]),
        };
        command.run(&self.root())?;
        if let Some(then) = &place.state {
            let there = Self::discover(&place.path)?;
            there.restore_files(&there.state()?, then)?;
            there.restore_notes(then.notes)?;
        }
        Ok(())
    }

    /// Files and index. Files that were edited since stay, unless the step was about them: then
    /// nothing happens at all.
    fn restore_files(&self, now: &State, then: &State) -> Result<()> {
        if self.entries()? != now.entries {
            return Err(Error::Outdated);
        }
        let repo = self.gix();
        let place = repo.index_path();
        // The lock of Git: no other command works with the index meanwhile.
        let lock = Lock::take(&place)?;
        let index = std::fs::read(&place).ok();
        self.files_as_tree(index.as_deref())?;
        let turn = GitCommand::new(["read-tree", "-m", "-u"])
            .arg(now.tree.to_string())
            .arg(then.tree.to_string());
        match self.aside(turn) {
            Ok(_) => {}
            Err(Error::Command { .. }) => return Err(Error::Outdated),
            Err(error) => return Err(error),
        }
        match then.index {
            Some(id) => lock.write(&repo.find_blob(id).map_err(read)?.data)?,
            None => {
                remove(&place)?;
                drop(lock);
            }
        }
        // The dates in there are from before. It reports changed files as a failure.
        let _ = GitCommand::new(["update-index", "-q", "--refresh"]).run(&self.root());
        Ok(())
    }

    fn restore_notes(&self, notes: ObjectId) -> Result<()> {
        let repo = self.gix();
        let dir = repo.git_dir();
        for name in NOTES {
            remove(&dir.join(name))?;
        }
        let notes = repo.find_blob(notes).map_err(read)?;
        for (name, bytes) in unpacked(&notes.data) {
            let place = dir.join(name);
            if let Some(dir) = place.parent() {
                std::fs::create_dir_all(dir).map_err(read)?;
            }
            std::fs::write(place, bytes).map_err(read)?;
        }
        Ok(())
    }

    /// Git only adds and removes at the top of the list. Newest first.
    fn restore_stashes(&self, now: &[Stash], then: &[Stash]) -> Result<()> {
        let mut pairs = now.iter().rev().zip(then.iter().rev());
        let same = pairs.by_ref().take_while(|(one, other)| one.id == other.id);
        let same = same.count();
        let root = self.root();
        for _ in same..now.len() {
            GitCommand::new(["stash", "drop", "--quiet", "stash@{0}"]).run(&root)?;
        }
        for stash in then[..then.len() - same].iter().rev() {
            GitCommand::new(["stash", "store", "--quiet"])
                .arg(format!("--message={}", stash.message))
                .arg(stash.id.to_string())
                .env("GIT_COMMITTER_DATE", format!("@{} +0000", stash.time))
                .run(&root)?;
        }
        Ok(())
    }

    /// What can be taken back here, also from the last time RGit was open.
    pub fn journal(&self) -> Journal {
        let saved = std::fs::read(self.gix().git_dir().join(JOURNAL)).ok();
        // One from a newer version may look different. Then the list begins anew.
        let journal = saved.and_then(|saved| serde_json::from_slice::<Journal>(&saved).ok());
        match (journal, self.refs()) {
            (Some(journal), Ok(refs)) => journal.checked(&refs),
            _ => Journal::default(),
        }
    }

    pub fn keep_journal(&self, journal: &Journal) -> Result<()> {
        let place = self.gix().git_dir().join(JOURNAL);
        if let Some(dir) = place.parent() {
            std::fs::create_dir_all(dir).map_err(read)?;
        }
        replace(&place, &serde_json::to_vec(journal).map_err(read)?)
    }
}

/// Git says no to single files and goes on with the others.
pub(crate) fn skip_refusals(result: Result<Vec<u8>>) -> Result<()> {
    match result {
        Ok(_) | Err(Error::Command { .. }) => Ok(()),
        Err(error) => Err(error),
    }
}

/// The new index, until it takes the place of the old one.
struct Lock {
    file: Option<std::fs::File>,
    lock: PathBuf,
    place: PathBuf,
}

impl Lock {
    fn take(place: &Path) -> Result<Self> {
        let mut lock = place.as_os_str().to_owned();
        lock.push(".lock");
        let lock = PathBuf::from(lock);
        let file = std::fs::File::create_new(&lock).map_err(|error| match error.kind() {
            std::io::ErrorKind::AlreadyExists => Error::Busy,
            _ => read(error),
        })?;
        Ok(Self {
            file: Some(file),
            lock,
            place: place.to_owned(),
        })
    }

    fn write(mut self, bytes: &[u8]) -> Result<()> {
        if let Some(mut file) = self.file.take() {
            file.write_all(bytes).map_err(read)?;
        }
        std::fs::rename(&self.lock, &self.place).map_err(read)
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // Windows removes only what is closed. After `write` there is nothing left to remove.
        self.file = None;
        let _ = std::fs::remove_file(&self.lock);
    }
}

/// Writes the whole file or nothing.
pub(crate) fn replace(place: &Path, bytes: &[u8]) -> Result<()> {
    let mut beside = place.as_os_str().to_owned();
    beside.push(".rgit");
    std::fs::write(&beside, bytes).map_err(read)?;
    std::fs::rename(&beside, place).map_err(read)
}

fn remove(path: &Path) -> Result<()> {
    let removed = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match removed {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(read(error)),
        _ => Ok(()),
    }
}

/// The files at `name`, which may be a folder. Names have slashes on every system.
fn collect(dir: &Path, name: &Path, files: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    let place = dir.join(name);
    if place.is_dir() {
        let mut inside = Vec::new();
        for entry in std::fs::read_dir(&place).map_err(read)? {
            inside.push(name.join(entry.map_err(read)?.file_name()));
        }
        inside.sort();
        for name in inside {
            collect(dir, &name, files)?;
        }
    } else if place.is_file() {
        let name = name.to_string_lossy().replace('\\', "/");
        files.push((name, std::fs::read(place).map_err(read)?));
    }
    Ok(())
}

/// Each file as its name, its length and its content.
fn packed(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut all = Vec::new();
    for (name, bytes) in files {
        all.extend_from_slice(format!("{name}\0{}\0", bytes.len()).as_bytes());
        all.extend_from_slice(bytes);
    }
    all
}

fn unpacked(mut all: &[u8]) -> Vec<(String, &[u8])> {
    let mut files = Vec::new();
    let word = |all: &mut &[u8]| -> Option<String> {
        let end = all.iter().position(|byte| *byte == 0)?;
        let word = String::from_utf8_lossy(&all[..end]).into_owned();
        *all = &all[end + 1..];
        Some(word)
    };
    while let Some(name) = word(&mut all) {
        let length = word(&mut all).and_then(|length| length.parse().ok());
        let Some((bytes, rest)) = length.and_then(|length| all.split_at_checked(length)) else {
            break;
        };
        files.push((name, bytes));
        all = rest;
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_unpacked_as_they_were() {
        let files = [
            ("MERGE_HEAD".to_owned(), b"abc\n".to_vec()),
            ("rebase-merge/empty".to_owned(), Vec::new()),
            ("rebase-merge/odd".to_owned(), vec![0, 1, 0, 255]),
        ];
        let all = packed(&files);
        let found = unpacked(&all)
            .into_iter()
            .map(|(name, bytes)| (name, bytes.to_vec()));
        assert_eq!(found.collect::<Vec<_>>(), files);
        assert!(unpacked(&all[..all.len() - 1]).len() < files.len());
    }
}
