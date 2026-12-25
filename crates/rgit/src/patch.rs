//! The changes of several files below each other, to look at them in passing.

use std::ops::Range;

use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    Styled as _,
    component::{ActiveTheme as _, StyledExt as _, h_flex},
    div,
    prelude::FluentBuilder as _,
};
use rgit_core::{FileDiff, Hunk, LineKind};

use crate::{diff::colored, syntax::Language, theme};

/// More lines are not shown.
const LINES: usize = 5_000;

pub enum Row {
    File(SharedString),
    Line {
        kind: LineKind,
        number: Option<u32>,
        text: Box<str>,
        language: Option<Language>,
    },
    Gap,
}

pub fn rows_of(files: Vec<(String, FileDiff)>) -> Vec<Row> {
    let mut rows = Vec::new();
    for (path, diff) in files {
        add_file(&mut rows, path, diff.hunks);
        if rows.len() > LINES {
            rows.truncate(LINES);
            break;
        }
    }
    rows
}

pub fn add_file(rows: &mut Vec<Row>, path: String, hunks: Vec<Hunk>) {
    let language = Language::of(&path);
    rows.push(Row::File(path.into()));
    for (ix, hunk) in hunks.into_iter().enumerate() {
        if ix > 0 {
            rows.push(Row::Gap);
        }
        rows.extend(hunk.lines.into_iter().map(|line| Row::Line {
            kind: line.kind,
            number: line.new.or(line.old),
            text: line.text,
            language,
        }));
    }
}

/// `beside` is what stands at the end of the line with the name of a file.
pub fn render(
    rows: &[Row],
    range: Range<usize>,
    beside: impl Fn(&SharedString) -> Option<AnyElement>,
    cx: &App,
) -> Vec<AnyElement> {
    let colors = cx.theme();
    let rows = range.filter_map(|ix| {
        let row = h_flex().id(ix).min_w_full().h(theme::code_row_height());
        Some(match rows.get(ix)? {
            Row::File(path) => row
                .px_2()
                .bg(colors.muted)
                .text_size(theme::SMALL_TEXT)
                .font_semibold()
                .whitespace_nowrap()
                .child(path.clone())
                .children(beside(path))
                .into_any_element(),
            Row::Gap => row
                .pl(theme::LINE_NUMBER_WIDTH)
                .text_color(colors.muted_foreground)
                .child("…")
                .into_any_element(),
            Row::Line {
                kind,
                number,
                text,
                language,
            } => row
                .when(*kind != LineKind::Context, |row| {
                    row.bg(theme::changed(*kind == LineKind::Added, false))
                })
                .child(
                    div()
                        .flex_none()
                        .w(theme::LINE_NUMBER_WIDTH)
                        .pr_2()
                        .text_right()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .children(number.map(|number| number.to_string())),
                )
                .child(
                    div()
                        .whitespace_nowrap()
                        .child(colored(text, *language, None)),
                )
                .into_any_element(),
        })
    });
    rows.collect()
}
