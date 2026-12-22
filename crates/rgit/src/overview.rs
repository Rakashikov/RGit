//! The whole history at a glance: zoom with the wheel, drag to move, open what you find.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, Bounds, ClickEvent, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, Pixels, Point, Render, ScrollEvent, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, canvas,
    component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex},
    div, fill, point,
    prelude::FluentBuilder as _,
    size,
};
use rgit_core::ObjectId;

use crate::{
    actions::{Dismiss, OpenSelected, SelectNext, SelectPrevious},
    controls::{self, OnPick},
    files::files,
    panorama::{self, ListPlace, Look, Mode, View},
    repository::Repository,
    session, theme, time,
};

/// How long the list needs to become the picture, and back.
const OPEN: f32 = 1.05;
const CLOSE: f32 = 0.95;

pub struct Overview {
    repository: Entity<Repository>,
    /// What is on the screen, on its way to `target`.
    view: View,
    target: View,
    selected: Option<usize>,
    hovered: Option<usize>,
    signs: Rc<RefCell<Vec<panorama::Sign>>>,
    /// Whether the first view fits the window already.
    is_placed: bool,
    drag: Option<Drag>,
    mode: Mode,
    /// 0 is the list, 1 the picture. It moves towards `is_open`.
    opened: f32,
    is_open: bool,
    list: ListPlace,
    /// In the flight: the row at the eye, and how far it has turned.
    eye: (f32, f32),
    /// The last highlighted branch, and how much the others have stepped back.
    highlighted: (usize, f32),
    mouse: Option<Point<Pixels>>,
    gap: Rc<Cell<Option<Pixels>>>,
    drawn: Instant,
    /// Where the picture and the strip were painted last.
    picture: Rc<Cell<Bounds<Pixels>>>,
    strip: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    _subscription: Subscription,
}

struct Drag {
    from: Point<Pixels>,
    first: f32,
    turn: f32,
    has_moved: bool,
}

pub enum OverviewEvent {
    /// Back to the list, at this commit.
    Open(Option<ObjectId>),
    /// The rows are back in the list.
    Closed,
}

impl EventEmitter<OverviewEvent> for Overview {}

impl Overview {
    pub fn new(
        repository: Entity<Repository>,
        selected: Option<ObjectId>,
        list: ListPlace,
        cx: &mut Context<Self>,
    ) -> Self {
        let history = repository.read(cx).history();
        let selected = selected
            .and_then(|id| history.row_of(id))
            .or_else(|| (!history.is_empty()).then_some(0));
        // The newest commits stay in sight as long as the selected one is among them.
        let first = selected
            .filter(|ix| *ix > 40)
            .map_or(View::START.first, |ix| panorama::row(ix) - 20.);
        let view = View {
            first,
            ..View::START
        };
        Self {
            _subscription: cx.observe(&repository, |_, _, cx| cx.notify()),
            repository,
            view,
            target: view,
            selected,
            hovered: None,
            drag: None,
            mode: Mode::Panorama,
            opened: 0.,
            is_open: true,
            list,
            eye: (selected.map_or(0., panorama::row), 0.),
            highlighted: (0, 0.),
            mouse: None,
            gap: Rc::default(),
            signs: Rc::default(),
            is_placed: false,
            drawn: Instant::now(),
            picture: Rc::default(),
            strip: Rc::default(),
            focus: cx.focus_handle(),
        }
    }

