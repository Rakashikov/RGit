//! Paints the graph, one row at a time, and the map of the whole history beside it.
//!
//! A row knows all its lines, so nothing outside the visible part is ever touched.

use std::{collections::HashMap, rc::Rc, sync::Arc};

use gpui_kit::{
    App, Bounds, DispatchPhase, HitboxBehavior, Hsla, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, PathBuilder, Pixels, Point, ScrollStrategy, Styled as _,
    UniformListScrollHandle, Window, canvas, component::ActiveTheme as _, fill, point, size,
};
use rgit_core::{PAGE_ROWS, Page};
use rgit_graph::{Color, Side};

use crate::{motion, theme};

/// Where the dashed line from the uncommitted changes to `HEAD` passes this row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Uncommitted {
    None,
    /// Past the row, on its way down.
    Through,
    /// Into the row: it is `HEAD`.
    Ends,
}

/// Lines that go to another lane do not jump there: how far each still is, in lanes, by its colour.
/// A line keeps its lane, so all its pieces move together and stay connected.
#[derive(Clone, Debug, Default)]
pub struct Drift {
    pub from: Rc<HashMap<usize, f32>>,
    /// The part of the way that is left, from 1 to 0.
    pub left: f32,
}

impl Drift {
    pub fn of(&self, color: usize) -> Pixels {
        let lanes = self.from.get(&color).copied().unwrap_or_default();
        theme::LANE_WIDTH * (lanes * self.left)
    }
}

/// What a row shows besides its commit and lines.
#[derive(Clone, Debug)]
pub struct Look {
    pub uncommitted: Uncommitted,
    pub is_selected: bool,
    /// The neighbours are hidden by a filter, so lines would lead nowhere.
    pub is_alone: bool,
    /// How far the commits that wait for a push have run along their line, from 0 to 1.
    pub phase: Option<f32>,
    /// How far the lights are that run along all branches, from 0 to 1.
    pub flow: Option<f32>,
    /// The branch under the mouse, by the number of its colour.
    pub highlighted: Option<(usize, f32)>,
    /// Whether it was made by the author who stands out, and how strong the light is.
    pub author: Option<(bool, f32)>,
    /// How many files it has changed. A bigger commit is a bigger dot.
    pub files: u16,
    pub drift: Drift,
}

