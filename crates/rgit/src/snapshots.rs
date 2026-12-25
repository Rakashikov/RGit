//! The uncommitted files as they were at some time, to bring them back.

use std::{ops::Range, rc::Rc, sync::Arc};

use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _,
    UniformListScrollHandle, WeakEntity, Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        button::ButtonVariants as _,
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div, fill, point,
    prelude::FluentBuilder as _,
    uniform_list,
};
use rgit_core::{FileDiff, ObjectId, Operation, Snapshot};

use crate::{
    actions::{OpenSelected, Perform, SelectNext, SelectPrevious},
    controls,
    files::{files, selected},
    lost::KEYS,
    motion,
    patch::{self, Row, rows_of},
    project::Project,
    repository::{Repository, RepositoryEvent},
    session, theme, time,
};

/// What bringing a copy back would change, for one of them.
struct Changes {
    /// When the copy was made. The same content may be there twice.
    time: i64,
    tree: ObjectId,
    /// Without those that the filter hides.
    paths: Vec<String>,
    rows: Rc<Vec<Row>>,
    /// The files or the filter are others by now. It stays until the new ones are there.
    is_stale: bool,
}

pub struct SnapshotView {
    repository: Entity<Repository>,
    project: WeakEntity<Project>,
    filter: Entity<InputState>,
    all: Vec<Arc<Snapshot>>,
    rows: Vec<Arc<Snapshot>>,
    /// By its time.
    chosen: Option<i64>,
    problem: Option<SharedString>,
    reading: Option<Task<()>>,
    changes: Option<Changes>,
    reading_changes: Option<Task<()>>,
    /// Why the chosen copy cannot be shown, and which one it is.
    trouble: Option<(i64, SharedString)>,
    entrance: motion::Entrance<Option<i64>>,
    scroll: UniformListScrollHandle,
    changes_scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 2],
}

/// Opens the list, for one file if there is a `path`.
pub fn open(
    repository: Entity<Repository>,
    path: Option<&str>,
    window: &mut Window,
    cx: &mut Context<Project>,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    let project = cx.weak_entity();
    let path = path.unwrap_or_default().to_owned();
    let view = cx.new(|cx| SnapshotView::new(repository, project, path, window, cx));
    let filter = view.read(cx).filter.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Earlier versions of local changes")
            .w(theme::HISTORY_DIALOG_WIDTH)
            .child(view.clone())
    });
    filter.update(cx, |filter, cx| filter.focus(window, cx));
}

/// `Today, 14:05`
fn moment(at: i64) -> String {
    let offset = rgit_core::local_offset();
    let day = time::local_day(at, offset);
    let today = time::local_day(time::now(), offset);
    format!("{}, {}", time::heading(day, today), time::clock(at, offset))
}

/// A copy on the line of time, like a commit in the graph. The newest one is at the top.
fn mark(is_first: bool, is_last: bool, is_chosen: bool, cx: &App) -> impl IntoElement + use<> {
    let (color, back) = (theme::branch(0), cx.theme().background);
    let line = cx.theme().input;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let at = bounds.center();
            let half = theme::HAIRLINE / 2.;
            let top = if is_first { at.y } else { bounds.top() };
            let bottom = if is_last { at.y } else { bounds.bottom() };
            let way = Bounds::from_corners(point(at.x - half, top), point(at.x + half, bottom));
            window.paint_quad(fill(way, line));
            let radius = theme::NODE_RADIUS;
            let dot = Bounds::from_corners(
                point(at.x - radius, at.y - radius),
                point(at.x + radius, at.y + radius),
            );
            window.paint_quad(
                fill(dot, if is_chosen { color } else { back })
                    .corner_radii(radius)
                    .border_widths(theme::HAIRLINE)
                    .border_color(color),
            );
        },
    )
    .flex_none()
    .w(theme::LANE_WIDTH)
    .h_full()
}

