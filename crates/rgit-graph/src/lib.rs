//! Lays out a commit graph, one row per commit, in a single pass.
//!
//! [`Layout`] remembers only the open lanes, so rows can be produced while history is still being
//! read, and a row never changes after it was pushed. A row describes just the space it occupies:
//! drawing the visible rows needs nothing from their neighbours.
//!
//! Lanes are stable. A line stays in its lane until it reaches a commit, and lane 0 belongs to
//! `HEAD` for the whole graph.

use std::{collections::HashSet, hash::Hash};

/// Identifies one line of the graph. All its pieces share the colour.
///
/// [`Color::HEAD`] is the line of the current branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color(u16);

impl Color {
    pub const HEAD: Self = Self(0);

    pub fn index(self) -> usize {
        self.0.into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// From the top of the row to the bottom, past the commit.
    Through,
    /// From the top of the row into the commit: a child above.
    In,
    /// From the commit to the bottom of the row: a parent below.
    Out,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub lane: u16,
    pub color: Color,
    pub side: Side,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub lane: u16,
    pub color: Color,
    pub edges: &'a [Edge],
}

/// Laid out rows, stored flat: two allocations, however many rows there are.
#[derive(Clone, Debug, Default)]
pub struct Rows {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    width: u16,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    lane: u16,
    color: Color,
    edges_end: u32,
}

impl Rows {
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The number of lanes the widest row needs.
    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn get(&self, ix: usize) -> Option<Row<'_>> {
        let node = self.nodes.get(ix)?;
        let start = match ix.checked_sub(1) {
            Some(previous) => self.nodes.get(previous)?.edges_end,
            None => 0,
        };
        Some(Row {
            lane: node.lane,
            color: node.color,
            edges: self.edges.get(start as usize..node.edges_end as usize)?,
        })
    }

    fn edge(&mut self, lane: usize, color: Color, side: Side) {
        let lane = narrow(lane);
        self.width = self.width.max(lane.saturating_add(1));
        self.edges.push(Edge { lane, color, side });
    }

    fn finish(&mut self, lane: usize, color: Color) {
        let lane = narrow(lane);
        self.width = self.width.max(lane.saturating_add(1));
        self.nodes.push(Node {
            lane,
            color,
            edges_end: u32::try_from(self.edges.len()).unwrap_or(u32::MAX),
        });
    }
}

/// A graph with more than 65,535 parallel lines is not drawable anyway.
fn narrow(lane: usize) -> u16 {
    u16::try_from(lane).unwrap_or(u16::MAX)
}

/// The state between two rows: which commit every open lane is waiting for.
#[derive(Clone, Debug)]
pub struct Layout<K> {
    lanes: Vec<Option<Lane<K>>>,
    /// Commits already placed. With skewed clocks a parent can come before its child, and a lane
    /// waiting for it would run to the end of the graph.
    placed: HashSet<K>,
    last_color: u16,
}

#[derive(Clone, Copy, Debug)]
struct Lane<K> {
    next: K,
    color: Color,
    /// False for the lane kept free for `HEAD` until something leads to it.
    drawn: bool,
}

impl<K: Copy + Eq + Hash> Layout<K> {
    /// `head` is the current commit. Its lane is reserved from the first row on.
    pub fn new(head: Option<K>) -> Self {
        Self {
            lanes: head
                .map(|next| {
                    Some(Lane {
                        next,
                        color: Color::HEAD,
                        drawn: false,
                    })
                })
                .into_iter()
                .collect(),
            placed: HashSet::new(),
            last_color: 0,
        }
    }

    /// Appends the row of commit `id` to `rows`. Children have to be pushed before parents.
    pub fn push(&mut self, rows: &mut Rows, id: K, parents: &[K]) {
        self.placed.insert(id);

        let mut own = None;
        for (ix, slot) in self.lanes.iter_mut().enumerate() {
            let Some(lane) = *slot else { continue };
            let arrives = lane.next == id;
            if lane.drawn {
                let side = if arrives { Side::In } else { Side::Through };
                rows.edge(ix, lane.color, side);
            }
            if arrives {
                own.get_or_insert((ix, lane.color));
                *slot = None;
            }
        }
        let (own_ix, color) = match own {
            Some(own) => own,
            None => (self.free_lane(), self.new_color()),
        };

        let mut parents = parents.iter().copied();
        if let Some(first) = parents.next().filter(|id| !self.placed.contains(id)) {
            self.open(own_ix, first, color);
            rows.edge(own_ix, color, Side::Out);
        }
        for parent in parents
            .filter(|id| !self.placed.contains(id))
            .collect::<Vec<_>>()
        {
            let (ix, color) = match self.waiting_for(parent) {
                Some(found) => found,
                None => {
                    // The row's own lane is not reused, even when the first parent left it empty.
                    let ix = self.free_lane_except(own_ix);
                    let color = self.new_color();
                    self.open(ix, parent, color);
                    (ix, color)
                }
            };
            rows.edge(ix, color, Side::Out);
        }

        while self.lanes.last().is_some_and(Option::is_none) {
            self.lanes.pop();
        }
        rows.finish(own_ix, color);
    }

    /// The lane that already leads to `id`. It counts as drawn from now on.
    fn waiting_for(&mut self, id: K) -> Option<(usize, Color)> {
        self.lanes.iter_mut().enumerate().find_map(|(ix, lane)| {
            let lane = lane.as_mut().filter(|lane| lane.next == id)?;
            lane.drawn = true;
            Some((ix, lane.color))
        })
    }

    fn open(&mut self, ix: usize, next: K, color: Color) {
        if self.lanes.len() <= ix {
            self.lanes.resize_with(ix + 1, || None);
        }
        if let Some(slot) = self.lanes.get_mut(ix) {
            *slot = Some(Lane {
                next,
                color,
                drawn: true,
            });
        }
    }

    fn free_lane(&self) -> usize {
        self.free_lane_except(usize::MAX)
    }

    fn free_lane_except(&self, taken: usize) -> usize {
        (0..)
            .find(|&ix| ix != taken && self.lanes.get(ix).is_none_or(Option::is_none))
            .unwrap_or(self.lanes.len())
    }

    /// Never returns [`Color::HEAD`].
    fn new_color(&mut self) -> Color {
        self.last_color = self.last_color.checked_add(1).unwrap_or(1);
        Color(self.last_color)
    }
}