/// Row `ix` of `page`. Shares the page, so drawing copies no graph data.
pub fn row(page: Arc<Page>, ix: usize, look: Look) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let (Some(row), Some(commit)) = (page.graph.get(ix), page.commits.get(ix)) else {
                return;
            };
            let lane = if look.is_alone { 0 } else { row.lane };
            let drift = if look.is_alone {
                Drift::default()
            } else {
                look.drift.clone()
            };
            let x = lane_x(bounds, lane) + drift.of(row.color.index());
            let node = point(x, bounds.center().y);
            // The lines of the others stay readable: they show where a commit belongs.
            let rest = look.author.map_or(1., |(_, part)| 1. - 0.5 * part);
            let color = |color: Color| match look.highlighted {
                Some((highlighted, part)) if highlighted != color.index() => {
                    theme::branch(color.index()).opacity((1. - 0.78 * part) * rest)
                }
                Some(_) => theme::branch(color.index()),
                None => theme::branch(color.index()).opacity(rest),
            };
            for edge in row.edges.iter().filter(|_| !look.is_alone) {
                let x = lane_x(bounds, edge.lane) + drift.of(edge.color.index());
                // The branch under the mouse gets a little heavier.
                let heavier = match look.highlighted {
                    Some((highlighted, part)) if highlighted == edge.color.index() => 0.6 * part,
                    _ => 0.,
                };
                let color = (color(edge.color), theme::LINE_WIDTH * (1. + heavier));
                match edge.side {
                    Side::Through => {
                        straight(window, color, x, bounds.top(), bounds.bottom());
                    }
                    Side::In => bend(window, color, point(x, bounds.top()), node),
                    Side::Out => bend(window, color, point(x, bounds.bottom()), node),
                }
                if let Some(flow) = look.flow {
                    let (top, bottom) = match edge.side {
                        Side::Through => (bounds.top(), bounds.bottom()),
                        // Around a corner there is no light: it goes on in the next row.
                        Side::In if x == node.x => (bounds.top(), node.y),
                        Side::Out if x == node.x => (node.y, bounds.bottom()),
                        _ => continue,
                    };
                    let own = flow + f32::from(edge.lane) * 0.37;
                    comets(window, x, (top, bottom), own, color.0);
                }
            }
            if let (Some(phase), false, true) = (look.phase, commit.is_published, commit.is_current)
            {
                run(window, bounds, node.x, phase, motion::is_vivid(cx));
            }
            let head = lane_x(bounds, 0) + drift.of(Color::HEAD.index());
            let end = match look.uncommitted {
                Uncommitted::None => None,
                Uncommitted::Through => Some(bounds.bottom()),
                Uncommitted::Ends => Some(node.y),
            };
            if let Some(end) = end {
                dashes(window, point(head, bounds.top()), point(head, end));
            }
            let color = match look.author {
                Some((true, _)) => theme::branch(row.color.index()),
                _ => color(row.color),
            };
            let background = cx.theme().background;
            let radius = theme::node_radius(look.files);
            if look.is_selected {
                halo(window, node, theme::NODE_RADIUS * 5., color);
            } else {
                halo(window, node, theme::NODE_RADIUS * 2.8, color);
            }
            if let Some((true, part)) = look.author {
                let light = theme::author().opacity(part);
                circle(window, node, radius + theme::HAIRLINE * 4. * part, light);
            }
            circle(window, node, radius + theme::HAIRLINE * 2., background);
            let color = if look.is_selected {
                theme::ring()
            } else {
                color
            };
            if commit.is_stash {
                // Not committed, like the changes at the top.
                circle(window, node, radius, background);
                dashed_ring(window, node, radius + theme::HAIRLINE, color);
            } else {
                disc(window, node, radius, color, commit.is_published, background);
            }
            if commit.parents.len() > 1 {
                // A merge is a ring: something has come in.
                let core = if commit.is_published {
                    background
                } else {
                    color
                };
                circle(window, node, radius * 0.45, core);
            }
            if look.is_selected {
                select(window, bounds, node, cx);
            }
        },
    )
    .size_full()
}

/// The row of the changes that are not committed yet. Its ring turns with `phase`.
pub fn uncommitted_row(is_selected: bool, phase: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let node = point(lane_x(bounds, 0), bounds.center().y);
            let radius = theme::NODE_RADIUS * 1.4;
            dashes(
                window,
                point(node.x, node.y + radius),
                point(node.x, bounds.bottom()),
            );
            glow(window, node, theme::branch(0));
            turned_ring(window, node, radius, theme::branch(0), phase);
            if is_selected {
                select(window, bounds, node, cx);
            }
        },
    )
    .size_full()
}

/// Dots on the background, the grid everything stands on.
pub fn backdrop() -> impl IntoElement {
    canvas(|_, _, _| (), |bounds, (), window, _| dots(window, bounds))
        .absolute()
        .size_full()
}

pub fn dots(window: &mut Window, bounds: Bounds<Pixels>) {
    if !theme::has_grid() {
        return;
    }
    let step = theme::LANE_WIDTH;
    let dot = size(theme::DOT_SIZE, theme::DOT_SIZE);
    let mut y = bounds.top() + step * 0.75;
    while y < bounds.bottom() {
        let mut x = bounds.left() + step * 0.75;
        while x < bounds.right() {
            window.paint_quad(fill(Bounds::new(point(x, y), dot), theme::dot()));
            x += step;
        }
        y += step;
    }
}