    /// Starts as the picture and folds into the list at once: how a repository appears.
    pub fn folding(repository: Entity<Repository>, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(repository, None, ListPlace::default(), cx);
        this.opened = 1.;
        this.is_placed = true;
        this.is_open = false;
        this
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// Whether the panels below are covered completely.
    pub fn covers(&self) -> bool {
        self.is_open && self.opened >= 1.
    }

    /// How visible the panels below are.
    pub fn panels(&self) -> f32 {
        if self.is_open {
            (1. - self.opened * OPEN / 0.25).max(0.)
        } else {
            (((1. - self.opened) * CLOSE - 0.3) / 0.35).clamp(0., 1.)
        }
    }

    pub fn set_open(&mut self, is_open: bool, cx: &mut Context<Self>) {
        self.is_open = is_open;
        self.hovered = None;
        self.drag = None;
        self.drawn = Instant::now();
        cx.notify();
    }

    pub fn set_list(&mut self, list: ListPlace) {
        self.list = list;
    }

    fn count(&self, cx: &App) -> usize {
        self.repository.read(cx).history().len()
    }

    fn go(&mut self, view: View, cx: &mut Context<Self>) {
        self.target = view.clamped(self.count(cx), self.picture.get());
        if !session::settings(cx).motion {
            self.view = self.target;
        }
        cx.notify();
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let count = self.count(cx);
        if count == 0 {
            return;
        }
        let ix = ix.min(count - 1);
        self.selected = Some(ix);
        let bounds = self.picture.get();
        let rows = self.target.rows(bounds);
        let place = panorama::row(ix) - self.target.first;
        if place < 2. || place > rows - 2. {
            let first = panorama::row(ix) - rows / 2.;
            self.go(
                View {
                    first,
                    ..self.target
                },
                cx,
            );
        }
        cx.notify();
    }

    fn step(&mut self, older: bool, cx: &mut Context<Self>) {
        let ix = match (self.selected, older) {
            (Some(ix), true) => ix + 1,
            (Some(ix), false) => ix.saturating_sub(1),
            (None, _) => 0,
        };
        self.select(ix, cx);
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let history = self.repository.read(cx).history();
        let id = self
            .selected
            .and_then(|ix| history.commit(ix))
            .map(|commit| commit.id);
        cx.emit(OverviewEvent::Open(id));
    }

    fn zoom(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        if !self.is_open {
            return;
        }
        let bounds = self.picture.get();
        let delta = event.delta.pixel_delta(theme::row_height());
        if self.mode == Mode::Flight {
            return self.step(delta.y < Pixels::ZERO, cx);
        }
        if delta.x.abs() > delta.y.abs() {
            let first = self.target.first + delta.x / self.target.step;
            return self.go(
                View {
                    first,
                    ..self.target
                },
                cx,
            );
        }
        let factor = (delta.y / theme::row_height() * 0.09).exp();
        // The commit under the mouse stays under the mouse.
        let row = self.target.row_at(event.position.x, bounds);
        let step = (self.target.step * factor).clamp(theme::PANORAMA_MIN, theme::PANORAMA_MAX);
        let first = row + 0.5 - (bounds.right() - event.position.x) / step;
        self.go(View { first, step }, cx);
    }

    /// The commit nearest to the mouse. Under the line the names lean, so there only x counts.
    fn row_at(&self, at: Point<Pixels>, cx: &App) -> Option<usize> {
        if self.opened < 1. || !self.is_open {
            return None;
        }
        let repository = self.repository.read(cx);
        panorama::nearest(at, self.picture.get(), repository.history(), &self.look())
    }

    fn look(&self) -> Look {
        Look {
            view: self.view,
            mode: self.mode,
            selected: self.selected,
            hovered: self.hovered,
            highlighted: (self.highlighted.1 > 0.).then_some(self.highlighted),
            opened: self.opened,
            list: Some(self.list),
            eye: self.eye,
            mouse: self.mouse,
            has_names: true,
            signs: self.signs.clone(),
            gap: self.gap.clone(),
        }
    }

    fn mouse_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        self.mouse = Some(event.position);
        cx.notify();
        if event.pressed_button == Some(MouseButton::Left)
            && let Some(drag) = &mut self.drag
        {
            let way = event.position.x - drag.from.x;
            drag.has_moved |= way.abs() > theme::NODE_RADIUS;
            if drag.has_moved && self.mode == Mode::Flight {
                self.eye.1 = (drag.turn + way / theme::LANE_WIDTH * 0.05).clamp(-0.9, 0.9);
            } else if drag.has_moved {
                let view = View {
                    first: drag.first + way / self.view.step,
                    ..self.target
                };
                self.target = view.clamped(self.count(cx), self.picture.get());
                self.view = self.target;
                cx.notify();
            }
            return;
        }
        let hovered = self.row_at(event.position, cx);
        if self.hovered != hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }

    fn mouse_released(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let was_click = self.drag.take().is_some_and(|drag| !drag.has_moved);
        if was_click && let Some(ix) = self.row_at(event.position, cx) {
            // A second click on the same commit opens it.
            let is_open = self.selected == Some(ix) || event.click_count == 2;
            self.select(ix, cx);
            if is_open {
                self.open(cx);
            }
        }
    }

    fn go_in_strip(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let strip = self.strip.get();
        let part = ((strip.right() - x) / strip.size.width).clamp(0., 1.);
        let first = part * panorama::row(self.count(cx)) - self.view.rows(self.picture.get()) / 2.;
        self.go(
            View {
                first,
                ..self.target
            },
            cx,
        );
    }

