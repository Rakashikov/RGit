//! How the window opens: branches come together and draw the sign of RGit, a wave clears the view,
//! and the sign flies to its place in the title bar.
//!
//! Everything is read meanwhile. A click or a key ends it at once.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, Bounds, BoxShadow, Context, Corners, InteractiveElement as _, IntoElement,
    ParentElement as _, PathBuilder, Pixels, Point, Render, Styled as _, Window, canvas,
    component::ActiveTheme as _, deferred, div, fill, point, prelude::FluentBuilder as _, size,
};

use crate::{
    graph, logo,
    motion::{self, Motion},
    theme,
};

/// Milliseconds from the first picture. The branches arrive, and the letter grows out of them.
const DRAWS: f32 = 330.;
const DRAWN: f32 = 900.;
/// The wave leaves the letter. From here on the window can be used.
const OPENS: f32 = 980.;
const OVER: f32 = 1560.;
/// The window opens after this time, however slowly it is drawn: people want to begin.
const PATIENCE: Duration = Duration::from_millis(1200);
/// With few animations it only gets visible.
const FADE: f32 = 260.;
/// A window that is still being built draws slowly. That must not cost the beginning.
const LONGEST_STEP: Duration = Duration::from_millis(34);

const BRANCHES: u8 = 9;
/// A branch gets brighter towards its tip in so many pieces.
const PIECES: u8 = 9;

pub struct Intro {
    /// Milliseconds. `None` when it is over, or was never there.
    passed: Option<f32>,
    began: Option<Instant>,
    drawn: Option<Instant>,
    /// Where the sign stands in the title bar.
    home: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Intro {
    pub fn new() -> Self {
        Self {
            passed: None,
            began: None,
            drawn: None,
            home: Rc::default(),
        }
    }

    pub fn begin(&mut self, cx: &mut Context<Self>) {
        self.passed = motion::is_on(cx).then_some(0.);
        (self.began, self.drawn) = (None, None);
        cx.notify();
    }

    /// Whoever wants to work does not have to watch.
    pub fn skip(&mut self, cx: &mut Context<Self>) {
        if let Some(passed) = &mut self.passed {
            *passed = passed.max(OPENS);
            cx.notify();
        }
    }

    pub fn is_over(&self) -> bool {
        self.passed.is_none()
    }

    /// A child of the sign in the title bar.
    pub fn target(&self) -> impl IntoElement + use<> {
        let home = self.home.clone();
        canvas(move |bounds, _, _| home.set(Some(bounds)), |_, (), _, _| ())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
    }

    fn step(&mut self, end: f32) -> Option<f32> {
        let now = Instant::now();
        let since = self
            .drawn
            .replace(now)
            .map_or(Duration::ZERO, |drawn| now - drawn);
        let mut passed = self.passed? + since.min(LONGEST_STEP).as_secs_f32() * 1000.;
        if self.began.get_or_insert(now).elapsed() > PATIENCE {
            passed = passed.max(OPENS);
        }
        self.passed = (passed < end).then_some(passed);
        self.passed
    }
}

impl Default for Intro {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for Intro {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_quiet = motion::level(cx) < Motion::Smooth;
        let Some(passed) = self.step(if is_quiet { FADE } else { OVER }) else {
            return div().into_any_element();
        };
        window.request_animation_frame();
        let home = self.home.clone();
        let is_closed = !is_quiet && passed < OPENS;
        let cover = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            // What cannot be seen must not be pressed.
            .when(is_closed, |cover| {
                cover
                    .occlude()
                    .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.skip(cx);
                    }))
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        if is_quiet {
                            let rest = 1. - motion::settle(passed / FADE);
                            window.paint_quad(fill(bounds, cx.theme().background.opacity(rest)));
                        } else {
                            paint(window, bounds, home.get(), passed, cx);
                        }
                    },
                )
                .size_full(),
            );
        deferred(cover).with_priority(usize::MAX).into_any_element()
    }
}

/// From 0 to 1 between two moments.
fn between(passed: f32, from: f32, to: f32) -> f32 {
    ((passed - from) / (to - from)).clamp(0., 1.)
}

