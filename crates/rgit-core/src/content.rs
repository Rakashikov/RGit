use std::ops::Range;

use gix::ObjectId;

use crate::{
    Details, FileChange, FileDiff, GitCommand, LineKind, Repo, Result,
    diff::{PLAIN, parse_changes, parse_diff, split_files},
};

/// What one reading may bring. The rest is read when somebody asks for it.
const MAX_OUTPUT: usize = 8 * 1024 * 1024;

/// All there is to see in a commit. It never changes, so it can be kept.
#[derive(Clone, Debug)]
pub struct Content {
    pub details: Details,
    pub changes: Vec<FileChange>,
    patch: Vec<u8>,
    /// Where each of the changes is in the patch.
    files: Vec<Range<usize>>,
}

#[derive(Debug, Default)]
pub struct Contents {
    pub read: Vec<Content>,
    /// Commits that are too big to be read together with others, and stashes.
    pub apart: Vec<ObjectId>,
}

impl Content {
    /// The same as [`Repo::diff`]. `None` when the commit has not changed the file.
    pub fn diff(&self, path: &str) -> Option<FileDiff> {
        let ix = self.changes.iter().position(|change| change.path == path)?;
        self.nth(ix)
    }

    fn nth(&self, ix: usize) -> Option<FileDiff> {
        Some(parse_diff(self.patch.get(self.files.get(ix)?.clone())?))
    }

    /// The same lines as in [`Repo::sketch`]: one around each change.
    pub fn sketch(&self) -> Vec<(String, FileDiff)> {
        let files = self.changes.iter().enumerate().filter_map(|(ix, change)| {
            let mut diff = self.nth(ix)?;
            for hunk in &mut diff.hunks {
                let changed: Vec<_> = hunk
                    .lines
                    .iter()
                    .map(|line| line.kind != LineKind::Context)
                    .collect();
                let mut ix = 0;
                hunk.lines.retain(|_| {
                    let near = changed.get(ix.max(1) - 1..(ix + 2).min(changed.len()));
                    ix += 1;
                    near.unwrap_or_default().contains(&true)
                });
            }
            Some((change.path.clone(), diff))
        });
        files.collect()
    }

    /// The memory it needs, about.
    pub fn size(&self) -> usize {
        self.patch.len() + self.changes.len() * 200 + 500
    }
}

impl Repo {
    /// Many commits with one start of Git, which takes longer than reading them. The most wanted
    /// ones come first: there is an end to how much is read.
    pub fn contents(&self, ids: &[ObjectId], context: u32) -> Result<Contents> {
        // The new files of a stash are in a commit of their own.
        let (stashes, ids): (Vec<_>, Vec<_>) = ids
            .iter()
            .copied()
            .partition(|id| self.stash_parts(*id).is_some());
        let mut contents = Contents {
            read: Vec::new(),
            apart: stashes,
        };
        if ids.is_empty() {
            return Ok(contents);
        }
        let command = GitCommand::literal(["show", "--format=%x01%H%x01", "-z"])
            .args(["--diff-merges=first-parent", "--raw", "--numstat", "-p"])
            .args(PLAIN)
            .arg(format!("-U{context}"))
            .args(ids.iter().map(ToString::to_string));
        let (output, is_whole) = command.run_up_to(&self.root(), MAX_OUTPUT)?;
        let mut rest = &output[..];
        for (ix, id) in ids.iter().enumerate() {
            let Some(own) = rest.strip_prefix(marker(*id).as_bytes()) else {
                break;
            };
            let next = ids.get(ix + 1).map(|id| marker(*id));
            let end = next.and_then(|next| find(own, next.as_bytes()));
            if end.is_none() && !is_whole {
                // Cut off. Alone it would be read in vain again and again.
                if ix == 0 || own.len() > MAX_OUTPUT / 4 {
                    contents.apart.push(*id);
                }
                break;
            }
            let (own, others) = own.split_at(end.unwrap_or(own.len()));
            rest = others;
            match parse(self.details(*id)?, own) {
                Some(content) => contents.read.push(content),
                None => contents.apart.push(*id),
            }
        }
        Ok(contents)
    }
}

fn marker(id: ObjectId) -> String {
    format!("\u{1}{id}\u{1}\0")
}

fn find(text: &[u8], wanted: &[u8]) -> Option<usize> {
    let first = wanted.first()?;
    let mut from = 0;
    loop {
        from += text.get(from..)?.iter().position(|byte| byte == first)?;
        if text[from..].starts_with(wanted) {
            return Some(from);
        }
        from += 1;
    }
}

/// The list of files, an empty record, and the patch.
fn parse(details: Details, output: &[u8]) -> Option<Content> {
    let output = output.strip_prefix(b"\n").unwrap_or(output);
    let start = find(output, b"\0\0diff --git ").map_or(output.len(), |at| at + 2);
    let (list, patch) = output.split_at(start);
    let changes = parse_changes(list);
    let mut files: Vec<(String, Range<usize>)> = Vec::new();
    let mut at = 0;
    for (name, part) in split_files(patch) {
        let range = at..at + part.len();
        at = range.end;
        match files.last_mut() {
            // A file that has become a link is deleted and created.
            Some((last, before)) if *last == name => before.end = range.end,
            _ => files.push((name, range)),
        }
    }
    // Both lists have the same order. Names in the patch are not always clear.
    (files.len() == changes.len()).then(|| Content {
        details,
        changes,
        patch: patch.to_vec(),
        files: files.into_iter().map(|(_, range)| range).collect(),
    })
}
