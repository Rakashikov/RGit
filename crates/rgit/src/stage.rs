//! The files of a commit as layers: how many there are, and where in them something has changed.

use std::{
    cell::Cell,
    collections::HashMap,
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, Hsla, InteractiveElement as _,
    IntoElement, MouseMoveEvent, ParentElement as _, PathBuilder, Pixels, Point, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, canvas,
    component::{ActiveTheme as _, StyledExt as _, scroll::ScrollableElement as _, v_flex},
    div, point,
    prelude::FluentBuilder as _,
};
use rgit_core::{Comparison, FileDiff, LineKind};

use crate::{
    files::{FilePanel, Row, Staged, header, render_counts, total},
    graph,
    motion::{self, Motion},
    repository::Repository,
    theme,
};

/// New files whose lines are looked up. Any more than that nobody scrolls through.
const MAX_READ: usize = 500;
/// Lines drawn on one layer.
const MAX_MARKS: usize = 14;

pub struct Stage {
    repository: Entity<Repository>,
    files: Entity<FilePanel>,
    layers: Rc<Vec<Layer>>,
    rows: Rc<Vec<Row>>,
    selected: Option<String>,
    reading: Option<Task<()>>,
    /// How far the layers have unfolded, from 0 to 1.
    unfolded: f32,
    /// How much of the lines on them is written, from 0 to 1.
    written: f32,
    scroll: ScrollHandle,
    /// The selected layer may be out of sight, and should come into it.
    follows: bool,
    /// Where the scrolling goes by itself.
    glide: Option<Pixels>,
    /// How far each layer has come forward.
    forward: HashMap<String, f32>,
    drawn: Instant,
    comparison: Option<Comparison>,
    /// Where the mouse is over the layers, from -0.5 to 0.5: they turn a little towards it.
    lean: f32,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// How long the layers have been moving. It stands still while they do.
    breathed: Duration,
    /// Keeps the layers alive as long as the window is in front.
    _breath: Task<()>,
    _subscription: Subscription,
}

/// The layers move so slowly that this is often enough.
const BREATH: Duration = Duration::from_millis(66);

pub enum StageEvent {
    Selected(String),
}

impl EventEmitter<StageEvent> for Stage {}

#[derive(Clone, Debug, PartialEq)]
struct Layer {
    path: String,
    marks: Vec<Mark>,
}

/// One line of code, as seen from far away. Both numbers are parts of the width.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Mark {
    from: f32,
    to: f32,
    kind: LineKind,
}

impl Layer {
    fn new(path: String, diff: &FileDiff) -> Self {
        let lines: Vec<_> = diff.hunks.iter().flat_map(|hunk| &hunk.lines).collect();
        // A long file is thinned out evenly, so its end is not lost.
        let step = lines.len().div_ceil(MAX_MARKS).max(1);
        let marks = lines
            .iter()
            .step_by(step)
            .map(|line| {
                let part = |length: usize| {
                    #[expect(clippy::cast_precision_loss, reason = "at most 80")]
                    let part = length.min(80) as f32 / 80.;
                    part
                };
                let indent = line.text.len() - line.text.trim_start().len();
                Mark {
                    from: part(indent),
                    to: part(line.text.len()).max(part(indent) + 0.05),
                    kind: line.kind,
                }
            })
            .collect();
        Self { path, marks }
    }
}

