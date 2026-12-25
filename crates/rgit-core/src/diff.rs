use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash as _, Hasher as _},
    path::Path,
    time::{Duration, Instant},
};

use gix::ObjectId;
use similar::{Algorithm, DiffTag, capture_diff_slices_deadline};

use crate::{Change, GitCommand, Repo, Result, status::Counts};

/// Longer lines are cut for display: minified files must not stop the window.
const MAX_LINE: usize = 2_000;
/// Bigger untracked files are not read. Nobody reviews them line by line.
pub(crate) const MAX_FILE: u64 = 4 * 1024 * 1024;

/// The lines of a hunk, where a line that was replaced by one with other spaces has not changed.
fn compared(lines: Vec<Line>, hidden: &mut usize, deadline: Instant) -> Vec<Line> {
    let mut all = Vec::with_capacity(lines.len());
    let mut lines = lines.into_iter().peekable();
    loop {
        while let Some(line) = lines.next_if(|line| line.kind == LineKind::Context) {
            all.push(line);
        }
        let mut run = |kind| {
            let run = std::iter::from_fn(|| lines.next_if(|line| line.kind == kind));
            run.map(Some).collect::<Vec<_>>()
        };
        let (mut old, mut new) = (run(LineKind::Removed), run(LineKind::Added));
        if old.is_empty() && new.is_empty() {
            return all;
        }
        let bare = |lines: &[Option<Line>], first: usize| {
            let lines = lines.iter().flatten().zip(first..);
            lines
                .map(|(line, ix)| Bare::of(line, ix))
                .collect::<Vec<_>>()
        };
        let (from, to) = (bare(&old, 0), bare(&new, old.len()));
        for change in capture_diff_slices_deadline(Algorithm::Myers, &from, &to, Some(deadline)) {
            let (tag, from, to) = change.as_tag_tuple();
            if tag == DiffTag::Equal {
                *hidden += from.len();
                for (from, to) in from.zip(to) {
                    if let (Some(old), Some(new)) = (&old[from], new[to].take()) {
                        all.push(Line {
                            kind: LineKind::Context,
                            old: old.old,
                            is_staged: false,
                            ..new
                        });
                    }
                }
            } else {
                all.extend(old[from].iter_mut().filter_map(Option::take));
                all.extend(new[to].iter_mut().filter_map(Option::take));
            }
        }
    }
}

/// The parts of a hunk that still have changes, each with so many lines around them.
fn around_changes(lines: Vec<Line>, place: &str, context: usize) -> Vec<Hunk> {
    let is_change = |line: &Line| line.kind != LineKind::Context;
    let changes: Vec<_> = (0..lines.len())
        .filter(|ix| is_change(&lines[*ix]))
        .collect();
    let mut parts: Vec<Hunk> = Vec::new();
    let mut last = None;
    let mut near = changes.iter().peekable();
    for (ix, line) in lines.into_iter().enumerate() {
        while near.next_if(|change| **change + context < ix).is_some() {}
        if near.peek().is_none_or(|change| **change > ix + context) {
            continue;
        }
        if last.is_none_or(|last| last + 1 < ix) {
            parts.push(Hunk {
                lines: Vec::new(),
                place: place.into(),
            });
        }
        last = Some(ix);
        if let Some(part) = parts.last_mut() {
            part.lines.push(line);
        }
    }
    parts
}

/// More uncommitted changes than this are read file by file.
const MAX_TOGETHER: usize = 8 * 1024 * 1024;

/// Two states of the files to compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Comparison {
    /// `HEAD` with the files on disk.
    Working,
    /// A commit with its first parent.
    Commit(ObjectId),
    /// Any two commits.
    Between(ObjectId, ObjectId),
}

/// A file that differs between two commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub from: Option<String>,
    pub change: Change,
    /// `None` for binary files.
    pub counts: Option<Counts>,
}

