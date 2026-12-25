//! What people say about the lines of a pull request, between these lines.

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, scroll::ScrollbarHandle as _,
};
use gpui_kit::{Styled as _, prelude::FluentBuilder as _, *};
use rgit_core::{Comparison, Line, LineKind, Operation, Suggestion};
use rgit_hosting::{Client, Passage, Place, Proposal, Thread, passages};

use super::{Cell, Content, DiffView, Prepared, Row, Target};
use crate::{
    actions::{Perform, Say, Saying},
    controls,
    discussion::Discussion,
    drafts,
    files::{draft_buttons, settle_button},
    graph, motion, session,
    syntax::Language,
    theme, time,
};

/// Letters in a line of a remark. All rows of the list are equally high, so a remark takes several.
const LETTERS: usize = 88;
/// A remark that has just come takes so long to get visible.
pub(super) const TELLING: Duration = Duration::from_millis(320);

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
    /// Which lines a proposal is for.
    Instead(SharedString),
    Proposed(SharedString),
    /// Puts the proposal into the file.
    Take(Rc<Proposal>),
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
        std::iter::once(Part::Head(ix)).chain(said_in(&remark.text, said))
    });
    let has_steps = said.can_reply || said.key.is_some() || drafts::id_of(said).is_some();
    let parts: Vec<_> = parts.chain(has_steps.then_some(Part::Steps)).collect();
    parts.into_iter().enumerate().map(move |(at, part)| Talk {
        thread,
        at,
        part,
        is_away,
    })
}

