//! The commands RGit has run, to look something up or to copy it into a terminal.

use std::{ops::Range, path::PathBuf, sync::Arc, time::Duration};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, ClipboardItem, Context, Entity, FocusHandle,
    Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};

use crate::{
    actions::{SelectNext, SelectPrevious},
    commands::{self, Commands, End, Entry},
    controls::{self, OnPick},
    files::selected,
    repository::folder_name,
    theme, time,
};

enum Row {
    Day(SharedString),
    Command(Arc<Entry>),
}

pub struct CommandHistory {
    /// The repository in front. `None` on the start page: then it is about all of them.
    repository: Option<PathBuf>,
    shows_all: bool,
    only_failed: bool,
    filter: Entity<InputState>,
    rows: Vec<Row>,
    count: usize,
    selected: Option<u64>,
    /// "Clear" was pressed once.
    asks: bool,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

pub fn open(repository: Option<PathBuf>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| CommandHistory::new(repository, window, cx));
    let filter = view.read(cx).filter.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Command history")
            .w(theme::HISTORY_DIALOG_WIDTH)
            .child(view.clone())
    });
    filter.update(cx, |filter, cx| filter.focus(window, cx));
}

impl CommandHistory {
    fn new(repository: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find a command"));
        let subscriptions = [
            cx.subscribe(&filter, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.find(cx);
                }
            }),
            cx.observe_global::<Commands>(Self::find),
        ];
        let mut this = Self {
            shows_all: repository.is_none(),
            repository,
            only_failed: false,
            filter,
            rows: Vec::new(),
            count: 0,
            selected: None,
            asks: false,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.find(cx);
        this
    }

    fn path(&self) -> Option<&PathBuf> {
        self.repository.as_ref().filter(|_| !self.shows_all)
    }

    /// Lists what fits, newest first, with a heading for every day.
    fn find(&mut self, cx: &mut Context<Self>) {
        let text = self.filter.read(cx).value().trim().to_lowercase();
        let path = self.path();
        let today = time::local_day(time::now(), rgit_core::local_offset());
        let has = |field: &str| field.to_lowercase().contains(&text);
        let found = commands::all(cx).iter().rev().filter(|entry| {
            path.is_none_or(|path| entry.repository == *path)
                && (!self.only_failed || entry.end == Some(End::Failed))
                && (text.is_empty() || has(&entry.title) || has(&entry.command) || has(&entry.said))
        });
        let mut rows = Vec::new();
        let (mut count, mut last) = (0, None);
        for entry in found {
            let day = time::local_day(entry.time, entry.offset);
            if last.replace(day) != Some(day) {
                rows.push(Row::Day(time::heading(day, today).into()));
            }
            rows.push(Row::Command(entry.clone()));
            count += 1;
        }
        self.rows = rows;
        self.count = count;
        self.asks = false;
        if self.selected_ix().is_none() {
            self.selected = self.rows.iter().find_map(|row| match row {
                Row::Command(entry) => Some(entry.id),
                Row::Day(_) => None,
            });
        }
        cx.notify();
    }

    fn selected_ix(&self) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| matches!(row, Row::Command(entry) if Some(entry.id) == self.selected))
    }

    fn step(&mut self, is_down: bool, cx: &mut Context<Self>) {
        let Some(from) = self.selected_ix() else {
            return;
        };
        let id = |ix: usize| match self.rows.get(ix) {
            Some(Row::Command(entry)) => Some((ix, entry.id)),
            _ => None,
        };
        // Over the headings.
        let next = if is_down {
            (from + 1..self.rows.len()).find_map(id)
        } else {
            (0..from).rev().find_map(id)
        };
        if let Some((ix, id)) = next {
            self.selected = Some(id);
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn render_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let choice = |label: &'static str, is_chosen, change: fn(&mut Self)| {
            let pick = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                change(this);
                this.find(cx);
            });
            (
                SharedString::from(label),
                is_chosen,
                Box::new(pick) as OnPick,
            )
        };
        let ends = [
            choice("All", !self.only_failed, |this| this.only_failed = false),
            choice("Failed", self.only_failed, |this| this.only_failed = true),
        ];
        let places = [
            choice("This repository", !self.shows_all, |this| {
                this.shows_all = false;
            }),
            choice("Everywhere", self.shows_all, |this| this.shows_all = true),
        ];
        h_flex()
            .gap_2()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.filter)
                        .h(theme::FILTER_HEIGHT)
                        .prefix(Icon::new(IconName::Search).small())
                        .cleanable(true),
                ),
            )
            .child(controls::segments(ends, cx))
            .when(self.repository.is_some(), |bar| {
                bar.child(controls::segments(places, cx))
            })
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme();
        let muted = colors.muted_foreground;
        let rows = self.rows[range].iter().map(|row| match row {
            Row::Day(day) => h_flex()
                .h(theme::file_row_height())
                .px_2()
                .items_end()
                .pb_1()
                .text_size(theme::SMALL_TEXT)
                .text_color(muted)
                .child(day.clone())
                .into_any_element(),
            Row::Command(entry) => {
                let id = entry.id;
                let place = self.shows_all.then(|| folder_name(&entry.repository));
                h_flex()
                    .id(SharedString::from(format!("command {id}")))
                    .w_full()
                    .h(theme::file_row_height())
                    .px_2()
                    .gap_3()
                    .text_sm()
                    .map(|row| selected(row, self.selected == Some(id), cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.selected = Some(id);
                        this.focus.focus(window, cx);
                        cx.notify();
                    }))
                    .child(mark(entry, cx))
                    .child(
                        div()
                            .flex_none()
                            .max_w_1_2()
                            .truncate()
                            .child(entry.title.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(colors.mono_font_family.clone())
                            .font_features(theme::plain_letters())
                            .text_size(theme::SMALL_TEXT)
                            .text_color(muted)
                            .child(beginning(&entry.command)),
                    )
                    .children(place.map(|place| {
                        div()
                            .flex_none()
                            .max_w(theme::AUTHOR_WIDTH)
                            .truncate()
                            .text_color(muted)
                            .child(place)
                    }))
                    .child(
                        div()
                            .flex_none()
                            .w(theme::HASH_WIDTH)
                            .text_right()
                            .text_color(muted)
                            .child(entry.duration().map(took).unwrap_or_default()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(theme::RANK_WIDTH)
                            .text_right()
                            .text_color(muted)
                            .child(time::clock(entry.time, entry.offset)),
                    )
                    .into_any_element()
            }
        });
        rows.collect()
    }

    /// All about the selected command. It keeps its height, so the list does not jump.
    fn render_details(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let entry = self.selected_ix().and_then(|ix| self.rows.get(ix));
        let colors = cx.theme();
        let (muted, mono) = (colors.muted_foreground, colors.mono_font_family.clone());
        v_flex()
            .flex_none()
            .h(theme::COMMAND_DETAILS_HEIGHT)
            .pt_3()
            .gap_2()
            .border_t_1()
            .border_color(colors.border)
            .when_some(entry, |details, row| {
                let Row::Command(entry) = row else {
                    return details;
                };
                let when = time::moment(entry.time, entry.offset);
                let about = format!("{}, {when}", ended(entry, cx));
                let command = entry.command.clone();
                let has_command = !command.is_empty();
                let shown = if has_command {
                    command.clone()
                } else {
                    "RGit has moved the branches and files back by itself.".into()
                };
                details
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div().truncate().font_medium().child(entry.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(theme::SMALL_TEXT)
                                            .text_color(muted)
                                            .child(format!(
                                                "{about}, {}",
                                                entry.repository.display()
                                            )),
                                    ),
                            )
                            .child(
                                controls::action("copy command")
                                    .icon(IconName::Copy)
                                    .label("Copy command")
                                    .disabled(!has_command)
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            command.clone(),
                                        ));
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .rounded(colors.radius)
                            .bg(colors.muted)
                            .child(
                                v_flex()
                                    // Another command begins at its top.
                                    .id(SharedString::from(format!("said {}", entry.id)))
                                    .size_full()
                                    .p_2()
                                    .gap_2()
                                    .overflow_y_scroll()
                                    .font_family(mono)
                                    .font_features(theme::plain_letters())
                                    .text_size(theme::SMALL_TEXT)
                                    .child(div().w_full().child(shown))
                                    .when(!entry.said.is_empty(), |text| {
                                        text.child(
                                            div()
                                                .w_full()
                                                .text_color(muted)
                                                .child(entry.said.clone()),
                                        )
                                    }),
                            ),
                    )
            })
    }

    fn render_end(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let count = match self.count {
            1 => "1 command".to_owned(),
            count => format!("{count} commands"),
        };
        let place = if self.shows_all {
            "of all repositories"
        } else {
            "of this repository"
        };
        let is_empty = match self.path() {
            Some(_) => self.rows.is_empty(),
            None => commands::all(cx).is_empty(),
        };
        h_flex()
            .flex_none()
            .h(theme::CONTROL_HEIGHT)
            .gap_2()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(div().flex_1().child(if self.asks {
                format!("Forget the whole command history {place}?")
            } else {
                count
            }))
            .when(self.asks, |line| {
                line.child(
                    controls::tool("keep history")
                        .label("Keep")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.asks = false;
                            cx.notify();
                        })),
                )
                .child(
                    controls::action("clear history")
                        .text_color(cx.theme().danger)
                        .label("Clear history")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let path = this.path().cloned();
                            this.asks = false;
                            commands::clear(path.as_deref(), cx);
                        })),
                )
            })
            .when(!self.asks, |line| {
                line.child(
                    controls::tool("ask to clear")
                        .label("Clear history…")
                        .disabled(is_empty)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.asks = true;
                            cx.notify();
                        })),
                )
            })
    }
}

