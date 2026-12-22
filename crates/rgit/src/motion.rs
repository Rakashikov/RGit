//! Things that move in the history: the light of an action, and values on their way.

use std::time::{Duration, Instant};

use gpui_kit::{
    App, Bounds, Global, Hsla, IntoElement, Pixels, Point, Styled as _, Window, canvas, fill,
    point, size,
};

use crate::{graph, theme};

/// Without the mouse and the keyboard for this long, nobody is looking.
const REST: Duration = Duration::from_secs(20);

struct Touched(Instant);

impl Global for Touched {}

/// The user is here: what moves by itself may go on.
pub fn touch(cx: &mut App) {
    cx.set_global(Touched(Instant::now()));
}

/// Whether what moves by itself should move: a window behind others, or one nobody
/// touches, must not cost the processor anything.
pub fn is_awake(cx: &App) -> bool {
    let touched = cx.try_global::<Touched>();
    cx.active_window().is_some() && touched.is_none_or(|Touched(at)| at.elapsed() < REST)
}

/// The curve everything settles with: fast at first, then slower and slower.
pub fn settle(part: f32) -> f32 {
    1. - (1. - part.clamp(0., 1.)).powi(4)
}

/// How much of `length` has passed, from 0 to 1.
pub fn part(passed: Duration, length: Duration) -> f32 {
    (passed.as_secs_f32() / length.as_secs_f32()).min(1.)
}

/// A wave that starts at a commit when something has happened to it.
#[derive(Clone, Copy, Debug)]
pub struct Wave {
    pub center: Point<Pixels>,
    /// From 0 to 1.
    pub part: f32,
}

/// Commits on their way to the server, along their line.
#[derive(Clone, Copy, Debug)]
pub struct Charge {
    pub from: Point<Pixels>,
    pub to: Point<Pixels>,
    pub part: f32,
}

/// The grid behind the graph. It gives way to the mouse and to waves.
pub fn field(
    width: Pixels,
    offset: Pixels,
    mouse: Option<Point<Pixels>>,
    waves: Vec<Wave>,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let step = theme::LANE_WIDTH;
            let mut y = bounds.top() - offset % step + step * 0.3;
            while y < bounds.bottom() {
                let mut x = bounds.left() + step * 0.35;
                while x < bounds.left() + width {
                    let edge = ((bounds.left() + width - x) / theme::FIELD_FADE).clamp(0., 1.);
                    let mut light = 0.17 * edge;
                    let (mut right, mut down) = (0., 0.);
                    let mut push = |center: Point<Pixels>, part: f32, light: f32, way: f32| {
                        let (dx, dy) = (f32::from(x - center.x), f32::from(y - center.y));
                        let far = dx.hypot(dy) + 1.;
                        right += dx / far * part * way;
                        down += dy / far * part * way;
                        part * light
                    };
                    let far = |center: Point<Pixels>| {
                        f32::from(x - center.x).hypot(f32::from(y - center.y))
                    };
                    if let Some(mouse) = mouse {
                        let near = (1. - far(mouse) / 80.).max(0.);
                        light += push(mouse, near, 0.5, 6.);
                    }
                    for wave in &waves {
                        let near = (1. - (far(wave.center) - wave.part * 170.).abs() / 36.).max(0.);
                        light += push(wave.center, near, 1. - wave.part, 8.);
                    }
                    let dot = size(theme::DOT_SIZE * 1.4, theme::DOT_SIZE * 1.4);
                    let at = point(x + Pixels::from(right), y + Pixels::from(down));
                    let color = theme::ring().opacity(light.min(0.95));
                    window.paint_quad(fill(Bounds::new(at, dot), color));
                    x += step;
                }
                y += step;
            }
        },
    )
    .absolute()
    .size_full()
}

/// What passes over the graph.
pub fn lights(waves: Vec<Wave>, charge: Option<Charge>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            for wave in &waves {
                let light = theme::ring().opacity((1. - wave.part) * 0.9);
                graph::ring(window, wave.center, theme::WAVE_RADIUS * wave.part, light);
            }
            if let Some(charge) = charge {
                paint_charge(window, charge, theme::ring());
            }
        },
    )
    .absolute()
    .size_full()
}

fn paint_charge(window: &mut Window, charge: Charge, color: Hsla) {
    for ix in 0..26_u8 {
        let late = f32::from(ix);
        let part = (charge.part - late * 0.012).clamp(0., 1.);
        let at = point(
            charge.from.x + (charge.to.x - charge.from.x) * part,
            charge.from.y + (charge.to.y - charge.from.y) * part,
        );
        let radius = theme::CHARGE_RADIUS * (1. - late * 0.028);
        graph::circle(window, at, radius, color.opacity(1. - late / 26.));
    }
}

/// Moves `value` towards `target`. Returns whether it still has to go on.
pub fn approach(value: &mut f32, target: f32, passed: f32, speed: f32, cx: &App) -> bool {
    let rest = target - *value;
    if rest.abs() < 0.01 || !crate::session::settings(cx).motion {
        *value = target;
        return false;
    }
    *value += rest * (1. - (-passed * speed).exp());
    true
}
