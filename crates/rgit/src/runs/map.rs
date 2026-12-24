//! The way of a run from its commit to its last job, drawn like the branch graph: jobs that run side
//! by side fork off, and come together again.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, BorderStyle, Bounds, ContentMask, Hsla, IntoElement, Pixels, Point, Styled as _, Window,
    canvas, component::ActiveTheme as _, fill, linear_color_stop, linear_gradient, point, quad,
    size,
};
use rgit_hosting::{Job, RunState};

use super::color;
use crate::{graph, motion, theme};

/// So many jobs stand below each other. The rest is a number.
const ROWS: usize = 4;
/// What has just happened to a job goes out from it this long.
pub const WAVE: Duration = Duration::from_millis(700);

/// Jobs that run side by side.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Column {
    /// Empty where the service has no stages.
    pub name: String,
    /// Positions in the list of jobs.
    pub jobs: Vec<usize>,
    /// These have no place.
    pub more: Vec<usize>,
}

impl Column {
    pub fn rows(&self) -> usize {
        self.jobs.len() + usize::from(!self.more.is_empty())
    }
}

/// Puts the jobs into columns. GitHub does not tell which job waits for which, so there a job stands
/// behind those that had ended when it began.
pub fn plan(jobs: &[Job]) -> Vec<Column> {
    let mut columns: Vec<Column> = Vec::new();
    if jobs.iter().any(|job| !job.stage.is_empty()) {
        for (ix, job) in jobs.iter().enumerate() {
            match columns.iter_mut().find(|column| column.name == job.stage) {
                Some(column) => column.jobs.push(ix),
                None => columns.push(Column {
                    name: job.stage.clone(),
                    jobs: vec![ix],
                    more: Vec::new(),
                }),
            }
        }
    } else {
        let began = |job: &Job| job.began.filter(|_| job.state != RunState::Skipped);
        let mut order: Vec<_> = (0..jobs.len()).collect();
        order.sort_by_key(|ix| began(&jobs[*ix]).unwrap_or(i64::MAX));
        let mut places: HashMap<usize, usize> = HashMap::new();
        for ix in order {
            let place = match began(&jobs[ix]) {
                Some(began) => {
                    let before = places.iter().filter(|(other, _)| {
                        let other = &jobs[**other];
                        // One that took no time at all is not before itself or its neighbours.
                        other.ended.is_some_and(|ended| ended <= began)
                            && other.began != Some(began)
                    });
                    before.map(|(_, place)| place + 1).max().unwrap_or(0)
                }
                // What has not begun comes after everything that has.
                None => {
                    let begun = places
                        .iter()
                        .filter(|(other, _)| began(&jobs[**other]).is_some());
                    begun.map(|(_, place)| place + 1).max().unwrap_or(0)
                }
            };
            places.insert(ix, place);
            if columns.len() <= place {
                columns.resize_with(place + 1, Column::default);
            }
            columns[place].jobs.push(ix);
        }
        for column in &mut columns {
            column.jobs.sort_unstable();
        }
    }
    for column in &mut columns {
        if column.jobs.len() > ROWS {
            // What failed or runs is worth a place more than what is done.
            column.jobs.sort_by_key(|ix| match jobs[*ix].state {
                RunState::Failed => 0,
                RunState::Running => 1,
                RunState::Manual => 2,
                _ => 3,
            });
            column.more = column.jobs.split_off(ROWS - 1);
            column.jobs.sort_unstable();
        }
    }
    columns
}

/// One job on the map, as far as its lines need to know it.
#[derive(Clone, Copy, Debug)]
pub struct Stop {
    pub state: RunState,
    pub may_fail: bool,
    /// Something has just happened to it.
    pub changed: Option<Instant>,
}

pub struct Lines {
    pub columns: Vec<Vec<Stop>>,
    /// How much of the way is drawn, from 0 to 1.
    pub part: f32,
    /// Where the light on the way to a running job is. `None` when nothing moves by itself.
    pub flow: Option<f32>,
}

fn row_y(bounds: Bounds<Pixels>, row: usize) -> Pixels {
    #[expect(clippy::cast_precision_loss, reason = "a few rows")]
    let row = row as f32;
    bounds.top() + theme::MAP_ROW_HEIGHT * (row + 0.5)
}

/// The place of a job, between the line that comes and the one that goes.
fn pill(bounds: Bounds<Pixels>, width: Pixels, column: usize, row: usize) -> Bounds<Pixels> {
    #[expect(clippy::cast_precision_loss, reason = "a few columns")]
    let left = bounds.left() + theme::MAP_START + width * column as f32 + theme::MAP_GAP;
    let height = theme::MAP_PILL_HEIGHT;
    Bounds::new(
        point(left, row_y(bounds, row) - height / 2.),
        size(width - theme::MAP_GAP, height),
    )
}

