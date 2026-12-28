//! What stands where something is still being read. It must not look like "there is nothing".

use std::time::{Duration, Instant};

use gpui_kit::{
    App, Bounds, IntoElement, Pixels, Styled as _, Window, canvas, component::ActiveTheme as _,
    fill, point, size,
};

use crate::{motion, theme};

/// Most repositories are there before that. A flash would be worse than nothing.
const PATIENCE: Duration = Duration::from_millis(120);
const FADE: Duration = Duration::from_millis(260);
/// How long the light needs from the first row to the last.
const ROUND: Duration = Duration::from_millis(1500);
/// How much of the room the words of a row take, one row after the other.
const WORDS: [f32; 8] = [0.62, 0.41, 0.74, 0.5, 0.68, 0.35, 0.56, 0.46];

/// What comes in the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Commits,
    Names,
}

/// Rows without words, over all of the room. Call it in `render`: it moves as long as it is
/// drawn.
pub fn rows(shape: Shape, since: Instant, window: &Window, cx: &App) -> impl IntoElement + use<> {
    let moves = motion::is_smooth(cx);
    let passed = since.elapsed();
    if moves || passed < PATIENCE + FADE {
        window.request_animation_frame();
    }
    let light = motion::part(passed.saturating_sub(PATIENCE), FADE);
    let around = motion::clock().as_secs_f32() / ROUND.as_secs_f32();
    let around = moves.then(|| around.fract());
    let (bar, line) = (cx.theme().muted_foreground, theme::branch(0));
    let row = match shape {
        Shape::Commits => theme::row_height(),
        Shape::Names => theme::file_row_height(),
    };
    canvas(
        |_, _, _| (),
        move |all, (), window, _| {
            if light == 0. {
                return;
            }
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a window has some hundred rows at most"
            )]
            let count = (all.size.height / row).floor().max(0.) as usize;
            for (ix, words) in (0..count).zip(WORDS.iter().cycle()) {
                #[expect(clippy::cast_precision_loss, reason = "a small number")]
                let (ix, count) = (ix as f32, count as f32);
                // A light that runs down the history, and a list that fades out below.
                let lit = around.map_or(0., |around| {
                    let distance = (ix / count - around * 1.4 + 0.2).abs();
                    (1. - distance / 0.2).max(0.)
                });
                let light = light * (1. - ix / count) * (0.1 + 0.2 * lit);
                let top = all.top() + row * ix;
                let middle = top + row / 2.;
                let mut left = all.left() + theme::LANE_WIDTH;
                if shape == Shape::Commits {
                    let half = theme::HAIRLINE / 2.;
                    let way = Bounds::from_corners(
                        point(left - half, if ix == 0. { middle } else { top }),
                        point(left + half, top + row),
                    );
                    window.paint_quad(fill(way, line.opacity(light)));
                    let radius = theme::NODE_RADIUS;
                    let dot = Bounds::from_corners(
                        point(left - radius, middle - radius),
                        point(left + radius, middle + radius),
                    );
                    window.paint_quad(fill(dot, line.opacity(light * 2.)).corner_radii(radius));
                    left += theme::LANE_WIDTH;
                }
                let room = (all.right() - left - theme::LANE_WIDTH).max(Pixels::ZERO);
                let height = theme::LOADING_BAR;
                let bar_at = Bounds::new(
                    point(left, middle - height / 2.),
                    size(room.min(theme::LOADING_WIDTH) * *words, height),
                );
                window.paint_quad(fill(bar_at, bar.opacity(light)).corner_radii(height / 2.));
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}