    /// One step of every movement.
    fn animate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let passed = self.drawn.elapsed().min(Duration::from_millis(50));
        let passed = passed.as_secs_f32();
        self.drawn = Instant::now();
        let has_motion = session::settings(cx).motion;
        self.opened = match (has_motion, self.is_open) {
            (true, true) => (self.opened + passed / OPEN).min(1.),
            (true, false) => (self.opened - passed / CLOSE).max(0.),
            (false, true) => 1.,
            (false, false) => 0.,
        };
        // How much of the rest is done now, for something that slows down on its way.
        let part = |speed: f32| {
            if has_motion {
                1. - (-passed * speed).exp()
            } else {
                1.
            }
        };
        let bounds = self.picture.get();
        if bounds.size.width > Pixels::ZERO {
            if !self.is_placed {
                self.is_placed = true;
                // A wide window shows its commits further apart, not only more of them.
                self.target.step = (bounds.size.width / 110.).max(theme::PANORAMA_STEP * 0.7);
                self.view.step = self.target.step;
            }
            self.target = self.target.clamped(self.count(cx), bounds);
        }
        let rest = self.target.first - self.view.first;
        let zoom = self.target.step - self.view.step;
        let mut is_moving = rest.abs() * self.view.step >= theme::DOT_SIZE / 2.
            || zoom.abs() >= theme::DOT_SIZE / 100.;
        if is_moving {
            self.view.first += rest * part(9.);
            self.view.step += zoom * part(9.);
        } else {
            self.view = self.target;
        }
        let way = self.selected.map_or(0., panorama::row) - self.eye.0;
        if way.abs() > 0.005 {
            self.eye.0 += way * part(5.);
            is_moving |= self.mode == Mode::Flight;
        }
        let hovered = self.hovered.and_then(|ix| {
            let (page, row) = self.repository.read(cx).history().locate(ix)?;
            Some(page.graph.get(row)?.color.index())
        });
        if let Some(color) = hovered {
            self.highlighted.0 = color;
        }
        let wanted = if hovered.is_some() { 1. } else { 0. };
        let rest = wanted - self.highlighted.1;
        if rest.abs() > 0.01 {
            self.highlighted.1 += rest * part(10.);
            is_moving = true;
        } else {
            self.highlighted.1 = wanted;
        }
        if !self.is_open && self.opened <= 0. {
            cx.emit(OverviewEvent::Closed);
        } else if is_moving || (self.is_open && self.opened < 1.) || !self.is_open {
            window.request_animation_frame();
        }
    }

    fn render_card(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let history = self.repository.read(cx).history();
        let commit = history.commit(self.selected?)?;
        let mut about = format!("{}, {}", commit.author, time::ago(commit.time));
        match self.repository.read(cx).size_of(commit.id) {
            0 => {}
            count => {
                about.push_str(", ");
                about.push_str(&files(usize::from(count)));
            }
        }
        let mode = |label: &'static str, mode| -> (SharedString, bool, OnPick) {
            let pick = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.mode = mode;
                cx.notify();
            });
            (label.into(), self.mode == mode, Box::new(pick))
        };
        let modes = [
            mode("Panorama", Mode::Panorama),
            mode("Flight", Mode::Flight),
        ];
        let colors = cx.theme();
        Some(
            h_flex()
                .occlude()
                .max_w(theme::CARD_WIDTH)
                .w_full()
                .px_4()
                .py_3()
                .gap_4()
                .rounded(colors.radius)
                .border_1()
                .border_color(colors.input)
                .bg(colors.popover)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_lg()
                                .font_medium()
                                .child(commit.summary.to_string()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(colors.muted_foreground)
                                .child(about),
                        ),
                )
                .child(controls::segments(modes, cx))
                .child(
                    controls::main_action("open commit")
                        .label("Open")
                        .on_click(cx.listener(|this, _, _, cx| this.open(cx))),
                ),
        )
    }

    /// The whole history: the more lines run side by side, the higher the bar.
    fn render_strip(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let repository = self.repository.clone();
        let (view, selected) = (self.view, self.selected);
        let (picture, strip) = (self.picture.get(), self.strip.clone());
        let highlighted = self.look().highlighted;
        let shown = ((self.opened - 0.72) / 0.28).clamp(0., 1.);
        div()
            .id("strip")
            .flex_none()
            .h(theme::STRIP_HEIGHT)
            .mx_4()
            .mb_3()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.go_in_strip(event.position.x, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) && this.drag.is_none() {
                    this.go_in_strip(event.position.x, cx);
                }
            }))
            .child(
                canvas(
                    move |bounds, _, _| strip.set(bounds),
                    move |bounds, (), window, cx| {
                        if shown <= 0. {
                            return;
                        }
                        let history = repository.read(cx).history();
                        let count = panorama::row(history.len());
                        if count < 1. {
                            return;
                        }
                        let bar = (bounds.size.width / count).max(theme::MAP_LINE);
                        let mut x = Pixels::ZERO;
                        while x < bounds.size.width {
                            let part = x / bounds.size.width;
                            #[expect(
                                clippy::cast_possible_truncation,
                                clippy::cast_sign_loss,
                                reason = "a part of the number of rows"
                            )]
                            let ix = (part * count + 0.01) as usize;
                            if let Some((page, row)) = history.locate(ix)
                                && let (Some(node), Some(commit)) =
                                    (page.graph.get(row), page.commits.get(row))
                            {
                                let files = f32::from(repository.read(cx).size_of(commit.id));
                                let height = bounds.size.height * (0.16 + (files * 0.08).min(0.64));
                                let origin =
                                    point(bounds.right() - x - bar, bounds.bottom() - height);
                                let mark = Bounds::new(origin, size(bar * 0.72, height));
                                let color = theme::branch(node.color.index());
                                let light = match highlighted {
                                    Some((branch, part)) if branch != node.color.index() => {
                                        panorama::mix(0.85, 0.3, part)
                                    }
                                    _ => 0.85,
                                };
                                window.paint_quad(fill(mark, color.opacity(light * shown)));
                            }
                            x += bar;
                        }
                        let x_of = |row: f32| {
                            bounds.right() - bounds.size.width * (row / count).clamp(0., 1.)
                        };
                        let frame = Bounds::from_corners(
                            point(x_of(view.first + view.rows(picture)), bounds.top()),
                            point(x_of(view.first), bounds.bottom()),
                        );
                        window.paint_quad(
                            fill(frame, theme::ring().opacity(0.13 * shown))
                                .border_widths(theme::HAIRLINE)
                                .border_color(theme::ring().opacity(shown)),
                        );
                        if let Some(selected) = selected {
                            let x = x_of(panorama::row(selected));
                            let mark = Bounds::new(
                                point(x, bounds.top()),
                                size(theme::MAP_LINE, bounds.size.height),
                            );
                            window.paint_quad(fill(mark, theme::ring()));
                        }
                    },
                )
                .size_full(),
            )
    }
}

