//! A picture before and after a change, with a curtain between the two.

use std::{sync::Arc, time::Duration};

use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{Styled as _, prelude::FluentBuilder as _, *};
use rgit_core::{FileBody, FileContent, TwoSides};
use serde::{Deserialize, Serialize};

use super::{Content, DiffView, picture_format};
use crate::{
    controls::{self, OnPick},
    explorer, motion, session, theme,
};

/// How long the curtain takes to its place when a picture comes in.
const SWEEP: Duration = Duration::from_millis(620);
/// Where it comes to rest.
const MIDDLE: f32 = 0.5;

/// How two versions of a picture are compared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PictureView {
    /// One above the other, with a line between them that can be moved.
    #[default]
    Curtain,
    SideBySide,
}

pub(super) struct Pictures {
    old: Side,
    new: Side,
}

enum Side {
    /// The picture was made by the change, or is gone with it.
    Nothing,
    Picture(Picture),
    /// Why it cannot be seen.
    Note(SharedString, u64),
}

struct Picture {
    /// The same for the same bytes.
    id: u64,
    size: u64,
    drawn: Arc<RenderImage>,
}

impl Picture {
    fn pixels(&self) -> (i32, i32) {
        let size = self.drawn.size(0);
        (size.width.0, size.height.0)
    }
}

impl PartialEq for Side {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Nothing, Self::Nothing) => true,
            (Self::Picture(one), Self::Picture(other)) => one.id == other.id,
            (Self::Note(one, _), Self::Note(other, _)) => one == other,
            _ => false,
        }
    }
}

impl Side {
    /// Takes a moment: the picture is unpacked here, not when it is drawn.
    fn new(content: FileContent, path: &str, renderer: &SvgRenderer) -> Self {
        let size = content.size;
        let note = |text: &str| Self::Note(text.to_owned().into(), size);
        let bytes = match content.body {
            FileBody::Missing => return Self::Nothing,
            FileBody::Binary(bytes) => bytes,
            FileBody::NotHere => return note("Git LFS has not downloaded this version"),
            FileBody::TooBig => return note("This version is too big to be shown"),
            FileBody::Text(_) | FileBody::Link(_) | FileBody::Module(_) => {
                return note("This version is no picture");
            }
        };
        let image = picture_format(path).map(|format| Image::from_bytes(format, bytes));
        let drawn = image.and_then(|image| {
            let drawn = image.to_image_data(renderer.clone()).ok()?;
            (drawn.frame_count() > 0).then(|| Picture {
                id: image.id(),
                size,
                drawn,
            })
        });
        drawn.map_or_else(|| note("This version cannot be shown"), Self::Picture)
    }

    fn picture(&self) -> Option<&Picture> {
        match self {
            Self::Picture(picture) => Some(picture),
            _ => None,
        }
    }

    fn about(&self) -> String {
        match self {
            Self::Nothing => String::new(),
            Self::Picture(picture) => {
                let (width, height) = picture.pixels();
                format!("{width} × {height}, {}", explorer::bytes(picture.size))
            }
            Self::Note(_, size) => explorer::bytes(*size),
        }
    }
}

impl Pictures {
    /// `None` when one of them has lines to compare: then it only is called like a picture.
    pub(super) fn new(
        sides: TwoSides,
        path: &str,
        from: Option<&str>,
        renderer: &SvgRenderer,
    ) -> Option<Self> {
        let is_text = |side: &FileContent| matches!(side.body, FileBody::Text(_));
        if is_text(&sides.old) || is_text(&sides.new) {
            return None;
        }
        Some(Self {
            old: Side::new(sides.old, from.unwrap_or(path), renderer),
            new: Side::new(sides.new, path, renderer),
        })
    }

    pub(super) fn is_same(&self, other: &Self) -> bool {
        self.old == other.old && self.new == other.new
    }

    /// What was unpacked for the screen, to let go of it.
    pub(super) fn drawn(&self) -> impl Iterator<Item = Arc<RenderImage>> + '_ {
        let sides = [&self.old, &self.new].into_iter();
        sides.filter_map(|side| Some(side.picture()?.drawn.clone()))
    }

    fn both(&self) -> Option<(&Picture, &Picture)> {
        self.old.picture().zip(self.new.picture())
    }
}

/// The curtain between the two.
pub(super) struct Curtain {
    /// How much of the width shows the old picture.
    at: f32,
    is_held: bool,
    /// Set while it glides to its place by itself.
    came: Option<std::time::Instant>,
    /// Where the pictures are on the screen.
    frame: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
}

impl Default for Curtain {
    fn default() -> Self {
        Self {
            at: MIDDLE,
            is_held: false,
            came: None,
            frame: std::rc::Rc::default(),
        }
    }
}

impl Curtain {
    /// For another picture.
    pub(super) fn begin(&mut self, moves: bool) {
        self.at = MIDDLE;
        self.is_held = false;
        self.came = moves.then(std::time::Instant::now);
    }

    fn place(&self) -> f32 {
        self.came.map_or(self.at, |came| {
            let part = motion::settle(motion::part(came.elapsed(), SWEEP));
            1. + (self.at - 1.) * part
        })
    }

