//! The two versions of a file in conflict and their merge, row by row next to each other.

use std::time::{Duration, Instant};

use similar::{Algorithm, DiffTag, capture_diff_slices_deadline};

use crate::{conflict::Part, diff::display};

/// After this long a comparison becomes coarse instead of exact.
const PATIENCE: Duration = Duration::from_millis(400);

/// One row of the three texts. What a text does not have here is a gap in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Aligned {
    pub ours: Option<Numbered>,
    pub theirs: Option<Numbered>,
    /// What Git has put into the file. Inside a conflict there is nothing yet.
    pub merged: Option<Box<str>>,
    /// The conflict this row belongs to. Its rows follow one another, and there is at least one.
    pub conflict: Option<usize>,
}

/// A line as it looks on the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Numbered {
    /// Its place in the whole file, from 1. Unknown when the file has no such line.
    pub number: Option<u32>,
    pub text: Box<str>,
}

/// Where the lines of a merged file come from in one version.
struct Origin {
    /// For every line of the merge: the line of the version.
    found: Vec<Option<usize>>,
    /// For every line of the merge, and its end: lines of the version that are gone before it.
    gone: Vec<Vec<usize>>,
}

/// Compares a version with the merge in which every conflict is settled its way.
fn origin(version: &[&str], merge: &[&str]) -> Origin {
    let mut origin = Origin {
        found: vec![None; merge.len()],
        gone: vec![Vec::new(); merge.len() + 1],
    };
    let deadline = Some(Instant::now() + PATIENCE);
    for change in capture_diff_slices_deadline(Algorithm::Myers, version, merge, deadline) {
        let (tag, from, to) = change.as_tag_tuple();
        if tag == DiffTag::Equal {
            for (from, to) in from.zip(to) {
                origin.found[to] = Some(from);
            }
        } else {
            origin.gone[to.start].extend(from);
        }
    }
    origin
}