impl Stage {
    pub fn new(
        repository: Entity<Repository>,
        files: Entity<FilePanel>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.observe(&files, |this, _, cx| this.files_changed(cx));
        let breath = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BREATH).await;
                let updated = this.update(cx, |this: &mut Self, cx| {
                    let is_seen = motion::is_awake(cx) && !this.rows.is_empty();
                    if is_seen && motion::is_smooth(cx) {
                        this.breathed += BREATH;
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    return;
                }
            }
        });
        Self {
            repository,
            files,
            layers: Rc::default(),
            rows: Rc::default(),
            selected: None,
            reading: None,
            unfolded: 0.,
            written: 0.,
            scroll: ScrollHandle::new(),
            follows: false,
            glide: None,
            forward: HashMap::new(),
            drawn: Instant::now(),
            comparison: None,
            lean: 0.,
            bounds: Rc::default(),
            breathed: Duration::ZERO,
            _breath: breath,
            _subscription: subscription,
        }
    }

    fn files_changed(&mut self, cx: &mut Context<Self>) {
        let files = self.files.read(cx);
        let rows = files.rows().clone();
        let selected = files.selected().map(str::to_owned);
        self.follows |= selected != self.selected;
        self.selected = selected;
        let comparison = files.showing().comparison();
        cx.notify();
        let is_same = self.comparison == Some(comparison)
            && rows.len() == self.rows.len()
            && rows
                .iter()
                .zip(&*self.rows)
                .all(|(new, old)| new.path == old.path && new.counts == old.counts);
        let is_other = self.comparison != Some(comparison)
            || rows.len() != self.rows.len()
            || rows
                .iter()
                .zip(&*self.rows)
                .any(|(new, old)| new.path != old.path);
        self.comparison = Some(comparison);
        if is_other {
            self.unfolded = 0.;
            self.written = 0.;
            self.layers = Rc::default();
            self.forward.clear();
            self.glide = None;
            self.follows = true;
            self.scroll.set_offset(Point::default());
        }
        self.rows = rows;
        if is_same {
            return;
        }
        // What is staged does not change the picture: only the outline does.
        let untracked: Vec<_> = self
            .rows
            .iter()
            .filter(|_| comparison == Comparison::Working)
            .filter(|row| row.change == rgit_core::Change::Untracked)
            .take(MAX_READ)
            .map(|row| row.path.clone())
            .collect();
        let content = match comparison {
            Comparison::Commit(id) => self.repository.read(cx).content(id).cloned(),
            _ => None,
        };
        let read = self.repository.read(cx).read(
            move |repo| {
                if let Some(content) = content {
                    return Ok(content.sketch());
                }
                let mut files = repo.sketch(comparison, usize::MAX)?;
                files.extend(untracked.into_iter().map(|path| {
                    let diff = repo.sketch_untracked(&path);
                    (path, diff)
                }));
                Ok(files)
            },
            cx,
        );
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                // Without marks the layers still show which files there are.
                let files = result.unwrap_or_default();
                let layers = files
                    .into_iter()
                    .map(|(path, diff)| Layer::new(path, &diff));
                this.layers = Rc::new(layers.collect());
                cx.notify();
            });
        }));
    }

    fn animate(&mut self, window: &Window, cx: &App) {
        let passed = self.drawn.elapsed().as_secs_f32().min(0.05);
        self.drawn = Instant::now();
        let mut goes_on = motion::approach(&mut self.unfolded, 1., passed, 5., cx);
        // The lines are written when they are there, not all at once.
        if self.reading.is_none() {
            goes_on |= motion::approach(&mut self.written, 1., passed, 5., cx);
        }
        goes_on |= self.follow(passed, cx);
        let rows = self.rows.clone();
        for row in rows.get(self.place().visible).unwrap_or_default() {
            let is_selected = self.selected.as_ref() == Some(&row.path);
            let forward = self.forward.entry(row.path.clone()).or_default();
            let wanted = if is_selected { 1. } else { 0. };
            goes_on |= motion::approach(forward, wanted, passed, 10., cx);
        }
        if goes_on {
            window.request_animation_frame();
        }
    }

    /// Brings the selected layer into sight. Says whether that is still going on.
    fn follow(&mut self, passed: f32, cx: &App) -> bool {
        let place = self.place();
        if self.follows && place.window > Pixels::ZERO {
            self.follows = false;
            let selected = self.selected.as_ref();
            let ix = self.rows.iter().position(|row| Some(&row.path) == selected);
            if let Some(ix) = ix {
                let top = place.top(ix) - theme::LAYER_STEP;
                let bottom = place.top(ix) + theme::LAYER_HEIGHT + theme::LAYER_STEP;
                let at = -self.scroll.offset().y;
                let last = (place.height - place.window).max(Pixels::ZERO);
                let to = at.max(bottom - place.window).min(top);
                let to = to.clamp(Pixels::ZERO, last);
                self.glide = (to != at).then_some(to);
            }
        }
        let Some(to) = self.glide else {
            return false;
        };
        let mut at = f32::from(-self.scroll.offset().y);
        let goes_on = motion::approach(&mut at, f32::from(to), passed, 12., cx);
        self.scroll
            .set_offset(point(Pixels::ZERO, -Pixels::from(at)));
        if !goes_on {
            self.glide = None;
        }
        goes_on
    }

    /// Where the layers stand, and which of them are in sight.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "numbers of layers, never below zero"
    )]
    fn place(&self) -> Place {
        let count = self.rows.len();
        let window = self.bounds.get().size.height;
        let gaps = count.saturating_sub(1);
        // A few layers stand further apart than many.
        let step = (theme::LAYERS_HEIGHT / gaps.max(1) as f32)
            .clamp(theme::LAYER_STEP, theme::LAYER_STEP * 1.5);
        let stack = theme::LAYER_HEIGHT + step * gaps as f32;
        let height = (stack + theme::LAYER_STEP * 2.).max(window);
        let first = (height - stack) / 2.;
        let at = -self.scroll.offset().y;
        let from = ((at - first - theme::LAYER_HEIGHT) / step).max(0.) as usize;
        let to = ((at + window - first) / step).max(0.).ceil() as usize + 1;
        Place {
            step,
            first,
            height,
            window,
            visible: from.min(count)..to.min(count),
        }
    }

    fn render_layers(&self, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let place = self.place();
        let visible = place.visible.clone();
        let unfolded = self.unfolded;
        // They unfold from the middle of what is in sight.
        #[expect(clippy::cast_precision_loss, reason = "a number of layers")]
        let middle = (visible.start + visible.end).saturating_sub(1) as f32 / 2.;
        let top = {
            let place = place.clone();
            move |ix: usize| {
                #[expect(clippy::cast_precision_loss, reason = "a number of layers")]
                let from_middle = ix as f32 - middle;
                place.top(ix) + place.step * from_middle * (unfolded - 1.)
            }
        };
        let rows = || {
            let rows = self.rows.get(visible.clone()).unwrap_or_default();
            visible.clone().zip(rows)
        };
        let level = motion::level(cx);
        let layers = rows().map(|(ix, row)| {
            let marks = self
                .layers
                .iter()
                .find(|layer| layer.path == row.path)
                .map(|layer| layer.marks.clone())
                .unwrap_or_default();
            #[expect(clippy::cast_precision_loss, reason = "a number of layers")]
            let place = ix as f32 * 0.6 - self.breathed.as_secs_f32() * 1.6;
            // A light goes through the stack, from the first layer to the last.
            let shine = if level == Motion::Wild {
                place.sin().max(0.).powi(8)
            } else {
                0.
            };
            let color = if row.is_conflicted() {
                colors.danger
            } else {
                colors.primary
            };
            Sheet {
                ix,
                marks,
                color,
                is_selected: self.selected.as_ref() == Some(&row.path),
                forward: self.forward.get(&row.path).copied().unwrap_or_default(),
                written: self.written,
                is_dashed: row.staged == Staged::No,
                shine: shine * unfolded,
            }
        });
        // From the lowest to the highest, so that the upper ones cover the lower ones.
        let mut sheets: Vec<_> = layers.collect();
        sheets.reverse();
        let (added, removed) = (colors.success, colors.danger);
        let (line, background) = (colors.input, colors.background);
        let tilt = if motion::is_smooth(cx) {
            (self.breathed.as_secs_f32() * 0.5).sin() * 0.04 + self.lean * 0.12
        } else {
            0.
        };
        let sheet_top = top.clone();
        let picture = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                for sheet in &sheets {
                    let top = bounds.top() + sheet_top(sheet.ix);
                    let sheet_at = Plane {
                        left: bounds.left() + theme::ENTRY * sheet.forward,
                        top,
                        tilt,
                    };
                    sheet.paint(sheet_at, [added, removed, line, background], window);
                }
            },
        )
        .w(theme::LAYER_WIDTH + theme::LAYER_LEAD)
        .h(place.height);
        let names = rows().map(|(ix, row)| {
            let is_selected = self.selected.as_ref() == Some(&row.path);
            let path = row.path.clone();
            let top = top(ix) + (theme::LAYER_HEIGHT - theme::LAYER_NAME_HEIGHT) / 2.;
            div()
                .id(SharedString::from(row.path.clone()))
                .absolute()
                .top(top)
                .left_2()
                .right_0()
                .h(theme::LAYER_NAME_HEIGHT)
                .truncate()
                .text_sm()
                .opacity(unfolded)
                .text_color(if is_selected {
                    colors.foreground
                } else {
                    colors.muted_foreground
                })
                .when(is_selected, |name| name.font_semibold())
                .hover(|name| name.text_color(colors.foreground))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(StageEvent::Selected(path.clone()));
                }))
                .child(row.name().0.to_owned())
        });
        gpui_kit::component::h_flex()
            .w_full()
            .flex_none()
            .items_start()
            .px_4()
            .child(div().flex_none().child(picture))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(place.height)
                    .children(names),
            )
            .into_any_element()
    }
}