impl SnapshotView {
    fn new(
        repository: Entity<Repository>,
        project: WeakEntity<Project>,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("A file or a branch")
                .default_value(path)
        });
        let subscriptions = [
            cx.subscribe(&filter, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.outdate();
                    this.sift(cx);
                }
            }),
            cx.subscribe(&repository, |this, _, event, cx| {
                if matches!(event, RepositoryEvent::Performed { .. }) {
                    this.outdate();
                    this.read_changes(cx);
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
            reading: None,
            changes: None,
            reading_changes: None,
            trouble: None,
            entrance: motion::Entrance::default(),
            scroll: UniformListScrollHandle::new(),
            changes_scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.read(cx);
        this
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let repository = self.repository.read(cx);
        let read = repository.read(|repo| Ok(repo.snapshots()), cx);
        self.reading = Some(cx.spawn(async move |this, cx| {
            let found = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match found {
                    Ok(found) => this.all = found.into_iter().map(Arc::new).collect(),
                    Err(error) => this.problem = Some(error.to_string().into()),
                }
                this.sift(cx);
            });
        }));
    }

    fn outdate(&mut self) {
        if let Some(changes) = &mut self.changes {
            changes.is_stale = true;
        }
    }

    fn wanted(&self, cx: &App) -> String {
        self.filter.read(cx).value().trim().to_lowercase()
    }

    fn sift(&mut self, cx: &mut Context<Self>) {
        let text = self.wanted(cx);
        let fits = |one: &&Arc<Snapshot>| {
            text.is_empty()
                || one.branch.to_lowercase().contains(&text)
                || one
                    .files
                    .iter()
                    .any(|path| path.to_lowercase().contains(&text))
        };
        self.rows = self.all.iter().filter(fits).cloned().collect();
        if self.chosen_ix().is_none() {
            self.chosen = self.rows.first().map(|one| one.time);
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        self.read_changes(cx);
        cx.notify();
    }

    fn chosen_ix(&self) -> Option<usize> {
        self.rows
            .iter()
            .position(|one| Some(one.time) == self.chosen)
    }

    fn step(&mut self, is_down: bool, cx: &mut Context<Self>) {
        let count = self.rows.len();
        if count == 0 {
            return;
        }
        let step = if is_down { 1 } else { count - 1 };
        let ix = self.chosen_ix().map_or(0, |ix| (ix + step) % count);
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        self.choose(self.rows[ix].time, cx);
    }

    fn choose(&mut self, time: i64, cx: &mut Context<Self>) {
        self.chosen = Some(time);
        self.read_changes(cx);
        cx.notify();
    }

    fn read_changes(&mut self, cx: &mut Context<Self>) {
        let Some(chosen) = self.chosen_ix().map(|ix| self.rows[ix].clone()) else {
            self.changes = None;
            self.reading_changes = None;
            return;
        };
        let is_known = |changes: &Changes| changes.time == chosen.time && !changes.is_stale;
        if self.changes.as_ref().is_some_and(is_known) {
            self.reading_changes = None;
            return;
        }
        let text = self.wanted(cx);
        let (time, tree) = (chosen.time, chosen.tree);
        let repository = self.repository.read(cx);
        let read = repository.read(move |repo| repo.changes_since(&chosen), cx);
        let read = cx.background_spawn(async move {
            let mut files: Vec<(String, FileDiff)> = read.await?;
            // Of a branch that was searched for all files are meant.
            let is_meant = |path: &str| path.to_lowercase().contains(&text);
            if files.iter().any(|(path, _)| is_meant(path)) {
                files.retain(|(path, _)| is_meant(path));
            }
            let paths = files.iter().map(|(path, _)| path.clone()).collect();
            rgit_core::Result::Ok((paths, rows_of(files)))
        });
        // The last one stays until this one is there.
        self.reading_changes = Some(cx.spawn(async move |this, cx| {
            let found: rgit_core::Result<_> = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading_changes = None;
                this.trouble = None;
                let is_other = this.changes.as_ref().is_none_or(|one| one.time != time);
                match found {
                    Ok((paths, rows)) => {
                        this.changes = Some(Changes {
                            time,
                            tree,
                            paths,
                            rows: Rc::new(rows),
                            is_stale: false,
                        });
                    }
                    // The other copies can still be good.
                    Err(error) => {
                        this.changes = None;
                        this.trouble = Some((time, error.to_string().into()));
                    }
                }
                if is_other {
                    this.changes_scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
                cx.notify();
            });
        }));
    }

    /// The files that would come back, for tests.
    pub fn paths(&self) -> &[String] {
        self.changes.as_ref().map_or(&[], |changes| &changes.paths)
    }

    fn bring_back(&self, only: Option<&str>, window: &mut Window, cx: &mut App) {
        let Some(changes) = self
            .changes
            .as_ref()
            .filter(|one| Some(one.time) == self.chosen && !one.is_stale)
        else {
            return;
        };
        let paths = match only {
            Some(path) => vec![path.to_owned()],
            None => changes.paths.clone(),
        };
        if paths.is_empty() {
            return;
        }
        let operation = Operation::BringBack {
            paths,
            tree: changes.tree,
        };
        let _ = self.project.update(cx, |project, cx| {
            project.perform(&Perform(operation), window, cx);
        });
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let small = || div().text_size(theme::SMALL_TEXT).text_color(muted);
        let rows = range.filter_map(|ix| {
            let one = self.rows.get(ix)?;
            let time = one.time;
            let names = one.files.iter().take(3).map(|path| {
                let name = path.rsplit('/').next().unwrap_or(path);
                name.to_owned()
            });
            let names = names.collect::<Vec<_>>().join(", ");
            let is_chosen = self.chosen == Some(time);
            let text = v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(div().flex_1().min_w_0().truncate().child(moment(one.time)))
                        .child(small().flex_none().child(files(one.count))),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(small().flex_1().min_w_0().truncate().child(names))
                        .child(small().flex_none().child(one.branch.clone())),
                );
            let row = h_flex()
                .id(SharedString::from(format!("snapshot {time}")))
                .test_support()
                .w_full()
                .h(theme::LOST_ROW_HEIGHT)
                .pr_2()
                .gap_2()
                .cursor_pointer()
                .map(|row| selected(row, is_chosen, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.choose(time, cx)))
                .child(mark(ix == 0, ix + 1 == self.rows.len(), is_chosen, cx))
                .child(text);
            Some(row.into_any_element())
        });
        rows.collect()
    }

    fn render_chosen(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let place = v_flex().flex_1().min_w_0().h_full().gap_2();
        let Some(chosen) = self.chosen_ix().map(|ix| self.rows[ix].clone()) else {
            return place;
        };
        let colors = cx.theme();
        let muted = colors.muted_foreground;
        let changes = self.changes.as_ref();
        let is_current = changes.is_some_and(|one| one.time == chosen.time && !one.is_stale);
        let trouble = self.trouble.as_ref();
        let trouble = trouble.filter(|(time, _)| *time == chosen.time);
        let count = self.paths().len();
        let label = match count {
            0 => "Bring back".to_owned(),
            count => format!("Bring back {}", files(count)),
        };
        let note = if let Some((_, trouble)) = trouble {
            trouble.clone()
        } else if is_current && count == 0 {
            "All of these files are the same now".into()
        } else {
            "Green lines come back, red lines go. Undo takes it back.".into()
        };
        let view = cx.entity();
        let rows = changes.filter(|_| count > 0).map(|one| one.rows.clone());
        place
            .child(
                v_flex()
                    .flex_none()
                    .child(div().truncate().font_medium().child(moment(chosen.time)))
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(muted)
                            .child(note),
                    ),
            )
            .child(
                h_flex().flex_none().child(
                    controls::action("bring back files")
                        .primary()
                        .label(label)
                        .disabled(!is_current || count == 0)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.bring_back(None, window, cx);
                        })),
                ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .rounded(colors.radius)
                    .border_1()
                    .border_color(colors.border)
                    .overflow_hidden()
                    .font_family(colors.mono_font_family.clone())
                    .text_size(colors.mono_font_size)
                    .children(rows.map(|rows| {
                        let list =
                            uniform_list("snapshot changes", rows.len(), move |range, _, cx| {
                                let button = |path: &SharedString| {
                                    if count < 2 {
                                        return None;
                                    }
                                    let (view, path) = (view.clone(), path.clone());
                                    let id = SharedString::from(format!("bring back {path}"));
                                    let button = controls::text(id, true, cx)
                                        .h_full()
                                        .label("Bring back")
                                        .on_click(move |_, window, cx| {
                                            // The project is changed while this view is only read.
                                            let path = path.clone();
                                            view.update(cx, |this, cx| {
                                                this.bring_back(Some(&path), window, cx);
                                            });
                                        });
                                    Some(button.into_any_element())
                                };
                                patch::render(&rows, range, button, cx)
                            })
                            .track_scroll(&self.changes_scroll)
                            .size_full();
                        self.entrance.page(div().size_full()).child(list)
                    }))
                    .vertical_scrollbar(&self.changes_scroll),
            )
    }

    /// What is said when there are no rows.
    fn note(&self, cx: &App) -> Option<SharedString> {
        if let Some(problem) = &self.problem {
            return Some(problem.clone());
        }
        if !self.rows.is_empty() {
            return None;
        }
        let minutes = session::settings(cx).snapshot_minutes;
        Some(match (self.reading.is_some(), self.all.is_empty()) {
            (true, _) => "Looking…".into(),
            (false, false) => "Nothing here fits".into(),
            (false, true) if minutes == 0 => {
                "RGit keeps no copies here. Turn them on in Settings, Git".into()
            }
            (false, true) => format!(
                "Nothing yet. RGit copies your local changes every {minutes} min while it is open"
            )
            .into(),
        })
    }
}

impl Render for SnapshotView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.changes.as_ref().map(|changes| changes.time);
        self.entrance.update(shown, window, cx);
        let note = self.note(cx);
        let muted = cx.theme().muted_foreground;
        v_flex()
            .h(theme::HISTORY_DIALOG_HEIGHT)
            .gap_3()
            .font_features(theme::plain_letters())
            .key_context(KEYS)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &OpenSelected, window, cx| {
                this.bring_back(None, window, cx);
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
                                            "snapshots",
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
            .child(
                div()
                    .flex_none()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(muted)
                    .child(
                        "Copies stay on this computer for 7 days. Ignored files and files over \
                         10 MB are not copied.",
                    ),
            )
    }
}
