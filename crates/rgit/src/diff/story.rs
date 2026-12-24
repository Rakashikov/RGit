//! A function through time: every commit that has changed it, with what it did.

use std::{ops::RangeInclusive, rc::Rc};

use gpui_kit::{Styled as _, prelude::FluentBuilder as _, *};
use gpui_kit::{
    component::{ActiveTheme as _, StyledExt as _, h_flex, menu::PopupMenu, v_flex},
    component::{menu::PopupMenuItem, scroll::ScrollableElement as _},
};
use rgit_core::{Line, LineKind};

use super::{Content, DiffEvent, DiffView, FileView, Prepared, Row, colored};
use crate::{controls, files::header, syntax::Language, theme, time};

/// How many rows away from a removed line its function is looked for.
const NEAR: usize = 200;

/// What is drawn for a [`rgit_core::Story`].
pub(super) struct Story {
    told: rgit_core::Story,
    rows: Vec<Told>,
    widest: Option<usize>,
}

#[derive(Clone, Copy)]
enum Told {
    Version(usize),
    /// The version, the hunk in it and the line in that.
    Line(usize, usize, usize),
    Gap,
}

impl Story {
    pub fn new(told: rgit_core::Story) -> Self {
        let mut rows = Vec::new();
        for (ix, (_, diff)) in told.versions.iter().enumerate() {
            if ix > 0 {
                rows.push(Told::Gap);
            }
            rows.push(Told::Version(ix));
            for (hunk, lines) in diff.hunks.iter().enumerate() {
                rows.extend((0..lines.lines.len()).map(|line| Told::Line(ix, hunk, line)));
            }
        }
        let mut this = Self {
            told,
            rows,
            widest: None,
        };
        let length = |ix: &usize| this.line(*ix).map_or(0, |line| line.text.chars().count());
        this.widest = (0..this.rows.len()).max_by_key(length);
        this
    }

    fn line(&self, ix: usize) -> Option<&Line> {
        let Told::Line(version, hunk, line) = *self.rows.get(ix)? else {
            return None;
        };
        let (_, diff) = self.told.versions.get(version)?;
        diff.hunks.get(hunk)?.lines.get(line)
    }
}

impl Prepared {
    /// The line of the new file closest to rows `from` to `to`.
    fn line_near(&self, from: usize, to: usize) -> Option<u32> {
        let number = |ix: usize| match self.rows.get(ix)? {
            Row::One(cell) | Row::Two(_, Some(cell)) => self.line(cell)?.new,
            _ => None,
        };
        let below = (to..self.rows.len()).take(NEAR).find_map(number);
        below.or_else(|| (0..from).rev().take(NEAR).find_map(number))
    }
}

impl DiffView {
    /// The lines that are marked, as numbers in the file on the screen.
    fn marked_lines(&self) -> Option<RangeInclusive<u32>> {
        let marked = self.marked?;
        let (from, to) = (marked.from.min(marked.to), marked.from.max(marked.to));
        let rows = from..=to;
        match &self.content {
            Content::Text(_) => {
                let number = |ix: usize| u32::try_from(ix + 1).ok();
                Some(number(*rows.start())?..=number(*rows.end())?)
            }
            Content::Diff(prepared) => {
                let cells = rows.filter_map(|ix| match prepared.rows.get(ix)? {
                    Row::One(cell) | Row::Two(_, Some(cell)) => prepared.line(cell)?.new,
                    _ => None,
                });
                let numbers: Vec<_> = cells.collect();
                if let (Some(first), Some(last)) = (numbers.first(), numbers.last()) {
                    return Some(*first..=*last);
                }
                // Removed lines were in the function that is still around them.
                let near = prepared.line_near(from, to)?;
                Some(near..=near)
            }
            _ => None,
        }
    }

    /// The file on the screen, and the line in it that somebody is at.
    pub fn place(&self) -> Option<(&str, Option<u32>)> {
        let target = self.shown.as_ref().or(self.target.as_ref())?;
        let top = || crate::graph::first_visible(&self.scroll, theme::code_row_height());
        let marked = self.marked_lines().map(|lines| *lines.start());
        let line = marked.or_else(|| match &self.content {
            Content::Text(_) | Content::Blame(_) => u32::try_from(top() + 1).ok(),
            Content::Diff(prepared) => prepared.line_near(top(), top()),
            _ => None,
        });
        Some((&target.path, line))
    }

    /// Adds the way to the story of the lines under the mouse.
    pub(super) fn with_story(view: &Entity<Self>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let this = view.read(cx);
        let is_new = this.target.as_ref().is_none_or(|target| target.is_new);
        let Some(lines) = this.marked_lines().filter(|_| !is_new) else {
            return menu;
        };
        let view = view.clone();
        menu.item(
            PopupMenuItem::new("History of This Function").on_click(move |_, _, cx| {
                view.update(cx, |this, cx| this.tell(lines.clone(), cx));
            }),
        )
    }