/// Slowly away, and slowly in.
fn glide(part: f32) -> f32 {
    part * part * (3. - 2. * part)
}

fn paint(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    home: Option<Bounds<Pixels>>,
    passed: f32,
    cx: &App,
) {
    let is_vivid = motion::is_vivid(cx);
    let background = cx.theme().background;
    let center = bounds.center();
    let opened = between(passed, OPENS, OVER);
    let far = f32::from(bounds.size.width).hypot(f32::from(bounds.size.height)) / 2.;
    // Beyond the corners, so that its light leaves the window too.
    let front = (far + f32::from(theme::INTRO_LIGHT)) * opened.powf(1.7);
    curtain(window, bounds, Pixels::from(front), background);
    // The letter answers when it is finished, before the wave itself begins.
    let pulse = between(passed, DRAWN - 60., OPENS + 260.);
    if is_vivid && theme::has_grid() {
        dots(window, bounds, front, (passed, pulse));
    }
    if opened > 0. {
        let light = theme::branch(0);
        let rest = 1. - opened;
        graph::ring(
            window,
            center,
            Pixels::from(front),
            light.opacity(rest * 0.9),
        );
        band(
            window,
            center,
            Pixels::from(front),
            light.opacity(rest * 0.018),
        );
    }

    let full = theme::INTRO_LOGO;
    let start = Bounds::new(
        point(center.x - full / 2., center.y - full / 2.),
        size(full, full),
    );
    branches(window, bounds, logo::root(start), passed);
    let place = home.map_or(start, |home| flight(start, home, glide(opened)));
    let drawn = glide(between(passed, DRAWS, DRAWN));
    if opened == 0. {
        shine(window, center, full, theme::branch(0).opacity(0.26 * drawn));
    }
    logo::paint(window, place, drawn, background);
    for tip in logo::tips(start, drawn) {
        graph::halo(window, tip, full * 0.16, theme::ring().opacity(0.9));
        graph::circle(window, tip, full * 0.03, theme::ring());
    }
}

/// Everything outside of a circle that gets wider. One rectangle, whose border is the curtain.
fn curtain(window: &mut Window, bounds: Bounds<Pixels>, hole: Pixels, color: gpui_kit::Hsla) {
    if hole <= Pixels::ZERO {
        window.paint_quad(fill(bounds, color));
        return;
    }
    let width = bounds.size.width + bounds.size.height;
    frame(window, bounds.center(), hole, width, color);
}

/// The light just behind the front of the wave.
fn band(window: &mut Window, center: Point<Pixels>, front: Pixels, color: gpui_kit::Hsla) {
    // So thin that no steps are seen.
    let strips = 16_u8;
    for ix in 1..=strips {
        let width = (theme::INTRO_LIGHT * (f32::from(ix) / f32::from(strips))).min(front);
        frame(window, center, front - width, width, color);
    }
}

/// Soft light around a place.
fn shine(window: &mut Window, center: Point<Pixels>, radius: Pixels, color: gpui_kit::Hsla) {
    let core = radius * 0.45;
    let place = Bounds::new(
        point(center.x - core, center.y - core),
        size(core * 2., core * 2.),
    );
    let light = BoxShadow::new(Pixels::ZERO, Pixels::ZERO, color).blur_radius(radius * 0.6);
    window.paint_drop_shadows(place, Corners::all(core), &[light]);
}

fn frame(
    window: &mut Window,
    center: Point<Pixels>,
    inside: Pixels,
    width: Pixels,
    color: gpui_kit::Hsla,
) {
    let radius = inside + width;
    let around = Bounds::new(
        point(center.x - radius, center.y - radius),
        size(radius * 2., radius * 2.),
    );
    let quad = fill(around, color.opacity(0.))
        .corner_radii(radius)
        .border_widths(width)
        .border_color(color);
    window.paint_quad(quad);
}

