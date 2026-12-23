//! Charts: numbers on their way to their place, and the marks that show them.
//!
//! A chart gets its numbers as a [`Series`] between 0 and 1 and never thinks about motion. All of
//! them have one shape and one hue: how much is said by length, area or light, not by colour.

use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, Bounds, Corners, Hsla, PathBuilder, Pixels, Point, SharedString, TextAlign, TextRun,
    Window, component::ActiveTheme as _, fill, font, linear_color_stop, linear_gradient, point,
    size,
};
use rgit_core::WEEKS;

use crate::{
    graph,
    motion::{self, Motion},
    theme,
};

/// A chart that comes into sight draws itself, and one with other numbers goes over to them.
const DRAW: Duration = Duration::from_millis(900);
const CHANGE: Duration = Duration::from_millis(420);
const FADE: Duration = Duration::from_millis(240);

/// The numbers of a chart. They move from what is on the screen to what is wanted, one after
/// another. A chart further down waits until somebody can see it.
#[derive(Clone, Default)]
pub struct Series(Rc<RefCell<Moving>>);

#[derive(Default)]
struct Moving {
    from: Vec<f32>,
    to: Vec<f32>,
    /// It was asked for, but nobody has seen it yet.
    is_waiting: bool,
    since: Option<Instant>,
    /// It grows out of nothing, and does not come from other numbers.
    is_first: bool,
}

/// What to draw now.
pub struct Shown {
    pub values: Vec<f32>,
    /// How far it has come, from 0 to 1.
    pub part: f32,
    pub is_first: bool,
}

impl Moving {
    fn values(&self, part: f32) -> Vec<f32> {
        let count = float(self.to.len().max(1));
        let values = self.to.iter().enumerate().map(|(ix, to)| {
            let from = self.from.get(ix).copied().unwrap_or_default();
            // The last one starts when the first one arrives.
            let late = float(ix) / count * 0.5;
            from + (to - from) * motion::settle((part - late) / 0.5)
        });
        values.collect()
    }

    fn length(&self, level: Motion) -> Duration {
        match (level, self.is_first) {
            (Motion::Off, _) => Duration::ZERO,
            (Motion::Subtle, _) => FADE,
            (_, true) => DRAW,
            (_, false) => CHANGE,
        }
    }

    fn part(&self, level: Motion) -> f32 {
        let length = self.length(level);
        match self.since {
            _ if length.is_zero() => 1.,
            Some(since) => motion::part(since.elapsed(), length),
            None if self.is_waiting => 0.,
            None => 1.,
        }
    }
}

impl Series {
    pub fn set(&self, to: Vec<f32>, cx: &App) {
        let mut moving = self.0.borrow_mut();
        if moving.to == to {
            return;
        }
        let part = moving.part(motion::level(cx));
        let now = moving.values(part);
        // A curve that is still growing goes on growing.
        moving.is_first = now.is_empty() || (moving.is_first && part < 1.);
        moving.from = resampled(&now, to.len());
        moving.to = to;
        moving.since = None;
        moving.is_waiting = true;
    }

    /// Draws itself again, the next time it is seen.
    pub fn restart(&self) {
        let mut moving = self.0.borrow_mut();
        moving.from = vec![0.; moving.to.len()];
        moving.since = None;
        moving.is_waiting = true;
        moving.is_first = true;
    }

    /// The numbers for this frame. Asks for the next frame while they move.
    pub fn show(&self, is_seen: bool, window: &Window, cx: &App) -> Shown {
        let mut moving = self.0.borrow_mut();
        if moving.is_waiting && is_seen {
            moving.is_waiting = false;
            moving.since = Some(Instant::now());
        }
        let part = moving.part(motion::level(cx));
        if part >= 1. {
            moving.since = None;
            moving.is_waiting = false;
            return Shown {
                values: moving.to.clone(),
                part,
                is_first: moving.is_first,
            };
        }
        if moving.since.is_some() {
            window.request_animation_frame();
        }
        Shown {
            values: moving.values(part),
            part,
            is_first: moving.is_first,
        }
    }

