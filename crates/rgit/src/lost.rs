//! What nothing leads to any more, to look at it and to bring it back.

use std::{ops::Range, rc::Rc, sync::Arc};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _,
    UniformListScrollHandle, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        button::ButtonVariants as _,
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        spinner::Spinner,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use rgit_core::{Comparison, FileDiff, LineKind, Lost, ObjectId, Operation, Stop};

use crate::{
    actions::{OpenSelected, Perform, SelectNext, SelectPrevious},
    controls,
    dialogs::{self, Field, Questions},
    diff::colored,
    files::selected,
    project::Project,
    repository::{Repository, RepositoryEvent},
    syntax::Language,
    theme, time,
};

/// Lines and rows of the list take these keys, also while something is typed.
pub const KEYS: &str = "Lost";
/// Files of a commit that are shown.
const FILES: usize = 200;
/// Lines of a commit that are shown.
const LINES: usize = 5_000;

/// A row of what a commit has changed.
enum Row {
    File(SharedString),
    Line {
        kind: LineKind,
        number: Option<u32>,
        text: Box<str>,
        language: Option<Language>,
    },
    Gap,
}

pub struct LostView {
    repository: Entity<Repository>,
    project: WeakEntity<Project>,
    filter: Entity<InputState>,
    all: Vec<Arc<Lost>>,
    /// Those that fit what was typed.
    rows: Vec<Arc<Lost>>,
    chosen: Option<ObjectId>,
    problem: Option<SharedString>,
    /// All objects were looked through, not only the logs.
    is_deep: bool,
    /// Ends the long look. It also ends when the window is closed.
    stop: Option<Stop>,
    reading: Option<Task<()>>,
    changes: Option<(ObjectId, Rc<Vec<Row>>)>,
    reading_changes: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    changes_scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl Drop for LostView {
    fn drop(&mut self) {
        self.end();
    }
}

pub fn open(repository: Entity<Repository>, window: &mut Window, cx: &mut Context<Project>) {
    if window.has_active_dialog(cx) {
        return;
    }
    let project = cx.weak_entity();
    let view = cx.new(|cx| LostView::new(repository, project, window, cx));
    let filter = view.read(cx).filter.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Find lost commits")
            .w(theme::HISTORY_DIALOG_WIDTH)
            .child(view.clone())
    });
    filter.update(cx, |filter, cx| filter.focus(window, cx));
}

/// What has happened, in words instead of those of the log.
fn how(lost: &Lost) -> String {
    let Some(left) = &lost.left else {
        return if lost.is_stash {
            "Deleted stash".into()
        } else {
            "Not in any log".into()
        };
    };
    if let Some(branch) = left.branch() {
        return format!("Was on {branch}");
    }
    let said = &left.how;
    let begins = |word: &str| said.starts_with(word);
    let told = if begins("reset:") {
        "Left by a reset"
    } else if begins("commit (amend)") {
        "Before an amend"
    } else if begins("rebase") {
        "Before a rebase"
    } else if begins("pull") {
        "Before a pull"
    } else if begins("merge") {
        "Before a merge"
    } else if begins("checkout:") {
        "Was checked out"
    } else if begins("fetch") || begins("update by push") {
        "Replaced on the server"
    } else {
        return said.clone();
    };
    told.into()
}

fn title(lost: &Lost) -> &str {
    let summary = &lost.summary;
    if lost.is_stash {
        // "On main: what the user wrote"
        summary.split_once(": ").map_or(summary, |(_, title)| title)
    } else {
        summary
    }
}