/// The grid on the curtain. The pulse of the letter and the front of the wave push it away.
fn dots(window: &mut Window, bounds: Bounds<Pixels>, front: f32, (passed, pulse): (f32, f32)) {
    let center = bounds.center();
    let step = theme::LANE_WIDTH;
    let reach = f32::from(theme::INTRO_LIGHT);
    let comes = between(passed, 0., DRAWS);
    let ring = pulse * reach * 3.;
    let mut y = bounds.top() + step / 2.;
    while y < bounds.bottom() {
        let mut x = bounds.left() + step / 2.;
        while x < bounds.right() {
            let (dx, dy) = (f32::from(x - center.x), f32::from(y - center.y));
            let far = dx.hypot(dy).max(1.);
            if far >= front {
                // Only around the letter, and then nothing.
                let still = 0.22 * comes * (1. - far / (reach * 4.)).max(0.);
                let near = |ring: f32| (1. - (far - ring).abs() / reach).max(0.).powi(2);
                let answer = near(ring) * (pulse * std::f32::consts::PI).sin();
                let wave = if front > 0. { near(front) } else { 0. };
                let light = (still + answer * 0.7 + wave * 0.9).min(0.95);
                if light > 0.03 {
                    let push = (answer * 7. + wave * 16.) / far;
                    let at = point(x + Pixels::from(dx * push), y + Pixels::from(dy * push));
                    let radius = theme::DOT_SIZE * (1. + answer + wave);
                    let dot = Bounds::new(at, size(radius, radius));
                    let color = theme::light(far / 900.).opacity(light);
                    window.paint_quad(fill(dot, color));
                }
            }
            x += step;
        }
        y += step;
    }
}

/// Lines from below that merge into the foot of the letter, each with a light at its tip.
fn branches(window: &mut Window, bounds: Bounds<Pixels>, foot: Point<Pixels>, passed: f32) {
    let middle = f32::from(BRANCHES - 1) / 2.;
    for ix in 0..BRANCHES {
        let side = (f32::from(ix) - middle) / middle;
        // The ones in the middle come first.
        let late = side.abs() * 170.;
        let head = glide(between(passed, late, late + DRAWS + 60.));
        let tail = glide(between(passed, late + 190., late + DRAWS + 330.));
        if head <= 0. || tail >= 1. {
            continue;
        }
        let from = point(foot.x + bounds.size.width * 0.42 * side, bounds.bottom());
        let turn = from.y + (foot.y - from.y) * 0.62;
        let at = |part: f32| {
            let rest = 1. - part;
            let mix = |a: Pixels, b: Pixels, c: Pixels, d: Pixels| {
                a * rest.powi(3)
                    + b * (3. * rest * rest * part)
                    + c * (3. * rest * part * part)
                    + d * part.powi(3)
            };
            point(
                mix(from.x, from.x, foot.x, foot.x),
                mix(from.y, turn, turn, foot.y),
            )
        };
        let color = theme::light(side.abs() * 0.5);
        for piece in 0..PIECES {
            let along = |piece: u8| tail + (head - tail) * f32::from(piece) / f32::from(PIECES);
            let (start, end) = (along(piece), along(piece + 1));
            let bright = f32::from(piece + 1) / f32::from(PIECES);
            for (width, light) in [
                (theme::GLOW_WIDTH, theme::GLOW * bright),
                (theme::LINE_WIDTH, bright),
            ] {
                let mut path = PathBuilder::stroke(width);
                path.move_to(at(start));
                for step in 1..=6_u8 {
                    path.line_to(at(start + (end - start) * f32::from(step) / 6.));
                }
                graph::paint(window, path, color.opacity(light));
            }
        }
        if head < 1. {
            graph::halo(window, at(head), theme::INTRO_TIP * 4., color);
            graph::circle(window, at(head), theme::INTRO_TIP, theme::ring());
        }
    }
}

fn flight(from: Bounds<Pixels>, to: Bounds<Pixels>, part: f32) -> Bounds<Pixels> {
    let mix = |a: Pixels, b: Pixels| a + (b - a) * part;
    // Up first, then to the side: a curve looks lighter than a straight way.
    let ahead = motion::settle(part);
    Bounds::new(
        point(
            mix(from.left(), to.left()),
            from.top() + (to.top() - from.top()) * (part + (ahead - part) * 0.35),
        ),
        size(
            mix(from.size.width, to.size.width),
            mix(from.size.height, to.size.height),
        ),
    )
}
