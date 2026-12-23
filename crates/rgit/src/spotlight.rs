//! One author stands out in the history: which commits are theirs, and how far the light is.

use std::{collections::HashMap, rc::Rc, sync::Arc};

use gpui_kit::{App, SharedString};

use crate::{motion, repository::History};

/// So many authors are offered. The palette and the menu of a commit know the others.
const OFFERED: usize = 100;

#[derive(Default)]
pub struct Spotlight {
    author: Option<SharedString>,
    /// Still known while the light goes out.
    last: SharedString,
    /// The rows of their commits, in order.
    rows: Rc<Vec<usize>>,
    /// So many rows were looked at.
    seen: usize,
    /// How much the others have stepped back, from 0 to 1.
    part: f32,
}

impl Spotlight {
    pub fn author(&self) -> Option<&SharedString> {
        self.author.as_ref()
    }

    /// Lights up the commits of `author`, or nobody's.
    pub fn set(&mut self, author: Option<SharedString>, history: &History) {
        if let Some(author) = &author {
            self.last = author.clone();
            self.forget();
        }
        self.author = author;
        self.read(history);
    }

    /// The rows are other ones now.
    pub fn forget(&mut self) {
        self.rows = Rc::default();
        self.seen = 0;
    }

    /// Looks at the rows that have come since the last time.
    pub fn read(&mut self, history: &History) {
        let Some(author) = &self.author else {
            return;
        };
        if history.len() < self.seen {
            self.rows = Rc::default();
            self.seen = 0;
        }
        let new = (self.seen..history.len())
            .filter(|row| is_by(history.commit(*row).map(|commit| &commit.author), author));
        let new: Vec<_> = new.collect();
        if !new.is_empty() {
            Rc::make_mut(&mut self.rows).extend(new);
        }
        self.seen = history.len();
    }

    pub fn rows(&self) -> &Rc<Vec<usize>> {
        &self.rows
    }

    /// Their next commit below `row`, or above it. `accepts` leaves out hidden ones.
    pub fn next(
        &self,
        row: Option<usize>,
        is_down: bool,
        accepts: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        let rows = &self.rows;
        let Some(row) = row else {
            return rows.iter().copied().find(|row| accepts(*row));
        };
        if is_down {
            let from = rows.partition_point(|other| *other <= row);
            rows[from..].iter().copied().find(|row| accepts(*row))
        } else {
            let to = rows.partition_point(|other| *other < row);
            rows[..to].iter().rev().copied().find(|row| accepts(*row))
        }
    }

    /// Moves the light on. Returns whether it still has to go on.
    pub fn animate(&mut self, passed: f32, cx: &App) -> bool {
        let wanted = if self.author.is_some() { 1. } else { 0. };
        motion::approach(&mut self.part, wanted, passed, 10., cx)
    }

    /// Whether a commit is in the light, and how strong that is. `None` without a light.
    pub fn on(&self, author: &Arc<str>) -> Option<(bool, f32)> {
        (self.part > 0.).then(|| (is_by(Some(author), &self.last), self.part))
    }

    pub fn part(&self) -> f32 {
        self.part
    }
}

fn is_by(author: Option<&Arc<str>>, name: &str) -> bool {
    author.is_some_and(|author| **author == *name)
}

/// Who has made commits here, and how many. The busiest first.
pub fn authors(history: &History) -> Vec<(SharedString, usize)> {
    let mut counts: HashMap<&Arc<str>, usize> = HashMap::new();
    let commits = history.pages().iter().flat_map(|page| &page.commits);
    for commit in commits {
        *counts.entry(&commit.author).or_default() += 1;
    }
    let mut authors: Vec<_> = counts.into_iter().collect();
    authors.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    authors.truncate(OFFERED);
    let authors = authors.into_iter();
    authors
        .map(|(author, count)| (SharedString::from(author.clone()), count))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_commit_is_found_in_both_directions() {
        let light = Spotlight {
            rows: Rc::new(vec![2, 5, 9]),
            ..Spotlight::default()
        };
        let all = |_| true;
        assert_eq!(light.next(None, true, all), Some(2));
        assert_eq!(light.next(Some(2), true, all), Some(5));
        assert_eq!(light.next(Some(3), false, all), Some(2));
        assert_eq!(light.next(Some(9), true, all), None);
        assert_eq!(light.next(Some(2), true, |row| row != 5), Some(9));
    }
}