/// The changed parts of one file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub hunks: Vec<Hunk>,
    pub is_binary: bool,
    /// Identifies what the user has seen, so lines are never staged from an outdated picture.
    pub seen: u64,
    /// Lines that were left out by [`FileDiff::without_spaces`].
    pub hidden: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub lines: Vec<Line>,
    /// The function or section around it, as Git guesses.
    pub place: Box<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    /// Line numbers from 1, in the old and in the new file.
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: Box<str>,
    /// Whether the next commit will contain this change. Only for [`Comparison::Working`].
    pub is_staged: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

/// Lines to compare after which a comparison becomes coarse instead of exact.
const PATIENCE: Duration = Duration::from_millis(300);

/// A line without its spaces. Two lines that are cut for display may differ behind the cut.
#[derive(PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Bare {
    text: String,
    cut: Option<usize>,
}

impl Bare {
    fn of(line: &Line, number: usize) -> Self {
        let is_cut = line.text.len() > MAX_LINE && line.text.ends_with('…');
        Self {
            text: line.text.split_whitespace().collect(),
            cut: is_cut.then_some(number),
        }
    }
}

impl FileDiff {
    /// The same without the changes that are only about spaces. What is left are changes of the
    /// file exactly as they are, but not all of them, see `hidden`.
    #[must_use]
    pub fn without_spaces(mut self, context: u32) -> Self {
        let deadline = Instant::now() + PATIENCE;
        let context = context as usize;
        let mut hidden = 0;
        let mut hunks = Vec::with_capacity(self.hunks.len());
        for hunk in self.hunks {
            let before = hidden;
            let lines = compared(hunk.lines, &mut hidden, deadline);
            if hidden == before {
                hunks.push(Hunk {
                    lines,
                    place: hunk.place,
                });
            } else {
                hunks.extend(around_changes(lines, &hunk.place, context));
            }
        }
        self.hunks = hunks;
        self.hidden = hidden;
        self
    }

    pub fn counts(&self) -> Counts {
        let count = |kind| {
            let lines = self.hunks.iter().flat_map(|hunk| &hunk.lines);
            u32::try_from(lines.filter(|line| line.kind == kind).count()).unwrap_or(u32::MAX)
        };
        Counts {
            added: count(LineKind::Added),
            removed: count(LineKind::Removed),
        }
    }
}

impl Repo {
    /// The files that differ, with their line counts. For [`Comparison::Working`] ask
    /// [`Repo::status`]: it also knows what is staged.
    pub fn changes(&self, comparison: Comparison) -> Result<Vec<FileChange>> {
        let command = self.compare(comparison, &["--raw", "--numstat", "-z"])?;
        let mut changes = parse_changes(&command.run(&self.root())?);
        if let Some(new_files) = self.stashed_files(comparison) {
            changes.extend(self.changes(new_files)?);
            changes.sort_by(|a, b| a.path.cmp(&b.path));
        }
        Ok(changes)
    }

    /// Git keeps the new files of a stash in a commit of their own.
    pub(crate) fn stashed_files(&self, comparison: Comparison) -> Option<Comparison> {
        let Comparison::Commit(id) = comparison else {
            return None;
        };
        let new_files = self.stash_parts(id)?.get(1).copied()?;
        Some(Comparison::Commit(new_files))
    }

    /// The differences in one file, with `context` unchanged lines around each.
    pub fn diff(
        &self,
        comparison: Comparison,
        path: &str,
        from: Option<&str>,
        context: u32,
    ) -> Result<FileDiff> {
        let root = self.root();
        let context = format!("-U{context}");
        let patch = |command: GitCommand| -> Result<Vec<u8>> {
            let command = from.into_iter().fold(command, GitCommand::arg);
            command.arg(path).run(&root)
        };
        if comparison != Comparison::Working {
            let output = patch(self.compare(comparison, &["-p", &context])?.arg("--"))?;
            if let (true, Some(new_files)) = (output.is_empty(), self.stashed_files(comparison)) {
                return Ok(Patch::parse(&patch(
                    self.compare(new_files, &["-p", &context])?.arg("--"),
                )?)
                .into_diff());
            }
            return Ok(Patch::parse(&output).into_diff());
        }
        if from.is_none() && self.is_new(path) {
            return Ok(untracked(&root.join(path)));
        }
        let commands = self.working_commands(&["-p", &context])?;
        let patches = together(commands.map(|command| || patch(command.arg("--"))));
        let [output, not_added, removed, exact] = patches;
        let (output, exact) = (output?, exact?);
        if output.is_empty() && !self.is_tracked(path)? {
            return Ok(untracked(&root.join(path)));
        }
        Ok(working_diff(&output, &not_added?, &removed?, &exact))
    }