impl Focusable for Overview {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Overview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.animate(window, cx);
        let look = self.look();
        let is_open = self.is_open;
        let hint = match self.mode {
            Mode::Panorama => "Scroll to zoom, drag to move",
            Mode::Flight => "Scroll to travel, drag to turn",
        };
        let has_hint = is_open && window.viewport_size().width > theme::HINT_FROM;
        let (repository, picture) = (self.repository.clone(), self.picture.clone());
        let is_empty = self.count(cx) == 0;
        v_flex()
            .size_full()
            .key_context("Overview List")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &OpenSelected, _, cx| this.open(cx)))
            .on_action(cx.listener(|_, _: &Dismiss, _, cx| cx.emit(OverviewEvent::Open(None))))
            .child(
                div()
                    .id("panorama")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .cursor(if self.hovered.is_some() {
                        CursorStyle::PointingHand
                    } else {
                        CursorStyle::OpenHand
                    })
                    .on_hover(cx.listener(|this, is_over: &bool, _, cx| {
                        if !is_over {
                            this.hovered = None;
                            this.mouse = None;
                            cx.notify();
                        }
                    }))
                    .on_scroll(cx.listener(|this, event, _, cx| this.zoom(event, cx)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.focus.focus(window, cx);
                            this.drag = Some(Drag {
                                from: event.position,
                                first: this.view.first,
                                turn: this.eye.1,
                                has_moved: false,
                            });
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, event, _, cx| this.mouse_moved(event, cx)))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, event, _, cx| this.mouse_released(event, cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.drag = None),
                    )
                    .child(
                        canvas(
                            move |bounds, _, _| picture.set(bounds),
                            move |bounds, (), window, cx| {
                                panorama::paint(window, bounds, &repository, &look, cx);
                            },
                        )
                        .size_full(),
                    )
                    .child(
                        h_flex()
                            .absolute()
                            .top_3()
                            .left_0()
                            .w_full()
                            .px_4()
                            .justify_center()
                            .when(is_open, |place| place.children(self.render_card(cx))),
                    )
                    .when(has_hint, |picture| {
                        picture.child(
                            div()
                                .absolute()
                                .top_4()
                                .left_4()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(hint),
                        )
                    })
                    .when(is_empty, |picture| {
                        picture.child(
                            v_flex()
                                .absolute()
                                .size_full()
                                .items_center()
                                .justify_center()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("No commits yet"),
                        )
                    }),
            )
            .child(self.render_strip(cx))
    }
}
