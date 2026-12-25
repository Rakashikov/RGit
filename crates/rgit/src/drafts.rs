//! Remarks on a pull request that wait to be sent together. They are kept when RGit is closed.

use rgit_core::{ObjectId, Repo};
use rgit_hosting::{Place, Remark, Thread};
use serde::{Deserialize, Serialize};

/// So many requests can wait at once. The oldest one goes first.
pub const KEPT: usize = 30;
/// What the thread of a draft is known by begins with this. No service has such names.
const SIGN: &str = "draft ";

/// What was written about one version of a request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    /// The page of the project: numbers are only good for one.
    pub project: String,
    pub number: u64,
    /// The lines are those of this version.
    pub base: String,
    pub head: String,
    pub remarks: Vec<Note>,
    /// What was to be said about the whole, when it could not be sent.
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    pub id: u64,
    pub path: String,
    pub from: Option<String>,
    /// Without any number the line is not there any more.
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

impl Note {
    pub fn place(&self) -> Place {
        Place {
            path: self.path.clone(),
            from: self.from.clone(),
            old: self.old,
            new: self.new,
        }
    }

    pub fn has_line(&self) -> bool {
        self.old.or(self.new).is_some()
    }

    /// It looks like the other remarks, with a sign that it was not sent.
    fn thread(&self) -> Thread {
        Thread {
            id: format!("{SIGN}{}", self.id),
            place: Some(self.place()),
            is_resolved: false,
            key: None,
            can_reply: false,
            remarks: vec![Remark {
                author: "Not sent yet".to_owned(),
                text: self.text.clone(),
                time: 0,
            }],
        }
    }
}

/// The number of the draft that is shown as this thread.
pub fn id_of(thread: &Thread) -> Option<u64> {
    thread.id.strip_prefix(SIGN)?.parse().ok()
}

impl Draft {
    pub fn is_about(&self, base: ObjectId, head: ObjectId) -> bool {
        let is = |name: &str, id: ObjectId| name.parse().is_ok_and(|known: ObjectId| known == id);
        is(&self.base, base) && is(&self.head, head)
    }

    pub fn threads(&self) -> impl Iterator<Item = Thread> {
        self.remarks.iter().map(Note::thread)
    }

    pub fn add(&mut self, place: Place, text: String) {
        let last = self.remarks.iter().map(|note| note.id).max();
        self.remarks.push(Note {
            id: last.map_or(1, |last| last + 1),
            path: place.path,
            from: place.from,
            old: place.old,
            new: place.new,
            text,
        });
    }

    /// The summary to begin with: what could not be sent, and remarks that have lost their line.
    pub fn summary(&self) -> String {
        let lost = self.remarks.iter().filter(|note| !note.has_line());
        let lost = lost.map(|note| format!("`{}`: {}", note.path, note.text));
        let parts = std::iter::once(self.text.clone()).chain(lost);
        let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
        parts.join("\n\n")
    }

    /// The same remarks at the same lines of another version. Blocks.
    pub fn follow(mut self, repo: &Repo, base: ObjectId, head: ObjectId) -> Self {
        let known = |name: &str| name.parse::<ObjectId>().ok();
        let follow = |path: &str, line: Option<u32>, from: Option<ObjectId>, to: ObjectId| {
            let lines = repo.follow(path, &[line?], from?, to);
            lines
                .inspect_err(|error| tracing::warn!(%error, "where has the line gone?"))
                .ok()?
                .pop()?
        };
        let (old_base, old_head) = (known(&self.base), known(&self.head));
        for note in &mut self.remarks {
            let before = note.from.as_deref().unwrap_or(&note.path);
            let old = follow(before, note.old, old_base, base);
            let new = follow(&note.path, note.new, old_head, head);
            // A line that is still in the file is known by its new number.
            let is_there = note.new.is_none() || new.is_some();
            (note.old, note.new) = (old.filter(|_| is_there), new);
        }
        self.base = base.to_string();
        self.head = head.to_string();
        self
    }
}