/// The whole history in one narrow strip. A click goes there.
pub fn map(
    pages: Vec<Arc<Page>>,
    scroll: UniformListScrollHandle,
    first: usize,
    selected: Option<usize>,
    theirs: Rc<Vec<usize>>,
    light: f32,
) -> impl IntoElement {
    let count = first + pages.iter().map(|page| page.commits.len()).sum::<usize>();
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            if count == 0 {
                return;
            }
            let line = theme::MAP_LINE;
            let lines = (bounds.size.height / line).floor().max(1.);
            #[expect(
                clippy::cast_precision_loss,
                reason = "a pixel more or less does not matter"
            )]
            let rows_per_line = (count as f32 / lines).max(1.);
            let y_of = |row: f32| bounds.top() + line * (row / rows_per_line);
            let lane = bounds.size.width / f32::from(theme::MAP_LANES);
            let mut at = 0.;
            while at < lines {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "both factors are positive and below the number of rows"
                )]
                let row = (at * rows_per_line) as usize;
                let found = row.checked_sub(first).and_then(|row| {
                    let page = pages.get(row / PAGE_ROWS)?;
                    page.graph.get(row % PAGE_ROWS)
                });
                if let Some(row) = found {
                    let mut mark = |lane_ix: u16, color: Color, width: Pixels, opacity| {
                        if lane_ix < theme::MAP_LANES {
                            let left = bounds.left() + lane * f32::from(lane_ix);
                            let origin = point(left, bounds.top() + line * at);
                            let mark = Bounds::new(origin, size(width, line));
                            let color = theme::branch(color.index()).opacity(opacity);
                            window.paint_quad(fill(mark, color));
                        }
                    };
                    for edge in row.edges.iter().filter(|edge| edge.side == Side::Through) {
                        mark(edge.lane, edge.color, line, 0.45);
                    }
                    mark(row.lane, row.color, lane * 0.7, 0.9);
                }
                at += 1.;
            }
            let mut at = 0.;
            while light > 0. && at < lines {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "both factors are positive and below the number of rows"
                )]
                let [from, to] =
                    [at, at + 1.].map(|at| ((at * rows_per_line) as usize).saturating_sub(first));
                let next = theirs.partition_point(|row| *row < from);
                if theirs.get(next).is_some_and(|row| *row < to) {
                    let width = bounds.size.width * 0.4;
                    let origin = point(bounds.right() - width, bounds.top() + line * at);
                    let mark = Bounds::new(origin, size(width, line));
                    window.paint_quad(fill(mark, theme::author().opacity(light)));
                }
                at += 1.;
            }
            #[expect(
                clippy::cast_precision_loss,
                reason = "a pixel more or less does not matter"
            )]
            let top = first_visible(&scroll, theme::row_height()) as f32;
            let visible = bounds.size.height / theme::row_height();
            let view = Bounds::from_corners(
                point(bounds.left(), y_of(top)),
                point(bounds.right(), y_of(top + visible).min(bounds.bottom())),
            );
            window.paint_quad(fill(view, theme::map_view()));
            if let Some(selected) = selected {
                #[expect(clippy::cast_precision_loss, reason = "see above")]
                let y = y_of(selected as f32);
                let mark = Bounds::new(point(bounds.left(), y), size(bounds.size.width, line));
                window.paint_quad(fill(mark, theme::ring()));
            }
            let go = move |at: Pixels| {
                let part = ((at - bounds.top()) / bounds.size.height).clamp(0., 1.);
                #[expect(
                    clippy::cast_precision_loss,
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a part of the number of rows"
                )]
                let row = (part * count as f32) as usize;
                scroll.scroll_to_item_strict(row.min(count - 1), ScrollStrategy::Center);
            };
            let press = go.clone();
            // A dialog or a menu can lie above: its clicks are not for the map.
            let (pressed, dragged) = (hitbox.clone(), hitbox);
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _| {
                if phase == DispatchPhase::Bubble && pressed.is_hovered(window) {
                    press(event.position.y);
                    window.refresh();
                }
            });
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                let is_held = event.pressed_button == Some(MouseButton::Left);
                if phase == DispatchPhase::Bubble && is_held && dragged.is_hovered(window) {
                    go(event.position.y);
                    window.refresh();
                }
            });
        },
    )
    .flex_none()
    .w(theme::MAP_WIDTH)
    .h_full()
}

/// The first row on the screen of a list with rows of this height.
pub fn first_visible(scroll: &UniformListScrollHandle, row: Pixels) -> usize {
    let offset = scroll.0.borrow().base_handle.offset().y;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "not below zero, and far fewer rows than a usize holds"
    )]
    let first = (-offset / row).max(0.) as usize;
    first
}

/// The width of the graph column for `lanes` lanes.
pub fn width(lanes: u16) -> Pixels {
    theme::LANE_WIDTH * (f32::from(lanes.clamp(1, theme::MAX_LANES)) + 0.5)
}

