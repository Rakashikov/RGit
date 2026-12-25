//! What people say about the lines of a pull request, between these lines.

use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, scroll::ScrollbarHandle as _};
use gpui_kit::{Styled as _, prelude::FluentBuilder as _, *};
use rgit_core::{Line, LineKind};
use rgit_hosting::{Place, Thread};

use super::{Cell, Content, DiffView, Prepared, Row, Target};
use crate::{
    actions::{Say, Saying},
    controls,
    discussion::Discussion,
    files::settle_button,
    graph, session, theme, time,
};

/// Letters in a line of a remark. All rows of the list are equally high, so a remark takes several.
const LETTERS: usize = 88;

/// One row of a thread.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Talk {
    thread: usize,
    /// Its number in the thread.
    at: usize,
    part: Part,
    /// It stands below the changes, because its line is not among them.
    is_away: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Part {
    /// Who has said something, and when.
    Head(usize),
    Text(SharedString),
    /// What can be done with the thread.
    Steps,
}

/// The threads of one file.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Threads {
    list: Rc<[Thread]>,
    /// The old side is not that of the request, so only the new lines are the same.
    is_news: bool,
}

impl std::ops::Deref for Threads {
    type Target = [Thread];

    fn deref(&self) -> &[Thread] {
        &self.list
    }
}

/// Puts every thread below the row with its line. Those whose lines are not shown come last.
pub(super) fn weave(
    rows: Vec<Row>,
    threads: &Threads,
    line: impl Fn(&Cell) -> Option<Line>,
) -> Vec<Row> {
    if threads.is_empty() {
        return rows;
    }
    let mut left: Vec<_> = (0..threads.len()).collect();
    let mut woven = Vec::with_capacity(rows.len());
    for row in rows {
        let cells: Vec<_> = match &row {
            Row::One(cell) => vec![cell],
            Row::Two(old, new) => old.iter().chain(new).collect(),
            _ => Vec::new(),
        };
        let lines: Vec<_> = cells.into_iter().filter_map(&line).collect();
        woven.push(row);
        left.retain(|thread| {
            let place = threads[*thread].place.as_ref();
            let is_here = place.is_some_and(|place| {
                (!threads.is_news || place.new.is_some())
                    && lines.iter().any(|line| is_at(line, place))
            });
            if is_here {
                woven.extend(told(*thread, &threads[*thread], false).map(Row::Talk));
            }
            !is_here
        });
    }
    for thread in left {
        let place = threads[thread].place.as_ref();
        if place.is_some_and(|place| place.old.or(place.new).is_some()) {
            woven.extend(told(thread, &threads[thread], true).map(Row::Talk));
        }
    }
    woven
}

fn is_at(line: &Line, place: &Place) -> bool {
    match (place.old, place.new) {
        (_, Some(_)) => line.new == place.new,
        // An unchanged line also has a number in the old file.
        (Some(_), None) => line.kind != LineKind::Added && line.old == place.old,
        (None, None) => false,
    }
}

fn told(thread: usize, said: &Thread, is_away: bool) -> impl Iterator<Item = Talk> {
    let remarks = said.remarks.iter().enumerate();
    let parts = remarks.flat_map(|(ix, remark)| {
        let lines = wrapped(&remark.text).into_iter().map(Part::Text);
        std::iter::once(Part::Head(ix)).chain(lines)
    });
    let has_steps = said.can_reply || said.key.is_some();
    let parts: Vec<_> = parts.chain(has_steps.then_some(Part::Steps)).collect();
    parts.into_iter().enumerate().map(move |(at, part)| Talk {
        thread,
        at,
        part,
        is_away,
    })
}

/// Breaks a text between its words. A word that is too long is cut.
fn wrapped(text: &str) -> Vec<SharedString> {
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        let mut length = 0;
        for word in paragraph.split_inclusive(' ') {
            let letters = word.trim_end().chars().count();
            if length > 0 && length + letters > LETTERS {
                lines.push(std::mem::take(&mut line).into());
                length = 0;
            }
            for letter in word.chars() {
                if length == LETTERS && letter != ' ' {
                    lines.push(std::mem::take(&mut line).into());
                    length = 0;
                }
                line.push(letter);
                length += 1;
            }
        }
        lines.push(line.into());
    }
    lines
}

