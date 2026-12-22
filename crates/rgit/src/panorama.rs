//! Paints the history from left to right: the current branch is a line, the others are arcs above.
//!
//! The same rows as in the list, turned by a quarter: a lane becomes a height. A second way to
//! look at them is the flight, where the rows lead away from the eye.
//!
//! What stands where depends on the view alone. The mouse changes brightness, never places.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    App, Bounds, Entity, Font, FontWeight, Hsla, PathBuilder, Pixels, Point, SharedString, TextRun,
    Window, component::ActiveTheme as _, fill, font, point, size,
};
use rgit_core::{Commit, Page};
use rgit_graph::Side;

use crate::{
    graph,
    lettering::Slope,
    repository::{History, Label, LabelKind, Repository},
    theme, time,
};

/// Names stand closer than this only when one of them is marked.
const NAME_GAP: f32 = 19.;
/// Names lean back, so that every commit has room for one.
const LEAN: f32 = 0.86;
/// Rows the flight sees ahead.
const SIGHT: f32 = 120.;
/// While the list turns into the picture, rows further away are not drawn.
const MORPHED: usize = 320;

/// The part of the history that is visible.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// The row at the right edge. Below zero there is room for what is not committed yet.
    pub first: f32,
    /// The width of one commit.
    pub step: Pixels,
}

impl View {
    pub const START: Self = Self {
        first: -12.,
        step: theme::PANORAMA_STEP,
    };

    pub fn x_of(self, row: f32, bounds: Bounds<Pixels>) -> Pixels {
        bounds.right() - self.step * (row - self.first + 0.5)
    }

    /// The row at this place, maybe outside the history.
    pub fn row_at(self, x: Pixels, bounds: Bounds<Pixels>) -> f32 {
        (bounds.right() - x) / self.step + self.first - 0.5
    }

    pub fn rows(self, bounds: Bounds<Pixels>) -> f32 {
        bounds.size.width / self.step
    }

    /// Moves so that the history never leaves the window completely.
    pub fn clamped(self, count: usize, bounds: Bounds<Pixels>) -> Self {
        let rows = self.rows(bounds);
        let newest = -1. - rows * 0.1;
        let oldest = row(count) - rows * 0.9;
        // A history narrower than the window stands in its middle.
        let first = if oldest < newest {
            (row(count) - 1. - rows) / 2.
        } else {
            self.first.clamp(newest, oldest)
        };
        Self { first, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Panorama,
    Flight,
}

/// Where the list has its rows, so the picture can grow out of it.
#[derive(Clone, Copy, Debug, Default)]
pub struct ListPlace {
    pub bounds: Bounds<Pixels>,
    /// How far it is scrolled.
    pub offset: Pixels,
    /// The place of row 0.
    pub first: usize,
}

#[derive(Clone)]
pub struct Look {
    /// Where the names stand that were drawn last. The mouse finds a commit by its name, too.
    pub signs: Rc<RefCell<Vec<Sign>>>,
    pub view: View,
    pub mode: Mode,
    pub selected: Option<usize>,
    pub hovered: Option<usize>,
    /// The branch that stays bright, and how much the others have stepped back.
    pub highlighted: Option<(usize, f32)>,
    /// From 0, where the rows are still in the list, to 1.
    pub opened: f32,
    pub list: Option<ListPlace>,
    /// In the flight: the row at the eye, and how far it has turned aside.
    pub eye: (f32, f32),
    pub mouse: Option<Point<Pixels>>,
    /// Names of commits and months. Off where the picture is only a preview.
    pub has_names: bool,
    /// The height of a lane follows what is visible, but not at once.
    pub gap: Rc<Cell<Option<Pixels>>>,
}

/// The place of a name, and the row it belongs to.
#[derive(Clone, Copy)]
pub struct Sign {
    row: usize,
    shape: Shape,
}

#[derive(Clone, Copy)]
enum Shape {
    Plate(Bounds<Pixels>),
    /// A leaning text and its width.
    Slope(Slope, Pixels),
}

impl Sign {
    fn plate(row: usize, place: Bounds<Pixels>) -> Self {
        let shape = Shape::Plate(place);
        Self { row, shape }
    }

    fn contains(&self, at: Point<Pixels>) -> bool {
        match self.shape {
            Shape::Plate(place) => place.contains(&at),
            Shape::Slope(slope, width) => slope.contains(at, width),
        }
    }
}

pub fn row(ix: usize) -> f32 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a history has fewer than 2^24 commits on screen"
    )]
    let row = ix as f32;
    row
}

/// The rows from `from` to `to`, both rounded outwards.
/// The row a place in the picture belongs to.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a row on the screen"
)]
fn ix_of(row: f32) -> usize {
    row.round().max(0.) as usize
}

fn between(from: f32, to: f32, count: usize) -> std::ops::Range<usize> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to what exists first"
    )]
    let index = |row: f32| row.clamp(0., self::row(count)) as usize;
    index(from.floor())..index(to.ceil() + 1.)
}

pub fn ease(part: f32) -> f32 {
    part * part * (3. - 2. * part)
}

pub fn mix(from: f32, to: f32, part: f32) -> f32 {
    from + (to - from) * part
}

