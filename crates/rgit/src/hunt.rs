//! The search for a broken commit in the graph: whoever is no longer a suspect steps back.

use std::collections::HashSet;

use gpui_kit::{
    App, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, button::Button,
        h_flex,
    },
    div,
    prelude::FluentBuilder as _,
    relative,
};
use rgit_core::{Bisect, ObjectId, Operation, Verdict};

use crate::{
    actions::{Perform, RevealCommit, StashAll},
    controls, motion,
    palette::{self, entry},
    repository::Repository,
    theme,
};

/// So many commits are offered as the one that still worked.
const OFFERED: usize = 500;

#[derive(Default)]
pub struct Hunt {
    seen: Option<Bisect>,
    /// `None` when everybody is one.
    suspects: Option<HashSet<ObjectId>>,
    before: Option<HashSet<ObjectId>>,
    /// How far the change from one to the other is, from 0 to 1.
    part: f32,
    /// How many suspects there were at the beginning.
    most: usize,
    /// How much of the bar is lit.
    left: f32,
    shown: Option<ObjectId>,
}

impl Hunt {
    /// Looks at the search again. Returns the commit that everything is about now, if it is
    /// another one.
    pub fn read(&mut self, repository: &Repository) -> Option<ObjectId> {
        let bisect = repository.bisect();
        if self.seen.as_ref() != bisect {
            self.seen = bisect.cloned();
            let suspects = bisect.filter(|bisect| !bisect.suspects.is_empty());
            let suspects = suspects.map(|bisect| bisect.suspects.iter().copied().collect());
            if suspects != self.suspects {
                self.before = std::mem::replace(&mut self.suspects, suspects);
                self.part = 0.;
            }
            let count = self.suspects.as_ref().map_or(0, HashSet::len);
            self.most = if count == 0 { 0 } else { self.most.max(count) };
        }
        let head = repository.refs().and_then(|refs| refs.head.id());
        let wanted = bisect
            .filter(|bisect| !bisect.suspects.is_empty())
            .and_then(|bisect| bisect.found().or(head));
        if self.shown == wanted {
            return None;
        }
        self.shown = wanted;
        wanted
    }

    /// Returns whether it still has to go on.
    pub fn animate(&mut self, passed: f32, cx: &App) -> bool {
        let count = self.suspects.as_ref().map_or(0, HashSet::len);
        #[allow(clippy::cast_precision_loss, reason = "only a width")]
        let left = count as f32 / self.most.max(1) as f32;
        let fades = motion::approach(&mut self.part, 1., passed, 6., cx);
        motion::approach(&mut self.left, left, passed, 6., cx) || fades
    }

    /// How far a commit has stepped back. `None` for a suspect.
    pub fn on(&self, id: &ObjectId) -> Option<f32> {
        let is_out = |suspects: &Option<HashSet<_>>| {
            let is_out = suspects.as_ref().is_some_and(|ids| !ids.contains(id));
            if is_out { 1. } else { 0. }
        };
        let (before, now): (f32, f32) = (is_out(&self.before), is_out(&self.suspects));
        let part = before + (now - before) * self.part;
        (part > 0.).then_some(part)
    }
}

/// What is known about a commit, beside its message.
pub fn mark(bisect: Option<&Bisect>, id: ObjectId, cx: &App) -> Option<Div> {
    let bisect = bisect?;
    let colors = cx.theme();
    let (label, icon, color): (_, _, Hsla) = if bisect.found() == Some(id) {
        ("broke it", IconName::Bug, colors.danger)
    } else {
        match bisect.verdict(id)? {
            Verdict::Working => ("works", IconName::Check, colors.success),
            Verdict::Broken => ("broken", IconName::X, colors.danger),
            Verdict::Unknown => ("skipped", IconName::SkipForward, colors.muted_foreground),
        }
    };
    Some(
        h_flex()
            .flex_none()
            .gap_1()
            .px_1p5()
            .rounded(theme::CHIP_RADIUS)
            .bg(color.opacity(0.18))
            .text_color(color)
            .text_size(theme::SMALL_TEXT)
            .font_medium()
            .child(Icon::new(icon).xsmall())
            .child(label),
    )
}