/// Where a line is, in the words of a service.
fn place(target: &Target, line: &Line) -> Place {
    Place {
        path: target.path.clone(),
        from: target.from.clone(),
        old: line.old.filter(|_| line.kind != LineKind::Added),
        new: line.new.filter(|_| line.kind != LineKind::Removed),
    }
}

impl DiffView {
    /// Shows what is said about the request that is looked at.
    pub fn discuss(&mut self, discussion: Entity<Discussion>, cx: &mut Context<Self>) {
        self.discussing = Some(cx.observe(&discussion, |this, _, cx| this.retell(cx)));
        self.discussion = Some(discussion);
    }

    /// The remarks on one file.
    pub(super) fn threads(&self, target: Option<&Target>, cx: &App) -> Threads {
        let Some((discussion, target)) = self.discussion.as_ref().zip(target) else {
            return Threads::default();
        };
        let discussion = discussion.read(cx);
        let Some(review) = discussion.review(target.comparison) else {
            return Threads::default();
        };
        let threads = review.threads.iter().filter(|thread| {
            let place = thread.place.as_ref();
            place.is_some_and(|place| place.path == target.path)
        });
        Threads {
            list: threads.cloned().collect(),
            is_news: discussion.is_news(target.comparison),
        }
    }

    /// The remarks have changed. The lines on the screen stay where they are.
    fn retell(&mut self, cx: &mut Context<Self>) {
        let threads = self.threads(self.shown.as_ref(), cx);
        if let Content::Diff(old) = &self.content
            && old.threads != threads
        {
            let path = self.drawn.as_deref().unwrap_or_default();
            let is_split = session::settings(cx).split_diff;
            let new = Prepared::new(old.diff.clone(), path, is_split, threads);
            let is_code = |row: &&Row| !matches!(row, Row::Talk(_));
            let row = theme::code_row_height();
            let top = graph::first_visible(&self.scroll, row);
            let before = old.rows.iter().take(top).filter(is_code).count();
            let mut code = new.rows.iter().enumerate().filter(|(_, row)| is_code(row));
            let now = code.nth(before).map_or(top, |(ix, _)| ix);
            // At the very top there is nothing to hold on to.
            if top > 0 && now != top {
                #[expect(clippy::cast_precision_loss, reason = "a number of rows")]
                let by = row * (now as f32 - top as f32);
                let at = self.scroll.offset();
                self.scroll.set_offset(point(at.x, at.y - by));
            }
            self.content = Content::Diff(Rc::new(new));
            self.marked = None;
            self.forget_links();
        }
        self.look_at_wanted();
        cx.notify();
    }

    /// Leads to a thread as soon as its file is on the screen.
    pub fn look_at(&mut self, thread: String, cx: &mut Context<Self>) {
        self.wanted = Some(thread);
        if self.shown == self.target {
            self.look_at_wanted();
        }
        cx.notify();
    }