/// How it ended, as a sign. Colour is never the only difference.
fn mark(entry: &Entry, cx: &App) -> impl IntoElement + use<> {
    let colors = cx.theme();
    let (icon, color): (IconName, Hsla) = match entry.end {
        Some(End::Done) => (IconName::Check, colors.success),
        Some(End::Failed) => (IconName::X, colors.danger),
        Some(End::Paused) => (IconName::Pause, colors.link),
        None if commands::is_running(entry.id, cx) => (IconName::CircleDashed, colors.link),
        None => (IconName::Minus, colors.muted_foreground),
    };
    Icon::new(icon).small().flex_none().text_color(color)
}

fn ended(entry: &Entry, cx: &App) -> String {
    let word = match entry.end {
        Some(End::Done) => "Done",
        Some(End::Failed) => "Failed",
        Some(End::Paused) => "Stopped for a decision",
        None if commands::is_running(entry.id, cx) => return "Still running".into(),
        None => return "The end is unknown, because the tab or RGit was closed first".into(),
    };
    match entry.duration() {
        Some(duration) => format!("{word} after {}", took(duration)),
        None => word.into(),
    }
}

/// As much as a row can show. Shaping a text of thousands of files would take its time.
fn beginning(command: &str) -> String {
    let line = command.lines().next().unwrap_or_default();
    line.chars().take(300).collect()
}