fn rows_of(files: Vec<(String, FileDiff)>) -> Vec<Row> {
    let mut rows = Vec::new();
    for (path, diff) in files {
        let language = Language::of(&path);
        rows.push(Row::File(path.into()));
        for (ix, hunk) in diff.hunks.into_iter().enumerate() {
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
        if rows.len() > LINES {
            rows.truncate(LINES);
            break;
        }
    }
    rows
}

impl LostView {
    fn new(
        repository: Entity<Repository>,
        project: WeakEntity<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("A message, an author or a hash"));
        let subscriptions = [
            cx.subscribe(&filter, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.sift(cx);
                }
            }),
            // What was brought back is not lost any more, and an undo loses it again.
            cx.subscribe(&repository, |this, _, event, cx| {
                if matches!(event, RepositoryEvent::Performed { .. }) {
                    this.read(this.is_deep, cx);
                }
            }),
        ];
        let mut this = Self {
            repository,
            project,
            filter,
            all: Vec::new(),
            rows: Vec::new(),
            chosen: None,
            problem: None,
            is_deep: false,
            stop: None,
            reading: None,
            changes: None,
            reading_changes: None,
            scroll: UniformListScrollHandle::new(),
            changes_scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.read(false, cx);
        this
    }

    fn end(&mut self) {
        if let Some(stop) = self.stop.take() {
            // It waits for another process.
            std::thread::spawn(move || stop.stop());
        }
    }

    fn read(&mut self, deep: bool, cx: &mut Context<Self>) {
        self.end();
        let repository = self.repository.read(cx);
        let read = if deep {
            let stop = Stop::default();
            self.stop = Some(stop.clone());
            repository.read(move |repo| repo.lost_anywhere(&stop), cx)
        } else {
            repository.read(|repo| repo.lost().map(Some), cx)
        };
        self.reading = Some(cx.spawn(async move |this, cx| {
            let lost = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                this.stop = None;
                match lost {
                    Ok(Some(lost)) => {
                        this.is_deep = deep;
                        this.problem = None;
                        this.all = lost.into_iter().map(Arc::new).collect();
                    }
                    // It was stopped. What was there stays.
                    Ok(None) => {}
                    Err(error) => this.problem = Some(error.to_string().into()),
                }
                this.sift(cx);
            });
        }));
        cx.notify();
    }

    fn sift(&mut self, cx: &mut Context<Self>) {
        let text = self.filter.read(cx).value().trim().to_lowercase();
        let fits = |lost: &&Arc<Lost>| {
            text.is_empty()
                || lost.summary.to_lowercase().contains(&text)
                || lost.author.to_lowercase().contains(&text)
                || how(lost).to_lowercase().contains(&text)
                || lost.id.to_string().starts_with(&text)
        };
        self.rows = self.all.iter().filter(fits).cloned().collect();
        if self.chosen_ix().is_none() {
            self.chosen = self.rows.first().map(|lost| lost.id);
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        self.read_changes(cx);
        cx.notify();
    }

    fn chosen_ix(&self) -> Option<usize> {
        self.rows
            .iter()
            .position(|lost| Some(lost.id) == self.chosen)
    }

    fn lost(&self) -> Option<&Arc<Lost>> {
        self.rows.get(self.chosen_ix()?)
    }

    fn step(&mut self, is_down: bool, cx: &mut Context<Self>) {
        let count = self.rows.len();
        if count == 0 {
            return;
        }
        let step = if is_down { 1 } else { count - 1 };
        let ix = self.chosen_ix().map_or(0, |ix| (ix + step) % count);
        self.chosen = self.rows.get(ix).map(|lost| lost.id);
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        self.read_changes(cx);
        cx.notify();
    }

    fn read_changes(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.chosen else {
            self.changes = None;
            self.reading_changes = None;
            return;
        };
        if self.changes.as_ref().is_some_and(|(of, _)| *of == id) {
            self.reading_changes = None;
            return;
        }
        let repository = self.repository.read(cx);
        let read = repository.read(move |repo| repo.sketch(Comparison::Commit(id), FILES), cx);
        let read = cx.background_spawn(async move { read.await.map(rows_of) });
        // The last one stays until this one is there.
        self.reading_changes = Some(cx.spawn(async move |this, cx| {
            let rows = read.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.reading_changes = None;
                this.changes = Some((id, Rc::new(rows)));
                this.changes_scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            });
        }));
    }

    fn perform(&self, operation: Operation, window: &mut Window, cx: &mut App) {
        let _ = self.project.update(cx, |project, cx| {
            project.perform(&Perform(operation), window, cx);
        });
    }

    /// The main thing to do with it: a branch, or the list of stashes.
    fn bring_back(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lost) = self.lost().cloned() else {
            return;
        };
        if lost.is_stash {
            let store = Operation::StoreStash {
                id: lost.id,
                message: lost.summary.clone(),
            };
            return self.perform(store, window, cx);
        }
        let refs = self.repository.read(cx).refs();
        let is_free = |name: &&str| {
            refs.is_none_or(|refs| refs.branches.iter().all(|one| *one.name != **name))
        };
        let old = lost.left.as_ref().and_then(|left| left.branch());
        let name = old.filter(is_free).unwrap_or_default().to_owned();
        let view = cx.entity();
        dialogs::ask(
            "Bring back as a branch",
            "Create branch",
            Questions {
                fields: vec![Field::new("Name", "feature/name", name)],
                option: Some(("Switch to it", false)),
                ..Questions::default()
            },
            move |answers, window, cx| {
                let create = Operation::CreateBranch {
                    name: crate::project::branch_name(answers)?,
                    at: lost.id,
                    switch: answers.option,
                };
                view.update(cx, |this, cx| this.perform(create, window, cx));
                Ok(())
            },
            window,
            cx,
        );
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme();
        let muted = colors.muted_foreground;
        let small = || div().text_size(theme::SMALL_TEXT).text_color(muted);
        let rows = range.filter_map(|ix| {
            let lost = self.rows.get(ix)?;
            let id = lost.id;
            let time = lost.left.as_ref().map_or(lost.time, |left| left.time);
            let more = match lost.commits {
                1 => String::new(),
                count => format!("{count} commits"),
            };
            let icon = if lost.is_stash {
                IconName::Archive
            } else {
                IconName::GitCommitHorizontal
            };
            let row = v_flex()
                .id(SharedString::from(format!("lost {id}")))
                .test_support()
                .w_full()
                .h(theme::LOST_ROW_HEIGHT)
                .justify_center()
                .px_2()
                .cursor_pointer()
                .map(|row| selected(row, self.chosen == Some(id), cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.chosen = Some(id);
                    this.read_changes(cx);
                    cx.notify();
                }))
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(Icon::new(icon).small().flex_none().text_color(muted))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(title(lost).to_owned()),
                        )
                        .child(small().flex_none().child(more)),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .pl_6()
                        .child(small().flex_1().min_w_0().truncate().child(how(lost)))
                        .child(small().flex_none().child(time::ago(time))),
                );
            Some(row.into_any_element())
        });
        rows.collect()
    }

    fn render_changes(rows: &[Row], range: Range<usize>, cx: &App) -> Vec<AnyElement> {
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

    fn render_chosen(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lost = self.lost().cloned();
        let muted = cx.theme().muted_foreground;
        let changes = self.changes.as_ref().map(|(_, rows)| rows.clone());
        let place = v_flex().flex_1().min_w_0().h_full().gap_2();
        let Some(lost) = lost else {
            return place;
        };
        let id = lost.id;
        let is_merge = lost.parents.len() > 1;
        let about = format!(
            "{}, {}, {}",
            id.to_hex_with_len(7),
            lost.author,
            time::ago(lost.time)
        );
        let pick = Operation::CherryPick {
            commit: id,
            is_merge,
        };
        // A stash that was popped with other files is a merge, but nothing to pick.
        let is_paused = self.repository.read(cx).progress().is_some();
        let label = if lost.is_stash {
            "Put back on the list of stashes"
        } else {
            "Bring back as a branch…"
        };
        place
            .child(
                v_flex()
                    .flex_none()
                    .child(
                        div()
                            .truncate()
                            .font_medium()
                            .child(title(&lost).to_owned()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(muted)
                            .child(about),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(
                        controls::action("bring back")
                            .primary()
                            .label(label)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.bring_back(window, cx);
                            })),
                    )
                    .when(!lost.is_stash, |line| {
                        line.child(
                            controls::action("pick lost")
                                .label("Cherry-pick")
                                .disabled(is_paused)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    // It may stop at conflicts, and they are behind this window.
                                    window.close_dialog(cx);
                                    this.perform(pick.clone(), window, cx);
                                })),
                        )
                    })
                    .child(
                        controls::icon("copy lost")
                            .icon(IconName::Copy)
                            .tooltip("Copy the hash")
                            .on_click(move |_, _, cx| {
                                let hash = ClipboardItem::new_string(id.to_string());
                                cx.write_to_clipboard(hash);
                            }),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .overflow_hidden()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(cx.theme().mono_font_size)
                    .children(changes.map(|rows| {
                        let count = rows.len();
                        uniform_list("lost changes", count, move |range, _, cx| {
                            Self::render_changes(&rows, range, cx)
                        })
                        .track_scroll(&self.changes_scroll)
                        .size_full()
                    }))
                    .vertical_scrollbar(&self.changes_scroll),
            )
    }

    /// What is said when there are no rows.
    fn note(&self) -> Option<SharedString> {
        if let Some(problem) = &self.problem {
            return Some(problem.clone());
        }
        if !self.rows.is_empty() {
            return None;
        }
        Some(match (self.reading.is_some(), self.all.is_empty()) {
            (true, _) => "Looking…".into(),
            (false, false) => "Nothing here fits".into(),
            (false, true) if self.is_deep => "Nothing is lost".into(),
            (false, true) => "The logs know of nothing. Deleted stashes need a deeper look".into(),
        })
    }

    fn render_end(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let is_looking = self.stop.is_some();
        let text = if is_looking {
            "Looking through everything Git has kept. In a big repository this takes a while."
        } else {
            "Git deletes what is lost after some time, usually 30 to 90 days."
        };
        h_flex()
            .flex_none()
            .h(theme::CONTROL_HEIGHT)
            .gap_3()
            .text_size(theme::SMALL_TEXT)
            .text_color(cx.theme().muted_foreground)
            .when(is_looking, |line| line.child(Spinner::new().small()))
            .child(div().flex_1().min_w_0().truncate().child(text))
            .child(if is_looking {
                controls::action("stop looking")
                    .label("Stop")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.end();
                        cx.notify();
                    }))
            } else {
                controls::action("look deeper")
                    .label(if self.is_deep {
                        "Look again"
                    } else {
                        "Look deeper"
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.read(true, cx)))
            })
    }
}