    /// The uncommitted changes of all files that Git knows, each as [`Repo::diff`] would read it.
    /// Empty when there is too much. Renamed files are left out: alone they are read differently.
    pub fn working_diffs(&self, context: u32) -> Result<Vec<(String, FileDiff)>> {
        let root = self.root();
        let commands = self.working_commands(&["-p", &format!("-U{context}")])?;
        let read = together(commands.map(|command| {
            let root = &root;
            move || command.run_up_to(root, MAX_TOGETHER)
        }));
        let mut patches = Vec::new();
        for patch in read {
            let (patch, is_whole) = patch?;
            if !is_whole {
                return Ok(Vec::new());
            }
            patches.push(patch);
        }
        let [output, not_added, removed, exact] = &patches[..] else {
            return Ok(Vec::new());
        };
        let others = [not_added, removed, exact].map(|patch| by_name(patch));
        let of = |ix: usize, name: &str| -> &[u8] {
            let parts: Option<&&[u8]> = others.get(ix).and_then(|parts| parts.get(name));
            parts.copied().unwrap_or_default()
        };
        let is_moved = |part: &[u8]| {
            let mut lines = part.split(|&byte| byte == b'\n').take(8);
            lines.any(|line| line.starts_with(b"similarity index "))
        };
        let files = by_name(output).into_iter();
        Ok(files
            .filter(|(name, part)| !is_moved(part) && (0..3).all(|ix| !is_moved(of(ix, name))))
            .map(|(name, part)| {
                let diff = working_diff(part, of(0, &name), of(1, &name), of(2, &name));
                (name, diff)
            })
            .collect())
    }

    /// What to show; what the index does not have; what it no longer has; and the exact changes.
    fn working_commands(&self, options: &[&str]) -> Result<[GitCommand; 4]> {
        let head = self.head_tree()?;
        Ok([
            working(&[&head]).args(options.iter().copied()),
            working(&["-U0"]),
            working(&["--cached", "-U0"]),
            working(&[&head, "-U0"]),
        ])
    }

    /// Neither in the index nor in the last commit. Found without starting Git; when in doubt, no.
    fn is_new(&self, path: &str) -> bool {
        let repo = self.gix();
        let Ok(index) = repo.open_index() else {
            return false;
        };
        let is_indexed = index
            .entries()
            .iter()
            .any(|entry| entry.path(&index) == path);
        if is_indexed {
            return false;
        }
        match repo.head_id() {
            Ok(_) => repo
                .head_tree()
                .and_then(|tree| Ok(tree.lookup_entry_by_path(path)?.is_none()))
                .unwrap_or(false),
            Err(_) => false,
        }
    }

    /// The differences of the first `limit` files at once: enough to draw what a commit looks like.
    pub fn sketch(&self, comparison: Comparison, limit: usize) -> Result<Vec<(String, FileDiff)>> {
        let output = self
            .compare(comparison, &["-p", "-U1"])?
            .run(&self.root())?;
        let mut files: Vec<_> = split_files(&output)
            .into_iter()
            .take(limit)
            .map(|(path, part)| (path, Patch::parse(part).into_diff()))
            .collect();
        if let Some(new_files) = self.stashed_files(comparison) {
            files.extend(self.sketch(new_files, limit - files.len())?);
        }
        Ok(files)
    }