/// Where everything is.
#[derive(Clone)]
struct Space {
    bounds: Bounds<Pixels>,
    look: Look,
    base: Pixels,
    gap: Pixels,
    /// The row in the middle: around it the list turns first.
    middle: f32,
}

impl Space {
    /// A place in the picture, and how near it is. `None` behind the eye.
    fn place(&self, row: f32, lane: f32) -> Option<(Point<Pixels>, f32)> {
        match self.look.mode {
            Mode::Panorama => {
                let x = self.look.view.x_of(row, self.bounds);
                Some((point(x, self.base - self.gap * lane), 1.))
            }
            Mode::Flight => {
                let (eye, turn) = self.look.eye;
                let distance = 270. + (row - eye) * 50.;
                if distance < 70. {
                    return None;
                }
                let near = 640. / distance;
                let aside = (lane - 1.2) * 66. + turn * distance * 0.25;
                let (left, top) = (self.bounds.left(), self.bounds.top());
                let at = point(
                    left + self.bounds.size.width * 0.4 + Pixels::from(aside * near),
                    top + self.bounds.size.height * 0.14 + theme::FLIGHT_DEPTH * near,
                );
                Some((at, near.min(1.6)))
            }
        }
    }

    /// How far a row is on its way from the list.
    fn arrived(&self, row: f32) -> f32 {
        let late = ((row - self.middle).abs() / 90.).min(1.) * 0.6;
        ease((self.look.opened * 1.6 - late).clamp(0., 1.))
    }

    fn at(&self, row: f32, lane: f32) -> Option<(Point<Pixels>, f32)> {
        let (to, near) = self.place(row, lane)?;
        let Some(list) = self.look.list.filter(|_| self.look.opened < 1.) else {
            return Some((to, near));
        };
        let part = self.arrived(row);
        let from = point(
            list.bounds.left() + theme::LANE_WIDTH * (lane + 0.75),
            list.bounds.top() + theme::row_height() * (row + self::row(list.first) + 0.5)
                - list.offset,
        );
        let rise = part * part * (2. - part);
        let at = point(
            from.x + (to.x - from.x) * part,
            from.y + (to.y - from.y) * rise,
        );
        Some((at, mix(1., near, part)))
    }

    /// Rows a line needs to leave its lane.
    fn turn(&self, run: &Run) -> f32 {
        (52. / f32::from(self.look.view.step))
            .max(0.95)
            .min((run.older - run.newer) / 2.)
    }

    /// The colour of a branch, dimmed while another one is under the mouse.
    fn sign(&self, sign: Sign) {
        self.look.signs.borrow_mut().push(sign);
    }

    fn color(&self, index: usize) -> Hsla {
        self.dimmed(index, 0.28)
    }

    fn dimmed(&self, index: usize, rest: f32) -> Hsla {
        let color = theme::branch(index);
        match self.look.highlighted {
            Some((highlighted, part)) if highlighted != index => color.opacity(mix(1., rest, part)),
            _ => color,
        }
    }

    fn is_level(&self) -> bool {
        self.look.mode == Mode::Panorama && self.look.opened >= 1.
    }

    /// Text and other small things come last.
    fn late(&self) -> f32 {
        ((self.look.opened - 0.72) / 0.28).clamp(0., 1.)
    }
}

/// A line in one lane, from a commit to its parent.
struct Run {
    newer: f32,
    older: f32,
    from: u16,
    lane: u16,
    to: u16,
    color: usize,
    is_current: bool,
    is_waiting: bool,
    /// The branch that was merged here.
    merged: Option<SharedString>,
}

type Rows = [(usize, Arc<Page>, usize)];

/// Joins the pieces that belong to one line. The rows know only their own piece.
fn runs(rows: &Rows) -> Vec<Run> {
    let Some(first) = rows.first().map(|(ix, ..)| row(*ix) - 1.) else {
        return Vec::new();
    };
    let mut open: Vec<Option<Run>> = Vec::new();
    let mut runs = Vec::new();
    let mut last = first;
    for (ix, page, in_page) in rows {
        let (Some(node), Some(commit)) = (page.graph.get(*in_page), page.commits.get(*in_page))
        else {
            continue;
        };
        last = row(*ix);
        let entering = |lane: u16, color: usize| Run {
            newer: first,
            older: last,
            from: lane,
            lane,
            to: lane,
            color,
            is_current: commit.is_current,
            is_waiting: false,
            merged: None,
        };
        for edge in node.edges {
            let lane = usize::from(edge.lane);
            if open.len() <= lane {
                open.resize_with(lane + 1, || None);
            }
            let Some(slot) = open.get_mut(lane) else {
                continue;
            };
            let color = edge.color.index();
            match edge.side {
                Side::Through => {
                    if slot.is_none() {
                        *slot = Some(entering(edge.lane, color));
                    }
                }
                Side::In => {
                    let mut run = slot.take().unwrap_or_else(|| entering(edge.lane, color));
                    run.older = last;
                    run.to = node.lane;
                    runs.push(run);
                }
                Side::Out => {}
            }
        }
        for edge in node.edges.iter().filter(|edge| edge.side == Side::Out) {
            let is_first = edge.color == node.color;
            if let Some(slot) = open.get_mut(usize::from(edge.lane)) {
                *slot = Some(Run {
                    from: node.lane,
                    newer: last,
                    is_waiting: is_first && commit.is_current && !commit.is_published,
                    merged: (commit.parents.len() > 1 && edge.lane != node.lane)
                        .then(|| merged_branch(&commit.summary))
                        .flatten(),
                    ..entering(edge.lane, edge.color.index())
                });
            }
        }
    }
    for mut run in open.into_iter().flatten() {
        run.older = last + 1.;
        runs.push(run);
    }
    runs
}