/// The stack of layers inside its scrolled area.
#[derive(Clone)]
struct Place {
    step: Pixels,
    /// The top of the first layer.
    first: Pixels,
    /// Of the whole stack, at least that of the window onto it.
    height: Pixels,
    window: Pixels,
    visible: Range<usize>,
}

impl Place {
    fn top(&self, ix: usize) -> Pixels {
        #[expect(clippy::cast_precision_loss, reason = "a number of layers")]
        let ix = ix as f32;
        self.first + self.step * ix
    }
}

struct Sheet {
    ix: usize,
    marks: Vec<Mark>,
    color: Hsla,
    is_selected: bool,
    forward: f32,
    written: f32,
    is_dashed: bool,
    /// How much of the wandering light is on it.
    shine: f32,
}

/// A square seen from above at an angle, so it becomes a rhombus.
#[derive(Clone, Copy)]
struct Plane {
    left: Pixels,
    top: Pixels,
    /// A little wider and flatter, or the other way round.
    tilt: f32,
}

impl Plane {
    /// `along` goes to the lower right, `across` to the lower left. Both from 0 to 1.
    fn at(self, along: f32, across: f32) -> Point<Pixels> {
        let (width, height) = (theme::LAYER_WIDTH, theme::LAYER_HEIGHT);
        point(
            self.left + width * (0.5 + (along - across) / 2. * (1. + self.tilt)),
            self.top + height * (0.5 + (along + across - 1.) / 2. * (1. - self.tilt)),
        )
    }
}