    fn painted(&self, bounds: Bounds<Pixels>, window: &Window, cx: &App) -> Shown {
        let is_seen = window.content_mask().bounds.intersects(&bounds);
        self.show(is_seen, window, cx)
    }
}

/// The same curve with another number of points.
fn resampled(values: &[f32], count: usize) -> Vec<f32> {
    if values.len() == count {
        return values.to_vec();
    }
    let last = values.len().saturating_sub(1);
    (0..count)
        .map(|ix| {
            let place = float(ix) / float(count.saturating_sub(1).max(1)) * float(last);
            let (before, part) = (whole(place), place.fract());
            let at = |ix: usize| values.get(ix.min(last)).copied().unwrap_or_default();
            at(before) + (at(before + 1) - at(before)) * part
        })
        .collect()
}

#[expect(clippy::cast_precision_loss, reason = "a pixel is less exact")]
pub fn float(number: usize) -> f32 {
    number as f32
}

#[expect(clippy::cast_precision_loss, reason = "a pixel is less exact")]
pub fn large(number: u64) -> f32 {
    number as f32
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "never negative, and small"
)]
fn whole(number: f32) -> usize {
    number.max(0.) as usize
}

/// The next round number: the end of a scale that is easy to read.
pub fn round_up(number: f32) -> f32 {
    if number <= 2. {
        return 2.;
    }
    let ten = 10_f32.powf(number.log10().floor());
    [1., 2., 4., 6., 8., 10.]
        .into_iter()
        .map(|step| step * ten)
        .find(|step| *step >= number)
        .unwrap_or(number)
}

/// `1,284`, `12.9K` and `4.2M`.
pub fn short(number: u64) -> String {
    let tenths = |unit: u64, sign: &str| {
        let tenths = number / (unit / 10);
        match tenths % 10 {
            0 => format!("{}{sign}", tenths / 10),
            rest if tenths < 1000 => format!("{}.{rest}{sign}", tenths / 10),
            _ => format!("{}{sign}", tenths / 10),
        }
    };
    match number {
        0..1000 => number.to_string(),
        1000..10_000 => format!("{},{:03}", number / 1000, number % 1000),
        10_000..1_000_000 => tenths(1000, "K"),
        _ => tenths(1_000_000, "M"),
    }
}

/// Writes a short note at `at`, which is the middle of its height.
fn write(
    text: impl Into<SharedString>,
    at: Point<Pixels>,
    align: TextAlign,
    window: &mut Window,
    cx: &mut App,
) {
    let text = text.into();
    let colors = cx.theme();
    let run = TextRun {
        len: text.len(),
        font: font(colors.font_family.clone()),
        color: colors.muted_foreground,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text, theme::SMALL_TEXT, &[run], None);
    let x = match align {
        TextAlign::Left => at.x,
        TextAlign::Center => at.x - line.width / 2.,
        TextAlign::Right => at.x - line.width,
    };
    let height = theme::SMALL_TEXT * 1.4;
    let origin = point(x, at.y - height / 2.);
    if let Err(error) = line.paint(origin, height, TextAlign::Left, None, window, cx) {
        tracing::debug!(%error, "a label was not painted");
    }
}

/// What is left for the marks, beside the numbers and above the dates.
fn plot(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds::from_corners(
        point(
            bounds.left() + theme::AXIS_WIDTH,
            bounds.top() + theme::SMALL_TEXT / 2.,
        ),
        point(bounds.right(), bounds.bottom() - theme::AXIS_HEIGHT),
    )
}

fn grid(marks: &[(f32, String)], plot: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    for (value, name) in marks {
        let y = plot.bottom() - plot.size.height * *value;
        let line = Bounds::new(
            point(plot.left(), y),
            size(plot.size.width, theme::HAIRLINE),
        );
        window.paint_quad(fill(line, theme::dot()));
        let at = point(plot.left() - theme::SMALL_TEXT / 2., y);
        write(name.clone(), at, TextAlign::Right, window, cx);
    }
}