/// The name in the message that Git and the servers write for a merge.
fn merged_branch(summary: &str) -> Option<SharedString> {
    let rest = summary.strip_prefix("Merge ")?;
    let name = if let Some((_, from)) = rest
        .strip_prefix("pull request ")
        .and_then(|rest| rest.split_once(" from "))
    {
        from.split_once('/').map_or(from, |(_, branch)| branch)
    } else if let Some(quoted) = rest.split('\'').nth(1) {
        quoted
    } else {
        rest
    };
    let is_name = !name.is_empty() && !name.contains(' ');
    is_name.then(|| name.to_owned().into())
}

pub fn paint(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    repository: &Entity<Repository>,
    look: &Look,
    cx: &mut App,
) {
    let entity = repository.clone();
    let repository = entity.read(cx);
    let history = repository.history();
    let view = look.view;
    let middle = match look.mode {
        Mode::Panorama => view.first + view.rows(bounds) / 2.,
        Mode::Flight => look.eye.0,
    };
    let mut visible = match look.mode {
        Mode::Panorama => between(
            view.first - 1.,
            view.first + view.rows(bounds) + 1.,
            history.len(),
        ),
        Mode::Flight => between(look.eye.0 - 4., look.eye.0 + SIGHT, history.len()),
    };
    if let Some(list) = look.list.filter(|_| look.opened < 1.) {
        let top = list.offset / theme::row_height();
        let shown = between(
            top,
            top + list.bounds.size.height / theme::row_height(),
            history.len(),
        );
        let start = visible.start.min(shown.start);
        if visible.end.max(shown.end) - start < MORPHED {
            visible = start..visible.end.max(shown.end);
        }
    }
    let rows: Vec<(usize, Arc<Page>, usize)> = visible
        .filter_map(|ix| {
            let (page, row) = history.locate(ix)?;
            Some((ix, page.clone(), row))
        })
        .collect();
    let labels: Vec<(usize, Vec<Label>)> = rows
        .iter()
        .filter_map(|(ix, page, row)| {
            let labels = repository.labels(page.commits.get(*row)?.id);
            (!labels.is_empty()).then(|| (*ix, labels.to_vec()))
        })
        .collect();
    let sizes: Vec<u16> = rows
        .iter()
        .map(|(_, page, row)| {
            let commit = page.commits.get(*row);
            commit.map_or(0, |commit| repository.size_of(commit.id))
        })
        .collect();
    let is_dirty = !repository.status().is_clean();
    let lines = runs(&rows);

    let base = bounds.top()
        + bounds.size.height
            * if look.has_names {
                theme::PANORAMA_BASE
            } else {
                theme::PREVIEW_BASE
            };
    let highest = lines.iter().map(|run| run.lane).max().unwrap_or(0).max(1);
    let room = base - bounds.top() - theme::PANORAMA_MARGIN;
    let wanted = (room / f32::from(highest)).min(theme::PANORAMA_LANE);
    let gap = match look.gap.get() {
        Some(gap) if (gap - wanted).abs() > theme::DOT_SIZE / 4. => {
            window.request_animation_frame();
            gap + (wanted - gap) * 0.065
        }
        _ => wanted,
    };
    look.gap.set(Some(gap));
    let space = Space {
        bounds,
        look: look.clone(),
        base,
        gap,
        middle,
    };

    look.signs.borrow_mut().clear();
    let late = space.late();
    match look.mode {
        Mode::Panorama => paint_grid(window, &space),
        Mode::Flight => paint_ground(window, &space),
    }
    if look.has_names && look.mode == Mode::Panorama && late > 0. {
        paint_months(window, &space, &rows, cx);
        paint_bars(window, &space, &rows, &sizes);
    }
    for run in &lines {
        paint_run(window, &space, run);
    }
    if is_dirty {
        paint_uncommitted(window, &space, &labels, cx);
    }
    paint_nodes(window, &space, &rows, &labels, &sizes, cx);
    if late <= 0. {
        return;
    }
    let mut taken = Vec::new();
    paint_labels(window, &space, &rows, &labels, &mut taken, cx);
    match look.mode {
        Mode::Panorama if look.has_names => {
            let known: Vec<_> = labels.iter().flat_map(|(_, labels)| labels).collect();
            let lines = lines.iter().filter(|run| {
                let name = run.merged.as_ref();
                !known.iter().any(|label| Some(&label.name) == name)
            });
            paint_branch_names(window, &space, &lines.collect::<Vec<_>>(), &mut taken, cx);
            paint_names(window, &space, &rows, cx);
        }
        Mode::Flight => paint_flight_names(window, &space, &rows, &mut taken, cx),
        Mode::Panorama => {}
    }
}