    /// The same for a file that Git does not know yet.
    pub fn sketch_untracked(&self, path: &str) -> FileDiff {
        untracked(&self.root().join(path))
    }

    fn compare(&self, comparison: Comparison, options: &[&str]) -> Result<GitCommand> {
        Ok(match comparison {
            Comparison::Working => working(&[&self.head_tree()?]).args(options.iter().copied()),
            Comparison::Commit(id) => {
                GitCommand::literal(["show", "--format=", "--diff-merges=first-parent"])
                    .args(PLAIN)
                    .args(options.iter().copied())
                    .arg(id.to_string())
            }
            Comparison::Between(from, to) => GitCommand::literal(["diff"])
                .args(PLAIN)
                .args(options.iter().copied())
                .arg(from.to_string())
                .arg(to.to_string()),
        })
    }

    /// Where these lines of `path` in `from` are in `to`. `None` for those that have changed.
    ///
    /// # Errors
    ///
    /// When one of the commits is not on this computer.
    pub fn follow(
        &self,
        path: &str,
        lines: &[u32],
        from: ObjectId,
        to: ObjectId,
    ) -> Result<Vec<Option<u32>>> {
        if from == to {
            return Ok(lines.iter().copied().map(Some).collect());
        }
        let command = GitCommand::literal(["diff"]).args(PLAIN);
        let command = command.args(["--no-renames", "-U0"]);
        let command = command.arg(from.to_string()).arg(to.to_string());
        let patch = command.arg("--").arg(path).run(&self.root())?;
        Ok(lines.iter().map(|line| followed(&patch, *line)).collect())
    }

    pub(crate) fn is_tracked(&self, path: &str) -> Result<bool> {
        let command = GitCommand::literal(["ls-files", "-z", "--"]).arg(path);
        Ok(!command.run(&self.root())?.is_empty())
    }
}