/// Dates below the marks: as many as fit, and none cut off.
fn dates(names: &[String], plot: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let count = names.len();
    if count == 0 {
        return;
    }
    let slot = plot.size.width / float(count);
    let step = whole((theme::DATE_WIDTH / slot).ceil()).max(1);
    let half = theme::DATE_WIDTH / 2.;
    let place = |ix: usize| plot.left() + slot * (float(ix) + 0.5);
    // Always the same distance, beginning with the newest one that fits.
    let newest = (0..count)
        .rev()
        .find(|ix| place(*ix) + half <= plot.right());
    for ix in (0..=newest.unwrap_or(0)).rev().step_by(step) {
        let x = place(ix);
        if x - half < plot.left() && ix != newest.unwrap_or(0) {
            break;
        }
        let at = point(x, plot.bottom() + theme::AXIS_HEIGHT * 0.6);
        write(names[ix].clone(), at, TextAlign::Center, window, cx);
    }
}

/// The line through the point under the mouse. Charts with the same dates show it together.
fn cross(x: Pixels, plot: Bounds<Pixels>, window: &mut Window) {
    let line = Bounds::new(
        point(x, plot.top()),
        size(theme::HAIRLINE, plot.size.height),
    );
    window.paint_quad(fill(line, theme::ring().opacity(0.45)));
}

/// Which of `count` points along the time is under the mouse.
pub fn point_at(at: Point<Pixels>, bounds: Bounds<Pixels>, count: usize) -> Option<usize> {
    let plot = plot(bounds);
    if at.x < plot.left() || at.x >= plot.right() || count == 0 {
        return None;
    }
    let part = (at.x - plot.left()) / plot.size.width;
    Some(whole(part * float(count)).min(count - 1))
}

/// A curve over time, with its light below it.
pub struct Curve {
    pub series: Series,
    /// Where zero is, as a part of the height.
    pub zero: f32,
    pub marks: Vec<(f32, String)>,
    pub dates: Vec<String>,
    pub hovered: Option<usize>,
    /// Something that runs along the curve, from 0 to 1.
    pub light: Option<f32>,
}

pub fn curve(curve: &Curve, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let plot = plot(bounds);
    grid(&curve.marks, plot, window, cx);
    dates(&curve.dates, plot, window, cx);
    let shown = curve.series.painted(bounds, window, cx);
    let count = shown.values.len();
    if count == 0 {
        return;
    }
    let slot = plot.size.width / float(count);
    // Growing means rising from the zero line, not from the bottom.
    let height = |value: f32| plot.bottom() - plot.size.height * (curve.zero + value);
    let points: Vec<_> = shown
        .values
        .iter()
        .enumerate()
        .map(|(ix, value)| point(plot.left() + slot * (float(ix) + 0.5), height(*value)))
        .collect();
    let color = theme::branch(0);
    paint_curve(&points, height(0.), plot, color, window);
    if let Some(at) = curve.hovered.and_then(|ix| points.get(ix)) {
        cross(at.x, plot, window);
        dot(*at, color, window, cx);
    } else if let Some(last) = points.last() {
        dot(*last, color, window, cx);
    }
    // The head of a curve that draws itself, and later a light that travels on it.
    let is_drawing = shown.is_first && shown.part < 1. && motion::is_vivid(cx);
    let light = if is_drawing {
        Some((shown.part - 0.2) / 0.5)
    } else {
        curve.light
    };
    if let Some(at) = light.and_then(|part| along(&points, part)) {
        graph::halo(window, at, theme::NODE_RADIUS * 3.5, theme::light(0.));
        graph::circle(window, at, theme::SPARK_RADIUS, theme::ring());
    }
}

fn dot(at: Point<Pixels>, color: Hsla, window: &mut Window, cx: &App) {
    let radius = theme::NODE_RADIUS;
    let around = radius + theme::LINE_WIDTH;
    graph::circle(window, at, around, cx.theme().background);
    graph::circle(window, at, radius, color);
}

