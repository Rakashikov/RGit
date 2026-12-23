//! Light that answers what was done, over the window, and a faint one behind it. One thing gets one
//! answer: more would only be in the way.
//!
//! Everything is painted over or under the views. It has no place in the layout and never gets the
//! mouse, so it cannot move or cover anything that is used.

use std::{
    f32::consts::{PI, TAU},
    time::{Duration, Instant},
};

use gpui_kit::{
    App, AppContext as _, Bounds, BoxShadow, Context, Corners, Entity, Global, Hsla, IntoElement,
    Pixels, Point, Render, Styled as _, Task, WeakEntity, Window, canvas,
    component::ActiveTheme as _, deferred, fill, linear_color_stop, linear_gradient, point, size,
};

use crate::{
    graph,
    motion::{self, Motion},
    theme,
};

/// Above dialogs and menus: the light is over everything.
const ON_TOP: usize = usize::MAX;
/// Time between two pictures of the northern lights. They are slow, and cost little.
const DRIFT: Duration = Duration::from_millis(50);
/// More at once is only noise, and work for the processor.
const MAX_SHOWN: usize = 12;
/// How long a stream is on its way, in milliseconds, and when most of it has arrived.
const STREAM: u64 = 760;
const ARRIVAL: u64 = 520;
/// A press of the mouse is what has led to the commit when it is not older than this.
const CAUSE: Duration = Duration::from_secs(4);
const LIGHTS: u16 = 5;

/// Something that deserves an answer.
#[derive(Clone, Copy, Debug)]
pub enum Cue {
    /// The commit at this place is new.
    Committed(Point<Pixels>),
    /// Commits reach the server here, after a while.
    Pushed(Point<Pixels>, Duration),
    /// Something was taken in where the mouse is. It flies to the other place, if that is there.
    Added(Point<Pixels>, Option<Point<Pixels>>),
    /// Something was put back, the same way round.
    PutBack(Point<Pixels>, Option<Point<Pixels>>),
    /// Something is gone for good.
    Removed(Point<Pixels>),
    /// The last step was taken back.
    Undone(Point<Pixels>),
    /// The files are those of another commit now.
    Turned,
    /// Git waits for the user.
    Paused,
    Failed,
    /// These animations were chosen in the settings: this is what they look like.
    Sample(Point<Pixels>),
}

#[derive(Clone, Copy, Debug)]
enum Shape {
    Ring {
        reach: f32,
    },
    Sparks {
        count: u16,
        reach: f32,
    },
    /// Sparks that come together.
    Gather {
        count: u16,
        reach: f32,
    },
    /// Sparks that fly from another place to this one, each on a curve of its own.
    Stream {
        from: Point<Pixels>,
        count: u16,
    },
    /// A band of light across the window.
    Sweep {
        strength: f32,
    },
    /// The edges of the window light up.
    Edges,
}

impl Shape {
    fn length(self) -> Duration {
        Duration::from_millis(match self {
            Self::Ring { .. } => 460,
            Self::Sparks { .. } => 820,
            Self::Gather { .. } => 520,
            Self::Stream { .. } => STREAM,
            Self::Sweep { .. } => 720,
            Self::Edges => 900,
        })
    }
}

struct Shown {
    shape: Shape,
    at: Point<Pixels>,
    /// `None` is the accent with its shades.
    color: Option<Hsla>,
    begins: Instant,
    seed: u32,
}

impl Shown {
    /// From 0 to 1. `None` before it begins.
    fn part(&self) -> Option<f32> {
        let passed = Instant::now().checked_duration_since(self.begins)?;
        Some(motion::part(passed, self.shape.length()))
    }

    fn is_over(&self) -> bool {
        self.begins.elapsed() >= self.shape.length()
    }

    fn color(&self, part: f32) -> Hsla {
        self.color.unwrap_or_else(|| theme::light(part))
    }
}

pub struct Effects {
    shown: Vec<Shown>,
    /// The last press of the mouse.
    pressed: Option<(Point<Pixels>, Instant)>,
    seed: u32,
    /// The start page has room for light of its own.
    is_on_start: bool,
    drifted: Duration,
    _drifting: Task<()>,
}

struct Handle(WeakEntity<Effects>);

impl Global for Handle {}

