//! Files that are being edited here while somebody else has changed them on another branch.

use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash as _, Hasher as _},
    ops::Range,
    time::{Duration, Instant},
};

use gix::ObjectId;
use similar::{Algorithm, DiffTag, capture_diff_slices_deadline};

use crate::{GitCommand, Refs, Repo, Result, Touch, error::read, tree::blob_at};

/// Work that is older than this was given up, or everybody knows about it.
const RECENT: i64 = 90 * 24 * 60 * 60;
/// Branches that are looked at, and files. Whoever has more has other worries.
const MOST_BRANCHES: usize = 400;
const MOST_FILES: usize = 500;
/// Bigger files are not compared line by line.
const MAX_COMPARED: usize = 4 << 20;
const PATIENCE: Duration = Duration::from_millis(200);

/// Somebody else has changed a file that is not committed here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overlap {
    pub path: String,
    /// Like `origin/topic`.
    pub branch: String,
    /// Their last commit that has changed the file.
    pub touch: Touch,
    /// The same places are changed on both sides: bringing the two together will conflict.
    pub is_same_lines: bool,
}

struct Theirs {
    touch: Touch,
    paths: Vec<String>,
}

impl Repo {
    /// A number for what [`Self::overlaps`] would look at. The same number means the same answer.
    pub fn overlap_mark(&self, refs: &Refs, paths: &[String]) -> u64 {
        let mut hasher = DefaultHasher::new();
        refs.head.id().hash(&mut hasher);
        for tip in &refs.remotes {
            (&tip.name, tip.id).hash(&mut hasher);
        }
        let root = self.root();
        for path in &paths[..paths.len().min(MOST_FILES)] {
            let about = root.join(path).symlink_metadata().ok();
            let about = about.map(|about| (about.len(), about.modified().ok()));
            (path, about).hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Looks for `paths` on the branches of the servers, as far as they were fetched. Commits of
    /// the user are left out, and so is what is in the current branch or in the files already.
    pub fn overlaps(&self, refs: &Refs, paths: &[String]) -> Result<Vec<Overlap>> {
        let Some(head) = refs.head.id() else {
            return Ok(Vec::new());
        };
        let tips: Vec<_> = refs.remotes.iter().take(MOST_BRANCHES).collect();
        let paths = &paths[..paths.len().min(MOST_FILES)];
        if tips.is_empty() || paths.is_empty() {
            return Ok(Vec::new());
        }
        let ids: String = tips.iter().map(|tip| format!("{}\n", tip.id)).collect();
        let commits = self.their_commits(&format!("{ids}^{head}\n"), paths)?;
        if commits.is_empty() {
            return Ok(Vec::new());
        }
        let parents = self.parents(&format!("{ids}^{head}\n"))?;
        let mut branches: Vec<_> = tips
            .into_iter()
            .map(|tip| (tip, ahead(tip.id, &parents)))
            .collect();
        // A commit is on the branch it was made on and on all that contain that one. The smallest
        // is the one people talk about.
        branches.sort_by_key(|(_, ahead)| ahead.len());
        let mut told = HashSet::new();
        let mut overlaps = Vec::new();
        for (tip, ahead) in branches {
            let mut newest: HashMap<&str, &Touch> = HashMap::new();
            for commit in commits.iter().filter(|one| ahead.contains(&one.touch.id)) {
                for path in &commit.paths {
                    newest.entry(path).or_insert(&commit.touch);
                }
            }
            if newest.is_empty() {
                continue;
            }
            let base = self.merge_base(head, tip.id)?;
            for path in paths {
                let Some(touch) = newest.get(path.as_str()) else {
                    continue;
                };
                if !told.insert((path, touch.id)) {
                    continue;
                }
                if let Some(is_same_lines) = self.differs(base, tip.id, path)? {
                    overlaps.push(Overlap {
                        path: path.clone(),
                        branch: tip.name.clone(),
                        touch: (*touch).clone(),
                        is_same_lines,
                    });
                }
            }
        }
        overlaps.sort_by(|one, other| {
            let order = |it: &Overlap| (!it.is_same_lines, -it.touch.time);
            one.path
                .cmp(&other.path)
                .then_with(|| order(one).cmp(&order(other)))
        });
        Ok(overlaps)
    }

    /// The commits of others that change `paths`, newest first.
    fn their_commits(&self, range: &str, paths: &[String]) -> Result<Vec<Theirs>> {
        let me = self.gix().config_snapshot().string("user.email");
        let me = me.map(|me| me.to_string().to_lowercase());
        let oldest = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |now| i64::try_from(now.as_secs()).unwrap_or(i64::MAX))
            - RECENT;
        let output = GitCommand::literal(["log", "-z", "--name-only", "--no-renames"])
            .args(["--no-merges", "--stdin"])
            .arg("--format=%x01%H%x00%an%x00%ae%x00%ct%x00%at%x00%s%x00")
            // Any number of paths, which a command line could not hold.
            .input(format!("{range}--\n{}\n", paths.join("\n")))
            .run(&self.root())?;
        let text = String::from_utf8_lossy(&output);
        let mut commits = Vec::new();
        for commit in text.split('\u{1}').skip(1) {
            let mut fields = commit.split('\0');
            let mut next = || fields.next().unwrap_or_default();
            let (id, author, email) = (next(), next(), next());
            let (committed, time, summary) = (next(), next(), next());
            let Ok(id) = id.parse() else { continue };
            let is_recent = committed.parse::<i64>().is_ok_and(|time| time >= oldest);
            if !is_recent || Some(email.to_lowercase()) == me {
                continue;
            }
            let paths = fields.map(|path| path.trim_start_matches('\n'));
            commits.push(Theirs {
                touch: Touch {
                    id,
                    author: author.to_owned(),
                    time: time.parse().unwrap_or_default(),
                    summary: summary.to_owned(),
                },
                paths: paths
                    .filter(|path| !path.is_empty())
                    .map(ToOwned::to_owned)
                    .collect(),
            });
        }
        Ok(commits)
    }

    fn parents(&self, range: &str) -> Result<HashMap<ObjectId, Vec<ObjectId>>> {
        let output = GitCommand::new(["rev-list", "--parents", "--stdin"])
            .input(range)
            .run(&self.root())?;
        let text = String::from_utf8_lossy(&output);
        let commits = text.lines().filter_map(|line| {
            let mut ids = line.split(' ').filter_map(|id| id.parse().ok());
            Some((ids.next()?, ids.collect()))
        });
        Ok(commits.collect())
    }

    /// `None` when their change is nothing new for the file on disk.
    fn differs(
        &self,
        base: Option<ObjectId>,
        theirs: ObjectId,
        path: &str,
    ) -> Result<Option<bool>> {
        let repo = self.gix();
        let base = match base {
            Some(base) => blob_at(&repo, base, path)?,
            None => None,
        };
        let theirs = blob_at(&repo, theirs, path)?;
        let place = self.root().join(path);
        if place.is_dir() {
            // A repository of its own.
            return Ok(None);
        }
        let ours = match std::fs::read(place) {
            Ok(ours) => Some(ours),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(read(error)),
        };
        if theirs == base || theirs == ours {
            return Ok(None);
        }
        let (Some(theirs), Some(ours)) = (theirs, ours) else {
            // Deleted on one side and changed on the other.
            return Ok(Some(true));
        };
        let base = base.unwrap_or_default();
        if [&base, &theirs, &ours]
            .iter()
            .any(|text| text.len() > MAX_COMPARED)
        {
            return Ok(Some(false));
        }
        if [&base, &theirs, &ours].iter().any(|text| text.contains(&0)) {
            return Ok(Some(true));
        }
        let [base, theirs, ours] = [&base, &theirs, &ours].map(|text| lines(text));
        let (theirs, ours) = (edits(&base, &theirs), edits(&base, &ours));
        if theirs.iter().all(|edit| ours.contains(edit)) {
            return Ok(None);
        }
        let clash = theirs.iter().any(|(there, text)| {
            ours.iter().any(|(here, own)| {
                // Without a line between them Git does not tell two changes apart.
                let is_near = there.start <= here.end && here.start <= there.end;
                is_near && (there, text) != (here, own)
            })
        });
        Ok(Some(clash))
    }
}

/// Everything that leads to `tip` and is not in the current branch.
fn ahead(tip: ObjectId, parents: &HashMap<ObjectId, Vec<ObjectId>>) -> HashSet<ObjectId> {
    let mut found = HashSet::new();
    let mut next = vec![tip];
    while let Some(id) = next.pop() {
        if let Some(parents) = parents.get(&id)
            && found.insert(id)
        {
            next.extend(parents);
        }
    }
    found
}

/// How lines end differs between the repository and the disk, and is no change.
fn lines(text: &[u8]) -> Vec<&[u8]> {
    let lines = text.split(|byte| *byte == b'\n');
    lines
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .collect()
}

/// The places of `base` that were changed, and what stands there now.
fn edits<'a>(base: &[&[u8]], text: &[&'a [u8]]) -> Vec<(Range<usize>, Vec<&'a [u8]>)> {
    let deadline = Some(Instant::now() + PATIENCE);
    capture_diff_slices_deadline(Algorithm::Myers, base, text, deadline)
        .into_iter()
        .map(|change| change.as_tag_tuple())
        .filter(|(tag, ..)| *tag != DiffTag::Equal)
        .map(|(_, from, to)| (from, text[to].to_vec()))
        .collect()
}