/// How much of a column is there while the way is drawn.
pub fn arrival(part: f32, column: usize, columns: usize) -> f32 {
    #[expect(clippy::cast_precision_loss, reason = "a few columns")]
    let (column, columns) = (column as f32, columns.max(1) as f32);
    ((part * (columns + 0.6) - column - 0.25) / 0.6).clamp(0., 1.)
}

/// The lines, below the jobs.
pub fn lines(lines: Lines) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let front = bounds.left() + bounds.size.width * lines.part;
            let drawn = Bounds::from_corners(bounds.origin, point(front, bounds.bottom()));
            window.with_content_mask(Some(ContentMask { bounds: drawn }), |window| {
                paint(&lines, bounds, window, cx);
            });
            if lines.part < 1. && motion::is_vivid(cx) {
                // A light leads the line.
                let at = point(front, row_y(bounds, 0));
                let light = theme::light(lines.part);
                graph::halo(window, at, theme::MAP_LIGHT, light);
                graph::circle(window, at, theme::SPARK_RADIUS, light);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn paint(lines: &Lines, bounds: Bounds<Pixels>, window: &mut Window, cx: &App) {
    #[expect(clippy::cast_precision_loss, reason = "a few columns")]
    let width = (bounds.size.width - theme::MAP_START) / lines.columns.len().max(1) as f32;
    let start = point(bounds.left() + theme::MAP_START / 2., row_y(bounds, 0));
    let quiet = cx.theme().border;
    // First what has not happened, so that what has lies over it.
    for is_lit in [false, true] {
        for (column, stops) in lines.columns.iter().enumerate() {
            let spine = pill(bounds, width, column, 0).left() - theme::MAP_GAP / 2.;
            for (row, stop) in stops.iter().enumerate() {
                let place = pill(bounds, width, column, row);
                let y = row_y(bounds, row);
                let has_begun = matches!(
                    stop.state,
                    RunState::Passed | RunState::Failed | RunState::Running
                );
                if has_begun == is_lit {
                    let ink = match stop.state {
                        _ if !is_lit => quiet,
                        RunState::Running => color(stop.state, cx),
                        // The way to a job that failed was free. What failed is the job.
                        _ => cx.theme().success,
                    };
                    fork(window, ink, point(spine, start.y), point(place.left(), y));
                }
                if column + 1 < lines.columns.len() {
                    let passes = stop.state == RunState::Passed
                        || stop.state == RunState::Failed && stop.may_fail;
                    let next = place.right() + theme::MAP_GAP / 2.;
                    if passes == is_lit {
                        let ink = if is_lit { cx.theme().success } else { quiet };
                        fork(window, ink, point(next, start.y), point(place.right(), y));
                    }
                    if is_lit && stop.state == RunState::Failed && !stop.may_fail {
                        // It goes no further from here.
                        let end = place.right() + theme::MAP_GAP / 4.;
                        graph::level(window, cx.theme().danger, point(place.right(), y), end);
                        cross(window, point(end, y), cx.theme().danger);
                    }
                }
            }
        }
    }
    let first = pill(bounds, width, 0, 0).left() - theme::MAP_GAP / 2.;
    graph::level(window, theme::branch(0), start, first);
    graph::disc(
        window,
        start,
        theme::NODE_RADIUS,
        theme::branch(0),
        true,
        cx.theme().background,
    );
    for (column, stops) in lines.columns.iter().enumerate() {
        for (row, stop) in stops.iter().enumerate() {
            let place = pill(bounds, width, column, row);
            if let Some(flow) = lines.flow.filter(|_| stop.state == RunState::Running) {
                let spine = point(place.left() - theme::MAP_GAP / 2., start.y);
                let from = if column == 0 {
                    start.x
                } else {
                    spine.x - theme::MAP_GAP / 2.
                };
                comet(
                    window,
                    from,
                    spine,
                    point(place.left(), row_y(bounds, row)),
                    flow,
                );
                sweep(window, place, flow);
            }
            if let Some(at) = stop.changed {
                wave(
                    window,
                    place,
                    motion::part(at.elapsed(), WAVE),
                    color(stop.state, cx),
                );
            }
        }
    }
}

/// From the line all jobs of a column share to one of them, like a branch.
fn fork(window: &mut Window, ink: Hsla, from: Point<Pixels>, to: Point<Pixels>) {
    if from.y == to.y {
        let (left, right) = (from.x.min(to.x), from.x.max(to.x));
        graph::level(window, ink, point(left, to.y), right);
    } else {
        graph::bend(window, (ink, theme::LINE_WIDTH), from, to);
    }
}

fn cross(window: &mut Window, at: Point<Pixels>, ink: Hsla) {
    let arm = theme::NODE_RADIUS;
    for side in [1., -1.] {
        let mut path = gpui_kit::PathBuilder::stroke(theme::LINE_WIDTH);
        path.move_to(point(at.x - arm, at.y - arm * side));
        path.line_to(point(at.x + arm, at.y + arm * side));
        graph::paint(window, path, ink);
    }
}

/// A light that goes along the line to a job that runs.
fn comet(window: &mut Window, from: Pixels, spine: Point<Pixels>, to: Point<Pixels>, flow: f32) {
    let (first, down, last) = (spine.x - from, to.y - spine.y, to.x - spine.x);
    let way = first + down + last;
    for ix in 0..10_u8 {
        let late = f32::from(ix);
        // The way takes a part of the time. The rest of it the light is in the job.
        let part = flow / 0.45 - late * 0.03;
        if !(0. ..=1.).contains(&part) {
            continue;
        }
        let mut gone = way * part;
        let at = if gone <= first {
            point(from + gone, spine.y)
        } else {
            gone -= first;
            if gone <= down {
                point(spine.x, spine.y + gone)
            } else {
                point(spine.x + gone - down, to.y)
            }
        };
        let light = theme::light(late / 20.).opacity(1. - late / 10.);
        if ix == 0 {
            graph::halo(window, at, theme::MAP_LIGHT * 0.6, light);
        }
        graph::circle(window, at, theme::SPARK_RADIUS * (1. - late * 0.06), light);
    }
}

/// The light passes through the job.
fn sweep(window: &mut Window, place: Bounds<Pixels>, flow: f32) {
    let part = (flow - 0.4) / 0.6;
    if part <= 0. {
        return;
    }
    let width = theme::MAP_SWEEP;
    let left = place.left() - width + (place.size.width + width) * part;
    let light = theme::light(0.).opacity(0.22);
    let glow = linear_gradient(
        90.,
        linear_color_stop(light.opacity(0.), 0.),
        linear_color_stop(light, 1.),
    );
    window.with_content_mask(Some(ContentMask { bounds: place }), |window| {
        let glow_place = Bounds::new(point(left, place.top()), size(width, place.size.height));
        window.paint_quad(fill(glow_place, glow));
    });
}

/// Something has happened to the job: its outline goes out from it once.
fn wave(window: &mut Window, place: Bounds<Pixels>, part: f32, ink: Hsla) {
    if part >= 1. {
        return;
    }
    let around = place.dilate(theme::MAP_LIGHT * motion::settle(part));
    window.paint_quad(quad(
        around,
        theme::CHIP_RADIUS + theme::MAP_LIGHT * motion::settle(part),
        ink.opacity(0.12 * (1. - part)),
        theme::HAIRLINE,
        ink.opacity(1. - part),
        BorderStyle::Solid,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: u64, stage: &str, state: RunState, began: Option<i64>, ended: Option<i64>) -> Job {
        Job {
            id,
            name: format!("job {id}"),
            stage: stage.to_owned(),
            state,
            may_fail: false,
            began,
            ended,
            page: String::new(),
            steps: Vec::new(),
            home: String::new(),
        }
    }

    fn places(jobs: &[Job]) -> Vec<Vec<usize>> {
        plan(jobs).into_iter().map(|column| column.jobs).collect()
    }

    #[test]
    fn stages_are_columns() {
        let jobs = [
            job(1, "test", RunState::Passed, Some(1), Some(5)),
            job(2, "test", RunState::Passed, Some(6), Some(7)),
            job(3, "deploy", RunState::Manual, None, None),
        ];
        assert_eq!(places(&jobs), [vec![0, 1], vec![2]]);
    }

    #[test]
    fn without_stages_the_time_decides() {
        let jobs = [
            job(1, "", RunState::Passed, Some(10), Some(20)),
            job(2, "", RunState::Running, Some(12), None),
            job(3, "", RunState::Passed, Some(20), Some(30)),
            job(4, "", RunState::Waiting, None, None),
            job(5, "", RunState::Skipped, Some(5), Some(5)),
        ];
        assert_eq!(places(&jobs), [vec![0, 1], vec![2], vec![3, 4]]);
        let new = [
            job(1, "", RunState::Waiting, None, None),
            job(2, "", RunState::Waiting, None, None),
        ];
        assert_eq!(places(&new), [vec![0, 1]]);
        assert!(plan(&[]).is_empty());
    }

    #[test]
    fn what_failed_keeps_its_place_among_many() {
        let mut jobs: Vec<_> = (0..9)
            .map(|id| job(id, "", RunState::Passed, Some(1), Some(5)))
            .collect();
        jobs[8].state = RunState::Failed;
        let columns = plan(&jobs);
        assert_eq!(columns[0].jobs, [0, 1, 8]);
        assert_eq!(columns[0].more.len(), 6);
        assert_eq!(columns[0].rows(), ROWS);
    }
}
