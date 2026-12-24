//! Repositories inside this one. Git keeps only the commit each of them should be at.

use std::{collections::HashMap, path::PathBuf};

use gix::ObjectId;

use crate::{GitCommand, Repo, Result, error::read};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    /// Relative to the root, with forward slashes.
    pub path: String,
    /// The same on this computer.
    pub folder: PathBuf,
    /// As it is written down. It may be relative to the address of this repository.
    pub url: Option<String>,
    /// The commit it should be at, as the next commit will say.
    pub wanted: ObjectId,
    /// The one it is at. `None` when its files were never fetched.
    pub there: Option<ObjectId>,
}

impl Module {
    pub fn is_loaded(&self) -> bool {
        self.there.is_some()
    }

    pub fn is_moved(&self) -> bool {
        self.there.is_some_and(|there| there != self.wanted)
    }
}

impl Repo {
    pub fn modules(&self) -> Result<Vec<Module>> {
        let root = self.root();
        let repo = self.gix();
        if !root.join(".gitmodules").is_file() || !repo.index_path().exists() {
            return Ok(Vec::new());
        }
        let index = repo.open_index().map_err(read)?;
        let links = index.entries().iter();
        let links = links.filter(|entry| entry.mode == gix::index::entry::Mode::COMMIT);
        let links: Vec<_> = links
            // In a conflict there are up to three. The first one names it.
            .map(|entry| (entry.path(&index).to_string(), entry.id))
            .collect();
        if links.is_empty() {
            return Ok(Vec::new());
        }
        let urls = module_urls(&root);
        let mut modules: Vec<Module> = links
            .into_iter()
            .map(|(path, wanted)| Module {
                folder: self.folder(&path),
                url: urls.get(&path).cloned(),
                there: gix::open(root.join(&path))
                    .ok()
                    .and_then(|module| module.head_id().ok().map(gix::Id::detach)),
                path,
                wanted,
            })
            .collect();
        modules.dedup_by(|a, b| a.path == b.path);
        Ok(modules)
    }

    fn folder(&self, path: &str) -> PathBuf {
        let folder = self.root().join(path);
        // With the slashes of this computer.
        std::path::absolute(&folder).unwrap_or(folder)
    }

    /// Commits in submodules that nothing leads to any more once they are updated.
    pub(crate) fn left_in_modules(&self, paths: &[String]) -> Result<usize> {
        let mut count = 0;
        for module in self.modules()? {
            let is_meant = paths.is_empty() || paths.contains(&module.path);
            let Some(there) = module.there.filter(|_| is_meant && module.is_moved()) else {
                continue;
            };
            let inside = Self::discover(&module.folder)?;
            let refs = inside.refs()?;
            if refs.head.branch().is_none() {
                let others = refs.tips().into_iter().filter(|id| *id != there);
                let is_named = refs.branches.iter().any(|branch| branch.id == there)
                    || refs.remotes.iter().any(|branch| branch.id == there)
                    || refs.tags.iter().any(|tag| tag.id == there);
                if !is_named {
                    count += inside.reachable([there], others)?.len();
                }
            }
        }
        Ok(count)
    }
}

/// The address of each submodule, by its path.
fn module_urls(root: &std::path::Path) -> HashMap<String, String> {
    let command = GitCommand::new(["config", "--file", ".gitmodules", "--null", "--list"]);
    let Ok(output) = command.run(root) else {
        return HashMap::new();
    };
    let output = String::from_utf8_lossy(&output);
    let mut known: HashMap<&str, (Option<&str>, Option<&str>)> = HashMap::new();
    for (key, value) in output
        .split('\0')
        .filter_map(|record| record.split_once('\n'))
    {
        let Some((name, field)) = key
            .strip_prefix("submodule.")
            .and_then(|key| key.rsplit_once('.'))
        else {
            continue;
        };
        match field {
            "path" => known.entry(name).or_default().0 = Some(value),
            "url" => known.entry(name).or_default().1 = Some(value),
            _ => {}
        }
    }
    known
        .into_values()
        .filter_map(|(path, url)| Some((path?.to_owned(), url?.to_owned())))
        .collect()
}
