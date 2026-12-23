//! Finds names, files and text in all files of a commit.

use std::ops::Range;

use gix::ObjectId;

use crate::{Error, GitCommand, Index, Kind, Repo, Result, Tree};

/// So much is read of what Git finds. Nobody looks through more.
const MAX_OUTPUT: usize = 4 * 1024 * 1024;
/// Letters of a line around what was found. Some files are one line.
const BEFORE: usize = 60;
const AROUND: usize = 300;

/// What is looked for in the text of the files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sought {
    pub text: String,
    /// `User` does not find `user`.
    pub has_case: bool,
    pub is_word: bool,
    pub is_pattern: bool,
}

/// A place that fits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: Box<str>,
    /// The first line is 1.
    pub line: u32,
    /// The name, the path or the line, and where in it the text was found, in bytes.
    pub text: Box<str>,
    pub marks: Vec<Range<usize>>,
    /// Of a name: what it is.
    pub kind: Option<Kind>,
    /// Of a name: the class it belongs to.
    pub owner: Option<Box<str>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Search {
    pub found: Vec<Found>,
    /// There is more than that.
    pub is_cut: bool,
}

impl Index {
    /// The definitions whose name fits, the best ones first. `UC` finds `UserController`, and
    /// `User.save` a member of a class.
    pub fn search(&self, text: &str, limit: usize) -> Search {
        let hits = self.symbols().search(text, limit + 1);
        let is_cut = hits.len() > limit;
        let found = hits.into_iter().take(limit).map(|(hit, marks)| Found {
            path: hit.path,
            line: hit.line,
            text: hit.name,
            marks,
            kind: Some(hit.kind),
            owner: hit.owner,
        });
        Search {
            found: found.collect(),
            is_cut,
        }
    }
}

impl Tree {
    /// The files with all words of `text` in their path, the best ones first.
    pub fn search_files(&self, text: &str, limit: usize) -> Search {
        let words = text.to_lowercase().replace('\\', "/");
        let mut found: Vec<_> = self
            .search(text, usize::MAX)
            .into_iter()
            .filter_map(|ix| self.nodes.get(ix))
            .filter(|node| node.kind == crate::NodeKind::File)
            .take(limit + 1)
            .map(|node| Found {
                path: node.path.clone(),
                line: 1,
                text: node.path.clone(),
                marks: marks(&node.path, &words),
                kind: None,
                owner: None,
            })
            .collect();
        let is_cut = found.len() > limit;
        found.truncate(limit);
        Search { found, is_cut }
    }
}

/// Where the words stand in a path, the last time each.
fn marks(path: &str, words: &str) -> Vec<Range<usize>> {
    let lower = path.to_lowercase();
    // A few letters change their length. Then the places would not fit.
    if lower.len() != path.len() {
        return Vec::new();
    }
    let places = words.split_whitespace();
    let places = places.filter_map(|word| {
        let at = lower.rfind(word)?;
        path.get(at..at + word.len())?;
        Some(at..at + word.len())
    });
    joined(places.collect())
}

/// In order, and without overlaps.
fn joined(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| range.start);
    let mut joined: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match joined.last_mut().filter(|last| range.start <= last.end) {
            Some(last) => last.end = last.end.max(range.end),
            None => joined.push(range),
        }
    }
    joined
}