    pub(super) fn go_on(&mut self, window: &Window) {
        if self.came.is_some_and(|came| came.elapsed() < SWEEP) {
            window.request_animation_frame();
        } else {
            self.came = None;
        }
    }
}

/// Both pictures inside `room`, and the smallest frame around them. Two of the same shape cover
/// each other exactly, also when one has more pixels. Others keep their sizes to each other.
fn fit(
    old: Size<f32>,
    new: Size<f32>,
    room: Bounds<Pixels>,
) -> (Bounds<Pixels>, Bounds<Pixels>, Bounds<Pixels>) {
    let shape = |size: Size<f32>| size.width / size.height.max(1.);
    let is_alike = (shape(old) / shape(new).max(f32::EPSILON) - 1.).abs() < 0.01;
    let whole = size(old.width.max(new.width), old.height.max(new.height));
    let space = size(f32::from(room.size.width), f32::from(room.size.height));
    let shrink = (space.width / whole.width.max(1.)).min(space.height / whole.height.max(1.));
    // Icons would be too small to see anything. Whole steps keep their pixels even.
    let longer = whole.width.max(whole.height).max(1.);
    let grow = (theme::SMALL_PICTURE / longer).floor().max(1.);
    let scale = shrink.min(grow).max(0.);
    let placed = |one: Size<f32>| {
        let size = size(px_of(one.width * scale), px_of(one.height * scale));
        let left = (room.size.width - size.width) / 2.;
        let top = (room.size.height - size.height) / 2.;
        Bounds::new(room.origin + point(left, top), size)
    };
    let frame = placed(whole);
    if is_alike {
        (frame, frame, frame)
    } else {
        (frame, placed(old), placed(new))
    }
}

fn px_of(length: f32) -> Pixels {
    Pixels::from(length)
}

#[expect(clippy::cast_precision_loss, reason = "a number of pixels")]
fn size_of(picture: &Picture) -> Size<f32> {
    let (width, height) = picture.pixels();
    size(width as f32, height as f32)
}

/// What is behind a picture, to be seen where it is transparent.
fn paint_back(at: Bounds<Pixels>, window: &mut Window) {
    window.paint_quad(fill(at, theme::picture_back()));
    let squares = checkerboard(theme::picture_square(), theme::PICTURE_SQUARE);
    window.paint_quad(fill(at, squares));
}

fn paint(drawn: &Arc<RenderImage>, at: Bounds<Pixels>, part: Bounds<Pixels>, window: &mut Window) {
    let corners = Corners::default();
    if let Err(error) = window.paint_image(part, at, corners, drawn.clone(), 0, false) {
        tracing::warn!(%error, "a picture could not be drawn");
    }
}

/// One of the two, or the only one, as big as it is beside the other.
fn one_side(picture: &Picture, other: Option<&Picture>, is_old: bool) -> impl IntoElement + use<> {
    let drawn = picture.drawn.clone();
    let own = size_of(picture);
    let other = other.map_or(own, size_of);
    canvas(
        |_, _, _| (),
        move |room, (), window, _| {
            let (_, first, second) = if is_old {
                fit(own, other, room)
            } else {
                fit(other, own, room)
            };
            let at = if is_old { first } else { second };
            paint_back(at, window);
            paint(&drawn, at, at, window);
        },
    )
    .size_full()
}

impl DiffView {
    /// Whether both versions of a picture are on the screen.
    pub fn compares_pictures(&self) -> bool {
        matches!(&self.content, Content::Pictures(pictures) if pictures.both().is_some())
    }

    /// How much of the width shows the old picture.
    pub fn curtain(&self) -> f32 {
        self.curtain.at
    }

    fn move_curtain(&mut self, to: Pixels, cx: &mut Context<Self>) {
        let frame = self.curtain.frame.get();
        if frame.size.width > Pixels::ZERO {
            self.curtain.at = ((to - frame.left()) / frame.size.width).clamp(0., 1.);
            self.curtain.came = None;
            cx.notify();
        }
    }

