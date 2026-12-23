use std::hash::{DefaultHasher, Hasher as _};

use serde::{Deserialize, Serialize};

use crate::{Aligned, Error, GitCommand, Repo, Result, aligned::align, diff::display, error::read};

/// One of the two versions that meet in a conflict.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Side {
    /// What the current branch has.
    Ours,
    /// What comes in.
    Theirs,
}

/// How one conflict in a file is settled.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Choice {
    Take(Side),
    /// Ours, then theirs.
    Both,
    /// These lines of the two versions, in this order. None at all is an answer, too.
    Lines(Vec<(Side, usize)>),
    /// Written by hand.
    Text(String),
}

/// A file in conflict.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conflicts {
    pub parts: Vec<Part>,
    /// The same with both whole files beside it, to be drawn.
    pub rows: Vec<Aligned>,
    /// What Git calls the two versions, usually by their branches. Empty when it does not say.
    pub ours: String,
    pub theirs: String,
    /// Which of the two sides still has the file.
    pub has_ours: bool,
    pub has_theirs: bool,
    /// The file these parts were read from.
    pub seen: Seen,
}

/// Tells one content of a file from another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Seen(u64);

impl Seen {
    fn of(content: &[u8]) -> Self {
        let mut hasher = DefaultHasher::new();
        hasher.write(content);
        Self(hasher.finish())
    }
}

/// A piece of the file, as exact lines without their ends. For the screen there is [`shown`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Agreed(Vec<Box<str>>),
    Conflict {
        ours: Vec<Box<str>>,
        theirs: Vec<Box<str>>,
    },
}

/// A line as it looks on the screen: tabs as spaces, and not too long.
pub fn shown(line: &str) -> Box<str> {
    display(line.as_bytes())
}

/// The same with the exact bytes.
enum Raw<'a> {
    Agreed(&'a [u8]),
    Conflict { ours: Vec<u8>, theirs: Vec<u8> },
}

impl Repo {
    /// The file with its conflicts, as Git has left it on disk.
    pub fn conflicts(&self, path: &str) -> Result<Conflicts> {
        let stages = GitCommand::literal(["ls-files", "--unmerged", "-z", "--"]).arg(path);
        let stages = stages.run(&self.root())?;
        // `<mode> <object> <stage>\t<path>`: 2 is ours, 3 is theirs.
        let has = |stage: &[u8]| {
            let mut entries = stages.split(|&byte| byte == 0);
            entries.any(|entry| {
                let about = entry.split(|&byte| byte == b'\t').next();
                about.is_some_and(|about| about.ends_with(stage))
            })
        };
        let (has_ours, has_theirs) = (has(b" 2"), has(b" 3"));
        let content = match std::fs::read(self.root().join(path)) {
            Ok(content) => content,
            // One side has deleted it, and that is the conflict.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(read(error)),
        };
        let exact = |bytes: &[u8]| {
            let lines = bytes.split_inclusive(|&byte| byte == b'\n');
            lines
                .map(|line| {
                    let line = line.strip_suffix(b"\n").unwrap_or(line);
                    let line = line.strip_suffix(b"\r").unwrap_or(line);
                    String::from_utf8_lossy(line).into()
                })
                .collect()
        };
        let mut parts: Vec<Part> = Vec::new();
        for raw in parse(&content) {
            match (raw, parts.last_mut()) {
                (Raw::Agreed(line), Some(Part::Agreed(agreed))) => {
                    agreed.extend::<Vec<_>>(exact(line));
                }
                (Raw::Agreed(line), _) => parts.push(Part::Agreed(exact(line))),
                (Raw::Conflict { ours, theirs }, _) => parts.push(Part::Conflict {
                    ours: exact(&ours),
                    theirs: exact(&theirs),
                }),
            }
        }
        let label = |marker: &[u8]| {
            let mut lines = content.split(|&byte| byte == b'\n');
            lines
                .find_map(|line| line.strip_prefix(marker))
                .map(|label| String::from_utf8_lossy(label).trim().to_owned())
                .unwrap_or_default()
        };
        // A file one side has deleted carries no marks with names in it.
        let incoming = || {
            let named = GitCommand::new([
                "for-each-ref",
                "--points-at=MERGE_HEAD",
                "--format=%(refname:short)",
                "refs/heads",
                "refs/remotes",
            ]);
            let named = named.run(&self.root()).unwrap_or_default();
            let named = String::from_utf8_lossy(&named);
            named.lines().next().unwrap_or_default().to_owned()
        };
        // The whole files, with line ends and filters as they would be on disk.
        let whole = |stage: &str| {
            let file = GitCommand::new(["cat-file", "--filters"]).arg(format!(":{stage}:{path}"));
            file.run(&self.root()).unwrap_or_default()
        };
        let has_conflicts = parts
            .iter()
            .any(|part| matches!(part, Part::Conflict { .. }));
        let rows = if has_conflicts {
            align(&parts, &whole("2"), &whole("3"))
        } else {
            Vec::new()
        };
        Ok(Conflicts {
            parts,
            rows,
            ours: label(b"<<<<<<< "),
            theirs: Some(label(b">>>>>>> "))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(incoming),
            has_ours,
            has_theirs,
            seen: Seen::of(&content),
        })
    }

