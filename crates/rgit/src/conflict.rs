//! What the page of a file in conflict shows, as plain rows: the two versions above, the result
//! below. All three are built from the same rows, so the same place is found in each of them.

use std::ops::Range;

use gpui_kit::SharedString;
use rgit_core::{Aligned, Choice, Conflicts, Numbered, Part, Side, shown};

type Lines = [Box<str>];

/// The two versions of conflict `ix`.
pub fn sides(found: &Conflicts, ix: usize) -> Option<(&Lines, &Lines)> {
    let mut conflicts = found.parts.iter().filter_map(|part| match part {
        Part::Conflict { ours, theirs } => Some((&**ours, &**theirs)),
        Part::Agreed(_) => None,
    });
    conflicts.nth(ix)
}

/// The lines a choice stands for. `None` for a text that was written.
pub fn picked(choice: Option<&Choice>, ours: usize, theirs: usize) -> Option<Vec<(Side, usize)>> {
    let all = |side, count| (0..count).map(move |ix| (side, ix));
    Some(match choice {
        None => Vec::new(),
        Some(Choice::Take(Side::Ours)) => all(Side::Ours, ours).collect(),
        Some(Choice::Take(Side::Theirs)) => all(Side::Theirs, theirs).collect(),
        Some(Choice::Both) => all(Side::Ours, ours)
            .chain(all(Side::Theirs, theirs))
            .collect(),
        Some(Choice::Lines(lines)) => lines.clone(),
        Some(Choice::Text(_)) => return None,
    })
}

/// Adds a line to the picked ones or takes it out. Lines of one side keep their order, and the
/// side that was picked first stays above the other.
pub fn toggled(mut lines: Vec<(Side, usize)>, line: (Side, usize)) -> Option<Choice> {
    if let Some(at) = lines.iter().position(|other| *other == line) {
        lines.remove(at);
    } else {
        let same = |other: &(Side, usize)| other.0 == line.0;
        let next = lines
            .iter()
            .position(|other| same(other) && other.1 > line.1);
        let last = lines.iter().rposition(same).map(|at| at + 1);
        lines.insert(next.or(last).unwrap_or(lines.len()), line);
    }
    // Taking the last line out means "not decided". For "nothing" there is a button.
    (!lines.is_empty()).then_some(Choice::Lines(lines))
}

/// Whether a choice has all of one version in it.
pub fn takes(choice: Option<&Choice>, side: Side, count: usize) -> bool {
    match choice {
        Some(Choice::Take(taken)) => *taken == side,
        Some(Choice::Both) => true,
        Some(Choice::Lines(lines)) => {
            count > 0 && lines.iter().filter(|line| line.0 == side).count() == count
        }
        Some(Choice::Text(_)) | None => false,
    }
}

/// Puts the whole of one version into a choice, or takes it out again. What was there first stays
/// above.
pub fn switched(choice: Option<&Choice>, side: Side, ours: usize, theirs: usize) -> Option<Choice> {
    let count = if side == Side::Ours { ours } else { theirs };
    let is_in = takes(choice, side, count);
    match (choice, side) {
        (Some(Choice::Take(_)), _) if is_in => return None,
        (Some(Choice::Both), Side::Ours) => return Some(Choice::Take(Side::Theirs)),
        (Some(Choice::Both), Side::Theirs) => return Some(Choice::Take(Side::Ours)),
        (Some(Choice::Take(_)), _) if ours == 0 || theirs == 0 => return Some(Choice::Both),
        (Some(Choice::Take(Side::Ours)), _) => return Some(Choice::Both),
        _ => {}
    }
    let mut lines = picked(choice, ours, theirs).unwrap_or_default();
    lines.retain(|line| line.0 != side);
    if !is_in {
        if lines.is_empty() {
            return Some(Choice::Take(side));
        }
        lines.extend((0..count).map(|ix| (side, ix)));
    }
    (!lines.is_empty()).then_some(Choice::Lines(lines))
}

/// One row of the upper half.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// The bar above conflict `ix`.
    Head(usize),
    /// A row of [`Conflicts::rows`], and which line of its conflict it is.
    Line(usize, usize),
}

/// What a line of a version is to the finished file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fate {
    Same,
    /// New in this version, and Git has taken it.
    Added,
    /// The other version has removed or replaced it, and Git has followed.
    Removed,
}

pub fn fate(row: &Aligned, side: Side) -> Fate {
    let (line, other) = match side {
        Side::Ours => (&row.ours, &row.theirs),
        Side::Theirs => (&row.theirs, &row.ours),
    };
    let Some(line) = line.as_ref().filter(|_| row.conflict.is_none()) else {
        return Fate::Same;
    };
    if row.merged.as_ref() != Some(&line.text) {
        Fate::Removed
    } else if other.as_ref().map(|other| &other.text) != Some(&line.text) {
        Fate::Added
    } else {
        Fate::Same
    }
}

/// A coloured piece of the strip beside the code.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub rows: Range<usize>,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Conflict(usize),
    Added,
    Removed,
}