    pub(super) fn render_pictures(&self, pictures: &Pictures, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let note = |text: SharedString| {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(colors.muted_foreground)
                .child(text)
                .into_any_element()
        };
        let view = session::settings(cx).picture_view;
        let side = |side: &Side, other: &Side, is_old| match side {
            Side::Picture(picture) => one_side(picture, other.picture(), is_old).into_any_element(),
            Side::Note(text, _) => note(text.clone()),
            Side::Nothing => div().into_any_element(),
        };
        let (old, new) = (&pictures.old, &pictures.new);
        let is_whole = match (old, new) {
            (Side::Nothing, Side::Nothing) => return note("There is no picture here".into()),
            (Side::Nothing, _) | (_, Side::Nothing) => true,
            _ => old == new,
        };
        let stage = match pictures.both().filter(|_| !is_whole) {
            Some((old, new)) if view == PictureView::Curtain => self.render_curtain(old, new, cx),
            _ if is_whole => {
                let is_old = *new == Side::Nothing;
                let (one, other) = if is_old { (old, new) } else { (new, old) };
                side(one, other, is_old)
            }
            _ => h_flex()
                .size_full()
                .gap_4()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(side(old, new, true)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(side(new, old, false)),
                )
                .into_any_element(),
        };
        let word = |word: &'static str, side: &Side| {
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(div().flex_none().font_medium().child(word))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(colors.muted_foreground)
                        .child(side.about()),
                )
        };
        let choice = |label: &'static str, one| -> (SharedString, bool, OnPick) {
            let pick = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                session::update(cx, |session| session.settings.picture_view = one);
            };
            (label.into(), view == one, Box::new(pick))
        };
        let foot = h_flex()
            .flex_none()
            .h(theme::HEADER_HEIGHT)
            .px_3()
            .gap_3()
            .text_size(theme::SMALL_TEXT)
            .border_t_1()
            .border_color(colors.border)
            .map(|foot| match (old, new) {
                (Side::Nothing, _) => foot.child(word("New picture", new)),
                (_, Side::Nothing) => foot.child(word("Deleted picture", old)),
                _ if is_whole => foot.child(word("The picture is the same", new)),
                _ => foot
                    .child(word("Before", old))
                    .when(pictures.both().is_some(), |foot| {
                        foot.child(controls::segments(
                            [
                                choice("Curtain", PictureView::Curtain),
                                choice("Side by side", PictureView::SideBySide),
                            ],
                            cx,
                        ))
                    })
                    .child(word("After", new).justify_end()),
            });
        v_flex()
            .size_full()
            .child(div().flex_1().min_h_0().p_4().child(stage))
            .child(foot)
            .into_any_element()
    }

    fn render_curtain(&self, old: &Picture, new: &Picture, cx: &Context<Self>) -> AnyElement {
        let sizes = (size_of(old), size_of(new));
        let drawn = (old.drawn.clone(), new.drawn.clone());
        let (place, is_held) = (self.curtain.place(), self.curtain.is_held);
        let frame = self.curtain.frame.clone();
        let color = cx.theme().primary;
        let view = cx.entity();
        let picture = canvas(
            move |room, _, _| {
                let places = fit(sizes.0, sizes.1, room);
                frame.set(places.0);
                places
            },
            move |_, (frame, first, second), window, _| {
                paint_back(frame, window);
                let line = frame.left() + frame.size.width * place;
                let left = Bounds::from_corners(frame.origin, point(line, frame.bottom()));
                let right = Bounds::from_corners(point(line, frame.top()), frame.bottom_right());
                paint(&drawn.0, first, left, window);
                paint(&drawn.1, second, right, window);
                let width = theme::CURTAIN_WIDTH;
                let bar = Bounds::new(
                    point(line - width / 2., frame.top()),
                    size(width, frame.size.height),
                );
                window.paint_quad(fill(bar, color));
                let grip = theme::CURTAIN_GRIP;
                let grip = Bounds::centered_at(point(line, frame.center().y), grip);
                window.paint_quad(fill(grip, color).corner_radii(grip.size.width / 2.));
                if !is_held {
                    return;
                }
                // The mouse may leave the picture on the way.
                let moved = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        moved.update(cx, |this, cx| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                this.move_curtain(event.position.x, cx);
                            } else {
                                this.curtain.is_held = false;
                                cx.notify();
                            }
                        });
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        view.update(cx, |this, cx| {
                            this.curtain.is_held = false;
                            cx.notify();
                        });
                    }
                });
            },
        );
        div()
            .id("curtain")
            .test_support()
            .size_full()
            .cursor_col_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.curtain.is_held = true;
                    this.move_curtain(event.position.x, cx);
                }),
            )
            .child(picture.size_full())
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, Pixels, point, size};

    use super::fit;

    fn room(width: f32, height: f32) -> Bounds<Pixels> {
        let zero = Pixels::ZERO;
        let size = size(Pixels::from(width), Pixels::from(height));
        Bounds::new(point(zero, zero), size)
    }

    fn wide(bounds: Bounds<Pixels>) -> (f32, f32) {
        (bounds.size.width.into(), bounds.size.height.into())
    }

    #[test]
    fn the_same_shape_covers_the_same_place() {
        let (frame, old, new) = fit(size(200., 100.), size(400., 200.), room(800., 800.));
        assert_eq!(wide(frame), (400., 200.));
        assert_eq!((old, new), (frame, frame));
    }

    #[test]
    fn other_shapes_keep_their_sizes() {
        let (frame, old, new) = fit(size(400., 100.), size(200., 200.), room(200., 200.));
        assert_eq!(wide(frame), (200., 100.));
        assert_eq!((wide(old), wide(new)), ((200., 50.), (100., 100.)));
        assert_eq!(old.center(), new.center());
    }

    #[test]
    fn icons_grow_and_nothing_breaks_without_room() {
        let icon = size(16., 16.);
        let (frame, ..) = fit(icon, icon, room(900., 900.));
        assert!(wide(frame).0 >= 100. && wide(frame).0 % 16. == 0.);
        let (frame, ..) = fit(icon, size(0., 0.), room(0., 0.));
        assert_eq!(wide(frame), (0., 0.));
    }
}