    /// Writes the file with every conflict settled.
    pub(crate) fn settle(&self, path: &str, seen: Seen, choices: &[Choice]) -> Result<()> {
        let path = self.root().join(path);
        let content = std::fs::read(&path).map_err(read)?;
        // The answers belong to the conflicts that were on the screen, not to other ones.
        if Seen::of(&content) != seen {
            return Err(Error::Outdated);
        }
        let mut choices = choices.iter();
        let mut settled = Vec::with_capacity(content.len());
        for part in parse(&content) {
            match part {
                Raw::Agreed(line) => settled.extend_from_slice(line),
                Raw::Conflict { ours, theirs } => {
                    let choice = choices.next().ok_or(Error::Outdated)?;
                    match choice {
                        Choice::Take(Side::Ours) => settled.extend_from_slice(&ours),
                        Choice::Take(Side::Theirs) => settled.extend_from_slice(&theirs),
                        Choice::Both => settled.extend([ours, theirs].concat()),
                        Choice::Lines(picked) => {
                            for (side, ix) in picked {
                                let lines = match side {
                                    Side::Ours => &ours,
                                    Side::Theirs => &theirs,
                                };
                                let mut lines = lines.split_inclusive(|&byte| byte == b'\n');
                                let line = lines.nth(*ix).ok_or(Error::Outdated)?;
                                settled.extend_from_slice(line);
                            }
                        }
                        Choice::Text(text) => {
                            // The rest of the file decides how its lines end.
                            let end = if content.windows(2).any(|pair| pair == b"\r\n") {
                                "\r\n"
                            } else {
                                "\n"
                            };
                            for line in text.lines() {
                                settled.extend_from_slice(line.as_bytes());
                                settled.extend_from_slice(end.as_bytes());
                            }
                        }
                    }
                }
            }
        }
        if choices.next().is_some() {
            return Err(Error::Outdated);
        }
        std::fs::write(path, settled).map_err(read)
    }
}

/// Finds the markers. A conflict that is not closed is ordinary text.
fn parse(content: &[u8]) -> Vec<Raw<'_>> {
    let is = |line: &[u8], marker: &[u8]| {
        line.strip_prefix(marker)
            .is_some_and(|rest| matches!(rest.first(), None | Some(b' ' | b'\r' | b'\n')))
    };
    let lines: Vec<_> = content.split_inclusive(|&byte| byte == b'\n').collect();
    let mut parts = Vec::new();
    let mut ix = 0;
    while let Some(line) = lines.get(ix) {
        if is(line, b"<<<<<<<") {
            let rest = &lines[ix + 1..];
            let middle = rest.iter().position(|line| is(line, b"======="));
            let end = rest.iter().position(|line| is(line, b">>>>>>>"));
            if let (Some(middle), Some(end)) = (middle, end)
                && middle < end
            {
                // With `diff3` the common ancestor sits between the two versions.
                let base = rest[..middle].iter().position(|line| is(line, b"|||||||"));
                parts.push(Raw::Conflict {
                    ours: rest[..base.unwrap_or(middle)].concat(),
                    theirs: rest[middle + 1..end].concat(),
                });
                ix += end + 2;
                continue;
            }
        }
        parts.push(Raw::Agreed(line));
        ix += 1;
    }
    parts
}