/// Settings of the user must not change the format.
pub(crate) const PLAIN: [&str; 6] = [
    "-M",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

fn working(options: &[&str]) -> GitCommand {
    GitCommand::literal(["--no-optional-locks", "diff"])
        .args(PLAIN)
        .args(options.iter().copied())
}

pub(crate) fn fingerprint(patch: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    patch.hash(&mut hasher);
    hasher.finish()
}

/// Which changes are in the index, found by comparing it with both of its neighbours.
pub(crate) struct StagedMarks {
    /// Lines of the file on disk that the index does not have.
    not_added: HashSet<u32>,
    /// Lines of `HEAD` that the index no longer has.
    removed: HashSet<u32>,
}

/// Starting Git is the slow part: everything starts at once.
fn together<T: Send, const N: usize>(
    jobs: [impl FnOnce() -> Result<T> + Send; N],
) -> [Result<T>; N] {
    std::thread::scope(|scope| {
        let running = jobs.map(|job| scope.spawn(job));
        running.map(|job| {
            let lost = || Err(crate::error::read("reading was interrupted"));
            job.join().unwrap_or_else(|_| lost())
        })
    })
}

/// The patch of each file in a patch of many.
fn by_name(patch: &[u8]) -> HashMap<String, &[u8]> {
    let mut at = 0;
    let mut files: HashMap<String, std::ops::Range<usize>> = HashMap::new();
    for (name, part) in split_files(patch) {
        let range = at..at + part.len();
        at = range.end;
        // A file that has become a link stands there twice, one after the other.
        let whole = files.entry(name).or_insert_with(|| range.clone());
        whole.end = range.end;
    }
    files
        .into_iter()
        .filter_map(|(name, range)| Some((name, patch.get(range)?)))
        .collect()
}

fn working_diff(output: &[u8], not_added: &[u8], removed: &[u8], exact: &[u8]) -> FileDiff {
    let marks = StagedMarks::parse(not_added, removed);
    let mut diff = Patch::parse(output).into_diff();
    for line in diff.hunks.iter_mut().flat_map(|hunk| &mut hunk.lines) {
        line.is_staged = marks.contains(line.kind, line.old, line.new);
    }
    diff.seen = fingerprint(exact);
    diff
}

impl StagedMarks {
    fn read(mut diff: impl FnMut(&[&str]) -> Result<Vec<u8>>) -> Result<Self> {
        Ok(Self::parse(&diff(&["-U0"])?, &diff(&["--cached", "-U0"])?))
    }

    fn parse(not_added: &[u8], removed: &[u8]) -> Self {
        let numbers = |patch: &[u8], kind, number: fn(&RawLine<'_>) -> Option<u32>| {
            let lines = Patch::parse(patch).hunks.into_iter().flat_map(|h| h.lines);
            lines
                .filter(|line| line.kind == kind)
                .filter_map(|line| number(&line))
                .collect()
        };
        Self {
            not_added: numbers(not_added, LineKind::Added, |line| line.new),
            removed: numbers(removed, LineKind::Removed, |line| line.old),
        }
    }

    fn contains(&self, kind: LineKind, old: Option<u32>, new: Option<u32>) -> bool {
        match kind {
            LineKind::Context => false,
            LineKind::Added => new.is_some_and(|new| !self.not_added.contains(&new)),
            LineKind::Removed => old.is_some_and(|old| self.removed.contains(&old)),
        }
    }
}

/// `git diff HEAD` of one file with the exact bytes, for building an index entry.
pub(crate) struct Working {
    patch: Vec<u8>,
    marks: StagedMarks,
}

impl Working {
    /// `from` is the old path of a renamed file.
    pub(crate) fn read(repo: &Repo, path: &str, from: Option<&str>) -> Result<Self> {
        let root = repo.root();
        let diff = |options: &[&str]| {
            let command = from
                .into_iter()
                .fold(working(options).arg("--"), GitCommand::arg);
            command.arg(path).run(&root)
        };
        Ok(Self {
            patch: diff(&[&repo.head_tree()?, "-U0"])?,
            marks: StagedMarks::read(diff)?,
        })
    }

    /// Only the changes, without a look at what is staged.
    pub(crate) fn of(patch: Vec<u8>) -> Self {
        Self {
            patch,
            marks: StagedMarks::parse(&[], &[]),
        }
    }

    pub(crate) fn seen(&self) -> u64 {
        fingerprint(&self.patch)
    }

    /// `base` with only those changes that `keep` accepts, given what is staged now.
    pub(crate) fn apply(
        &self,
        base: &[u8],
        keep: impl Fn(LineKind, Option<u32>, Option<u32>, bool) -> bool,
    ) -> Partial {
        let base: Vec<_> = base.split_inclusive(|&byte| byte == b'\n').collect();
        let mut partial = Partial {
            content: Vec::new(),
            kept: 0,
            left: 0,
        };
        let mut next = 0;
        for hunk in Patch::parse(&self.patch).hunks {
            // Without context an insertion names the line it comes after.
            let start = match hunk.old_count {
                0 => hunk.old_start,
                _ => hunk.old_start.saturating_sub(1),
            } as usize;
            for line in base.get(next..start).unwrap_or_default() {
                push_line(&mut partial.content, line);
            }
            next = next.max(start) + hunk.old_count as usize;
            for line in hunk.lines {
                let is_staged = self.marks.contains(line.kind, line.old, line.new);
                let is_kept = keep(line.kind, line.old, line.new, is_staged);
                if is_kept {
                    partial.kept += 1;
                } else {
                    partial.left += 1;
                }
                if is_kept == (line.kind == LineKind::Added) {
                    push_line(&mut partial.content, line.text);
                    if line.has_newline {
                        partial.content.push(b'\n');
                    }
                }
            }
        }
        for line in base.get(next..).unwrap_or_default() {
            push_line(&mut partial.content, line);
        }
        partial
    }
}

pub(crate) struct Partial {
    pub content: Vec<u8>,
    /// Changed lines that are in the content, and those that are not.
    pub kept: usize,
    pub left: usize,
}

/// The last line of a file may have no newline, and stops being the last here.
fn push_line(content: &mut Vec<u8>, line: &[u8]) {
    if content.last().is_some_and(|&byte| byte != b'\n') {
        content.push(b'\n');
    }
    content.extend_from_slice(line);
}

/// The exact changes of these files against the last commit, from one look at all of them.
pub(crate) fn exact_diffs(repo: &Repo, paths: &[String]) -> Result<HashMap<String, Vec<u8>>> {
    if paths.is_empty() {
        return Ok(HashMap::new());
    }
    let command = working(&[&repo.head_tree()?, "-U0"]);
    // Windows cuts longer commands. Then all changes are read, and most of them for nothing.
    let command = if paths.iter().map(String::len).sum::<usize>() < 20_000 {
        command.arg("--").args(paths.iter().cloned())
    } else {
        command
    };
    let patch = command.run(&repo.root())?;
    let parts = by_name(&patch).into_iter();
    Ok(parts.map(|(name, part)| (name, part.to_vec())).collect())
}

/// Where lines of `path` in `from` are in `to`. `None` for those that are not there any more.
pub(crate) fn followed(patch: &[u8], line: u32) -> Option<u32> {
    let mut shift = 0_i64;
    for hunk in Patch::parse(patch).hunks {
        // Without context an insertion names the line it comes after.
        let first = hunk.old_start + u32::from(hunk.old_count == 0);
        if line < first {
            break;
        }
        if line < first + hunk.old_count {
            return None;
        }
        let added = hunk
            .lines
            .iter()
            .filter(|line| line.kind == LineKind::Added);
        shift += i64::try_from(added.count()).ok()? - i64::from(hunk.old_count);
    }
    u32::try_from(i64::from(line) + shift).ok()
}

/// The patch of one file.
pub(crate) fn parse_diff(patch: &[u8]) -> FileDiff {
    Patch::parse(patch).into_diff()
}

pub(crate) struct Patch<'a> {
    pub(crate) hunks: Vec<RawHunk<'a>>,
    is_binary: bool,
}