impl Render for LostView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let note = self.note();
        let muted = cx.theme().muted_foreground;
        v_flex()
            .h(theme::HISTORY_DIALOG_HEIGHT)
            .gap_3()
            .font_features(theme::plain_letters())
            .key_context(KEYS)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &OpenSelected, window, cx| {
                this.bring_back(window, cx);
            }))
            .child(
                Input::new(&self.filter)
                    .flex_none()
                    .h(theme::FILTER_HEIGHT)
                    .prefix(Icon::new(IconName::Search).small())
                    .cleanable(true),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_4()
                    .when_some(note.clone(), |place, note| {
                        place.child(
                            h_flex()
                                .size_full()
                                .justify_center()
                                .text_sm()
                                .text_color(muted)
                                .child(note),
                        )
                    })
                    .when(note.is_none(), |place| {
                        place
                            .child(
                                div()
                                    .relative()
                                    .flex_none()
                                    .w(theme::LOST_LIST_WIDTH)
                                    .h_full()
                                    .child(
                                        uniform_list(
                                            "lost",
                                            self.rows.len(),
                                            cx.processor(|this, range, _, cx| {
                                                this.render_rows(range, cx)
                                            }),
                                        )
                                        .track_scroll(&self.scroll)
                                        .size_full(),
                                    )
                                    .vertical_scrollbar(&self.scroll),
                            )
                            .child(self.render_chosen(cx))
                    }),
            )
            .child(self.render_end(cx))
    }
}
