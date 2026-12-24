//! Which earlier commit a change belongs to: the commits that can take it, as a list to search.

use std::collections::HashSet;

use gpui_kit::{
    App, Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window,
    assets::IconName, component::ActiveTheme as _, div,
};
use rgit_core::{Commit, ObjectId, Operation};

use crate::{
    actions::Perform,
    palette::{self, Entry, entry},
    repository::Repository,
    theme,
};

/// Older ones are rarely meant, and rewriting so many takes long.
const OFFERED: usize = 200;

/// Files on their way to a commit.
#[derive(Clone)]
pub struct DraggedFiles {
    pub paths: std::rc::Rc<[String]>,
    pub label: SharedString,
}

impl Render for DraggedFiles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        div()
            .px_2()
            .py_1()
            .rounded(theme::CHIP_RADIUS)
            .border_1()
            .border_color(colors.input)
            .bg(colors.popover)
            .text_sm()
            .child(self.label.clone())
    }
}

/// A merge cannot be rewritten, and neither can what is not in the current branch.
pub fn can_take(commit: &Commit) -> bool {
    commit.is_current && commit.parents.len() < 2
}

pub fn add_to(commit: &Commit, paths: Option<Vec<String>>) -> Operation {
    Operation::AddTo {
        commit: commit.id,
        base: commit.parents.first().copied(),
        paths,
    }
}

/// The commits down to the first merge, newest first.
pub fn line(repository: &Repository) -> Vec<&Commit> {
    let history = repository.history();
    let head = repository.refs().and_then(|refs| refs.head.id());
    let mut line = Vec::new();
    let mut next = head.and_then(|head| Some((history.row_of(head)?, head)));
    while let Some((row, id)) = next {
        // Parents always stand below their children.
        let found = (row..history.len())
            .find_map(|row| Some((row, history.commit(row).filter(|commit| commit.id == id)?)));
        let Some((row, commit)) = found.filter(|(_, commit)| can_take(commit)) else {
            break;
        };
        line.push(commit);
        next = commit.parents.first().map(|parent| (row + 1, *parent));
        if line.len() == OFFERED {
            break;
        }
    }
    line
}

/// `related` are the commits that have changed the same files: mostly it is one of those.
pub fn open(
    line: &[Commit],
    related: &HashSet<ObjectId>,
    paths: &Option<Vec<String>>,
    window: &mut Window,
    cx: &mut App,
) {
    let entries = |is_related: bool| -> Vec<Entry> {
        let commits = line.iter();
        let commits = commits.filter(|commit| related.contains(&commit.id) == is_related);
        commits
            .map(|commit| {
                let short = commit.id.to_hex_with_len(7);
                let pushed = if commit.is_published {
                    " (already pushed)"
                } else {
                    ""
                };
                entry(
                    format!("{short}  {}{pushed}", commit.summary),
                    IconName::GitCommitHorizontal,
                    Perform(add_to(commit, paths.clone())),
                )
            })
            .collect()
    };
    let groups = vec![
        ("Has changed the same files", entries(true)),
        ("Other commits", entries(false)),
    ];
    palette::choose("Which commit do the changes belong to?", groups, window, cx);
}