fn along(points: &[Point<Pixels>], part: f32) -> Option<Point<Pixels>> {
    if !(0. ..=1.).contains(&part) || points.len() < 2 {
        return None;
    }
    let place = part * float(points.len() - 1);
    let from = points.get(whole(place))?;
    let to = points.get(whole(place) + 1).unwrap_or(from);
    let rest = place.fract();
    Some(point(
        from.x + (to.x - from.x) * rest,
        from.y + (to.y - from.y) * rest,
    ))
}

/// The curve goes through every point and never beyond two neighbours: it shows no number that
/// is not there.
fn paint_curve(
    points: &[Point<Pixels>],
    zero: Pixels,
    plot: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return;
    };
    if points.len() == 1 {
        return;
    }
    let slopes = slopes(points);
    let draw = |path: &mut PathBuilder| {
        for (ix, pair) in points.windows(2).enumerate() {
            let [from, to] = pair else {
                continue;
            };
            let third = (to.x - from.x) / 3.;
            path.cubic_bezier_to(
                *to,
                point(from.x + third, from.y + slopes[ix] / 3.),
                point(to.x - third, to.y - slopes[ix + 1] / 3.),
            );
        }
    };
    let mut area = PathBuilder::fill();
    area.move_to(point(first.x, zero));
    area.line_to(*first);
    draw(&mut area);
    area.line_to(point(last.x, zero));
    area.close();
    if let Ok(area) = area.build() {
        // From the highest point down to nothing.
        let is_below = zero <= plot.top() + plot.size.height / 2.;
        let angle = if is_below { 0. } else { 180. };
        let fade = linear_gradient(
            angle,
            linear_color_stop(color.opacity(0.26), 0.),
            linear_color_stop(color.opacity(0.02), 1.),
        );
        window.paint_path(area, fade);
    }
    for (width, opacity) in [
        (theme::GLOW_WIDTH, theme::GLOW * 0.7),
        (theme::LINE_WIDTH, 1.),
    ] {
        let mut line = PathBuilder::stroke(width);
        line.move_to(*first);
        draw(&mut line);
        graph::paint(window, line, color.opacity(opacity));
    }
}

/// How steep the curve is at each point, by Fritsch and Carlson: level at every peak.
fn slopes(points: &[Point<Pixels>]) -> Vec<Pixels> {
    let steps: Vec<f32> = points
        .windows(2)
        .map(|pair| f32::from(pair[1].y - pair[0].y))
        .collect();
    (0..points.len())
        .map(|ix| {
            let before = ix.checked_sub(1).and_then(|ix| steps.get(ix));
            let slope = match (before, steps.get(ix)) {
                (Some(a), Some(b)) if a * b > 0. => 2. * a * b / (a + b),
                (Some(_), Some(_)) | (None, None) => 0.,
                (None, Some(step)) | (Some(step), None) => *step,
            };
            Pixels::from(slope)
        })
        .collect()
}

/// Two numbers for each time: one above the line and one below it.
pub struct Mirror {
    /// First everything above, then everything below.
    pub series: Series,
    /// Where the line is, as a part of the height.
    pub zero: f32,
    pub marks: Vec<(f32, String)>,
    pub dates: Vec<String>,
    /// Bars that go beyond the scale.
    pub cut: Vec<bool>,
    pub hovered: Option<usize>,
}