pub(crate) struct RawHunk<'a> {
    old_start: u32,
    old_count: u32,
    place: &'a [u8],
    pub(crate) lines: Vec<RawLine<'a>>,
}

pub(crate) struct RawLine<'a> {
    pub(crate) kind: LineKind,
    old: Option<u32>,
    pub(crate) new: Option<u32>,
    pub(crate) text: &'a [u8],
    has_newline: bool,
}

impl<'a> Patch<'a> {
    pub(crate) fn parse(patch: &'a [u8]) -> Self {
        let mut this = Patch {
            hunks: Vec::new(),
            is_binary: false,
        };
        let (mut old, mut new, mut left) = (0, 0, (0, 0));
        for line in patch.split(|&byte| byte == b'\n') {
            // Counting is the only safe way to tell `--- a/file` from a removed `-- a/file`.
            if left == (0, 0) {
                if let Some(header) = parse_header(line) {
                    (old, new) = (header.old.0.max(1), header.new.0.max(1));
                    left = (header.old.1, header.new.1);
                    this.hunks.push(RawHunk {
                        old_start: header.old.0,
                        old_count: header.old.1,
                        place: header.place,
                        lines: Vec::new(),
                    });
                    continue;
                }
                this.is_binary |= line.starts_with(b"Binary files ");
            }
            let Some(hunk) = this.hunks.last_mut() else {
                continue;
            };
            let Some((sign, text)) = line.split_first() else {
                continue;
            };
            let (kind, has_old, has_new) = match sign {
                b' ' => (LineKind::Context, true, true),
                b'-' => (LineKind::Removed, true, false),
                b'+' => (LineKind::Added, false, true),
                b'\\' => {
                    if let Some(last) = hunk.lines.last_mut() {
                        last.has_newline = false;
                    }
                    continue;
                }
                _ => continue,
            };
            if (has_old && left.0 == 0) || (has_new && left.1 == 0) {
                continue;
            }
            hunk.lines.push(RawLine {
                kind,
                old: has_old.then_some(old),
                new: has_new.then_some(new),
                text,
                has_newline: true,
            });
            old += u32::from(has_old);
            new += u32::from(has_new);
            left.0 -= u32::from(has_old);
            left.1 -= u32::from(has_new);
        }
        this
    }

