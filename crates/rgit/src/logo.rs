//! The sign of RGit: an R made of two branches. One runs straight, the other leaves it, comes
//! back and goes on to a commit that is not on the remote yet.
//!
//! `assets/rgit.svg` and `assets/rgit.ico` show the same letter to the system.

use gpui_kit::{
    Bounds, Hsla, IntoElement, PathBuilder, Pixels, Point, Styled, Window, canvas, point,
};

use crate::{graph, theme};

/// The square around the letter in the drawing of the icon: its corner and its side.
const CORNER: (f32, f32) = (46., 47.);
const SIDE: f32 = 164.;
const LINE: f32 = 18.;
const NODE: f32 = 20.;

const STEM: f32 = 84.;
const TOP: f32 = 62.;
const MIDDLE: f32 = 134.;
const BOTTOM: f32 = 196.;

/// `inside` is what is behind it, for the hollow commit.
/// `part` from 0 to 1 is how much of it has been drawn, from the oldest commit to the newest.
pub fn logo(part: f32, inside: Hsla) -> impl IntoElement + Styled {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| paint(window, bounds, part, inside),
    )
    .flex_none()
}

type Spot = (f32, f32);

/// From the drawing to the window.
fn place(bounds: Bounds<Pixels>, (x, y): Spot) -> Point<Pixels> {
    let unit = bounds.size.width / SIDE;
    point(
        bounds.left() + unit * (x - CORNER.0),
        bounds.top() + unit * (y - CORNER.1),
    )
}

fn stage(part: f32, from: f32, to: f32) -> f32 {
    ((part - from) / (to - from)).clamp(0., 1.)
}

/// Every line with its colour, and how much of it is there.
fn lines(part: f32) -> [(Vec<Spot>, Hsla, f32); 3] {
    let (main, side) = (theme::branch(0), theme::branch(2));
    [
        (bowl(), side, stage(part, 0.3, 0.75)),
        (leg(), side, stage(part, 0.6, 0.9)),
        (
            vec![(STEM, BOTTOM), (STEM, TOP)],
            main,
            stage(part, 0., 0.4),
        ),
    ]
}

pub fn paint(window: &mut Window, bounds: Bounds<Pixels>, part: f32, inside: Hsla) {
    let unit = bounds.size.width / SIDE;
    let (main, side) = (theme::branch(0), theme::branch(2));
    for (points, color, drawn) in lines(part) {
        let points = beginning(&points, drawn);
        if let Some((first, rest)) = points.split_first() {
            let mut path = PathBuilder::stroke(unit * LINE);
            path.move_to(place(bounds, *first));
            for next in rest {
                path.line_to(place(bounds, *next));
            }
            graph::paint(window, path, color);
        }
    }
    let nodes = [
        ((STEM, BOTTOM), main, stage(part, 0., 0.12)),
        ((STEM, MIDDLE), main, stage(part, 0.18, 0.3)),
        ((STEM, TOP), main, stage(part, 0.36, 0.48)),
        ((172., BOTTOM), side, stage(part, 0.86, 1.)),
    ];
    for (at, color, grown) in nodes {
        graph::circle(window, place(bounds, at), unit * NODE * grown, color);
    }
    let hole = unit * 9. * stage(part, 0.9, 1.);
    graph::circle(window, place(bounds, (172., BOTTOM)), hole, inside);
}

/// Where the letter begins: its oldest commit.
pub fn root(bounds: Bounds<Pixels>) -> Point<Pixels> {
    place(bounds, (STEM, BOTTOM))
}

/// Where it is being drawn just now.
pub fn tips(bounds: Bounds<Pixels>, part: f32) -> Vec<Point<Pixels>> {
    lines(part)
        .into_iter()
        .filter(|(_, _, drawn)| *drawn > 0. && *drawn < 1.)
        .filter_map(|(points, _, drawn)| beginning(&points, drawn).last().copied())
        .map(|spot| place(bounds, spot))
        .collect()
}

fn bowl() -> Vec<Spot> {
    let turn = (0..=32u8).map(|step| {
        let (sin, cos) = (f32::from(step) / 32. * std::f32::consts::PI).sin_cos();
        (136. + 36. * sin, 98. - 36. * cos)
    });
    let mut points = vec![(STEM, TOP)];
    points.extend(turn);
    points.push((STEM, MIDDLE));
    points
}

fn leg() -> Vec<Spot> {
    (0..=24u8)
        .map(|step| {
            let part = f32::from(step) / 24.;
            let rest = 1. - part;
            let mix = |a: f32, b: f32, c: f32, d: f32| {
                rest.powi(3) * a
                    + 3. * rest * rest * part * b
                    + 3. * rest * part * part * c
                    + part.powi(3) * d
            };
            (
                mix(118., 156., 172., 172.),
                mix(MIDDLE, MIDDLE, 152., BOTTOM),
            )
        })
        .collect()
}

/// The first `part` of a line through `points`.
fn beginning(points: &[Spot], part: f32) -> Vec<Spot> {
    let far = |a: Spot, b: Spot| (b.0 - a.0).hypot(b.1 - a.1);
    let whole: f32 = points.windows(2).map(|pair| far(pair[0], pair[1])).sum();
    let mut left = whole * part;
    let mut drawn = Vec::new();
    if left <= 0. {
        return drawn;
    }
    drawn.extend(points.first());
    for pair in points.windows(2) {
        let (last, next) = (pair[0], pair[1]);
        let step = far(last, next);
        let reached = (left / step).min(1.);
        drawn.push((
            last.0 + (next.0 - last.0) * reached,
            last.1 + (next.1 - last.1) * reached,
        ));
        left -= step;
        if left <= 0. {
            break;
        }
    }
    drawn
}