impl Effects {
    /// The effects of the window. [`play`] finds them.
    pub fn install(cx: &mut App) -> Entity<Self> {
        let effects = cx.new(|cx: &mut Context<Self>| Self {
            shown: Vec::new(),
            pressed: None,
            seed: 1,
            is_on_start: true,
            drifted: Duration::ZERO,
            _drifting: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(DRIFT).await;
                    let updated = this.update(cx, |this: &mut Self, cx| {
                        if this.has_aurora(cx) && motion::is_awake(cx) {
                            this.drifted += DRIFT;
                            cx.notify();
                        }
                    });
                    if updated.is_err() {
                        return;
                    }
                }
            }),
        });
        cx.set_global(Handle(effects.downgrade()));
        effects
    }

    pub fn set_on_start(&mut self, is_on_start: bool) {
        self.is_on_start = is_on_start;
    }

    fn has_aurora(&self, cx: &App) -> bool {
        match motion::level(cx) {
            Motion::Wild => true,
            Motion::Vivid => self.is_on_start,
            _ => false,
        }
    }

    /// The light behind everything. `None` when there is none.
    pub fn aurora(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let strength = if self.is_on_start { 0.12 } else { 0.08 };
        let passed = self.drifted.as_secs_f32();
        self.has_aurora(cx).then(|| {
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| paint_aurora(window, bounds, passed, strength),
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        })
    }

    fn add(&mut self, shape: Shape, at: Point<Pixels>, color: Option<Hsla>, late: u64) {
        if self.shown.len() < MAX_SHOWN {
            self.seed = self.seed.wrapping_add(1);
            self.shown.push(Shown {
                shape,
                at,
                color,
                begins: Instant::now() + Duration::from_millis(late),
                seed: self.seed,
            });
        }
    }

    fn answer(&mut self, cue: Cue, is_wild: bool, cx: &App) {
        let nowhere = Point::default();
        let colors = cx.theme();
        let (added, warning, danger) = (colors.success, colors.warning, colors.danger);
        let many = |few: u16| if is_wild { few * 2 } else { few };
        let far = |near: f32| if is_wild { near * 1.8 } else { near };
        let sparks = |count, reach| Shape::Sparks {
            count: many(count),
            reach: far(reach),
        };
        match cue {
            Cue::Committed(at) => {
                // The changes fly from the button to their place in the graph.
                let pressed = self.pressed.take();
                let from = pressed.filter(|(_, since)| since.elapsed() < CAUSE);
                let late = from.map_or(120, |(from, _)| {
                    let count = many(16);
                    self.add(Shape::Stream { from, count }, at, None, 0);
                    ARRIVAL
                });
                self.add(sparks(16, 60.), at, None, late);
            }
            Cue::Pushed(at, late) => {
                let late = u64::try_from(late.as_millis()).unwrap_or_default();
                self.add(sparks(20, 76.), at, None, late);
            }
            Cue::Added(from, Some(to)) => {
                let count = many(6);
                self.add(Shape::Stream { from, count }, to, Some(added), 0);
            }
            Cue::Added(at, None) => self.add(sparks(8, 30.), at, Some(added), 0),
            Cue::PutBack(at, Some(from)) => {
                let count = many(6);
                self.add(Shape::Stream { from, count }, at, Some(warning), 0);
            }
            Cue::PutBack(at, None) => {
                let (count, reach) = (many(8), far(30.));
                self.add(Shape::Gather { count, reach }, at, Some(warning), 0);
            }
            Cue::Removed(at) => self.add(sparks(12, 40.), at, Some(danger), 0),
            Cue::Undone(at) => {
                let (count, reach) = (many(16), far(60.));
                self.add(Shape::Gather { count, reach }, at, None, 0);
            }
            Cue::Turned => {
                self.add(Shape::Sweep { strength: 0.1 }, nowhere, None, 0);
            }
            Cue::Paused => self.add(Shape::Edges, nowhere, Some(warning), 0),
            Cue::Failed => self.add(Shape::Edges, nowhere, Some(danger), 0),
            Cue::Sample(at) => self.add(sparks(18, 70.), at, None, 0),
        }
    }
}

/// The effects of the window, if they are switched on.
fn lively(cx: &App) -> Option<Entity<Effects>> {
    if motion::level(cx) < Motion::Vivid {
        return None;
    }
    cx.try_global::<Handle>()?.0.upgrade()
}

pub fn play(cue: Cue, cx: &mut App) {
    if let Some(effects) = lively(cx) {
        let is_wild = motion::level(cx) == Motion::Wild;
        effects.update(cx, |effects, cx| {
            effects.answer(cue, is_wild, cx);
            cx.notify();
        });
    }
}

/// The mouse was pressed. The wildest animations show a small ring there.
pub fn click(at: Point<Pixels>, cx: &mut App) {
    if let Some(effects) = lively(cx) {
        let is_wild = motion::level(cx) == Motion::Wild;
        effects.update(cx, |effects, cx| {
            effects.pressed = Some((at, Instant::now()));
            if is_wild {
                effects.add(Shape::Ring { reach: 20. }, at, None, 0);
                cx.notify();
            }
        });
    }
}

