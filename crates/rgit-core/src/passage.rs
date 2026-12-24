//! How a function has become what it is: every commit that has changed its lines.

use std::ops::RangeInclusive;

use gix::ObjectId;
use rgit_symbols::{Definition, Kind, Language, Outline, outline};

use crate::{
    FileDiff, FileVersion, GitCommand, Repo, Result, Version, details::version, diff::parse_diff,
};

/// More changes of one function nobody reads. Git looks at every line of the way for them.
const MOST: &str = "--max-count=200";

/// A function, or some lines, through time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Story {
    /// The function. `None` when the lines are in none, or in a language that cannot be read.
    pub name: Option<String>,
    /// Newest first, each with what it has changed in there.
    pub versions: Vec<(FileVersion, FileDiff)>,
}

fn is_function(kind: Kind) -> bool {
    matches!(kind, Kind::Function | Kind::Method)
}

fn same<'a>(outline: &'a Outline, wanted: &Definition) -> Option<&'a Definition> {
    let mut all = outline.definitions.iter();
    all.find(|one| one.name == wanted.name && one.owner == wanted.owner && is_function(one.kind))
}

impl Repo {
    /// What has changed the function around these lines of `path`, in `at` or on disk. Without
    /// a function the lines themselves count, as long as they are in a commit.
    pub fn story(
        &self,
        path: &str,
        at: Option<ObjectId>,
        lines: RangeInclusive<u32>,
    ) -> Result<Story> {
        let read = |version| self.lines_of(path, version);
        let names = |text: &[Box<str>]| {
            let language = Language::of(path)?;
            Some(outline(&text.join("\n"), language))
        };
        let shown = read(at.map_or(Version::Working, Version::Commit))?;
        let around = names(&shown).and_then(|outline| {
            let one = outline.around(*lines.start(), is_function)?;
            (*lines.end() <= one.end).then(|| one.clone())
        });
        let name = around.as_ref().map(|one| match &one.owner {
            Some(owner) => format!("{owner}.{}", one.name),
            None => one.name.to_string(),
        });
        let (commit, last, range) = match (at, around) {
            (Some(at), Some(one)) => (at, shown.len(), one.line..=one.end),
            (Some(at), None) => (at, shown.len(), lines),
            (None, around) => {
                // On disk the lines may be anywhere. In the last commit only the name is the same.
                let committed = match self.head_id() {
                    Some(head) => Some((head, read(Version::Commit(head))?)),
                    None => None,
                };
                let found = around.zip(committed).and_then(|(one, (head, text))| {
                    let then = names(&text)?;
                    let then = same(&then, &one)?;
                    Some((head, text.len(), then.line..=then.end))
                });
                let Some(found) = found else {
                    return Ok(Story {
                        name,
                        versions: Vec::new(),
                    });
                };
                found
            }
        };
        // Git refuses lines that are not there.
        let last = u32::try_from(last).unwrap_or(u32::MAX);
        let (from, to) = (*range.start().max(&1), *range.end().min(&last));
        if from > to {
            return Ok(Story {
                name,
                versions: Vec::new(),
            });
        }
        let output = GitCommand::literal([
            "log",
            "--no-color",
            "--no-ext-diff",
            // Newer versions of Git listen to `diff.noprefix` here.
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--format=%x01%H%x02%an%x02%at%x02%s%x02",
            MOST,
        ])
        .arg(format!("-L{from},{to}:{path}"))
        .arg(commit.to_string())
        .run(&self.root())?;
        Ok(Story {
            name,
            versions: parse(&output),
        })
    }
}

fn parse(output: &[u8]) -> Vec<(FileVersion, FileDiff)> {
    let mut starts = Vec::new();
    let mut at = 0;
    for line in output.split_inclusive(|byte| *byte == b'\n') {
        // Lines of the file begin with a space or a sign.
        if line.starts_with(b"\x01") {
            starts.push(at);
        }
        at += line.len();
    }
    let ends = starts.iter().copied().skip(1).chain([output.len()]);
    let records = starts.iter().zip(ends);
    records
        .filter_map(|(from, to)| {
            let record = &output[from + 1..to];
            let end = record.iter().position(|byte| *byte == b'\n')?;
            let (about, patch) = record.split_at(end);
            let about = String::from_utf8_lossy(about);
            let mut version = version(&about)?;
            let mut names = patch.split(|byte| *byte == b'\n');
            let name = names.find_map(|line| line.strip_prefix(b"+++ b/"));
            if let Some(name) = name {
                version.path = String::from_utf8_lossy(name)
                    .trim_end_matches('\t')
                    .to_owned();
            }
            Some((version, parse_diff(patch)))
        })
        .collect()
}