    fn into_diff(self) -> FileDiff {
        FileDiff {
            hidden: 0,
            hunks: self
                .hunks
                .into_iter()
                .map(|hunk| Hunk {
                    place: String::from_utf8_lossy(hunk.place).trim().into(),
                    lines: hunk
                        .lines
                        .into_iter()
                        .map(|line| Line {
                            kind: line.kind,
                            old: line.old,
                            new: line.new,
                            text: display(line.text),
                            is_staged: false,
                        })
                        .collect(),
                })
                .collect(),
            is_binary: self.is_binary,
            seen: 0,
        }
    }
}

struct Header<'a> {
    old: (u32, u32),
    new: (u32, u32),
    place: &'a [u8],
}

/// `@@ -12,3 +12,4 @@ fn main()`
fn parse_header(line: &[u8]) -> Option<Header<'_>> {
    let rest = line.strip_prefix(b"@@ -")?;
    let end = rest.windows(3).position(|part| part == b" @@")?;
    let ranges = std::str::from_utf8(&rest[..end]).ok()?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |text: &str| -> Option<(u32, u32)> {
        match text.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((text.parse().ok()?, 1)),
        }
    };
    Some(Header {
        old: range(old)?,
        new: range(new)?,
        place: &rest[end + 3..],
    })
}

/// Text for the screen: no line end, tabs as spaces, not too long.
pub(crate) fn display(text: &[u8]) -> Box<str> {
    let text = text.strip_suffix(b"\r").unwrap_or(text);
    let text = String::from_utf8_lossy(text).replace('\t', "    ");
    match text.char_indices().nth(MAX_LINE) {
        Some((end, _)) => format!("{}…", &text[..end]).into(),
        None => text.into(),
    }
}

fn untracked(path: &Path) -> FileDiff {
    let too_large = std::fs::metadata(path).is_ok_and(|file| file.len() > MAX_FILE);
    let content = if too_large {
        None
    } else {
        std::fs::read(path).ok()
    };
    let Some(content) = content.filter(|content| !is_binary(content)) else {
        return FileDiff {
            is_binary: true,
            ..FileDiff::default()
        };
    };
    let lines: Vec<_> = (1..)
        .zip(content.split_inclusive(|&byte| byte == b'\n'))
        .map(|(number, line)| Line {
            kind: LineKind::Added,
            old: None,
            new: Some(number),
            text: display(line.strip_suffix(b"\n").unwrap_or(line)),
            is_staged: false,
        })
        .collect();
    FileDiff {
        hunks: if lines.is_empty() {
            Vec::new()
        } else {
            vec![Hunk {
                lines,
                place: "".into(),
            }]
        },
        is_binary: false,
        seen: 0,
        hidden: 0,
    }
}

/// The same test as Git's: a zero byte near the start.
pub(crate) fn is_binary(content: &[u8]) -> bool {
    content.iter().take(8_000).any(|&byte| byte == 0)
}

pub(crate) fn count_untracked(path: &Path) -> Option<Counts> {
    if std::fs::metadata(path).ok()?.len() > MAX_FILE {
        return None;
    }
    let content = std::fs::read(path).ok()?;
    if is_binary(&content) {
        return None;
    }
    let lines = content.split_inclusive(|&byte| byte == b'\n').count();
    Some(Counts {
        added: u32::try_from(lines).ok()?,
        removed: 0,
    })
}