/// The commit under the mouse. Below the line only the column counts: the names stand there.
pub fn nearest(
    at: Point<Pixels>,
    bounds: Bounds<Pixels>,
    history: &History,
    look: &Look,
) -> Option<usize> {
    // The last one was drawn above the others.
    if let Some(sign) = look
        .signs
        .borrow()
        .iter()
        .rev()
        .find(|sign| sign.contains(at))
    {
        return Some(sign.row).filter(|row| *row < history.len());
    }
    let base = bounds.top() + bounds.size.height * theme::PANORAMA_BASE;
    let space = Space {
        bounds,
        look: look.clone(),
        base,
        gap: look.gap.get()?,
        middle: 0.,
    };
    // From far away there are bars instead of names: each one is a column.
    let has_bars = look.mode == Mode::Panorama && look.view.step < theme::BARS_UNTIL;
    let is_below = has_bars && at.y > base + theme::NODE_RADIUS;
    let rows = match look.mode {
        Mode::Panorama => {
            let row = look.view.row_at(at.x, bounds);
            let reach = theme::NODE_RADIUS * 6. / look.view.step;
            between(row - reach, row + reach, history.len())
        }
        Mode::Flight => between(look.eye.0 - 4., look.eye.0 + SIGHT, history.len()),
    };
    let distances = rows.filter_map(|ix| {
        let (page, in_page) = history.locate(ix)?;
        let node = page.graph.get(in_page)?;
        let (place, _) = space.place(row(ix), f32::from(node.lane))?;
        let across = f32::from(place.x - at.x);
        let down = if is_below {
            0.
        } else {
            f32::from(place.y - at.y)
        };
        Some((ix, across.hypot(down)))
    });
    distances
        .filter(|(_, distance)| *distance < f32::from(theme::NODE_RADIUS) * 6.5)
        .min_by(|(_, one), (_, other)| one.total_cmp(other))
        .map(|(ix, _)| ix)
}

/// Dots that follow the history slowly, and wake up under the mouse.
fn paint_grid(window: &mut Window, space: &Space) {
    let step = theme::LANE_WIDTH;
    let bounds = space.bounds;
    let moved = (space.look.view.step * space.look.view.first * 0.35) % step;
    let (late, color) = (space.late(), theme::ring());
    let mut y = bounds.top() + step * 0.7;
    while y < bounds.bottom() {
        let mut x = bounds.left() + moved - step;
        while x < bounds.right() {
            let near = space.look.mouse.map_or(0., |mouse| {
                let (across, down) = (f32::from(x - mouse.x), f32::from(y - mouse.y));
                (1. - across.hypot(down) / 120.).max(0.)
            });
            let dot = theme::DOT_SIZE * (1. + near);
            let dot = Bounds::new(point(x, y), size(dot, dot));
            window.paint_quad(fill(dot, color.opacity(late * (0.1 + near * 0.5))));
            x += step;
        }
        y += step;
    }
}

/// The ground under the flight.
fn paint_ground(window: &mut Window, space: &Space) {
    let eye = space.look.eye.0;
    let opened = space.look.opened;
    for ahead in 0..46_u8 {
        for aside in -14..=14_i8 {
            let lane = f32::from(aside);
            let row = eye.floor() + f32::from(ahead) - 3.;
            let Some((at, near)) = space.place(row, lane) else {
                continue;
            };
            if !space.bounds.contains(&at) {
                continue;
            }
            let part = (0.5 - f32::from(ahead) / 90.).clamp(0., 1.) * 0.7 * opened;
            let dot = theme::DOT_SIZE * (0.4 + 1.2 * near);
            let dot = Bounds::new(at, size(dot, dot));
            window.paint_quad(fill(dot, theme::ring().opacity(part)));
        }
    }
}

fn paint_run(window: &mut Window, space: &Space, run: &Run) {
    let fade = (space.look.opened * 4.5).min(1.);
    let color = space.color(run.color);
    let color = color.opacity(fade * if run.is_current { 1. } else { 0.78 });
    let is_straight = run.from == run.lane && run.to == run.lane;
    if is_straight && space.is_level() {
        let (Some((right, _)), Some((left, _))) = (
            space.at(run.newer, f32::from(run.lane)),
            space.at(run.older, f32::from(run.lane)),
        ) else {
            return;
        };
        if run.lane > 0 {
            let veil = Bounds::from_corners(left, point(right.x, space.base));
            window.paint_quad(fill(veil, color.opacity(theme::VEIL)));
        }
        graph::level(window, color, left, right.x);
        if run.is_waiting {
            paint_waiting(window, &[right, left], space.late());
        }
        return;
    }
    let turn = space.turn(run);
    let (from, lane, to) = (f32::from(run.from), f32::from(run.lane), f32::from(run.to));
    let mut points = Vec::with_capacity(24);
    let mut add = |row: f32, lane: f32| points.extend(space.at(row, lane).map(|(at, _)| at));
    add(run.newer, from);
    let steps = 10_u8;
    if run.from != run.lane {
        for step in 1..=steps {
            let part = f32::from(step) / f32::from(steps);
            add(run.newer + turn * part, mix(from, lane, ease(part)));
        }
    }
    if !space.is_level() {
        // On the way every line is bent, so it needs places in between.
        let mut row = run.newer + turn;
        let stop = (run.older - turn).min(space.look.eye.0.max(space.middle) + SIGHT);
        while row < stop {
            add(row, lane);
            row += 2.;
        }
    }
    if run.to != run.lane {
        for step in 0..steps {
            let part = f32::from(step) / f32::from(steps);
            add(run.older - turn * (1. - part), mix(lane, to, ease(part)));
        }
    }
    add(run.older, to);
    let [start, .., end] = &*points else { return };
    let late = space.late();
    if space.look.mode == Mode::Panorama && late > 0. {
        // A veil down to the ground, so that an arc is one body.
        let mut veil = PathBuilder::fill();
        veil.move_to(point(start.x, space.base));
        for at in &points {
            veil.line_to(*at);
        }
        veil.line_to(point(end.x, space.base));
        veil.close();
        graph::paint(window, veil, color.opacity(theme::VEIL * late));
    }
    for (width, opacity) in [(theme::GLOW_WIDTH, theme::GLOW), (theme::LINE_WIDTH, 1.)] {
        graph::paint(
            window,
            polyline(PathBuilder::stroke(width), &points),
            color.opacity(opacity),
        );
    }
    if run.is_waiting {
        paint_waiting(window, &points, late);
    }
}

