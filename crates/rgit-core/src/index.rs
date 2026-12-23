//! What the next commit will contain.

use std::fmt::Write as _;

use gix::ObjectId;

use crate::{
    Error, GitCommand, Operation, Planned, PlannedAction, Repo, Result, StageLines, Step,
    diff::Working,
    error::read,
    journal::{Files, Trees},
    operation::{PLAN, restore},
};

/// A file with nothing in it: what a new file is compared with.
const NO_MODE: &str = "100644";

impl Repo {
    /// The index as a tree. `None` while it has conflicts: then there is no such tree.
    pub(crate) fn index_tree(&self) -> Result<Option<ObjectId>> {
        match GitCommand::new(["write-tree"]).run(&self.root()) {
            Ok(output) => Ok(id(&output)),
            Err(Error::Command { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// `before` is the index as a tree, when it can be one. Only then there is a step.
    pub(crate) fn perform_on_files(
        &self,
        operation: &Operation,
        before: Option<ObjectId>,
    ) -> Result<Option<Step>> {
        let mut files = None;
        match operation {
            Operation::StageLines(lines) => self.stage_lines(lines)?,
            Operation::Discard { .. } | Operation::RestoreFile { .. } => {
                let (paths, source) = match operation {
                    Operation::RestoreFile { path, commit } => {
                        (vec![path.clone()], commit.to_string())
                    }
                    Operation::Discard { paths } => (paths.clone(), self.head_tree()?),
                    _ => return Ok(None),
                };
                let root = self.root();
                GitCommand::literal(["add", "--all"])
                    .paths(&self.existing(&paths)?)
                    .run(&root)?;
                let saved = self.index_tree()?;
                // `restore` wants every path to exist on one of the two sides. A file that was
                // staged as new and then deleted is on neither, and is already gone.
                let mut found = paths.clone();
                let mut error = None;
                found.retain(|path| {
                    root.join(path).symlink_metadata().is_ok()
                        || self.is_in_tree(&source, path).unwrap_or_else(|reason| {
                            error = Some(reason);
                            true
                        })
                });
                if let Some(error) = error {
                    return Err(error);
                }
                if !found.is_empty()
                    && let Err(error) = restore(&source, &found).run(&root)
                {
                    // Another program may hold a file. Then nothing is discarded at all.
                    if let Some(saved) = saved {
                        let _ = restore(&saved.to_string(), &found).run(&root);
                    }
                    if let Some(before) = before {
                        self.read_tree(before)?;
                    }
                    return Err(error);
                }
                files = saved.zip(self.index_tree()?).map(|(before, after)| Files {
                    paths: paths.clone(),
                    found,
                    trees: Trees { before, after },
                });
            }
            operation => {
                for command in operation.commands()? {
                    command.run(&self.root())?;
                }
            }
        }
        let trees = before
            .zip(self.index_tree()?)
            .map(|(before, after)| Trees { before, after });
        let is_paused = self.progress().is_some();
        Ok(trees.and_then(|trees| Step::of_files(operation, trees, files, is_paused)))
    }

    pub(crate) fn revert_files(&self, trees: &Trees, files: Option<&Files>) -> Result<()> {
        if self.index_tree()? != Some(trees.after) {
            return Err(Error::Outdated);
        }
        let root = self.root();
        if let Some(Files {
            paths,
            found,
            trees,
        }) = files
        {
            // Includes what was edited since, so the comparison below notices it.
            GitCommand::literal(["add", "--all", "--ignore-errors"])
                .paths(&self.existing(paths)?)
                .run(&root)?;
            if self.index_tree()? != Some(trees.after) {
                self.read_tree(trees.after)?;
                return Err(Error::Outdated);
            }
            if !found.is_empty() {
                restore(&trees.before.to_string(), found).run(&root)?;
            }
        }
        self.read_tree(trees.before)
    }

    pub(crate) fn read_tree(&self, tree: ObjectId) -> Result<()> {
        let root = self.root();
        GitCommand::new(["read-tree"])
            .arg(tree.to_string())
            .run(&root)?;
        // Compares dates and sizes once, or every later status would read all files again. It
        // reports changed files as a failure.
        let _ = GitCommand::new(["update-index", "-q", "--refresh"]).run(&root);
        Ok(())
    }

    fn is_in_tree(&self, tree: &str, path: &str) -> Result<bool> {
        let command = GitCommand::literal(["ls-tree", "-z", tree, "--", path]);
        Ok(!command.run(&self.root())?.is_empty())
    }

    /// A file that is deleted on disk and in the index is nothing `git add` can find.
    fn existing(&self, paths: &[String]) -> Result<Vec<String>> {
        let mut existing = Vec::new();
        for path in paths {
            if self.root().join(path).symlink_metadata().is_ok() || self.is_tracked(path)? {
                existing.push(path.clone());
            }
        }
        Ok(existing)
    }

    /// What `HEAD` names, or the empty tree before the first commit.
    pub(crate) fn head_tree(&self) -> Result<String> {
        match self.head_id() {
            Some(id) => Ok(id.to_string()),
            None => {
                let command = GitCommand::new(["hash-object", "-t", "tree", "-w", "--stdin"]);
                let tree = id(&command.input("").run(&self.root())?);
                tree.map(|tree| tree.to_string())
                    .ok_or_else(|| read("Git returned no tree"))
            }
        }
    }

    /// Writes a version of the file that is neither on disk nor in `HEAD` into the index.
    fn stage_lines(&self, lines: &StageLines) -> Result<()> {
        let root = self.root();
        let path = &lines.path;
        if !self.is_tracked(path)? {
            // A new file is known from now on, with none of its lines.
            GitCommand::literal(["add", "--intent-to-add", "--"])
                .arg(path)
                .run(&root)?;
        }
        let working = Working::read(self, path, lines.from.as_deref())?;
        if lines.seen != 0 && working.seen() != lines.seen {
            return Err(Error::Outdated);
        }
        let old_path = lines.from.as_ref().unwrap_or(path);
        let base = self
            .head_id()
            .and_then(|head| {
                let command =
                    GitCommand::new(["cat-file", "blob"]).arg(format!("{head}:{old_path}"));
                command.run(&root).ok()
            })
            .unwrap_or_default();
        let partial = working.apply(&base, |_, old, new, is_staged| {
            // A changed line has exactly one of the two numbers.
            let is_chosen = match (old, new) {
                (None, Some(new)) => lines.added.contains(&new),
                (Some(old), _) => lines.removed.contains(&old),
                (None, None) => false,
            };
            if is_chosen { lines.include } else { is_staged }
        });
        let whole = |operation: Operation| -> Result<()> {
            for command in operation.commands()? {
                command.run(&root)?;
            }
            Ok(())
        };
        let paths = vec![path.clone()];
        if partial.left == 0 {
            return whole(Operation::Stage { paths });
        }
        // A renamed file stays renamed, also without any of its changed lines.
        if partial.kept == 0 && lines.from.is_none() {
            return whole(Operation::Unstage { paths });
        }
        let blob = GitCommand::new(["hash-object", "-w", "--stdin"])
            .input(partial.content)
            .run(&root)?;
        let blob = id(&blob).ok_or_else(|| read("Git returned no object"))?;
        let entry = GitCommand::literal(["ls-files", "--stage", "-z", "--"])
            .arg(path)
            .run(&root)?;
        let entry = String::from_utf8_lossy(&entry);
        let mode = entry.split(' ').next().filter(|mode| mode.len() == 6);
        let mode = mode.unwrap_or(NO_MODE);
        GitCommand::new(["update-index", "--add", "-z", "--index-info"])
            .input(format!("{mode} {blob}\t{path}\0"))
            .run(&root)?;
        Ok(())
    }

    /// Leaves the plan where the `sequence.editor` of [`Operation::Rearrange`] finds it.
    pub(crate) fn write_plan(&self, plan: &[Planned]) -> Result<()> {
        let dir = self.gix().git_dir().join("rgit");
        std::fs::create_dir_all(&dir).map_err(read)?;
        let mut text = String::new();
        for (ix, Planned { commit, action }) in plan.iter().enumerate() {
            let verb = match action {
                PlannedAction::Keep | PlannedAction::Reword(_) => "pick",
                PlannedAction::Squash => "squash",
                PlannedAction::Fixup => "fixup",
                PlannedAction::Drop => "drop",
            };
            let _ = writeln!(text, "{verb} {commit}");
            if let PlannedAction::Reword(message) = action {
                std::fs::write(dir.join(format!("message-{ix}")), message).map_err(read)?;
                let _ = writeln!(
                    text,
                    "exec git commit --amend --quiet --only --allow-empty \
                     --file=\"$(git rev-parse --git-path rgit/message-{ix})\""
                );
            }
        }
        let file = self.gix().git_dir().join(PLAN);
        std::fs::write(file, text).map_err(read)
    }
}

pub(crate) fn id(output: &[u8]) -> Option<ObjectId> {
    std::str::from_utf8(output).ok()?.trim().parse().ok()
}