/// The rows of one remark, with its proposals as code.
fn said_in(text: &str, thread: &Thread) -> Vec<Part> {
    let line = thread.place.as_ref().and_then(|place| place.new);
    let mut parts = Vec::new();
    for passage in passages(text) {
        match passage {
            Passage::Text(text) => {
                let text = text.trim_matches('\n');
                parts.extend(wrapped(text).into_iter().map(Part::Text));
            }
            Passage::Proposal(proposal) => {
                let what = match &proposal.text {
                    Some(_) => "Suggested for",
                    None => "Suggests to remove",
                };
                let (above, below) = (proposal.above, proposal.below);
                let which = match line {
                    None => "these lines".to_owned(),
                    Some(line) if above + below == 0 => format!("line {line}"),
                    Some(line) => {
                        let first = line.saturating_sub(above).max(1);
                        format!("lines {first} to {}", line.saturating_add(below))
                    }
                };
                parts.push(Part::Instead(format!("{what} {which}").into()));
                let lines = proposal.text.iter().flat_map(|text| text.split('\n'));
                parts.extend(lines.map(|line| Part::Proposed(line.to_owned().into())));
                if line.is_some() && drafts::id_of(thread).is_none() {
                    parts.push(Part::Take(Rc::new(proposal)));
                }
            }
        }
    }
    parts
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
        let mut threads = discussion.threads(target.comparison);
        threads.retain(|thread| {
            let place = thread.place.as_ref();
            place.is_some_and(|place| place.path == target.path)
        });
        Threads {
            list: threads.into(),
            is_news: discussion.is_news(target.comparison),
        }
    }

    /// The remarks have changed. The lines on the screen stay where they are.
    fn retell(&mut self, cx: &mut Context<Self>) {
        let threads = self.threads(self.shown.as_ref(), cx);
        if let Content::Diff(old) = &self.content
            && old.threads != threads
        {
            if motion::is_on(cx) {
                let is_new = |one: &&Thread| old.threads.iter().all(|known| known.id != one.id);
                let new = threads.iter().filter(is_new);
                self.told
                    .extend(new.map(|thread| (thread.id.clone(), Instant::now())));
            }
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

    /// The step that begins with the line as it is, to write it differently.
    pub(super) fn suggest_on_row(&self, ix: usize, cx: &App) -> Option<Say> {
        let Say(Saying::Remark(Some(place))) = self.remark_on_row(ix, cx)? else {
            return None;
        };
        let target = self.shown.as_ref()?;
        let discussion = self.discussion.as_ref()?.read(cx);
        let about = discussion.about(target.comparison)?;
        if !Client::can_suggest(about.project.service) {
            return None;
        }
        // What is not there any more cannot be written differently.
        let line = self.line_at(ix).filter(|line| line.new.is_some())?;
        Some(Say(Saying::Suggest(place, line.text.to_string())))
    }

    /// Puts a proposal into the file of the user. An error says what is in the way.
    fn take(&self, thread: &Thread, wanted: &Proposal, cx: &App) -> Result<Perform, SharedString> {
        let gone = || SharedString::from("The line is not there any more");
        let place = thread.place.as_ref().ok_or_else(gone)?;
        let line = place.new.ok_or_else(gone)?;
        let target = self.shown.as_ref().ok_or_else(gone)?;
        let discussion = self.discussion.as_ref().ok_or_else(gone)?.read(cx);
        let about = discussion.about(target.comparison).ok_or_else(gone)?;
        let Comparison::Between(_, head) = about.comparison else {
            return Err(gone());
        };
        let refs = self.repository.read(cx).refs();
        let now = refs.map(|refs| &refs.head);
        let from = &about.request.from;
        let is_here = now.is_some_and(|now| {
            now.id() == Some(head) || now.branch().is_some_and(|name| name == from.as_str())
        });
        if !is_here {
            return Err(format!("Check out {from} first").into());
        }
        Ok(Perform(Operation::Suggest(Suggestion {
            path: place.path.clone(),
            head,
            first: line.saturating_sub(wanted.above).max(1),
            last: line.saturating_add(wanted.below),
            text: wanted.text.clone(),
        })))
    }

    /// The same for the row under the mouse.
    pub(super) fn remark_on_row(&self, ix: usize, cx: &App) -> Option<Say> {
        self.remark_on(self.line_at(ix), cx)
    }

    fn line_at(&self, ix: usize) -> Option<&Line> {
        let Content::Diff(prepared) = &self.content else {
            return None;
        };
        let cell = match prepared.rows.get(ix)? {
            Row::One(cell) => Some(cell),
            Row::Two(old, new) => new.as_ref().or(old.as_ref()),
            _ => None,
        };
        prepared.line(cell?)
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
            } else if drafts::id_of(thread).is_some() {
                colors.warning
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
            Part::Instead(text) => row.child(dim(text.to_string())),
            Part::Proposed(text) => {
                let path = self.shown.as_ref().map_or("", |target| &target.path);
                row.child(
                    h_flex()
                        .size_full()
                        .px_2()
                        .font_family(colors.mono_font_family.clone())
                        .text_size(colors.mono_font_size)
                        .bg(theme::changed(true, false))
                        .child(super::colored(text, Language::of(path), None)),
                )
            }
            Part::Take(proposal) => {
                let take = self.take(thread, proposal, cx);
                let hint = match &take {
                    Ok(_) => "Changes the file. Nothing is committed yet".into(),
                    Err(problem) => problem.clone(),
                };
                let id = SharedString::from(format!("apply {} {}", thread.id, talk.at));
                let button = controls::text(id, true, cx)
                    .h_full()
                    .icon(IconName::Check)
                    .label("Apply")
                    .tooltip(hint)
                    .disabled(take.is_err());
                row.pl_1().child(match take {
                    Ok(take) => button.on_click(move |_, window, cx| {
                        window.dispatch_action(Box::new(take.clone()), cx);
                    }),
                    Err(_) => button,
                })
            }
            Part::Steps if drafts::id_of(thread).is_some() => {
                let id = drafts::id_of(thread)?;
                row.pl_1().child(draft_buttons(id, cx).h_full())
            }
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
        let (mut light, mut aside) = self.entry(ix);
        if let Some(at) = self.told.get(&thread.id) {
            let part = motion::settle(motion::part(at.elapsed(), TELLING));
            light *= part;
            if motion::is_smooth(cx) {
                aside += theme::ENTRY * (1. - part);
            }
        }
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