fn polyline(mut path: PathBuilder, points: &[Point<Pixels>]) -> PathBuilder {
    for (ix, at) in points.iter().enumerate() {
        if ix == 0 {
            path.move_to(*at);
        } else {
            path.line_to(*at);
        }
    }
    path
}

/// Commits that wait for a push are marked on their line.
fn paint_waiting(window: &mut Window, points: &[Point<Pixels>], late: f32) {
    let path = PathBuilder::stroke(theme::LINE_WIDTH).dash_array(&theme::WAITING);
    let path = polyline(path, points);
    graph::paint(window, path, theme::ring().opacity(late));
}

fn paint_uncommitted(window: &mut Window, space: &Space, labels: &[(usize, Vec<Label>)], cx: &App) {
    let head = labels
        .iter()
        .find(|(_, labels)| labels.iter().any(|label| label.kind == LabelKind::Current))
        .map_or(0., |(ix, _)| self::row(*ix));
    let (Some((node, _)), Some((head, _))) = (space.at(-1., 0.), space.at(head, 0.)) else {
        return;
    };
    let color = space.color(0);
    let mut path = PathBuilder::stroke(theme::LINE_WIDTH).dash_array(&theme::DASHES);
    path.move_to(head);
    path.line_to(node);
    graph::paint(window, path, color);
    let radius = theme::NODE_RADIUS * 1.6;
    graph::circle(window, node, radius, cx.theme().background);
    graph::dashed_ring(window, node, radius, color);
}

/// A bigger commit is a bigger dot.
fn node_radius(files: u16) -> f32 {
    2.2 + (f32::from(files) * 0.25).min(2.)
}

fn paint_nodes(
    window: &mut Window,
    space: &Space,
    rows: &Rows,
    labels: &[(usize, Vec<Label>)],
    sizes: &[u16],
    cx: &App,
) {
    let look = &space.look;
    let background = cx.theme().background;
    let fade = (look.opened * 4.5).min(1.);
    let zoom = (look.view.step / theme::PANORAMA_STEP).clamp(0.45, 1.5);
    for ((ix, page, row), files) in rows.iter().zip(sizes) {
        let (Some(node), Some(commit)) = (page.graph.get(*row), page.commits.get(*row)) else {
            continue;
        };
        let Some((at, near)) = space.at(self::row(*ix), f32::from(node.lane)) else {
            continue;
        };
        let is_selected = look.selected == Some(*ix);
        let has_label = labels.binary_search_by_key(ix, |(ix, _)| *ix).is_ok();
        let scale = match look.mode {
            Mode::Panorama => zoom,
            Mode::Flight => near.clamp(0.35, 1.7) * 1.3,
        };
        let radius = if is_selected || look.hovered == Some(*ix) {
            5.5
        } else if has_label {
            4.
        } else {
            node_radius(*files)
        };
        let radius = Pixels::from(radius * scale);
        let color = space.dimmed(node.color.index(), 0.35);
        let color = color.opacity(fade);
        let is_named = look.has_names && look.mode == Mode::Panorama;
        if is_named && node.lane > 0 && look.view.step > theme::NAMES_FROM && space.is_level() {
            let stem =
                Bounds::from_corners(point(at.x, at.y), point(at.x + theme::HAIRLINE, space.base));
            window.paint_quad(fill(stem, color.opacity(0.22)));
        }
        if is_selected {
            graph::halo(window, at, theme::NODE_RADIUS * 6., color);
        } else if has_label {
            graph::halo(window, at, theme::NODE_RADIUS * 3.2, color);
        }
        graph::circle(window, at, radius + theme::HAIRLINE * 1.6, background);
        if is_selected {
            graph::circle(window, at, radius, theme::ring());
        } else if commit.is_stash {
            graph::circle(window, at, radius, background);
            graph::dashed_ring(window, at, radius, color);
        } else {
            graph::disc(window, at, radius, color, commit.is_published, background);
        }
        if is_selected && is_named {
            let late = space.late();
            let top = space.bounds.top() + theme::PANORAMA_MARGIN * 0.8;
            for (from, to) in [(top, at.y - radius * 2.), (at.y + radius * 2., space.base)] {
                if to > from {
                    let line =
                        Bounds::from_corners(point(at.x, from), point(at.x + theme::HAIRLINE, to));
                    window.paint_quad(fill(line, theme::ring().opacity(0.9 * late)));
                }
            }
        }
    }
}