/// Asks about the commit that is checked out, and tells what is left.
pub fn bar(hunt: &Hunt, repository: &Repository, cx: &App) -> Option<impl IntoElement + use<>> {
    let bisect = repository.bisect()?;
    let colors = cx.theme();
    let is_busy = repository.busy().is_some();
    let head = repository.refs().and_then(|refs| refs.head.id());
    let short = |id: ObjectId| id.to_hex_with_len(7).to_string();
    let count = bisect.suspects.len();
    let found = bisect.found();
    let is_asking = count > 1 && !bisect.is_stuck();
    let (question, note) = match (found, head) {
        (Some(id), _) => {
            let history = repository.history();
            let commit = history.row_of(id).and_then(|row| history.commit(row));
            let note = commit.map(|commit| format!("{}, {}", commit.summary, commit.author));
            (format!("{} broke it", short(id)), note.unwrap_or_default())
        }
        _ if count == 0 => (
            "Looking for a broken commit".into(),
            "Mark one that works and one that is broken".into(),
        ),
        _ if !is_asking => (
            format!("One of {count} commits broke it"),
            "The others were skipped".into(),
        ),
        (None, Some(head)) if bisect.verdict(head).is_some() => (
            "The next commit is waiting".into(),
            "Your changes are in the way. Stash or commit them, then go on".into(),
        ),
        (None, head) => {
            let steps = bisect.steps();
            let answers = if steps == 1 { "answer" } else { "answers" };
            (
                format!("Does {} work?", head.map(short).unwrap_or_default()),
                format!("{count} suspects, {steps} more {answers}"),
            )
        }
    };
    let button = |id: &'static str, label: &'static str, icon, operation: Operation| -> Button {
        controls::action(id)
            .h(theme::FILTER_HEIGHT)
            .icon(Icon::new(icon).xsmall())
            .label(label)
            .disabled(is_busy)
            .on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(Perform(operation.clone())), cx);
            })
    };
    let judge = |commit, verdict| Operation::Judge { commit, verdict };
    // The answer is known, but Git could not go to the next commit.
    let held = head.filter(|_| is_asking);
    let held = held.and_then(|head| Some((head, bisect.verdict(head)?)));
    let color = if found.is_some() {
        colors.danger
    } else {
        colors.primary
    };
    Some(
        h_flex()
            .id("bisect")
            .test_support()
            .relative()
            .flex_none()
            .h(theme::TOOLBAR_HEIGHT)
            .px_2p5()
            .gap_2()
            .border_b_1()
            .border_color(colors.border)
            .child(Icon::new(IconName::Bug).small().text_color(color))
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(SharedString::from(question)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(SharedString::from(note)),
            )
            .when_some(held, |bar, (head, verdict)| {
                bar.child(
                    controls::action("stash for bisect")
                        .h(theme::FILTER_HEIGHT)
                        .icon(Icon::new(IconName::Archive).xsmall())
                        .label("Stash")
                        .disabled(is_busy)
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(StashAll), cx);
                        }),
                )
                .child(button(
                    "go on",
                    "Go On",
                    IconName::Play,
                    judge(head, verdict),
                ))
            })
            .when_some(head.filter(|_| is_asking && held.is_none()), |bar, head| {
                bar.child(button(
                    "works",
                    "Works",
                    IconName::Check,
                    judge(head, Verdict::Working),
                ))
                .child(button(
                    "broken",
                    "Broken",
                    IconName::X,
                    judge(head, Verdict::Broken),
                ))
                .child(
                    button(
                        "skip commit",
                        "Skip",
                        IconName::SkipForward,
                        judge(head, Verdict::Unknown),
                    )
                    .tooltip("It cannot be tried, for example because it does not build"),
                )
            })
            .when_some(found, |bar, found| {
                bar.child(
                    controls::action("show found")
                        .h(theme::FILTER_HEIGHT)
                        .label("Show")
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(Box::new(RevealCommit(found)), cx);
                        }),
                )
            })
            .child(
                button("end bisect", "End", IconName::Undo2, Operation::EndBisect)
                    .tooltip("Back to where you were before the search"),
            )
            // Narrows down with every answer.
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(relative((1. - hunt.left) / 2.))
                    .w(relative(hunt.left))
                    .h(theme::MARK_WIDTH)
                    .bg(color),
            ),
    )
}

/// Lets the user choose a commit that still worked. The current one is broken.
pub fn ask(repository: &Repository, window: &mut Window, cx: &mut App) -> bool {
    let Some(broken) = repository.refs().and_then(|refs| refs.head.id()) else {
        return false;
    };
    let history = repository.history();
    let rows = (0..history.len()).filter_map(|row| history.commit(row));
    let commits = rows.filter(|commit| commit.is_current && commit.id != broken);
    let entries = commits.take(OFFERED).map(|commit| {
        entry(
            format!("{}  {}", commit.id.to_hex_with_len(7), commit.summary),
            IconName::GitCommitHorizontal,
            Perform(Operation::StartBisect {
                working: commit.id,
                broken,
            }),
        )
    });
    let entries: Vec<_> = entries.collect();
    if entries.is_empty() {
        return false;
    }
    let groups = vec![("Commits before the current one", entries)];
    palette::choose("Which commit still worked?", groups, window, cx);
    true
}