pub fn mirror(mirror: &Mirror, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let plot = plot(bounds);
    grid(&mirror.marks, plot, window, cx);
    dates(&mirror.dates, plot, window, cx);
    let shown = mirror.series.painted(bounds, window, cx);
    let count = shown.values.len() / 2;
    if count == 0 {
        return;
    }
    let slot = plot.size.width / float(count);
    let width = (slot - theme::LINE_WIDTH).clamp(theme::HAIRLINE, theme::BAR_MOST);
    let zero = plot.bottom() - plot.size.height * mirror.zero;
    if let Some(ix) = mirror.hovered {
        cross(plot.left() + slot * (float(ix) + 0.5), plot, window);
    }
    let colors = [cx.theme().success, cx.theme().danger];
    let background = cx.theme().background;
    for (ix, value) in shown.values.iter().enumerate() {
        let (time, is_below) = (ix % count, ix >= count);
        let height = plot.size.height * *value;
        if height < theme::DOT_SIZE / 2. {
            continue;
        }
        let x = plot.left() + slot * (float(time) + 0.5) - width / 2.;
        let is_dim = mirror.hovered.is_some_and(|hovered| hovered != time);
        let color = colors[usize::from(is_below)].opacity(if is_dim { 0.35 } else { 0.85 });
        let round = theme::CHIP_RADIUS.min(width / 2.);
        let (top, corners) = if is_below {
            (zero + theme::HAIRLINE, bottom_corners(round))
        } else {
            (zero - height, top_corners(round))
        };
        let bar = Bounds::new(point(x, top), size(width, height));
        window.paint_quad(fill(bar, color).corner_radii(corners));
        if mirror.cut.get(ix).copied().unwrap_or_default() {
            // A gap near the end: this bar goes on.
            let y = if is_below {
                bar.bottom() - theme::NODE_RADIUS * 2.
            } else {
                bar.top() + theme::NODE_RADIUS * 1.5
            };
            let gap = Bounds::new(point(x, y), size(width, theme::LINE_WIDTH));
            window.paint_quad(fill(gap, background));
        }
    }
}

fn top_corners(radius: Pixels) -> Corners<Pixels> {
    Corners {
        top_left: radius,
        top_right: radius,
        ..Corners::default()
    }
}

fn bottom_corners(radius: Pixels) -> Corners<Pixels> {
    Corners {
        bottom_left: radius,
        bottom_right: radius,
        ..Corners::default()
    }
}

/// A few columns with their numbers on top and their names below.
pub struct Columns {
    pub series: Series,
    pub numbers: Vec<String>,
    pub names: Vec<&'static str>,
}

pub fn columns(columns: &Columns, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let shown = columns.series.painted(bounds, window, cx);
    let bottom = bounds.bottom() - theme::AXIS_HEIGHT;
    let room = bottom - bounds.top() - theme::SMALL_TEXT * 1.6;
    let slot = bounds.size.width / float(shown.values.len().max(1));
    let line = Bounds::new(
        point(bounds.left(), bottom),
        size(bounds.size.width, theme::HAIRLINE),
    );
    window.paint_quad(fill(line, theme::dot()));
    for (ix, value) in shown.values.iter().enumerate() {
        let x = bounds.left() + slot * (float(ix) + 0.5);
        let height = room * *value;
        let width = (slot * 0.6).min(theme::BAR_MOST);
        let bar = Bounds::new(point(x - width / 2., bottom - height), size(width, height));
        window.paint_quad(
            fill(bar, theme::branch(0).opacity(0.8))
                .corner_radii(top_corners(theme::CHIP_RADIUS.min(height))),
        );
        if let Some(number) = columns.numbers.get(ix) {
            let at = point(x, bottom - height - theme::SMALL_TEXT * 0.8);
            write(number.clone(), at, TextAlign::Center, window, cx);
        }
        if let Some(name) = columns.names.get(ix) {
            let at = point(x, bottom + theme::AXIS_HEIGHT * 0.6);
            write(*name, at, TextAlign::Center, window, cx);
        }
    }
}

/// How long something is, compared with the longest of its list.
pub fn bar(series: &Series, ix: usize, bounds: Bounds<Pixels>, window: &mut Window, cx: &App) {
    let shown = series.painted(bounds, window, cx);
    let height = theme::BAR_HEIGHT.min(bounds.size.height);
    let top = bounds.top() + (bounds.size.height - height) / 2.;
    let whole = Bounds::new(point(bounds.left(), top), size(bounds.size.width, height));
    let color = theme::branch(0);
    window.paint_quad(fill(whole, color.opacity(0.08)).corner_radii(height / 2.));
    let value = shown.values.get(ix).copied().unwrap_or_default();
    if value > 0. {
        // A little is still something.
        let width = (bounds.size.width * value).max(height);
        let part = Bounds::new(whole.origin, size(width, height));
        window.paint_quad(fill(part, color.opacity(0.85)).corner_radii(height / 2.));
    }
}