impl Render for Effects {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if motion::level(cx) < Motion::Vivid {
            self.shown.clear();
        }
        self.shown.retain(|shown| !shown.is_over());
        if !self.shown.is_empty() {
            window.request_animation_frame();
        }
        let effects = cx.entity();
        deferred(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, cx| {
                    let effects = effects.read(cx);
                    for shown in &effects.shown {
                        if let Some(part) = shown.part() {
                            paint(window, bounds, shown, part);
                        }
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .with_priority(ON_TOP)
    }
}

/// A number from 0 to 1 that is always the same for the same spark.
fn chance(seed: u32, ix: u16) -> f32 {
    let mut mixed = seed.wrapping_mul(0x9E37_79B1) ^ u32::from(ix).wrapping_mul(0x85EB_CA77);
    mixed = (mixed ^ (mixed >> 15)).wrapping_mul(0x2C1B_3C6D);
    mixed = (mixed ^ (mixed >> 12)).wrapping_mul(0x297A_2D39);
    mixed ^= mixed >> 15;
    f32::from(u16::try_from(mixed >> 16).unwrap_or_default()) / f32::from(u16::MAX)
}

fn towards(from: Point<Pixels>, angle: f32, distance: f32) -> Point<Pixels> {
    let (sin, cos) = angle.sin_cos();
    point(
        from.x + Pixels::from(distance * cos),
        from.y + Pixels::from(distance * sin),
    )
}

fn paint(window: &mut Window, bounds: Bounds<Pixels>, shown: &Shown, part: f32) {
    match shown.shape {
        Shape::Ring { reach } => {
            let radius = Pixels::from(reach * motion::settle(part));
            let light = shown.color(part * 0.4).opacity((1. - part) * 0.8);
            graph::ring(window, shown.at, radius, light);
            let light = shown.color(part).opacity((1. - part) * 0.10);
            graph::circle(window, shown.at, radius, light);
        }
        Shape::Sparks { count, reach } => {
            paint_sparks(window, shown, shown.at, (count, reach), part);
        }
        Shape::Gather { count, reach } => {
            for ix in 0..count {
                let angle = chance(shown.seed, ix) * TAU + part * 1.6;
                let from = reach * (0.5 + 0.5 * chance(shown.seed, ix + count));
                let at = towards(shown.at, angle, from * (1. - motion::settle(part)));
                let light = shown.color(f32::from(ix) / f32::from(count));
                let light = light.opacity((part * PI).sin());
                graph::circle(window, at, theme::SPARK_RADIUS, light);
            }
        }
        Shape::Stream { from, count } => paint_stream(window, shown, from, count, part),
        Shape::Sweep { strength } => paint_sweep(window, bounds, shown, strength, part),
        Shape::Edges => {
            let color = shown.color(0.);
            let light = color.opacity((part * PI).sin() * 0.34);
            let dark = color.opacity(0.);
            let depth = theme::EDGE_DEPTH;
            let (width, height) = (bounds.size.width, bounds.size.height);
            let right = point(bounds.right() - depth, bounds.top());
            let bottom = point(bounds.left(), bounds.bottom() - depth);
            // The angle is the way from the light to the dark.
            for (origin, size, angle) in [
                (bounds.origin, size(depth, height), 90.),
                (right, size(depth, height), 270.),
                (bounds.origin, size(width, depth), 180.),
                (bottom, size(width, depth), 0.),
            ] {
                let colors = (linear_color_stop(light, 0.), linear_color_stop(dark, 1.));
                let glow = linear_gradient(angle, colors.0, colors.1);
                window.paint_quad(fill(Bounds::new(origin, size), glow));
            }
        }
    }
}

/// Sparks fly apart, get slower, and fall a little. Each has a short tail.
fn paint_sparks(
    window: &mut Window,
    shown: &Shown,
    center: Point<Pixels>,
    (count, reach): (u16, f32),
    part: f32,
) {
    for ix in 0..count {
        let angle = (f32::from(ix) + chance(shown.seed, ix)) / f32::from(count) * TAU;
        let far = reach * (0.35 + 0.65 * chance(shown.seed, ix + count));
        let color = shown.color(f32::from(ix) / f32::from(count) + part * 0.2);
        for (behind, rest) in [(0., 1.), (0.03, 0.5), (0.06, 0.25)] {
            let part = part - behind;
            if part <= 0. {
                continue;
            }
            let mut at = towards(center, angle, far * motion::settle(part * 0.8));
            at.y += Pixels::from(part * part * reach * 0.3);
            let light = color.opacity((1. - part * part) * rest);
            let radius = theme::SPARK_RADIUS * (1.3 - part) * (0.5 + rest / 2.);
            if behind == 0. {
                graph::circle(window, at, radius * 3., light.opacity(0.16));
            }
            graph::circle(window, at, radius, light);
        }
    }
}

fn paint_stream(window: &mut Window, shown: &Shown, from: Point<Pixels>, count: u16, part: f32) {
    let to = shown.at;
    let (dx, dy) = (f32::from(to.x - from.x), f32::from(to.y - from.y));
    for ix in 0..count {
        let late = 0.38 * f32::from(ix) / f32::from(count);
        let side = (chance(shown.seed, ix) - 0.5) * 0.9;
        // A point beside the straight way bends it.
        let middle = point(
            from.x + Pixels::from(dx * 0.4 - dy * side),
            from.y + Pixels::from(dy * 0.4 + dx * side),
        );
        let color = shown.color(chance(shown.seed, ix + count));
        for tail in 0..7_u8 {
            let own = (part - late) / 0.62 - f32::from(tail) * 0.022;
            if !(0. ..1.).contains(&own) {
                continue;
            }
            // Slowly away, fast in.
            let own = own * own * (1.6 - 0.6 * own);
            let mix = |a: Pixels, b: Pixels, c: Pixels| {
                a * ((1. - own) * (1. - own)) + b * (2. * own * (1. - own)) + c * (own * own)
            };
            let at = point(mix(from.x, middle.x, to.x), mix(from.y, middle.y, to.y));
            let rest = 1. - f32::from(tail) / 7.;
            let radius = theme::SPARK_RADIUS * (0.45 + 0.65 * rest);
            if tail == 0 {
                graph::circle(window, at, radius * 3.2, color.opacity(0.18));
            }
            graph::circle(window, at, radius, color.opacity(rest * 0.9));
        }
    }
}

fn paint_sweep(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    shown: &Shown,
    strength: f32,
    part: f32,
) {
    let width = theme::SWEEP_WIDTH;
    let front = bounds.left() + (bounds.size.width + width) * motion::settle(part * 0.75);
    let bright = strength * (1. - part);
    // Strips of their own shades: a gradient has only two.
    let strips = 6_u8;
    let strip = width / f32::from(strips);
    for ix in 0..strips {
        let near = |ix: u8| f32::from(ix) / f32::from(strips);
        let color = |ix: u8| {
            let light = bright * near(ix) * near(ix);
            shown.color(near(ix) * 0.7 + part * 0.3).opacity(light)
        };
        let origin = point(front - width + strip * f32::from(ix), bounds.top());
        let place = Bounds::new(origin, size(strip, bounds.size.height));
        let colors = (
            linear_color_stop(color(ix), 0.),
            linear_color_stop(color(ix + 1), 1.),
        );
        window.paint_quad(fill(place, linear_gradient(90., colors.0, colors.1)));
    }
    let line = Bounds::new(
        point(front, bounds.top()),
        size(theme::HAIRLINE, bounds.size.height),
    );
    let light = shown.color(0.7 + part * 0.3);
    window.paint_quad(fill(line, light.opacity((1. - part) * 0.7)));
}

/// Soft lights that wander slowly behind the views.
fn paint_aurora(window: &mut Window, bounds: Bounds<Pixels>, passed: f32, strength: f32) {
    let (width, height) = (bounds.size.width, bounds.size.height);
    for ix in 0..LIGHTS {
        let own = f32::from(ix) / f32::from(LIGHTS);
        let across = (passed * (0.09 + own * 0.05) + own * TAU).sin();
        let down = (passed * (0.07 + own * 0.04) + own * TAU * 1.7).cos();
        let breath = 0.75 + 0.25 * (passed * 0.4 + own * TAU).sin();
        let radius = theme::AURORA_RADIUS;
        let center = point(
            bounds.left() + width * (0.5 + across * 0.48),
            bounds.top() + height * (0.42 + down * 0.42),
        );
        let place = Bounds::new(
            point(center.x - radius * 1.5, center.y - radius * 0.6),
            size(radius * 3., radius * 1.2),
        );
        let color = theme::light(own + passed * 0.012).opacity(strength * breath);
        let light = BoxShadow::new(Pixels::ZERO, Pixels::ZERO, color).blur_radius(radius * 0.7);
        window.paint_drop_shadows(place, Corners::all(radius * 0.6), &[light]);
    }
}