/// Reads `--raw --numstat -z`: first all files with their kind, then all with their counts.
pub(crate) fn parse_changes(output: &[u8]) -> Vec<FileChange> {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let mut changes: Vec<FileChange> = Vec::new();
    let mut counted = 0;
    let mut records = output.split(|&byte| byte == 0);
    while let Some(record) = records.next() {
        if record.starts_with(b":") {
            let code = record.rsplit(|&byte| byte == b' ').next();
            let change = code.and_then(|code| Change::parse(*code.first()?));
            let first = records.next().map(text).unwrap_or_default();
            let (path, from) = match change {
                Some(Change::Renamed | Change::Copied) => {
                    (records.next().map(text).unwrap_or_default(), Some(first))
                }
                _ => (first, None),
            };
            changes.push(FileChange {
                path,
                from,
                change: change.unwrap_or(Change::Modified),
                counts: None,
            });
        } else if !record.is_empty() {
            let mut fields = record.splitn(3, |&byte| byte == b'\t');
            let mut number = || std::str::from_utf8(fields.next()?).ok()?.parse().ok();
            let (added, removed) = (number(), number());
            if fields.next().is_some_and(<[u8]>::is_empty) {
                records.next();
                records.next();
            }
            if let Some(change) = changes.get_mut(counted) {
                change.counts = added
                    .zip(removed)
                    .map(|(added, removed)| Counts { added, removed });
            }
            counted += 1;
        }
    }
    changes
}

/// Cuts a patch of many files at its headers.
pub(crate) fn split_files(patch: &[u8]) -> Vec<(String, &[u8])> {
    let mut starts = Vec::new();
    let mut at = 0;
    for line in patch.split_inclusive(|&byte| byte == b'\n') {
        // Lines of a file always begin with a space or a sign.
        if line.starts_with(b"diff --git ") {
            starts.push(at);
        }
        at += line.len();
    }
    let ends = starts.iter().copied().skip(1).chain([patch.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|(&start, end)| {
            let part = &patch[start..end];
            let line = part.split(|&byte| byte == b'\n').next().unwrap_or(part);
            (new_name(line, part), part)
        })
        .collect()
}

/// `diff --git a/x b/x` says the name twice, unless the file has moved.
fn new_name(header: &[u8], part: &[u8]) -> String {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let names = header.strip_prefix(b"diff --git a/").unwrap_or_default();
    let (first, second) = names.split_at(names.len().saturating_sub(3) / 2);
    if second.strip_prefix(b" b/") == Some(first) {
        return text(first);
    }
    let mut about = part
        .split(|&byte| byte == b'\n')
        .take_while(|line| !line.starts_with(b"@@"));
    let moved = about.find_map(|line| {
        [&b"rename to "[..], b"copy to "]
            .into_iter()
            .find_map(|word| line.strip_prefix(word))
    });
    // With special characters it stands in quotation marks.
    let quoted = String::from_utf8_lossy(header);
    let quoted = quoted.rsplit_once(" \"b/").map_or("", |(_, name)| name);
    moved.map_or_else(|| quoted.trim_end_matches('"').to_owned(), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removed_line_that_looks_like_a_header_stays_a_line() {
        let patch = b"--- a/x\n+++ b/x\n@@ -1,2 +1 @@ fn a()\n--- b/x\n-@@ -1 +1 @@\n+one\n\\ No newline at end of file\n";
        let parsed = Patch::parse(patch);
        assert_eq!(parsed.hunks.len(), 1);
        let lines = &parsed.hunks[0].lines;
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text, b"-- b/x");
        assert!(lines[1].has_newline && !lines[2].has_newline);
        assert_eq!((lines[1].old, lines[2].new), (Some(2), Some(1)));
    }

    #[test]
    fn renames_and_binary_files_keep_their_counts_apart() {
        let output = b":1 1 a b R090\0old\0new\0:1 1 a b M\0pic\0:0 1 0 b A\0c\0\
            2\t1\t\0old\0new\0-\t-\tpic\x005\t0\tc\0";
        let changes = parse_changes(output);
        let counts = |added, removed| Some(Counts { added, removed });
        assert_eq!(changes[0].from.as_deref(), Some("old"));
        assert_eq!(changes[0].counts, counts(2, 1));
        assert_eq!(changes[1].counts, None);
        assert_eq!(changes[2].counts, counts(5, 0));
    }
}