/// The upper half.
#[derive(Debug, Default)]
pub struct Versions {
    pub places: Vec<Place>,
    /// Where the bar of each conflict is.
    pub heads: Vec<usize>,
    pub marks: Vec<Mark>,
    /// The longest text.
    pub widest: SharedString,
}

impl Versions {
    pub fn new(found: &Conflicts) -> Self {
        let mut this = Self::default();
        let mut line = 0;
        let mut widest = (0, "");
        for (ix, row) in found.rows.iter().enumerate() {
            let is_first = row.conflict.is_some_and(|ix| ix == this.heads.len());
            line = if is_first { 0 } else { line + 1 };
            if is_first {
                this.places.push(Place::Head(this.heads.len()));
                this.heads.push(this.places.len() - 1);
            }
            this.places.push(Place::Line(ix, line));
            let fates = [Side::Ours, Side::Theirs].map(|side| fate(row, side));
            let kind = match row.conflict {
                Some(ix) => Some(Kind::Conflict(ix)),
                None if fates.contains(&Fate::Added) => Some(Kind::Added),
                None if fates.contains(&Fate::Removed) => Some(Kind::Removed),
                None => None,
            };
            if let Some(kind) = kind {
                let end = this.places.len();
                let start = end - 1 - usize::from(is_first);
                match this.marks.last_mut() {
                    Some(mark) if mark.kind == kind && mark.rows.end == start => {
                        mark.rows.end = end;
                    }
                    _ => this.marks.push(Mark {
                        rows: start..end,
                        kind,
                    }),
                }
            }
            for Numbered { text, .. } in row.ours.iter().chain(&row.theirs) {
                let length = text.chars().count();
                if length > widest.0 {
                    widest = (length, text);
                }
            }
        }
        this.widest = widest.1.to_owned().into();
        this
    }
}

/// One line of the result.
#[derive(Debug, PartialEq)]
pub struct Row {
    pub text: SharedString,
    /// Its number in the finished file.
    pub number: Option<usize>,
    /// The conflict it comes from.
    pub conflict: Option<usize>,
    pub from: Origin,
    /// The row of the upper half it stands for. Never smaller than the one before.
    pub at: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Origin {
    /// The bar above a conflict.
    Head,
    Agreed,
    /// One of the versions has brought it, without a conflict.
    Added,
    Side(Side),
    Written,
    /// The versions have a line here, and the result does not.
    Gap,
}

pub fn result(found: &Conflicts, choices: &[Option<Choice>]) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut number = 0;
    // Rows and bars of the upper half before this one.
    let (mut at, mut conflict) = (0, 0);
    let mut ix = 0;
    while let Some(row) = found.rows.get(ix) {
        if row.conflict.is_none() {
            let is_new = [Side::Ours, Side::Theirs]
                .iter()
                .all(|side| fate(row, *side) != Fate::Same || side_is_missing(row, *side));
            number += usize::from(row.merged.is_some());
            rows.push(Row {
                text: row.merged.as_deref().unwrap_or_default().to_owned().into(),
                number: row.merged.is_some().then_some(number),
                conflict: None,
                from: match row.merged {
                    None => Origin::Gap,
                    Some(_) if is_new => Origin::Added,
                    Some(_) => Origin::Agreed,
                },
                at,
            });
            (at, ix) = (at + 1, ix + 1);
            continue;
        }
        let height = found.rows[ix..]
            .iter()
            .take_while(|row| row.conflict == Some(conflict))
            .count()
            .max(1);
        let (ours, theirs) = sides(found, conflict).unwrap_or_default();
        let choice = choices.get(conflict).and_then(Option::as_ref);
        let lines: Vec<(Origin, String)> = match (picked(choice, ours.len(), theirs.len()), choice)
        {
            (Some(picked), _) => picked
                .into_iter()
                .filter_map(|(side, ix)| {
                    let lines = if side == Side::Ours { ours } else { theirs };
                    Some((Origin::Side(side), shown(lines.get(ix)?).into()))
                })
                .collect(),
            (None, Some(Choice::Text(text))) => text
                .lines()
                .map(|line| (Origin::Written, shown(line).into()))
                .collect(),
            (None, _) => Vec::new(),
        };
        let mut push = |from, text: String, number, at| {
            rows.push(Row {
                text: text.into(),
                number,
                conflict: Some(conflict),
                from,
                at,
            });
        };
        push(Origin::Head, String::new(), None, at);
        // As high as above, whatever is chosen: what follows stays where it is.
        for step in 0..height.max(lines.len()) {
            let at = at + 1 + step.min(height - 1);
            match lines.get(step) {
                Some((from, text)) => {
                    number += 1;
                    push(*from, text.clone(), Some(number), at);
                }
                None => push(Origin::Gap, String::new(), None, at),
            }
        }
        at += 1 + height;
        ix += height;
        conflict += 1;
    }
    rows
}

fn side_is_missing(row: &Aligned, side: Side) -> bool {
    match side {
        Side::Ours => row.ours.is_none(),
        Side::Theirs => row.theirs.is_none(),
    }
}