/// Months, and days when there is room for them.
fn paint_months(window: &mut Window, space: &Space, rows: &Rows, cx: &mut App) {
    let commit = |(_, page, row): &(usize, Arc<Page>, usize)| {
        page.commits.get(*row).map(|commit: &Commit| commit.time)
    };
    let now = time::now();
    let has_days = space.look.view.step > theme::DAYS_FROM;
    let name = |time| {
        if has_days {
            time::day(time, now)
        } else {
            time::month(time, now)
        }
    };
    let bounds = space.bounds;
    let color = cx.theme().foreground.opacity(0.75 * space.late());
    let mut last: Option<String> = None;
    let mut free = bounds.right();
    for row in rows {
        let Some(name) = commit(row).map(name) else {
            continue;
        };
        if last.as_ref() == Some(&name) {
            continue;
        }
        let x = space.look.view.x_of(self::row(row.0) - 0.5, bounds);
        if last.is_some() {
            let line = Bounds::from_corners(
                point(x, bounds.top() + theme::PANORAMA_MARGIN * 0.75),
                point(x + theme::HAIRLINE, bounds.bottom()),
            );
            window.paint_quad(fill(line, theme::ring().opacity(0.16 * space.late())));
        }
        let line = shape(window, name.clone().into(), color, false, cx);
        last = Some(name);
        let left = (x - line.width - theme::CHIP_RADIUS * 2.)
            .min(bounds.right() - line.width - theme::PANORAMA_TEXT * 2.);
        if left + line.width < free && left > bounds.left() {
            free = left - theme::PANORAMA_TEXT;
            draw(
                window,
                &line,
                point(left, bounds.bottom() - theme::PANORAMA_TEXT * 2.2),
                cx,
            );
        }
    }
}

/// From far away names turn into bars: how many files each commit has changed.
fn paint_bars(window: &mut Window, space: &Space, rows: &Rows, sizes: &[u16]) {
    let step = space.look.view.step;
    let part = ((theme::BARS_UNTIL - step) / theme::BARS_FADE).clamp(0., 1.) * space.late();
    if part <= 0. {
        return;
    }
    for ((ix, page, row), files) in rows.iter().zip(sizes) {
        let Some(node) = page.graph.get(*row) else {
            continue;
        };
        let x = space.look.view.x_of(self::row(*ix), space.bounds);
        let height = theme::bar_height(*files);
        let bar = Bounds::new(
            point(x - step * 0.36, space.base + theme::PANORAMA_TEXT),
            size((step * 0.72).max(theme::HAIRLINE), height),
        );
        let color = space.dimmed(node.color.index(), 0.35);
        window.paint_quad(fill(bar, color.opacity(0.6 * part)));
    }
}

/// Names of branches and tags above their commits. What finds no room is left out.
fn paint_labels(
    window: &mut Window,
    space: &Space,
    rows: &Rows,
    labels: &[(usize, Vec<Label>)],
    taken: &mut Vec<Bounds<Pixels>>,
    cx: &mut App,
) {
    let first = rows.first().map_or(0, |(ix, ..)| *ix);
    let mut order: Vec<_> = labels
        .iter()
        .flat_map(|(ix, labels)| {
            let two = labels.iter().take(2).enumerate();
            two.map(move |(level, label)| (*ix, level, label))
        })
        .collect();
    // The current branch chooses its place first.
    order.sort_by_key(|(_, _, label)| label.kind != LabelKind::Current);
    let late = space.late();
    for (ix, level, label) in order {
        let Some((_, page, row)) = rows.get(ix - first) else {
            continue;
        };
        let Some(node) = page.graph.get(*row) else {
            continue;
        };
        let Some((at, near)) = space.at(self::row(ix), f32::from(node.lane)) else {
            continue;
        };
        if near < 0.3 {
            continue;
        }
        let color = space.dimmed(node.color.index(), 0.35);
        let color = color.opacity(late);
        let is_current = label.kind == LabelKind::Current;
        let front = if is_current {
            cx.theme().primary_foreground
        } else {
            color
        };
        let line = shape(window, label.name.clone(), front, true, cx);
        let padding = theme::CHIP_RADIUS * 1.75;
        let chip = size(line.width + padding * 2., theme::CHIP_HEIGHT);
        let up = chip.height * 1.2 * self::row(level);
        let origin = point(
            (at.x - chip.width / 2.)
                .min(space.bounds.right() - chip.width - theme::CHIP_RADIUS)
                .max(space.bounds.left() + theme::CHIP_RADIUS),
            at.y - chip.height - theme::NODE_RADIUS * 2.7 - up,
        );
        let place = Bounds::new(origin, chip);
        if taken.iter().any(|other| other.intersects(&place)) {
            continue;
        }
        let back = if is_current {
            color
        } else {
            color.opacity(0.2)
        };
        let radius = theme::CHIP_RADIUS;
        let background = cx.theme().background.opacity(late);
        window.paint_quad(fill(place, background).corner_radii(radius));
        window.paint_quad(fill(place, back).corner_radii(radius));
        draw_in(window, &line, place, padding, cx);
        taken.push(place);
        space.sign(Sign::plate(ix, place));
    }
}

