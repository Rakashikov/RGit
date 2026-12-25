//! A branch of a stack as a thin plate, seen from above at an angle.

use gpui_kit::{App, Hsla, PathBuilder, Pixels, Point, Window, component::ActiveTheme as _, point};

use crate::{graph, theme};

/// Commits drawn on one plate. A bigger branch looks the same.
const MARKS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Stands,
    /// On an old version of what is below it, or above one that is.
    Off,
    Conflict,
    Merged,
    /// The branch everything goes into.
    Ground,
}

pub struct Plate {
    pub top: Pixels,
    /// How far it sticks out.
    pub shift: Pixels,
    pub commits: usize,
    pub look: Look,
    /// Only on this computer.
    pub is_hollow: bool,
    /// Lines down to the plate it stands on.
    pub has_posts: bool,
    /// 1, or less where there is little room.
    pub scale: f32,
    /// From 1 to 0, when it has just found its place.
    pub shine: f32,
}

impl Plate {
    pub fn ground(top: Pixels, scale: f32) -> Self {
        Self {
            top,
            shift: Pixels::ZERO,
            commits: 0,
            look: Look::Ground,
            is_hollow: false,
            has_posts: false,
            scale,
            shine: 0.,
        }
    }

    pub fn paint(&self, origin: Point<Pixels>, window: &mut Window, cx: &App) {
        let colors = cx.theme();
        let color = match self.look {
            Look::Stands => colors.primary,
            Look::Off => colors.warning,
            Look::Conflict => colors.danger,
            Look::Merged => colors.success,
            Look::Ground => colors.muted_foreground,
        };
        let (width, height) = (
            theme::PLATE_WIDTH * self.scale,
            theme::PLATE_HEIGHT * self.scale,
        );
        let left = origin.x + (theme::PLATE_LEFT + self.shift) * self.scale;
        let top = origin.y + self.top + theme::PLATE_TOP + (theme::PLATE_HEIGHT - height) / 2.;
        // `along` and `down` are parts of the plate.
        let at = |along: f32, down: f32| point(left + width * along, top + height * down);
        let corners = [at(0.5, 0.), at(1., 0.5), at(0.5, 1.), at(0., 0.5)];

        if self.has_posts {
            for corner in [corners[1], corners[2], corners[3]] {
                let mut path = PathBuilder::stroke(theme::HAIRLINE);
                path.move_to(corner);
                path.line_to(point(corner.x, corner.y + theme::FLOOR_HEIGHT));
                graph::paint(window, path, color.opacity(0.4));
            }
        }
        let mut fill = |color: Hsla| {
            let mut face = PathBuilder::fill();
            face.add_polygon(&corners, true);
            graph::paint(window, face, color);
        };
        // What is below it shines through a little.
        fill(colors.background.opacity(0.72));
        fill(color.opacity(if self.is_hollow { 0.04 } else { 0.12 } + 0.3 * self.shine));

        let outline = |width: Pixels| {
            let path = PathBuilder::stroke(width);
            let mut path = if self.look == Look::Off {
                path.dash_array(&theme::DASHES)
            } else {
                path
            };
            path.add_polygon(&corners, true);
            path
        };
        if self.shine > 0. {
            let glow = color.opacity(0.4 * self.shine);
            graph::paint(window, outline(theme::GLOW_WIDTH), glow);
        }
        graph::paint(window, outline(theme::PLATE_LINE), color);

        let mark = if self.is_hollow {
            color
        } else {
            colors.foreground
        };
        for ix in 0..self.commits.min(MARKS) {
            #[expect(clippy::cast_precision_loss, reason = "at most MARKS")]
            let ix = ix as f32;
            let (along, down) = (0.33 + ix * 0.085, 0.45 + ix * 0.085);
            let mut path = PathBuilder::stroke(theme::LINE_WIDTH);
            path.move_to(at(along, down));
            path.line_to(at(along + 0.13, down - 0.13));
            graph::paint(window, path, mark);
        }
    }
}