impl Sheet {
    fn paint(&self, plane: Plane, colors: [Hsla; 4], window: &mut Window) {
        let [added, removed, line, background] = colors;
        let corners = [(0., 0.), (1., 0.), (1., 1.), (0., 1.)].map(|(x, y)| plane.at(x, y));
        let mut face = PathBuilder::fill();
        face.add_polygon(&corners, true);
        graph::paint(window, face, background.opacity(0.75));
        let mut face = PathBuilder::fill();
        face.add_polygon(&corners, true);
        let light = 0.07 + 0.15 * self.forward;
        graph::paint(window, face, self.color.opacity(light));
        if self.shine > 0.01 {
            let mut face = PathBuilder::fill();
            face.add_polygon(&corners, true);
            let light = theme::light(0.5 + self.shine * 0.4);
            graph::paint(window, face, light.opacity(0.22 * self.shine));
        }

        let count = self.marks.len();
        for (ix, mark) in self.marks.iter().enumerate() {
            #[expect(clippy::cast_precision_loss, reason = "at most MAX_MARKS")]
            let across = 0.12 + 0.76 * (ix as f32 + 0.5) / count.max(6) as f32;
            let mut path = PathBuilder::stroke(theme::LINE_WIDTH);
            path.move_to(plane.at(0.1 + 0.8 * mark.from, across));
            #[expect(clippy::cast_precision_loss, reason = "at most MAX_MARKS")]
            let written = (self.written * 1.5 - ix as f32 * 0.03).clamp(0., 1.);
            let to = mark.from + (mark.to - mark.from) * written;
            path.line_to(plane.at(0.1 + 0.8 * to, across));
            let color = match mark.kind {
                LineKind::Added => added,
                LineKind::Removed => removed,
                LineKind::Context => line,
            };
            graph::paint(window, path, color);
        }

        let outline = |width: Pixels| {
            let path = PathBuilder::stroke(width);
            let mut path = if self.is_dashed {
                path.dash_array(&theme::DASHES)
            } else {
                path
            };
            path.add_polygon(&corners, true);
            path
        };
        if self.forward > 0. {
            let glow = outline(theme::GLOW_WIDTH);
            graph::paint(window, glow, self.color.opacity(theme::GLOW * self.forward));
        }
        let strength = 0.45 + 0.55 * self.forward;
        let path = outline(theme::HAIRLINE);
        graph::paint(window, path, self.color.opacity(strength));

        // The line to the name.
        let mut path = PathBuilder::stroke(theme::HAIRLINE);
        let corner = plane.at(1., 0.);
        path.move_to(corner);
        path.line_to(point(
            plane.left + theme::LAYER_WIDTH + theme::LAYER_LEAD - theme::ENTRY * self.forward,
            corner.y,
        ));
        graph::paint(
            window,
            path,
            if self.is_selected {
                theme::ring()
            } else {
                line
            },
        );
    }
}

impl Render for Stage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.animate(window, cx);
        let place = self.bounds.clone();
        let count = self.rows.len();
        let layers = match count {
            // Nobody has counted them yet.
            0 if self.repository.read(cx).awaits_status().is_some() => "Layers".into(),
            1 => "1 layer".into(),
            count => format!("{count} layers"),
        };
        v_flex()
            .size_full()
            .child(
                header(cx)
                    .child(div().font_semibold().child(layers))
                    .child(render_counts(total(&*self.rows), cx)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .id("layers")
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        let bounds = this.bounds.get();
                        if bounds.size.width > Pixels::ZERO {
                            this.lean =
                                (event.position.x - bounds.left()) / bounds.size.width - 0.5;
                            cx.notify();
                        }
                    }))
                    .child(
                        canvas(move |at, _, _| place.set(at), |_, (), _, _| ())
                            .absolute()
                            .size_full(),
                    )
                    .child(graph::backdrop())
                    .when(count > 0, |stage| {
                        stage
                            .child(
                                div()
                                    .id("layers scroll")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll)
                                    .on_scroll(cx.listener(|this, _, _, cx| {
                                        // The hand is stronger than the glide.
                                        this.glide = None;
                                        cx.notify();
                                    }))
                                    .child(self.render_layers(cx)),
                            )
                            .vertical_scrollbar(&self.scroll)
                    }),
            )
    }
}