/// Merged branches have no label any more. The merge remembers their names.
fn paint_branch_names(
    window: &mut Window,
    space: &Space,
    runs: &[&Run],
    taken: &mut Vec<Bounds<Pixels>>,
    cx: &mut App,
) {
    for run in runs {
        let Some(name) = &run.merged else { continue };
        let mut older = run.older;
        let mut end = run.to;
        // The commits of the branch cut its line into pieces.
        while end == run.lane
            && let Some(next) = runs
                .iter()
                .find(|next| next.lane == run.lane && (next.newer - older).abs() < 0.1)
            && next.from == run.lane
        {
            older = next.older;
            end = next.to;
        }
        let view = space.look.view;
        let (left, right) = (
            view.x_of(older, space.bounds),
            view.x_of(run.newer, space.bounds),
        );
        let color = space.color(run.color);
        let color = color.opacity(space.late());
        let line = shape(window, name.clone(), color, true, cx);
        if right - left < line.width + theme::PANORAMA_TEXT * 2. {
            continue;
        }
        let place = Bounds::new(
            point(
                (left + right - line.width) / 2.,
                space.base
                    - space.gap * f32::from(run.lane)
                    - theme::CHIP_HEIGHT
                    - theme::NODE_RADIUS * 1.5,
            ),
            size(line.width, theme::CHIP_HEIGHT),
        );
        if !taken.iter().any(|other| other.intersects(&place)) {
            draw_in(window, &line, place, Pixels::ZERO, cx);
            taken.push(place);
            // Its newest commit, or the merge if the branch has none of its own in sight.
            let is_own = run.to == run.lane && run.older < run.newer + SIGHT;
            let row = if is_own { run.older } else { run.newer };
            space.sign(Sign::plate(ix_of(row), place));
        }
    }
}

/// Messages under the line. Every commit has its own place, so nothing moves when one is marked.
fn paint_names(window: &mut Window, space: &Space, rows: &Rows, cx: &App) {
    let look = &space.look;
    let step = f32::from(look.view.step);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small number above zero"
    )]
    let every = (NAME_GAP / step).ceil().max(1.) as usize;
    let room = (space.bounds.bottom() - space.base - theme::PANORAMA_TEXT * 4.) * 1.28;
    let (late, foreground) = (space.late(), cx.theme().foreground);
    let slope_at = |ix: usize, is_strong| Slope {
        end: point(
            look.view.x_of(row(ix), space.bounds) + theme::HAIRLINE * 3.,
            space.base + theme::PANORAMA_TEXT * 1.4,
        ),
        angle: LEAN,
        size: theme::PANORAMA_TEXT,
        is_strong,
    };
    let is_marked = |ix: usize| look.selected == Some(ix) || look.hovered == Some(ix);
    for (ix, page, row) in rows {
        let is_named = step >= 5.5 && ix % every == 0 && !is_marked(*ix);
        let (Some(node), Some(commit)) = (page.graph.get(*row), page.commits.get(*row)) else {
            continue;
        };
        if is_named {
            let slope = slope_at(*ix, false);
            let color = foreground.opacity(if commit.is_current { 0.78 } else { 0.55 });
            let dimmed = space.dimmed(node.color.index(), 0.35).a;
            let text = slope.fit(&commit.summary, room);
            slope.paint(&text, color.opacity(dimmed * late), window);
            let shape = Shape::Slope(slope, slope.width(&text));
            space.sign(Sign { row: *ix, shape });
        }
    }
    // Above their neighbours, the one under the mouse above all.
    for marked in [look.selected, look.hovered].into_iter().flatten() {
        let Some((_, page, row)) = rows.iter().find(|(ix, ..)| *ix == marked) else {
            continue;
        };
        let (Some(node), Some(commit)) = (page.graph.get(*row), page.commits.get(*row)) else {
            continue;
        };
        let slope = slope_at(marked, true);
        let text = slope.fit(&commit.summary, room);
        let back = if look.selected == Some(marked) {
            theme::ring()
        } else {
            theme::branch(node.color.index())
        };
        let width = slope.width(&text);
        paint_sign(window, slope, width, back.opacity(late));
        let shape = Shape::Slope(slope, width);
        space.sign(Sign { row: marked, shape });
        slope.paint(&text, cx.theme().background, window);
    }
}