    pub(super) fn look_at_wanted(&mut self) {
        let Some(wanted) = self.wanted.take() else {
            return;
        };
        let Content::Diff(prepared) = &self.content else {
            return;
        };
        let is_wanted = |row: &Row| match row {
            Row::Talk(talk) => prepared.threads[talk.thread].id == wanted,
            _ => false,
        };
        if let Some(ix) = prepared.rows.iter().position(is_wanted) {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
    }

    /// Whether these are the changes of a request, and people can say something about them.
    fn is_discussed(&self, cx: &App) -> bool {
        let (discussion, target) = (self.discussion.as_ref(), self.shown.as_ref());
        discussion.zip(target).is_some_and(|(discussion, target)| {
            discussion.read(cx).about(target.comparison).is_some()
        })
    }

    /// The step that begins a remark on this line.
    pub(super) fn remark_on(&self, line: Option<&Line>, cx: &App) -> Option<Say> {
        let target = self.shown.as_ref().filter(|_| self.is_discussed(cx))?;
        let mut place = place(target, line?);
        let discussion = self.discussion.as_ref()?.read(cx);
        if discussion.is_news(target.comparison) {
            // The line may have another number in the old file of the request, or not be there.
            place.old = None;
            place.new?;
        }
        Some(Say(Saying::Remark(Some(place))))
    }

    /// The same for the row under the mouse.
    pub(super) fn remark_on_row(&self, ix: usize, cx: &App) -> Option<Say> {
        let Content::Diff(prepared) = &self.content else {
            return None;
        };
        let cell = match prepared.rows.get(ix)? {
            Row::One(cell) => Some(cell),
            Row::Two(old, new) => new.as_ref().or(old.as_ref()),
            _ => None,
        };
        self.remark_on(prepared.line(cell?), cx)
    }

    /// The texts of all remarks on the screen, for tests.
    pub fn talk(&self) -> Vec<String> {
        let Content::Diff(prepared) = &self.content else {
            return Vec::new();
        };
        let rows = prepared.rows.iter();
        rows.filter_map(|row| match row {
            Row::Talk(Talk {
                part: Part::Text(text),
                ..
            }) => Some(text.to_string()),
            _ => None,
        })
        .collect()
    }

    pub(super) fn render_talk(
        &self,
        prepared: &Prepared,
        ix: usize,
        talk: &Talk,
        cx: &App,
    ) -> Option<AnyElement> {
        let colors = cx.theme();
        let thread = prepared.threads.get(talk.thread)?;
        let dim = |text: String| {
            div()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
                .child(text)
        };
        let row = h_flex()
            .h_full()
            .w(theme::TALK_WIDTH)
            .px_3()
            .gap_2()
            .text_sm()
            .whitespace_nowrap()
            .border_l_2()
            .border_color(if thread.is_resolved {
                colors.border
            } else {
                colors.primary
            })
            .bg(colors.muted);
        let row = match &talk.part {
            Part::Head(ix) => {
                let remark = thread.remarks.get(*ix)?;
                let is_resolved = *ix == 0 && thread.is_resolved;
                let place = thread.place.as_ref().filter(|_| talk.is_away && *ix == 0);
                let line = place.and_then(|place| place.new.or(place.old));
                row.child(div().font_semibold().child(remark.author.clone()))
                    .when(remark.time > 0, |row| {
                        row.child(dim(time::ago(remark.time)))
                    })
                    .children(line.map(|line| dim(format!("on line {line}, not shown here"))))
                    .when(is_resolved, |row| row.child(dim("Resolved".into())))
            }
            Part::Text(text) => row
                .when(thread.is_resolved, |row| {
                    row.text_color(colors.muted_foreground)
                })
                .child(text.clone()),
            Part::Steps => {
                let answer = Say(Saying::Answer(thread.id.clone()));
                let reply = thread.can_reply.then(|| {
                    controls::text(SharedString::from(format!("reply {}", thread.id)), true, cx)
                        .h_full()
                        .label("Reply")
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(Box::new(answer.clone()), cx);
                        })
                });
                let discussion = self.discussion.as_ref()?.read(cx);
                let settle = thread.key.is_some();
                let settle = settle.then(|| settle_button(thread, discussion, cx).h_full());
                row.pl_1().children(reply).children(settle)
            }
        };
        let (light, aside) = self.entry(ix);
        Some(
            h_flex()
                .id(SharedString::from(format!(
                    "talk {} {}",
                    thread.id, talk.at
                )))
                .relative()
                .left(aside)
                .opacity(light)
                .min_w_full()
                .h(theme::code_row_height())
                .pl(theme::LINE_NUMBER_WIDTH)
                .child(row)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{LETTERS, wrapped};

    #[test]
    fn remarks_break_between_words() {
        assert_eq!(wrapped("one two\n\nthree"), ["one two", "", "three"]);
        let long = "word ".repeat(40);
        let lines = wrapped(long.trim());
        assert_eq!(lines.concat(), long.trim());
        assert!(
            lines
                .iter()
                .all(|line| line.trim_end().chars().count() <= LETTERS)
        );
        assert!(lines.iter().all(|line| line.starts_with("word")));
        let endless = "я".repeat(LETTERS * 2 + 1);
        let lengths: Vec<_> = wrapped(&endless)
            .iter()
            .map(|line| line.chars().count())
            .collect();
        assert_eq!(lengths, [LETTERS, LETTERS, 1]);
    }
}