    /// Shows what has changed the function around these lines.
    pub fn tell(&mut self, lines: RangeInclusive<u32>, cx: &mut Context<Self>) {
        self.passage = Some(lines);
        self.view = FileView::History;
        self.is_carried = false;
        self.starts_over = true;
        self.read(cx);
    }

    /// The function whose history is on the screen, and how many commits have changed it.
    pub fn told(&self) -> Option<(Option<&str>, usize)> {
        match &self.content {
            Content::Story(story) => Some((story.told.name.as_deref(), story.told.versions.len())),
            _ => None,
        }
    }

    pub(super) fn render_story(
        &self,
        story: &Rc<Story>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let count = story.told.versions.len();
        let changes = if count == 1 { "change" } else { "changes" };
        let title = match &story.told.name {
            Some(name) => SharedString::from(name.clone()),
            None => "These lines".into(),
        };
        let is_known = story.told.name.is_some();
        let head = header(cx)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .when(is_known, |title| {
                        title.font_family(colors.mono_font_family.clone())
                    })
                    .child(title),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(format!("{count} {changes}")),
            )
            .child(
                controls::action("whole file")
                    .h(theme::SEGMENT_HEIGHT)
                    .label("Whole File")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_view(FileView::History, cx);
                    })),
            );
        let rows = story.clone();
        let body = if count == 0 {
            let note = if is_known {
                "It is not in the last commit yet"
            } else {
                "There is no function here that RGit can follow"
            };
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(colors.muted_foreground)
                .child(note)
        } else {
            v_flex()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list(
                        "story",
                        story.rows.len(),
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                            range
                                .filter_map(|ix| this.render_told(&rows, ix, cx))
                                .collect()
                        }),
                    )
                    .with_width_from_item(story.widest)
                    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                    .track_scroll(&self.scroll)
                    .size_full(),
                )
                .vertical_scrollbar(&self.scroll)
        };
        v_flex().size_full().child(head).child(body)
    }

    fn render_told(&self, story: &Story, ix: usize, cx: &Context<Self>) -> Option<AnyElement> {
        let colors = cx.theme();
        let row = h_flex().id(ix).min_w_full().h(theme::code_row_height());
        let (version, path) = match *story.rows.get(ix)? {
            Told::Gap => return Some(row.into_any_element()),
            Told::Version(ix) => {
                let (version, _) = story.told.versions.get(ix)?;
                (version, version.path.clone())
            }
            Told::Line(version, ..) => {
                let (version, _) = story.told.versions.get(version)?;
                let line = story.line(ix)?;
                return Some(render_line(row, line, &version.path, cx).into_any_element());
            }
        };
        let id = version.id;
        let dim = || {
            div()
                .flex_none()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
        };
        let row = h_flex()
            .id(SharedString::from(format!("told {id}")))
            .test_support()
            .min_w_full()
            .h(theme::code_row_height())
            .px_3()
            .gap_3()
            .bg(colors.muted)
            .cursor_pointer()
            .hover(|row| row.bg(colors.list_hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.emit(if this.is_browsing {
                    DiffEvent::Version(id, path.clone())
                } else {
                    DiffEvent::Reveal(id)
                });
            }))
            .child(
                div()
                    .text_sm()
                    .font_medium()
                    .whitespace_nowrap()
                    .child(version.summary.clone()),
            )
            .child(dim().child(version.author.clone()))
            .child(dim().child(time::age(version.time, time::now())))
            .child(
                dim()
                    .font_family(colors.mono_font_family.clone())
                    .child(id.to_hex_with_len(7).to_string()),
            );
        Some(row.into_any_element())
    }
}

fn render_line(row: Stateful<Div>, line: &Line, path: &str, cx: &App) -> Stateful<Div> {
    let colors = cx.theme();
    let (sign, color) = match line.kind {
        LineKind::Context => ("", colors.muted_foreground),
        LineKind::Added => ("+", colors.success),
        LineKind::Removed => ("−", colors.danger),
    };
    row.font_family(colors.mono_font_family.clone())
        .when(line.kind != LineKind::Context, |row| {
            row.bg(theme::changed(line.kind == LineKind::Added, false))
        })
        .child(
            div()
                .flex_none()
                .w(theme::LINE_NUMBER_WIDTH)
                .pr_2()
                .text_right()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
                .children(line.new.or(line.old).map(|number| number.to_string())),
        )
        .child(
            div()
                .flex_none()
                .w(theme::SIGN_WIDTH)
                .pl_1()
                .text_size(colors.mono_font_size)
                .text_color(color)
                .child(sign),
        )
        .child(
            div()
                .pr(theme::CODE_END)
                .text_size(colors.mono_font_size)
                .whitespace_nowrap()
                .child(colored(&line.text, Language::of(path), None)),
        )
}