/// When somebody was here: a curve without numbers, as small as a word.
pub fn trend(
    series: &Series,
    from: usize,
    count: usize,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &App,
) {
    let shown = series.painted(bounds, window, cx);
    let Some(values) = shown.values.get(from..from + count) else {
        return;
    };
    let step = bounds.size.width / float(count.saturating_sub(1).max(1));
    let points: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(ix, value)| {
            let height = (bounds.size.height - theme::LINE_WIDTH) * *value;
            let y = bounds.bottom() - theme::HAIRLINE - height;
            point(bounds.left() + step * float(ix), y)
        })
        .collect();
    let Some(first) = points.first() else {
        return;
    };
    let mut line = PathBuilder::stroke(theme::HAIRLINE * 1.5);
    line.move_to(*first);
    for at in &points[1..] {
        line.line_to(*at);
    }
    graph::paint(window, line, theme::branch(0).opacity(0.9));
}

/// Where the days of the calendar are.
#[derive(Clone, Copy)]
struct Cells {
    origin: Point<Pixels>,
    step: Pixels,
}

fn cells(bounds: Bounds<Pixels>) -> Cells {
    let room = bounds.size.width - theme::DAY_NAME_WIDTH;
    Cells {
        origin: point(
            bounds.left() + theme::DAY_NAME_WIDTH,
            bounds.top() + theme::AXIS_HEIGHT,
        ),
        step: (room / float(WEEKS)).min(theme::CELL_MOST),
    }
}

pub fn day_at(at: Point<Pixels>, bounds: Bounds<Pixels>) -> Option<usize> {
    let cells = cells(bounds);
    let place = at - cells.origin;
    if place.x < Pixels::ZERO || place.y < Pixels::ZERO {
        return None;
    }
    let (week, day) = (whole(place.x / cells.step), whole(place.y / cells.step));
    (week < WEEKS && day < 7).then_some(week * 7 + day)
}

pub struct Calendar {
    pub series: Series,
    /// Days that are not part of the period, or have not come yet. They are fainter.
    pub outside: Vec<bool>,
    /// Months, by the week they begin in.
    pub months: Vec<(usize, String)>,
    pub hovered: Option<usize>,
}

pub fn calendar(calendar: &Calendar, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let Cells { origin, step } = cells(bounds);
    let shown = calendar.series.painted(bounds, window, cx);
    for (week, name) in &calendar.months {
        let at = point(
            origin.x + step * float(*week),
            bounds.top() + theme::AXIS_HEIGHT * 0.4,
        );
        write(name.clone(), at, TextAlign::Left, window, cx);
    }
    for (day, name) in [(0, "Mon"), (2, "Wed"), (4, "Fri")] {
        let at = point(bounds.left(), origin.y + step * (float(day) + 0.5));
        write(name, at, TextAlign::Left, window, cx);
    }
    let color = theme::branch(0);
    let side = step - theme::LINE_WIDTH;
    // What the colours mean, from nothing to the busiest day.
    let y = origin.y + step * 7.9;
    let end = origin.x + step * float(WEEKS);
    write("More", point(end, y), TextAlign::Right, window, cx);
    let first = end - theme::DAY_NAME_WIDTH - step * 5.;
    for (ix, light) in [0., 0.22, 0.48, 0.74, 1.].into_iter().enumerate() {
        let corner = point(first + step * float(ix), y - side / 2.);
        let cell = Bounds::new(corner, size(side, side));
        window.paint_quad(fill(cell, theme::dot()).corner_radii(theme::LINE_WIDTH));
        window.paint_quad(fill(cell, color.opacity(light)).corner_radii(theme::LINE_WIDTH));
    }
    let at = point(first - theme::LINE_WIDTH * 3., y);
    write("Less", at, TextAlign::Right, window, cx);
    for (ix, value) in shown.values.iter().enumerate() {
        let (week, day) = (float(ix / 7), float(ix % 7));
        let is_outside = calendar.outside.get(ix).copied().unwrap_or_default();
        let corner = point(origin.x + step * week, origin.y + step * day);
        let cell = Bounds::new(corner, size(side, side));
        let radius = theme::LINE_WIDTH;
        let empty = theme::dot().opacity(if is_outside { 0.4 } else { 1. });
        window.paint_quad(fill(cell, empty).corner_radii(radius));
        if *value > 0. {
            window.paint_quad(fill(cell, color.opacity(*value)).corner_radii(radius));
        }
        if calendar.hovered == Some(ix) {
            window.paint_quad(
                fill(cell, theme::ring().opacity(0.))
                    .corner_radii(radius)
                    .border_widths(theme::HAIRLINE)
                    .border_color(theme::ring()),
            );
        }
    }
}

