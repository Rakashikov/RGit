//! Conflicts that a merge would have, found out without merging anything.

use std::{
    collections::HashMap,
    fmt::Write as _,
    hash::{BuildHasher as _, Hasher as _, RandomState},
    path::PathBuf,
};

use gix::ObjectId;

use crate::{GitCommand, Repo, Result, error::read};

/// The files in which a merge would stop, for every branch it was asked for.
pub type Forecast = Vec<(ObjectId, Vec<String>)>;

/// A file both sides have changed, and who was the last to do so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clash {
    pub path: String,
    pub ours: Option<Touch>,
    pub theirs: Option<Touch>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Touch {
    pub id: ObjectId,
    pub author: String,
    /// In seconds since the Unix epoch.
    pub time: i64,
    pub summary: String,
}

/// A folder for the files a trial makes. It goes when the trial is over.
pub(crate) struct Trial(PathBuf);

impl Trial {
    pub fn new() -> std::io::Result<Self> {
        // A name nobody else has. A folder that is there already is an error.
        let name = RandomState::new().build_hasher().finish();
        let path = std::env::temp_dir().join(format!("rgit-trial-{name:016x}"));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        // What stays in the folder for temporary files harms nobody.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    /// Tries to merge each of `others` into `head`, and tells in which files that would stop. An
    /// empty list is a merge without conflicts. Branches that cannot be merged at all are left
    /// out. The repository does not change. Needs Git 2.40.
    pub fn forecast(&self, head: ObjectId, others: &[ObjectId]) -> Result<Forecast> {
        let mut forecast = Vec::with_capacity(others.len());
        let mut tried = Vec::new();
        let mut pairs = String::new();
        let mut repo = self.gix();
        repo.object_cache_size_if_unset(16 * 1024 * 1024);
        // Shared by all of them: most of the history is the same, and is read only once.
        let cache = repo.commit_graph_if_enabled().map_err(read)?;
        let mut graph = repo.revision_graph(cache.as_ref());
        for other in others {
            let bases = repo.merge_bases_many_with_graph(head, &[*other], &mut graph);
            match &*bases.map_err(read)? {
                // Without a common commit Git refuses.
                [] => {}
                // One contains the other: there is nothing to disagree about.
                [base] if *base == head || *base == *other => forecast.push((*other, Vec::new())),
                [base] => {
                    tried.push(*other);
                    // Git need not look for it again.
                    let _ = writeln!(pairs, "{base} -- {head} {other}");
                }
                // Git first merges these with each other.
                _ => {
                    tried.push(*other);
                    let _ = writeln!(pairs, "{head} {other}");
                }
            }
        }
        if tried.is_empty() {
            return Ok(forecast);
        }
        // The merged files go to a folder of their own, so that the repository does not grow.
        let trial = Trial::new().map_err(read)?;
        let command =
            GitCommand::new(["merge-tree", "--stdin", "--name-only", "--no-messages"]).input(pairs);
        let output = self.on_trial(command, &trial).run(&self.root())?;
        forecast.extend(tried.into_iter().zip(parse(&output)));
        Ok(forecast)
    }

    /// What the command writes goes into the folder of the trial, and it changes nothing here.
    pub(crate) fn on_trial(&self, command: GitCommand, trial: &Trial) -> GitCommand {
        let repo = self.gix();
        let command = command
            .env("GIT_OBJECT_DIRECTORY", trial.0.to_string_lossy())
            .env(
                "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                repo.objects.store_ref().path().to_string_lossy(),
            );
        self.unasked(command)
    }

    /// For a merge that nobody has asked for.
    pub(crate) fn unasked(&self, command: GitCommand) -> GitCommand {
        // Nothing is loaded for it.
        let command = command.env("GIT_NO_LAZY_FETCH", "1");
        // A tool of the user that merges files may do anything, and here it would run unasked.
        // Without the attributes nothing leads to it.
        if self.has_merge_tools() {
            let nothing = ObjectId::empty_tree(self.gix().object_hash());
            command.env("GIT_ATTR_SOURCE", nothing.to_string())
        } else {
            command
        }
    }

    fn has_merge_tools(&self) -> bool {
        let repo = self.gix();
        let config = repo.config_snapshot();
        let mut tools = config
            .plumbing()
            .sections_by_name("merge")
            .into_iter()
            .flatten();
        tools.any(|tool| tool.value("driver").is_some())
    }

    /// Who has changed these files last, on both sides of a merge.
    pub fn clashes(&self, head: ObjectId, other: ObjectId, paths: &[String]) -> Result<Vec<Clash>> {
        let repo = self.gix();
        let Some(base) = repo.merge_base(head, other).map_err(read)? else {
            return Ok(Vec::new());
        };
        let base = base.detach();
        let mut ours = self.last_touches(base, head, paths)?;
        let mut theirs = self.last_touches(base, other, paths)?;
        let clashes = paths.iter().map(|path| Clash {
            path: path.clone(),
            ours: ours.remove(path),
            theirs: theirs.remove(path),
        });
        Ok(clashes.collect())
    }

    fn last_touches(
        &self,
        base: ObjectId,
        tip: ObjectId,
        paths: &[String],
    ) -> Result<HashMap<String, Touch>> {
        let output = GitCommand::literal(["log", "-z", "--name-only", "--no-renames"])
            .arg("--format=%x01%H%x00%an%x00%at%x00%s%x00")
            .arg(format!("{base}..{tip}"))
            .arg("--")
            .args(paths.iter().cloned())
            .run(&self.root())?;
        let text = String::from_utf8_lossy(&output);
        let mut touches = HashMap::new();
        for commit in text.split('\u{1}').skip(1) {
            let mut fields = commit.split('\0');
            let mut next = || fields.next().unwrap_or_default();
            let (id, author, time, summary) = (next(), next(), next(), next());
            let Ok(id) = id.parse() else { continue };
            let touch = Touch {
                id,
                author: author.to_owned(),
                time: time.parse().unwrap_or_default(),
                summary: summary.to_owned(),
            };
            for path in fields.map(|path| path.trim_start_matches('\n')) {
                // The newest commit comes first.
                if !path.is_empty() && !touches.contains_key(path) {
                    touches.insert(path.to_owned(), touch.clone());
                }
            }
        }
        Ok(touches)
    }
}

/// For each merge `0` for conflicts or `1`, the tree, the files, and an empty field.
fn parse(output: &[u8]) -> Vec<Vec<String>> {
    let mut merges = Vec::new();
    let mut fields = output.split(|byte| *byte == 0);
    while let (Some(state), Some(_tree)) = (fields.next(), fields.next()) {
        let files = fields.by_ref().take_while(|field| !field.is_empty());
        let files = files.map(|path| String::from_utf8_lossy(path).into_owned());
        let files: Vec<_> = files.collect();
        merges.push(if state == b"0" { files } else { Vec::new() });
    }
    merges
}