fn lane_x(bounds: Bounds<Pixels>, lane: u16) -> Pixels {
    bounds.left() + theme::LANE_WIDTH * (f32::from(lane) + 0.75)
}

/// The colour of a line and its width without the glow.
type Ink = (Hsla, Pixels);

/// Straight lines are most of the graph. A rectangle costs less than a path.
fn straight(window: &mut Window, (color, core): Ink, x: Pixels, top: Pixels, bottom: Pixels) {
    for (width, opacity) in [(theme::GLOW_WIDTH, theme::GLOW), (core, 1.)] {
        let line = Bounds::from_corners(point(x - width / 2., top), point(x + width / 2., bottom));
        window.paint_quad(fill(line, color.opacity(opacity)));
    }
}

/// Along the lane, then around one corner to the commit.
pub fn bend(window: &mut Window, (color, core): Ink, start: Point<Pixels>, node: Point<Pixels>) {
    if start.x == node.x {
        return straight(
            window,
            (color, core),
            start.x,
            start.y.min(node.y),
            start.y.max(node.y),
        );
    }
    let radius = theme::LANE_WIDTH / 2.;
    // Lanes on their way can be closer than a corner is wide.
    let radius_x = radius.min((node.x - start.x).abs());
    let across = if node.x < start.x {
        -radius_x
    } else {
        radius_x
    };
    let along = if node.y < start.y { radius } else { -radius };
    for (width, opacity) in [(theme::GLOW_WIDTH, theme::GLOW), (core, 1.)] {
        let mut path = PathBuilder::stroke(width);
        path.move_to(start);
        path.line_to(point(start.x, node.y + along));
        path.curve_to(point(start.x + across, node.y), point(start.x, node.y));
        path.line_to(node);
        paint(window, path, color.opacity(opacity));
    }
}

fn dashes(window: &mut Window, from: Point<Pixels>, to: Point<Pixels>) {
    let mut path = PathBuilder::stroke(theme::LINE_WIDTH).dash_array(&theme::DASHES);
    path.move_to(from);
    path.line_to(to);
    paint(window, path, theme::branch(0));
}

/// Short bright marks that move up, towards the server.
fn run(window: &mut Window, bounds: Bounds<Pixels>, x: Pixels, phase: f32, is_vivid: bool) {
    let gap = bounds.size.height / 2.;
    let mark = size(theme::LINE_WIDTH, gap * 0.4);
    let mut y = bounds.top() + gap * (1. - phase) - gap;
    while y < bounds.bottom() {
        let top = y.max(bounds.top());
        let bottom = (y + mark.height).min(bounds.bottom());
        if bottom > top {
            let mark = Bounds::from_corners(
                point(x - mark.width / 2., top),
                point(x + mark.width / 2., bottom),
            );
            let color = if is_vivid {
                theme::light(f32::from(y) / 180. + phase)
            } else {
                theme::ring()
            };
            window.paint_quad(fill(mark, color));
        }
        y += gap;
    }
}

/// Lights with a tail that run up a straight line. Their place depends only on the window, so
/// they go on from row to row.
fn comets(window: &mut Window, x: Pixels, (top, bottom): (Pixels, Pixels), flow: f32, color: Hsla) {
    let gap = f32::from(theme::COMET_GAP);
    let pieces = 9_u8;
    let piece = f32::from(theme::COMET_LENGTH) / f32::from(pieces);
    for ix in 0..pieces {
        let behind = f32::from(ix) * piece;
        // The first one at or below the upper end.
        let start = (behind - flow * gap - f32::from(top)).rem_euclid(gap) + f32::from(top);
        let rest = 1. - f32::from(ix) / f32::from(pieces);
        let mut y = Pixels::from(start - gap);
        while y < bottom {
            let (from, to) = (y.max(top), (y + Pixels::from(piece)).min(bottom));
            if to > from {
                for (width, light) in [
                    (theme::GLOW_WIDTH * rest, color.opacity(0.3 * rest)),
                    (theme::LINE_WIDTH * 1.4, theme::ring().opacity(0.9 * rest)),
                ] {
                    let place = Bounds::from_corners(
                        point(x - width / 2., from),
                        point(x + width / 2., to),
                    );
                    window.paint_quad(fill(place, light));
                }
            }
            y += Pixels::from(gap);
        }
    }
}