/// `40 ms`, `1.4 s` and `2 m 5 s`.
pub fn took(duration: Duration) -> String {
    let millis = duration.as_millis();
    match millis {
        0..100 => format!("{millis} ms"),
        100..60_000 => format!("{}.{} s", millis / 1000, millis % 1000 / 100),
        _ => format!("{} m {} s", millis / 60_000, millis % 60_000 / 1000),
    }
}

impl Render for CommandHistory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_empty = self.rows.is_empty();
        let nothing = if self.filter.read(cx).value().is_empty() && !self.only_failed {
            "Everything RGit does to a repository will be listed here."
        } else {
            "No such command"
        };
        v_flex()
            .h(theme::HISTORY_DIALOG_HEIGHT)
            .gap_3()
            .key_context("CommandHistory")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(false, cx)))
            .child(self.render_bar(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .when(is_empty, |place| {
                        place.child(
                            h_flex()
                                .size_full()
                                .justify_center()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(nothing),
                        )
                    })
                    .when(!is_empty, |place| {
                        place
                            .child(
                                uniform_list(
                                    "commands",
                                    self.rows.len(),
                                    cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
                                )
                                .track_scroll(&self.scroll)
                                .size_full(),
                            )
                            .vertical_scrollbar(&self.scroll)
                    }),
            )
            .child(self.render_details(cx))
            .child(self.render_end(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duration_is_as_exact_as_it_matters() {
        let took = |millis| took(Duration::from_millis(millis));
        assert_eq!(
            [took(40), took(1430), took(125_000)],
            ["40 ms", "1.4 s", "2 m 5 s"]
        );
    }
}