/// A rounded plate under a leaning text.
fn paint_sign(window: &mut Window, slope: Slope, width: Pixels, color: Hsla) {
    let (side, radius) = (theme::CHIP_RADIUS * 1.75, theme::CHIP_RADIUS);
    let (left, right) = (-width - side, side);
    let (bottom, top) = (-slope.size * 0.42, slope.size * 1.05);
    let mut path = PathBuilder::fill();
    path.move_to(slope.at(left + radius, bottom));
    path.line_to(slope.at(right - radius, bottom));
    path.curve_to(slope.at(right, bottom + radius), slope.at(right, bottom));
    path.line_to(slope.at(right, top - radius));
    path.curve_to(slope.at(right - radius, top), slope.at(right, top));
    path.line_to(slope.at(left + radius, top));
    path.curve_to(slope.at(left, top - radius), slope.at(left, top));
    path.line_to(slope.at(left, bottom + radius));
    path.curve_to(slope.at(left + radius, bottom), slope.at(left, bottom));
    path.close();
    graph::paint(window, path, color);
}

/// In the flight names stand beside their commits, the nearest first.
fn paint_flight_names(
    window: &mut Window,
    space: &Space,
    rows: &Rows,
    taken: &mut Vec<Bounds<Pixels>>,
    cx: &mut App,
) {
    let look = space.look.clone();
    let eye = look.selected.unwrap_or(0);
    let mut order: Vec<_> = rows
        .iter()
        .filter(|(ix, ..)| ix.abs_diff(eye) < 26)
        .collect();
    order.sort_by_key(|(ix, ..)| ix.abs_diff(eye));
    // The one under the mouse is drawn over the others and takes no place from them.
    let hovered = rows
        .iter()
        .find(|(ix, ..)| look.hovered == Some(*ix) && *ix != eye);
    for (row, is_over) in order
        .into_iter()
        .map(|row| (row, false))
        .chain(hovered.map(|row| (row, true)))
    {
        let (ix, page, in_page) = row;
        let (Some(node), Some(commit)) = (page.graph.get(*in_page), page.commits.get(*in_page))
        else {
            continue;
        };
        let Some((at, _)) = space.at(self::row(*ix), f32::from(node.lane)) else {
            continue;
        };
        let is_strong = *ix == eye || is_over;
        let away = 0.95 - self::row(ix.abs_diff(eye)) * 0.03;
        let light = if is_strong { 1. } else { away.max(0.5) };
        let color = cx.theme().foreground.opacity(light * space.late());
        let summary: String = commit.summary.chars().take(60).collect();
        let line = shape(window, summary.into(), color, is_strong, cx);
        let padding = theme::CHIP_RADIUS * 1.75;
        let chip = size(line.width + padding * 2., theme::CHIP_HEIGHT);
        let place = Bounds::new(
            point(
                at.x + theme::NODE_RADIUS * 3. - padding / 2.,
                at.y - chip.height / 2.,
            ),
            chip,
        );
        let is_blocked = taken.iter().any(|other| other.intersects(&place));
        if place.right() > space.bounds.right() || (is_blocked && !is_over) {
            continue;
        }
        let background = cx.theme().background.opacity(space.late());
        window.paint_quad(fill(place, background).corner_radii(theme::CHIP_RADIUS));
        draw_in(window, &line, place, padding, cx);
        space.sign(Sign::plate(*ix, place));
        if !is_over {
            taken.push(place);
        }
    }
}

fn shape(
    window: &mut Window,
    text: SharedString,
    color: Hsla,
    is_strong: bool,
    _: &App,
) -> gpui_kit::ShapedLine {
    let font = Font {
        weight: if is_strong {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        },
        ..font(theme::FONT)
    };
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, theme::PANORAMA_TEXT, &[run], None)
}

fn draw_in(
    window: &mut Window,
    line: &gpui_kit::ShapedLine,
    place: Bounds<Pixels>,
    padding: Pixels,
    cx: &mut App,
) {
    let top = place.top() + (place.size.height - theme::PANORAMA_TEXT * 1.4) / 2.;
    draw(window, line, point(place.left() + padding, top), cx);
}

fn draw(window: &mut Window, line: &gpui_kit::ShapedLine, at: Point<Pixels>, cx: &mut App) {
    // A glyph that cannot be drawn is missing. Nothing else depends on it.
    let _ = line.paint(
        at,
        theme::PANORAMA_TEXT * 1.4,
        gpui_kit::TextAlign::Left,
        None,
        window,
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_of_a_merged_branch_is_in_the_message() {
        let name = |summary| merged_branch(summary).map(|name| name.to_string());
        assert_eq!(name("Merge fix/latency").as_deref(), Some("fix/latency"));
        assert_eq!(
            name("Merge branch 'net/lobby' into main").as_deref(),
            Some("net/lobby")
        );
        assert_eq!(
            name("Merge pull request #7 from ada/feature/hud").as_deref(),
            Some("feature/hud")
        );
        assert_eq!(name("Merge the two lists"), None);
        assert_eq!(name("Fix shadows"), None);
    }

    #[test]
    fn a_short_history_stands_in_the_middle() {
        let bounds = Bounds::new(
            Point::default(),
            size(theme::CARD_WIDTH, theme::DIALOG_WIDTH),
        );
        let view = View {
            first: 40.,
            step: theme::PANORAMA_STEP,
        };
        let view = view.clamped(20, bounds);
        let (newest, oldest) = (view.x_of(0., bounds), view.x_of(19., bounds));
        assert!((bounds.right() - newest - oldest).abs() < theme::PANORAMA_STEP * 1.1);
    }
}