/// `parts` with exact lines, and the whole files they were made of.
pub(crate) fn align(parts: &[Part], ours: &[u8], theirs: &[u8]) -> Vec<Aligned> {
    let texts = [ours, theirs].map(String::from_utf8_lossy);
    let versions = texts.each_ref().map(|text| {
        let lines = text.lines();
        lines.collect::<Vec<_>>()
    });
    // Without the file itself the numbers are unknown, and nothing counts as changed.
    let [our_origin, their_origin] = [0, 1].map(|side| {
        let merge: Vec<&str> = parts
            .iter()
            .flat_map(|part| match part {
                Part::Agreed(lines) => lines,
                Part::Conflict { ours, theirs } => [ours, theirs][side],
            })
            .map(|line| &**line)
            .collect();
        origin(&versions[side], &merge)
    });
    let origins = [our_origin, their_origin];
    let line = |side: usize, ix: usize| Numbered {
        number: u32::try_from(ix + 1).ok(),
        text: display(versions[side][ix].as_bytes()),
    };
    let mut rows = Vec::new();
    let mut at = [0, 0];
    let mut conflict = 0;
    // Lines that one version has and the merge has not.
    let gone = |rows: &mut Vec<Aligned>, at: [usize; 2]| {
        let [ours, theirs] = [0, 1].map(|side| &origins[side].gone[at[side]]);
        for ix in 0..ours.len().max(theirs.len()) {
            rows.push(Aligned {
                ours: ours.get(ix).map(|ix| line(0, *ix)),
                theirs: theirs.get(ix).map(|ix| line(1, *ix)),
                ..Aligned::default()
            });
        }
    };
    for part in parts {
        match part {
            Part::Agreed(lines) => {
                // The first row of lines that are gone and have no counterpart yet.
                let mut free = rows.len();
                for text in lines {
                    let before = rows.len();
                    gone(&mut rows, at);
                    if rows.len() > before {
                        free = before;
                    }
                    let [ours, theirs] =
                        [0, 1].map(|side| origins[side].found[at[side]].map(|ix| line(side, ix)));
                    at = at.map(|at| at + 1);
                    let merged = Some(display(text.as_bytes()));
                    // A changed line stands opposite the one it replaces.
                    let opposite = rows.get_mut(free).filter(|row| {
                        row.merged.is_none()
                            && (ours.is_none() || row.ours.is_none())
                            && (theirs.is_none() || row.theirs.is_none())
                            && ours.is_none() != theirs.is_none()
                    });
                    if let Some(row) = opposite {
                        row.merged = merged;
                        row.ours = row.ours.take().or(ours);
                        row.theirs = row.theirs.take().or(theirs);
                        free += 1;
                    } else {
                        rows.push(Aligned {
                            ours,
                            theirs,
                            merged,
                            conflict: None,
                        });
                        free = rows.len();
                    }
                }
            }
            Part::Conflict { ours, theirs } => {
                let sides = [ours, theirs];
                // Whatever is gone inside comes first: a conflict stays in one piece.
                for step in 0..ours.len().max(theirs.len()).max(1) {
                    let has = [0, 1].map(|side| step == 0 || step < sides[side].len());
                    for side in [0, 1] {
                        if has[side] {
                            let lost = &origins[side].gone[at[side] + step];
                            // Before the end of a part they belong to what follows.
                            if step < sides[side].len() {
                                rows.extend(lost.iter().map(|ix| {
                                    let mut row = Aligned::default();
                                    *(if side == 0 {
                                        &mut row.ours
                                    } else {
                                        &mut row.theirs
                                    }) = Some(line(side, *ix));
                                    row
                                }));
                            }
                        }
                    }
                }
                for step in 0..ours.len().max(theirs.len()).max(1) {
                    let [ours, theirs] = [0, 1].map(|side| {
                        let text = sides[side].get(step)?;
                        let found = origins[side].found[at[side] + step];
                        Some(Numbered {
                            number: found.and_then(|ix| u32::try_from(ix + 1).ok()),
                            text: display(text.as_bytes()),
                        })
                    });
                    rows.push(Aligned {
                        ours,
                        theirs,
                        merged: None,
                        conflict: Some(conflict),
                    });
                }
                at = [at[0] + ours.len(), at[1] + theirs.len()];
                conflict += 1;
            }
        }
    }
    gone(&mut rows, at);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<Box<str>> {
        text.split_whitespace().map(Into::into).collect()
    }

    /// Every row as `ours|theirs|merge`, with a dash for a gap.
    fn drawn(parts: &[Part], ours: &str, theirs: &str) -> Vec<String> {
        let file = |text: &str| lines(text).join("\r\n");
        let rows = align(parts, file(ours).as_bytes(), file(theirs).as_bytes());
        let side = |line: &Option<Numbered>| match line {
            Some(Numbered { number, text }) => format!("{}{text}", number.unwrap_or_default()),
            None => "-".into(),
        };
        rows.iter()
            .map(|row| {
                let merged = match (row.conflict, &row.merged) {
                    (Some(ix), _) => format!("#{ix}"),
                    (None, Some(text)) => text.to_string(),
                    (None, None) => "-".into(),
                };
                format!("{}|{}|{merged}", side(&row.ours), side(&row.theirs))
            })
            .collect()
    }

    #[test]
    fn what_one_side_added_or_removed_is_a_gap_on_the_other() {
        let parts = [
            Part::Agreed(lines("a new b c")),
            Part::Conflict {
                ours: lines("x y"),
                theirs: vec![],
            },
            Part::Agreed(lines("d")),
        ];
        assert_eq!(
            drawn(&parts, "a b old c x y d", "a new b c d"),
            [
                "1a|1a|a",
                "-|2new|new",
                "2b|3b|b",
                "3old|-|-",
                "4c|4c|c",
                "5x|-|#0",
                "6y|-|#0",
                "7d|5d|d",
            ]
        );
    }

    #[test]
    fn a_changed_line_stands_opposite_the_old_one() {
        let parts = [Part::Agreed(lines("a B1 B2 c"))];
        assert_eq!(
            drawn(&parts, "a b c", "a B1 B2 c"),
            ["1a|1a|a", "2b|2B1|B1", "-|3B2|B2", "3c|4c|c"]
        );
    }

    #[test]
    fn nothing_is_lost_when_the_file_was_edited_since() {
        let parts = [
            Part::Conflict {
                ours: lines("x other"),
                theirs: lines("z"),
            },
            Part::Agreed(lines("typed")),
        ];
        let rows = drawn(&parts, "x gone y", "z end");
        for line in ["1x", "2gone", "3y", "0other", "2end"] {
            assert!(
                rows.iter().any(|row| row.contains(line)),
                "{line}: {rows:?}"
            );
        }
        // Without the files there are still the conflicts.
        assert_eq!(drawn(&parts, "", "").len(), 3);
    }
}