pub const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// The hours of a week. A bigger circle is more commits.
pub struct Clock {
    pub series: Series,
    pub hovered: Option<usize>,
}

fn hours(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds::from_corners(
        point(bounds.left() + theme::DAY_NAME_WIDTH, bounds.top()),
        point(bounds.right(), bounds.bottom() - theme::AXIS_HEIGHT),
    )
}

pub fn hour_at(at: Point<Pixels>, bounds: Bounds<Pixels>) -> Option<usize> {
    let hours = hours(bounds);
    if !hours.contains(&at) {
        return None;
    }
    let place = at - hours.origin;
    let hour = whole(place.x / hours.size.width * 24.).min(23);
    let day = whole(place.y / hours.size.height * 7.).min(6);
    Some(day * 24 + hour)
}

pub fn clock(clock: &Clock, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let hours = hours(bounds);
    let shown = clock.series.painted(bounds, window, cx);
    let (width, height) = (hours.size.width / 24., hours.size.height / 7.);
    let most = width.min(height) / 2. - theme::HAIRLINE;
    for (day, name) in DAYS.iter().enumerate() {
        let at = point(bounds.left(), hours.top() + height * (float(day) + 0.5));
        write(&name[..3], at, TextAlign::Left, window, cx);
    }
    for hour in (0..24).step_by(6) {
        let at = point(
            hours.left() + width * (float(hour) + 0.5),
            hours.bottom() + theme::AXIS_HEIGHT * 0.6,
        );
        write(format!("{hour:02}:00"), at, TextAlign::Center, window, cx);
    }
    for (ix, value) in shown.values.iter().enumerate() {
        let center = point(
            hours.left() + width * (float(ix % 24) + 0.5),
            hours.top() + height * (float(ix / 24) + 0.5),
        );
        if *value > 0.01 {
            // The area is what one compares, so the radius is its root.
            let radius = (most * value.sqrt()).max(theme::DOT_SIZE * 1.5);
            graph::circle(window, center, radius, theme::branch(0).opacity(0.8));
        } else {
            graph::circle(window, center, theme::DOT_SIZE, theme::ring().opacity(0.16));
        }
        if clock.hovered == Some(ix) {
            graph::ring(window, center, most + theme::LINE_WIDTH, theme::ring());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_end_with_round_numbers() {
        assert_eq!(round_up(0.), 2.);
        assert_eq!(round_up(7.), 8.);
        assert_eq!(round_up(130.), 200.);
        assert!((round_up(41_000.) - 60_000.).abs() < 1.);
    }

    #[test]
    fn numbers_are_short() {
        let numbers = [7, 1284, 12_940, 250_400, 4_200_000].map(short);
        assert_eq!(numbers, ["7", "1,284", "12.9K", "250K", "4.2M"]);
    }

    #[test]
    fn a_curve_keeps_its_shape_with_more_points() {
        assert_eq!(resampled(&[0., 1.], 3), [0., 0.5, 1.]);
        assert_eq!(resampled(&[], 2), [0., 0.]);
        assert_eq!(resampled(&[1., 2., 3.], 1), [1.]);
    }

    #[test]
    fn a_curve_is_level_at_its_peaks() {
        let at = |x: f32, y: f32| point(Pixels::from(x), Pixels::from(y));
        let slopes = slopes(&[at(0., 0.), at(1., 4.), at(2., 0.), at(3., -4.)]);
        assert_eq!(slopes[1], Pixels::ZERO);
        assert_eq!(slopes[2], Pixels::from(-4.));
    }
}
