#![allow(clippy::unwrap_used, reason = "a missing row must fail the test")]

use std::collections::{BTreeSet, HashMap};

use rgit_graph::{Color, Layout, Row, Rows, Side};

type Commits = Vec<(u32, Vec<u32>)>;

fn layout(head: Option<u32>, commits: &Commits) -> Rows {
    let (mut layout, mut rows) = (Layout::new(head), Rows::default());
    for (id, parents) in commits {
        layout.push(&mut rows, *id, parents);
    }
    rows
}

fn lanes(row: Row<'_>, sides: [Side; 2]) -> BTreeSet<(u16, usize)> {
    row.edges
        .iter()
        .filter(|edge| sides.contains(&edge.side))
        .map(|edge| (edge.lane, edge.color.index()))
        .collect()
}

/// Follows every line from child to parent, the way an eye does.
fn assert_correct(commits: &Commits, rows: &Rows) {
    assert_eq!(rows.len(), commits.len());
    let row_of: HashMap<u32, usize> = commits
        .iter()
        .enumerate()
        .map(|(ix, c)| (c.0, ix))
        .collect();
    for (ix, (_, parents)) in commits.iter().enumerate() {
        let row = rows.get(ix).unwrap();
        let bottom = lanes(row, [Side::Through, Side::Out]);
        let next_top = rows
            .get(ix + 1)
            .map(|row| lanes(row, [Side::Through, Side::In]))
            .unwrap_or_default();
        assert_eq!(
            bottom,
            next_top,
            "lines break between rows {ix} and {}",
            ix + 1
        );

        let reached: BTreeSet<usize> = row
            .edges
            .iter()
            .filter(|edge| edge.side == Side::Out)
            .map(|edge| {
                (ix + 1..rows.len())
                    .find(|&below| {
                        rows.get(below)
                            .unwrap()
                            .edges
                            .iter()
                            .any(|e| e.side == Side::In && e.lane == edge.lane)
                    })
                    .unwrap()
            })
            .collect();
        let parents: BTreeSet<usize> = parents.iter().map(|id| row_of[id]).collect();
        assert_eq!(reached, parents, "row {ix} leads to the wrong commits");
    }
}

#[test]
fn a_straight_history_uses_one_lane() {
    let commits = vec![(3, vec![2]), (2, vec![1]), (1, vec![])];
    let rows = layout(Some(3), &commits);
    assert_correct(&commits, &rows);
    assert_eq!(rows.width(), 1);
    assert!((0..3).all(|ix| rows.get(ix).unwrap().color == Color::HEAD));
}

#[test]
fn a_merge_opens_a_lane_and_the_fork_closes_it() {
    let commits = vec![(4, vec![3, 2]), (3, vec![1]), (2, vec![1]), (1, vec![])];
    let rows = layout(Some(4), &commits);
    assert_correct(&commits, &rows);
    let lanes: Vec<_> = (0..4).map(|ix| rows.get(ix).unwrap().lane).collect();
    assert_eq!(lanes, [0, 0, 1, 0]);
}

#[test]
fn head_keeps_lane_zero_even_when_other_branches_are_newer() {
    let commits = vec![(4, vec![2]), (3, vec![2]), (2, vec![1]), (1, vec![])];
    let rows = layout(Some(2), &commits);
    assert_correct(&commits, &rows);
    assert_eq!(rows.get(0).unwrap().lane, 1);
    let head = rows.get(2).unwrap();
    assert_eq!((head.lane, head.color), (0, Color::HEAD));
    // Nothing is drawn in the reserved lane above it.
    assert!(rows.get(0).unwrap().edges.iter().all(|edge| edge.lane != 0));
}

#[test]
fn a_parent_that_came_first_leaves_no_endless_line() {
    let commits = vec![(1, vec![]), (3, vec![1]), (2, vec![])];
    let rows = layout(None, &commits);
    assert!(rows.get(2).unwrap().edges.is_empty());
}

#[test]
fn any_history_is_connected_correctly() {
    let mut seed = 0x9e37_79b9_u32;
    let mut random = move |below: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % below
    };
    for _ in 0..300 {
        let count = 2 + random(60);
        let commits: Commits = (0..count)
            .rev()
            .map(|id| {
                let mut parents = BTreeSet::new();
                for _ in 0..random(4).min(id) {
                    parents.insert(id - 1 - random(id.min(9)));
                }
                (id, parents.into_iter().collect())
            })
            .collect();
        let head = random(count);
        assert_correct(&commits, &layout(Some(head), &commits));
    }
}