impl Repo {
    /// The lines of a commit that contain what is sought, in the order of files. Text that is
    /// not a valid pattern is an error.
    pub fn search_text(&self, commit: ObjectId, sought: &Sought, limit: usize) -> Result<Search> {
        if sought.text.is_empty() || sought.text.contains('\n') {
            return Ok(Search::default());
        }
        // The colour tells where in a line it is.
        let plain = ["filename", "linenumber", "separator", "context", "selected"];
        let plain = plain.map(|part| format!("color.grep.{part}=normal"));
        let colors = plain
            .into_iter()
            .chain(["color.grep.match=red".to_owned()])
            .flat_map(|setting| ["-c".to_owned(), setting]);
        // For `-w` only Latin letters make words.
        let is_pattern = sought.is_pattern || sought.is_word;
        let wanted = match (sought.is_word, sought.is_pattern) {
            (false, _) => sought.text.clone(),
            (true, true) => format!(r"(?<!\w)(?:{})(?!\w)", sought.text),
            (true, false) => {
                let text = sought.text.replace(r"\E", r"\E\\E\Q");
                format!(r"(?<!\w)\Q{text}\E(?!\w)")
            }
        };
        let options = [
            (!sought.has_case, "-i"),
            (is_pattern, "-P"),
            (!is_pattern, "-F"),
        ];
        let command = GitCommand::new(colors)
            .args(["grep", "--color=always", "-I", "-z", "-n", "--full-name"])
            // Whatever the user has set for the command line.
            .args(["--no-column", "--no-recurse-submodules"])
            .args(options.iter().filter(|(is_on, _)| *is_on).map(|one| one.1))
            .args(["-e", &wanted])
            .arg(commit.to_string())
            .arg("--");
        let output = match command.search(&self.root(), MAX_OUTPUT) {
            Err(Error::Command { .. }) if sought.is_pattern => {
                return Err(Error::BadPattern(sought.text.clone()));
            }
            output => output?,
        };
        let before = format!("{commit}:");
        let mut is_cut = output.len() >= MAX_OUTPUT;
        let mut found = Vec::new();
        for record in output.split(|byte| *byte == b'\n') {
            let mut fields = record.splitn(3, |byte| *byte == 0);
            let (Some(path), Some(line), Some(text)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let (path, line) = (String::from_utf8_lossy(path), String::from_utf8_lossy(line));
            let (Some(path), Ok(line)) = (path.strip_prefix(&before), line.parse()) else {
                continue;
            };
            if found.len() == limit {
                is_cut = true;
                break;
            }
            let (text, marks) = unpainted(text);
            found.push(Found {
                path: path.into(),
                line,
                text,
                marks,
                kind: None,
                owner: None,
            });
        }
        Ok(Search { found, is_cut })
    }
}

/// A line without its colours, and where they were. Of a long one only the part around the first
/// place, without the space before the line.
fn unpainted(line: &[u8]) -> (Box<str>, Vec<Range<usize>>) {
    const BEGIN: &str = "\u{1b}[31m";
    const END: &str = "\u{1b}[m";
    // Tabs are as wide here as everywhere. The line may be longer than the screen can show.
    let line = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line));
    let line = line.trim_start().replace('\t', "    ");
    let mut text = String::with_capacity(line.len());
    let mut marks = Vec::new();
    let mut rest = &*line;
    while let Some((before, after)) = rest.split_once(BEGIN) {
        text.push_str(before);
        let (marked, after) = after.split_once(END).unwrap_or((after, ""));
        let from = text.len();
        text.push_str(marked);
        marks.push(from..text.len());
        rest = after;
    }
    text.push_str(rest);
    let first = marks.first().map_or(0, |mark: &Range<usize>| mark.start);
    let letters = |text: &str| text.chars().count();
    let is_far = letters(&text[..first]) > AROUND / 2;
    let start = if is_far {
        let from = text[..first].char_indices().rev().nth(BEFORE);
        from.map_or(0, |(at, _)| at)
    } else {
        0
    };
    let end = text[start..].char_indices().nth(AROUND);
    let end = end.map_or(text.len(), |(at, _)| start + at);
    let sign = if is_far { "…" } else { "" };
    let shown = format!(
        "{sign}{}{}",
        &text[start..end],
        if end < text.len() { "…" } else { "" }
    );
    let moved = marks.into_iter().filter(|mark| mark.start < end);
    let moved = moved.map(|mark| {
        let from = mark.start - start + sign.len();
        from..mark.end.min(end) - start + sign.len()
    });
    let moved = moved.collect();
    (shown.into(), moved)
}
