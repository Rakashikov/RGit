//! Things that move in the history: the light of an action, and values on their way.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, Bounds, Global, Hsla, IntoElement, Pixels, Point, Styled as _, Window, canvas, fill,
    point, size,
};

use crate::{graph, theme};

/// Without the mouse and the keyboard for this long, nobody is looking.
const REST: Duration = Duration::from_secs(20);

/// Lines of code come in one after another, each a little later than the one above it.
pub const LINE_DELAY: Duration = Duration::from_millis(5);
pub const LINE_ENTRY: Duration = Duration::from_millis(180);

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
            if !theme::has_grid() {
                return;
            }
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

/// How long a page, a list or a row needs to come in.
const ENTRY: Duration = Duration::from_millis(240);
/// The rows of a list follow one another, up to this one. The rest comes with it.
const ROW_DELAY: Duration = Duration::from_millis(14);
const ROWS: usize = 14;
/// Whoever leafs through things faster than this wants to see them, not to wait for them.
const LEAFING: Duration = Duration::from_millis(350);

/// Lets content come in when it is about something else than before. What is shown first is simply
/// there: it comes with its page.
pub struct Entrance<K> {
    shown: Option<K>,
    changed: Option<Instant>,
    /// Set while it moves.
    since: Option<Instant>,
}

impl<K> Default for Entrance<K> {
    fn default() -> Self {
        Self {
            shown: None,
            changed: None,
            since: None,
        }
    }
}

impl<K: PartialEq> Entrance<K> {
    /// Call it once in every `render`, with what is shown.
    pub fn update(&mut self, key: K, window: &Window, cx: &App) {
        if self.shown.as_ref() != Some(&key) {
            let is_leafing = self.changed.is_some_and(|at| at.elapsed() < LEAFING);
            let is_first = self.shown.is_none();
            let moves = crate::session::settings(cx).motion && !is_leafing && !is_first;
            self.since = moves.then(Instant::now);
            self.changed = Some(Instant::now());
            self.shown = Some(key);
        }
        #[expect(clippy::cast_possible_truncation, reason = "a small constant")]
        let length = ENTRY + ROW_DELAY * ROWS as u32;
        if self.since.is_some_and(|since| since.elapsed() < length) {
            window.request_animation_frame();
        } else {
            self.since = None;
        }
    }

    /// How much of row `ix` is there, from 0 to 1. A page is row 0.
    pub fn part(&self, ix: usize) -> f32 {
        #[expect(clippy::cast_possible_truncation, reason = "at most ROWS")]
        self.since.map_or(1., |since| {
            let late = ROW_DELAY * ix.min(ROWS) as u32;
            settle(part(since.elapsed().saturating_sub(late), ENTRY))
        })
    }

    /// A whole page: it gets visible, and settles into its place.
    pub fn page(&self, page: gpui_kit::Div) -> gpui_kit::Div {
        let part = self.part(0);
        page.relative()
            .top(theme::ENTRY * 0.6 * (1. - part))
            .opacity(part)
    }
}

/// The mark of the chosen one among several. It slides from one to the next.
#[derive(Clone)]
pub struct Slider(Rc<Slide>);

struct Slide {
    /// Where the chosen one is, inside the field.
    target: Cell<Option<Bounds<Pixels>>>,
    /// Left, top, width and height of the mark.
    at: Cell<Option<[f32; 4]>>,
    drawn: Cell<Instant>,
}

impl Default for Slider {
    fn default() -> Self {
        Self(Rc::new(Slide {
            target: Cell::default(),
            at: Cell::default(),
            drawn: Cell::new(Instant::now()),
        }))
    }
}

impl Slider {
    /// The first child of the field: everything else is drawn over it.
    pub fn mark<F>(&self, paint: F) -> impl IntoElement + use<F>
    where
        F: Fn(Bounds<Pixels>, &mut Window) + 'static,
    {
        let (before, slide) = (self.0.clone(), self.0.clone());
        canvas(
            move |_, _, _| before.target.set(None),
            move |field, (), window, cx| {
                let Some(target) = slide.target.get() else {
                    // Nothing is chosen. The next mark begins where it belongs.
                    slide.at.set(None);
                    return;
                };
                let from = target.origin - field.origin;
                let wanted = [from.x, from.y, target.size.width, target.size.height];
                let wanted = wanted.map(f32::from);
                let mut at = slide.at.get().unwrap_or(wanted);
                let passed = slide.drawn.replace(Instant::now()).elapsed();
                let passed = passed.as_secs_f32().min(0.02);
                let mut goes_on = false;
                for (value, wanted) in at.iter_mut().zip(wanted) {
                    goes_on |= approach(value, wanted, passed, 18., cx);
                }
                slide.at.set(Some(at));
                let [left, top, width, height] = at.map(Pixels::from);
                let origin = field.origin + point(left, top);
                paint(Bounds::new(origin, size(width, height)), window);
                if goes_on {
                    window.request_animation_frame();
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// A child of the chosen one: tells the mark where to go.
    pub fn target(&self) -> impl IntoElement + use<> {
        let slide = self.0.clone();
        canvas(
            move |bounds, _, _| slide.target.set(Some(bounds)),
            |_, (), _, _| (),
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}