pub fn paint(window: &mut Window, path: PathBuilder, color: Hsla) {
    // A path fails to build only when it is empty. Then there is nothing to paint.
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

pub fn circle(window: &mut Window, center: Point<Pixels>, radius: Pixels, color: Hsla) {
    window.paint_quad(fill(around(center, radius), color).corner_radii(radius));
}

fn around(center: Point<Pixels>, radius: Pixels) -> Bounds<Pixels> {
    Bounds::new(
        point(center.x - radius, center.y - radius),
        size(radius * 2., radius * 2.),
    )
}

/// A level line with its light. `from` is its left end.
pub fn level(window: &mut Window, color: Hsla, from: Point<Pixels>, right: Pixels) {
    for (width, opacity) in [(theme::GLOW_WIDTH, theme::GLOW), (theme::LINE_WIDTH, 1.)] {
        let line = Bounds::from_corners(
            point(from.x, from.y - width / 2.),
            point(right, from.y + width / 2.),
        );
        window.paint_quad(fill(line, color.opacity(opacity)));
    }
}

/// Light that fades towards `radius`.
pub fn halo(window: &mut Window, center: Point<Pixels>, radius: Pixels, color: Hsla) {
    for part in [1., 0.82, 0.66, 0.52, 0.4] {
        circle(window, center, radius * part, color.opacity(0.09));
    }
}

pub fn glow(window: &mut Window, center: Point<Pixels>, color: Hsla) {
    for part in [1.8, 2.6] {
        circle(
            window,
            center,
            theme::NODE_RADIUS * part,
            color.opacity(theme::GLOW),
        );
    }
}

/// A white ring, and a line to the message: this row is the selected one.
fn select(window: &mut Window, bounds: Bounds<Pixels>, node: Point<Pixels>, _: &App) {
    let radius = theme::NODE_RADIUS * 2.4;
    ring(window, node, radius, theme::ring());
    let from = point(node.x + radius, node.y);
    if from.x < bounds.right() {
        let line = Bounds::new(from, size(bounds.right() - from.x, theme::HAIRLINE));
        window.paint_quad(fill(line, theme::ring()));
    }
}

pub fn ring(window: &mut Window, center: Point<Pixels>, radius: Pixels, color: Hsla) {
    let ring = fill(around(center, radius), color.opacity(0.))
        .corner_radii(radius)
        .border_widths(theme::HAIRLINE)
        .border_color(color);
    window.paint_quad(ring);
}

pub fn dashed_ring(window: &mut Window, center: Point<Pixels>, radius: Pixels, color: Hsla) {
    turned_ring(window, center, radius, color, 0.);
}

/// `turn` from 0 to 1 moves the dashes by one of them.
fn turned_ring(window: &mut Window, center: Point<Pixels>, radius: Pixels, color: Hsla, turn: f32) {
    let around = f32::from(radius) * std::f32::consts::TAU;
    // Eight dashes always meet at the end.
    let dash = Pixels::from(around / 16.);
    let (sin, cos) = (turn * std::f32::consts::TAU / 8.).sin_cos();
    let mut path = PathBuilder::stroke(theme::LINE_WIDTH).dash_array(&[dash, dash]);
    let radii = point(radius, radius);
    path.move_to(point(center.x - radius * cos, center.y - radius * sin));
    for side in [1., -1.] {
        let to = point(
            center.x + radius * cos * side,
            center.y + radius * sin * side,
        );
        path.arc_to(radii, Pixels::ZERO, false, true, to);
    }
    paint(window, path, color);
}

/// Solid: the server has it. Hollow: only this computer does.
pub fn disc(
    window: &mut Window,
    center: Point<Pixels>,
    radius: Pixels,
    color: Hsla,
    is_solid: bool,
    inside: Hsla,
) {
    let dot = fill(
        around(center, radius),
        if is_solid { color } else { inside },
    )
    .corner_radii(radius)
    .border_widths(theme::LINE_WIDTH)
    .border_color(color);
    window.paint_quad(dot);
}