/// Where the result has to be, in rows, when the upper half is at `at`. And the way back.
pub fn below(rows: &[Row], at: f32) -> f32 {
    let row = rows.partition_point(|row| as_f32(row.at) < at.floor());
    as_f32(row) + at.fract()
}

pub fn above(rows: &[Row], at: f32) -> f32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a row on the screen"
    )]
    let row = rows.get(at.max(0.) as usize).or(rows.last());
    row.map_or(0., |row| as_f32(row.at)) + at.fract()
}

#[expect(clippy::cast_precision_loss, reason = "files are not that long")]
pub fn as_f32(row: usize) -> f32 {
    row as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picked_lines_keep_the_order_of_their_side() {
        let (ours, theirs) = (Side::Ours, Side::Theirs);
        let pick = |lines: &[(Side, usize)], line| toggled(lines.to_vec(), line);
        assert_eq!(
            pick(&[(theirs, 1), (ours, 2)], (ours, 0)),
            Some(Choice::Lines(vec![(theirs, 1), (ours, 0), (ours, 2)]))
        );
        assert_eq!(
            pick(&[(theirs, 1), (ours, 2)], (theirs, 3)),
            Some(Choice::Lines(vec![(theirs, 1), (theirs, 3), (ours, 2)]))
        );
        assert_eq!(pick(&[(ours, 2)], (ours, 2)), None);
    }

    #[test]
    fn a_whole_version_is_switched_on_and_off() {
        let (ours, theirs) = (Side::Ours, Side::Theirs);
        let switch = |choice: Option<Choice>, side| switched(choice.as_ref(), side, 2, 1);
        assert_eq!(switch(None, ours), Some(Choice::Take(ours)));
        assert_eq!(switch(Some(Choice::Take(ours)), ours), None);
        assert_eq!(switch(Some(Choice::Take(ours)), theirs), Some(Choice::Both));
        assert_eq!(switch(Some(Choice::Both), ours), Some(Choice::Take(theirs)));
        // What was taken first stays above.
        let turned = switch(Some(Choice::Take(theirs)), ours);
        assert_eq!(
            turned,
            Some(Choice::Lines(vec![(theirs, 0), (ours, 0), (ours, 1)]))
        );
        assert!(takes(turned.as_ref(), ours, 2) && takes(turned.as_ref(), theirs, 1));
        assert_eq!(
            switch(turned, theirs),
            Some(Choice::Lines(vec![(ours, 0), (ours, 1)]))
        );
        // A version without lines can be taken, too.
        assert_eq!(switched(None, ours, 0, 3), Some(Choice::Take(ours)));
        let both = switched(Some(&Choice::Take(ours)), theirs, 0, 3);
        assert_eq!(both, Some(Choice::Both));
    }

    fn found() -> Conflicts {
        let line = |text: &str| {
            Some(Numbered {
                number: Some(1),
                text: text.into(),
            })
        };
        let row = |ours, theirs, merged: Option<&str>, conflict| Aligned {
            ours,
            theirs,
            merged: merged.map(Into::into),
            conflict,
        };
        Conflicts {
            parts: vec![
                Part::Agreed(vec!["1".into(), "new".into()]),
                Part::Conflict {
                    ours: vec!["a".into(), "b".into()],
                    theirs: vec!["c".into()],
                },
                Part::Agreed(vec!["2".into()]),
            ],
            rows: vec![
                row(line("1"), line("1"), Some("1"), None),
                row(None, line("new"), Some("new"), None),
                row(line("old"), None, None, None),
                row(line("a"), line("c"), None, Some(0)),
                row(line("b"), None, None, Some(0)),
                row(line("2"), line("2"), Some("2"), None),
            ],
            ..Conflicts::default()
        }
    }

    #[test]
    fn a_choice_does_not_move_what_follows() {
        let found = found();
        let versions = Versions::new(&found);
        assert_eq!(versions.heads, [3]);
        assert_eq!(versions.places.len(), 7);
        assert_eq!(
            versions.marks,
            [
                (1..2, Kind::Added),
                (2..3, Kind::Removed),
                (3..6, Kind::Conflict(0))
            ]
            .map(|(rows, kind)| Mark { rows, kind })
        );
        for choice in [None, Some(Choice::Take(Side::Theirs))] {
            let rows = result(&found, &[choice]);
            assert_eq!(rows.len(), versions.places.len());
            assert!(rows.iter().enumerate().all(|(ix, row)| row.at == ix));
        }
        let rows = result(&found, &[Some(Choice::Both)]);
        let numbers: Vec<_> = rows.iter().map(|row| row.number).collect();
        let expected = [
            Some(1),
            Some(2),
            None,
            None,
            Some(3),
            Some(4),
            Some(5),
            Some(6),
        ];
        assert_eq!(numbers, expected);
        assert_eq!(rows[1].from, Origin::Added);
        assert_eq!(rows[2].from, Origin::Gap);
        // Both halves find each other, also behind the longer result.
        assert!((below(&rows, 6.5) - 7.5).abs() < 0.01);
        assert!((above(&rows, 7.5) - 6.5).abs() < 0.01);
    }
}
