//! A second folder for the same repository: where it goes, and what is said about the others.

use std::path::{Path, PathBuf};

use gpui_kit::{App, SharedString, Window};
use rgit_core::{Head, Operation, Worktree, WorktreeFrom};

use crate::{
    dialogs::{self, Field, Questions},
    repository::folder_name,
};

/// Beside the main folder, named after both, like `shop-feature-login`.
fn beside(main: &Path, branch: &str) -> PathBuf {
    let branch: String = branch
        .chars()
        .map(|c| if r#"/\:*?"<>|"#.contains(c) { '-' } else { c })
        .collect();
    let name = format!("{}-{branch}", folder_name(main));
    main.parent().unwrap_or(main).join(name)
}

/// What stands beside the name of the folder.
pub fn about(worktree: &Worktree) -> SharedString {
    if worktree.is_missing {
        return "missing".into();
    }
    match &worktree.head {
        Head::Branch { name, .. } | Head::Unborn { name } => name.clone().into(),
        Head::Detached { id } => id.to_hex_with_len(7).to_string().into(),
    }
}

pub fn ask(
    main: PathBuf,
    branch: Option<String>,
    from: WorktreeFrom,
    run: impl Fn(Operation, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let folder =
        |value: String| Field::new("Folder", "Beside this one, named after the branch", value);
    let (title, fields) = match &branch {
        Some(branch) => (
            format!("Open {branch} in a new worktree"),
            vec![folder(beside(&main, branch).display().to_string())],
        ),
        None => (
            "New worktree".to_owned(),
            vec![
                Field::new("Name of the new branch", "feature/name", ""),
                folder(String::new()),
            ],
        ),
    };
    let questions = Questions {
        fields,
        ..Questions::default()
    };
    let submit = move |answers: &dialogs::Answers, window: &mut Window, cx: &mut App| {
        let (branch, folder) = match &branch {
            Some(branch) => (branch.clone(), answers.text(0)),
            None => {
                let branch = answers.required(0, "Enter a name.")?;
                (branch.replace(' ', "-"), answers.text(1))
            }
        };
        let path = if folder.is_empty() {
            beside(&main, &branch)
        } else if Path::new(folder).is_absolute() {
            PathBuf::from(folder)
        } else {
            return Err("Enter the whole path of the folder.".into());
        };
        let add = Operation::AddWorktree {
            path: path.to_string_lossy().into_owned(),
            branch,
            from: from.clone(),
        };
        run(add, window, cx);
        Ok(())
    };
    dialogs::ask(title, "Create worktree", questions, submit, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_named_after_the_branch() {
        let place = beside(Path::new("/work/shop"), "feature/log in");
        assert_eq!(place, Path::new("/work/shop-feature-log in"));
    }
}
