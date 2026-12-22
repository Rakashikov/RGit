//! Text at an angle. The framework draws text only upright, so here letters become shapes.

use std::sync::LazyLock;

use gpui_kit::{Hsla, PathBuilder, Pixels, Point, Window, point};
use skrifa::{
    FontRef, GlyphId, MetadataProvider as _,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
};

use crate::{graph, theme};

static REGULAR: LazyLock<Option<FontRef<'static>>> = LazyLock::new(|| face(theme::REGULAR_FACE));
static STRONG: LazyLock<Option<FontRef<'static>>> = LazyLock::new(|| face(theme::STRONG_FACE));

fn face(font: &'static [u8]) -> Option<FontRef<'static>> {
    FontRef::new(font)
        .inspect_err(|error| tracing::warn!(%error, "could not read the bundled font"))
        .ok()
}

/// One line of text that ends at `end` and rises towards it.
#[derive(Clone, Copy)]
pub struct Slope {
    pub end: Point<Pixels>,
    /// In radians. Above zero the text runs up to the right.
    pub angle: f32,
    pub size: Pixels,
    pub is_strong: bool,
}

impl Slope {
    fn face(self) -> Option<&'static FontRef<'static>> {
        if self.is_strong { &STRONG } else { &REGULAR }.as_ref()
    }

    fn em(self) -> Size {
        Size::new(f32::from(self.size))
    }

    /// The letters of `text`, each with the way to the next one.
    fn glyphs(self, face: &FontRef<'static>, text: &str) -> Vec<(GlyphId, Pixels)> {
        let letters = face.charmap();
        let metrics = face.glyph_metrics(self.em(), LocationRef::default());
        text.chars()
            .map(|letter| {
                let glyph = letters.map(letter).unwrap_or_default();
                let advance = metrics.advance_width(glyph).unwrap_or_default();
                (glyph, Pixels::from(advance))
            })
            .collect()
    }

    pub fn width(self, text: &str) -> Pixels {
        self.face().map_or(Pixels::ZERO, |face| {
            let glyphs = self.glyphs(face, text);
            glyphs
                .iter()
                .fold(Pixels::ZERO, |width, (_, advance)| width + *advance)
        })
    }

    /// `text`, or as much of its beginning as fits.
    pub fn fit(self, text: &str, room: Pixels) -> String {
        if self.width(text) <= room {
            return text.to_owned();
        }
        let mut short: String = text.chars().take(120).collect();
        while !short.is_empty() && self.width(&short) + self.width("…") > room {
            short.pop();
        }
        short.truncate(short.trim_end().len());
        short.push('…');
        short
    }

    /// A place `along` the text, counted from its end, and `above` its base line.
    pub fn at(self, along: Pixels, above: Pixels) -> Point<Pixels> {
        let (sin, cos) = self.angle.sin_cos();
        point(
            self.end.x + along * cos - above * sin,
            self.end.y - along * sin - above * cos,
        )
    }

    /// Whether `at` is on a text of this width, or on its plate.
    pub fn contains(self, at: Point<Pixels>, width: Pixels) -> bool {
        let (sin, cos) = self.angle.sin_cos();
        let (x, y) = (at.x - self.end.x, at.y - self.end.y);
        let (along, above) = (x * cos - y * sin, x * -sin - y * cos);
        let side = theme::CHIP_RADIUS * 1.75;
        along > -width - side
            && along < side
            && above > self.size * -0.42
            && above < self.size * 1.05
    }

    pub fn paint(self, text: &str, color: Hsla, window: &mut Window) {
        let Some(face) = self.face() else { return };
        let outlines = face.outline_glyphs();
        let mut pen = Pen {
            slope: self,
            path: PathBuilder::fill(),
            along: -self.width(text),
        };
        for (glyph, advance) in self.glyphs(face, text) {
            if let Some(outline) = outlines.get(glyph) {
                let settings = DrawSettings::unhinted(self.em(), LocationRef::default());
                if let Err(error) = outline.draw(settings, &mut pen) {
                    tracing::debug!(%error, "could not draw a letter");
                }
            }
            pen.along += advance;
        }
        graph::paint(window, pen.path, color);
    }
}

struct Pen {
    slope: Slope,
    path: PathBuilder,
    along: Pixels,
}

impl Pen {
    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        self.slope.at(self.along + Pixels::from(x), Pixels::from(y))
    }
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to(self.at(x, y));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to(self.at(x, y));
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.path.curve_to(self.at(x, y), self.at(x1, y1));
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.path
            .cubic_bezier_to(self.at(x, y), self.at(x1, y1), self.at(x2, y2));
    }

    fn close(&mut self) {
        self.path.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leaning_name_is_found_where_it_stands() {
        let slope = Slope {
            end: point(theme::DIALOG_WIDTH, theme::DIALOG_WIDTH),
            angle: 0.86,
            size: theme::PANORAMA_TEXT,
            is_strong: false,
        };
        let width = slope.width("Merge main");
        let middle = slope.at(width / -2., slope.size / 3.);
        assert!(slope.contains(middle, width));
        assert!(slope.contains(slope.at(width * -0.95, slope.size / 3.), width));
        assert!(!slope.contains(slope.at(width * -1.5, slope.size / 3.), width));
        // Right above the end of the text there is nothing.
        assert!(!slope.contains(slope.at(width / -2., slope.size * 2.), width));
    }

    #[test]
    fn long_text_is_cut_to_the_room_it_has() {
        let slope = Slope {
            end: point(Pixels::ZERO, Pixels::ZERO),
            angle: 0.86,
            size: theme::PANORAMA_TEXT,
            is_strong: false,
        };
        assert_eq!(slope.fit("Merge main", theme::DIALOG_WIDTH), "Merge main");
        let short = slope.fit("Split packet reads and writes", theme::AGE_WIDTH);
        assert!(short.ends_with('…') && slope.width(&short) <= theme::AGE_WIDTH);
    }
}
