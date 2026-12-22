//! The files of the selected commit, or the next commit and what goes into it.

use std::{cell::Cell, ops::Range, rc::Rc, time::Instant};

use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, ClipboardItem, Context, Entity,
    EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Pixels,
    Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TestSupportExt as _, UniformListScrollHandle, Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputState, Textarea, TextareaState},
        menu::ContextMenuExt as _,
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use rgit_core::{
    Change, Comparison, Counts, Details, FileChange, FileStatus, ObjectId, Operation, Progress,
    Side,
};
use rgit_hosting::{Checks, Request};

use crate::{
    actions::{
        Ask, Commit, CommitAndPush, LIST, OnRequest, OpenFile, OpenPage, Page, Perform, Question,
        RequestStep, SelectNext, SelectPrevious, ShowFile, ToggleFile,
    },
    controls,
    diff::{FileView, Target},
    motion,
    repository::{Repository, RepositoryEvent},
    theme, time,
};

/// How long the title of another commit needs to come in.
const APPEAR: std::time::Duration = std::time::Duration::from_millis(320);

pub struct FilePanel {
    repository: Entity<Repository>,
    showing: Showing,
    /// What the user has asked for. It is read first and then shown in one go, so that nothing
    /// appears in parts.
    wanted: Showing,
    details: Option<Details>,
    rows: Rc<Vec<Row>>,
    selected: Option<String>,
    subject: Entity<InputState>,
    body: Entity<TextareaState>,
    amend: bool,
    /// The commit that runs now is followed by a push.
    push_after: bool,
    is_merging: bool,
    /// The message Git suggested. It leaves with the merge, unless it was changed.
    prepared: Option<String>,
    reading: Option<Task<()>>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// How high the text about the commit is, and how much of it has opened.
    about_height: Rc<Cell<Pixels>>,
    about_open: f32,
    drawn: Instant,
    _subscriptions: [Subscription; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Showing {
    Working,
    Commit(ObjectId),
    /// Two commits, with the names the user chose them by.
    Between {
        from: (ObjectId, SharedString),
        to: (ObjectId, SharedString),
    },
    /// A pull request, from where its branch began to its newest commit.
    Request {
        request: Box<Request>,
        checks: Checks,
        base: ObjectId,
        head: ObjectId,
        /// What its service calls it, and the service.
        words: (&'static str, &'static str),
    },
}

impl Showing {
    pub fn comparison(&self) -> Comparison {
        match self {
            Self::Working => Comparison::Working,
            Self::Commit(id) => Comparison::Commit(*id),
            Self::Between { from, to } => Comparison::Between(from.0, to.0),
            Self::Request { base, head, .. } => Comparison::Between(*base, *head),
        }
    }
}

pub enum FilesEvent {
    /// Show this file, or nothing.
    Selected(Option<Target>),
    /// Go to this commit in the history.
    Reveal(ObjectId),
    Push,
}

impl EventEmitter<FilesEvent> for FilePanel {}

/// One file, whichever comparison it comes from.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub path: String,
    pub from: Option<String>,
    pub change: Change,
    pub counts: Option<Counts>,
    pub staged: Staged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Staged {
    No,
    Partly,
    Yes,
}

impl Row {
    fn working(file: &FileStatus) -> Self {
        Self {
            path: file.name(),
            from: file.from.as_ref().map(ToString::to_string),
            change: file.change(),
            counts: file.counts,
            staged: match (file.staged, file.unstaged) {
                (Some(_), None) => Staged::Yes,
                (Some(_), Some(_)) => Staged::Partly,
                (None, _) => Staged::No,
            },
        }
    }

    fn committed(file: FileChange) -> Self {
        Self {
            path: file.path,
            from: file.from,
            change: file.change,
            counts: file.counts,
            staged: Staged::Yes,
        }
    }

    fn paths(&self) -> Vec<String> {
        self.from.iter().chain([&self.path]).cloned().collect()
    }

    pub fn is_conflicted(&self) -> bool {
        self.change == Change::Conflicted
    }

    /// The name and the folder it is in.
    pub fn name(&self) -> (&str, &str) {
        match self.path.rsplit_once('/') {
            Some((folder, name)) => (name, folder),
            None => (&self.path, ""),
        }
    }
}

impl FilePanel {
    pub fn new(
        repository: Entity<Repository>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subject = cx.new(|cx| InputState::new(window, cx).placeholder("Commit message"));
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 6)
                .placeholder("Description (optional)")
        });
        let subscriptions = [
            cx.observe_in(&repository, window, |this, _, window, cx| {
                this.repository_changed(cx);
                this.prepare_message(window, cx);
            }),
            cx.subscribe_in(&repository, window, |this, _, event, window, cx| {
                this.performed(event, window, cx);
            }),
            cx.observe(&subject, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            repository,
            showing: Showing::Working,
            wanted: Showing::Working,
            details: None,
            rows: Rc::default(),
            selected: None,
            subject,
            body,
            amend: false,
            push_after: false,
            is_merging: false,
            prepared: None,
            reading: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            about_height: Rc::default(),
            about_open: 0.,
            drawn: Instant::now(),
            _subscriptions: subscriptions,
        };
        this.repository_changed(cx);
        this.prepare_message(window, cx);
        this
    }

    pub fn showing(&self) -> &Showing {
        &self.showing
    }

    pub fn rows(&self) -> &Rc<Vec<Row>> {
        &self.rows
    }

    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn subject(&self) -> &Entity<InputState> {
        &self.subject
    }

    pub fn show(&mut self, showing: Showing, cx: &mut Context<Self>) {
        if self.wanted == showing {
            return;
        }
        self.wanted = showing.clone();
        self.reading = None;
        if showing == Showing::Working {
            if self.showing == showing {
                return;
            }
            self.showing = showing;
            self.details = None;
            self.about_open = 0.;
            self.selected = None;
            self.repository_changed(cx);
            self.select_first(cx);
            return;
        }
        let comparison = showing.comparison();
        let read = self.repository.read(cx).read(
            move |repo| {
                let details = match comparison {
                    Comparison::Commit(id) => Some(repo.details(id)?),
                    _ => None,
                };
                Ok((details, repo.changes(comparison)?))
            },
            cx,
        );
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                let (details, changes) = result.unwrap_or_else(|error| {
                    tracing::warn!(%error, "could not read the commit");
                    (None, Vec::new())
                });
                this.showing = showing;
                this.details = details;
                this.rows = Rc::new(changes.into_iter().map(Row::committed).collect());
                this.select_first(cx);
            });
        }));
    }

    /// A merge arrives with a message of its own.
    fn prepare_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repository = self.repository.read(cx);
        let is_merging = repository.progress() == Some(Progress::Merge);
        if is_merging == std::mem::replace(&mut self.is_merging, is_merging) {
            return;
        }
        if !is_merging {
            let prepared = self.prepared.take();
            if prepared.is_some_and(|prepared| prepared == self.message(cx)) {
                self.write_message("", window, cx);
            }
            return;
        }
        let read = repository.read(|repo| Ok(repo.prepared_message()), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(message)) = read.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.is_merging && this.message(cx).is_empty() {
                    this.write_message(&message, window, cx);
                    this.prepared = Some(this.message(cx));
                }
            });
        })
        .detach();
    }

    fn write_message(&self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (subject, body) = message.split_once('\n').unwrap_or((message, ""));
        let (subject, body) = (subject.to_owned(), body.trim().to_owned());
        self.subject
            .update(cx, |input, cx| input.set_value(subject, window, cx));
        self.body
            .update(cx, |input, cx| input.set_value(body, window, cx));
    }

    fn repository_changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.showing != Showing::Working {
            return;
        }
        let repository = self.repository.read(cx);
        let files = repository.status().files.iter();
        // The box answers the click at once. Git confirms it a moment later.
        let mut rows: Vec<_> = files
            .map(|file| {
                let mut row = Row::working(file);
                match repository.pending(&row.path) {
                    Some(true) => row.staged = Staged::Yes,
                    Some(false) => row.staged = Staged::No,
                    None => {}
                }
                row
            })
            .collect();
        let is_pending = repository.is_pending();
        rows.sort_by(|a, b| {
            let key = |row: &Row| (!row.is_conflicted(), row.path.to_lowercase());
            key(a).cmp(&key(b))
        });
        // `git rm --cached` reports a file twice: deleted, and new.
        rows.dedup_by(|a, b| a.path == b.path);
        if *self.rows == rows {
            return;
        }
        let was_at = self.selected_ix();
        let is_conflicted = |rows: &[Row], ix: usize| rows.get(ix).is_some_and(Row::is_conflicted);
        let was_conflicted = was_at.is_some_and(|ix| is_conflicted(&self.rows, ix));
        self.rows = Rc::new(rows);
        let is_resolved = self
            .selected_ix()
            .is_some_and(|ix| was_conflicted && !is_conflicted(&self.rows, ix));
        // One conflict less: on to the next one. They stand first.
        if is_resolved && is_conflicted(&self.rows, 0) {
            return self.select_first(cx);
        }
        if self.selected_ix().is_none() {
            // The file was committed or discarded: go on with the one that took its place.
            let next = was_at.map(|ix| ix.min(self.rows.len().saturating_sub(1)));
            self.select(next.unwrap_or(0), cx);
        } else if !is_pending {
            self.announce(cx);
        }
    }

    fn performed(&mut self, event: &RepositoryEvent, window: &mut Window, cx: &mut Context<Self>) {
        let RepositoryEvent::Performed { operation, .. } = event else {
            if matches!(
                event,
                RepositoryEvent::Failed { .. } | RepositoryEvent::Paused { .. }
            ) {
                self.push_after = false;
            }
            return;
        };
        if matches!(
            **operation,
            Operation::Commit { .. } | Operation::Continue(_)
        ) {
            self.amend = false;
            self.write_message("", window, cx);
            if std::mem::take(&mut self.push_after) {
                cx.emit(FilesEvent::Push);
            }
        }
    }

    fn selected_ix(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows.iter().position(|row| row.path == *selected)
    }

    fn select_first(&mut self, cx: &mut Context<Self>) {
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.select(0, cx);
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = self.rows.get(ix).map(|row| row.path.clone());
        self.announce(cx);
    }

    pub fn select_path(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(ix) = self.rows.iter().position(|row| row.path == path) {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            self.select(ix, cx);
        }
    }

    fn announce(&mut self, cx: &mut Context<Self>) {
        let target = self.selected_ix().and_then(|ix| {
            let row = self.rows.get(ix)?;
            Some(Target {
                comparison: self.showing.comparison(),
                path: row.path.clone(),
                from: row.from.clone(),
                is_conflicted: row.is_conflicted(),
                is_new: match row.change {
                    Change::Untracked => true,
                    Change::Added => self.showing == Showing::Working,
                    _ => false,
                },
            })
        });
        cx.emit(FilesEvent::Selected(target));
        cx.notify();
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let ix = self
            .selected_ix()
            .map_or(0, |ix| ix.saturating_add_signed(delta).min(last));
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        self.select(ix, cx);
    }

    fn toggle(row: &Row, window: &mut Window, cx: &mut App) {
        let paths = row.paths();
        let operation = if row.staged == Staged::Yes {
            Operation::Unstage { paths }
        } else {
            Operation::Stage { paths }
        };
        window.dispatch_action(Box::new(Perform(operation)), cx);
    }

    fn toggle_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.showing == Showing::Working
            && let Some(row) = self.selected_ix().and_then(|ix| self.rows.get(ix))
        {
            Self::toggle(row, window, cx);
        }
    }

    fn message(&self, cx: &App) -> String {
        let subject = self.subject.read(cx).value();
        let body = self.body.read(cx).value();
        let message = format!("{}\n\n{}", subject.trim(), body.trim());
        message.trim().to_owned()
    }

    fn staged_count(&self) -> usize {
        let staged = self.rows.iter().filter(|row| row.staged != Staged::No);
        staged.count()
    }

    fn conflict_count(&self) -> usize {
        self.rows.iter().filter(|row| row.is_conflicted()).count()
    }

    /// `None` when there is nothing to commit, or nothing to call it.
    fn commit_operation(&self, cx: &App) -> Option<Operation> {
        let message = self.message(cx);
        let is_merge = self.repository.read(cx).progress() == Some(Progress::Merge);
        let has_files = !self.rows.is_empty() || self.amend || is_merge;
        if message.is_empty() || !has_files || self.conflict_count() > 0 {
            return None;
        }
        Some(Operation::Commit {
            message,
            amend: self.amend,
            all: self.staged_count() == 0 && !self.amend && !is_merge,
        })
    }

    pub fn commit(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.commit_operation(cx) {
            Some(operation) => {
                self.push_after = push;
                window.dispatch_action(Box::new(Perform(operation)), cx);
            }
            None => self.subject.update(cx, |input, cx| input.focus(window, cx)),
        }
    }

    fn set_amend(&mut self, amend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = amend;
        cx.notify();
        let head = self
            .repository
            .read(cx)
            .refs()
            .and_then(|refs| refs.head.id());
        if let (true, true, Some(head)) = (amend, self.message(cx).is_empty(), head) {
            let read = self
                .repository
                .read(cx)
                .read(move |repo| repo.details(head), cx);
            cx.spawn_in(window, async move |this, cx| {
                let details = read.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Ok(details) = details {
                        this.subject.update(cx, |input, cx| {
                            input.set_value(details.subject, window, cx);
                        });
                        this.body
                            .update(cx, |input, cx| input.set_value(details.body, window, cx));
                    }
                });
            })
            .detach();
        }
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let is_working = self.showing == Showing::Working;
        let is_paused = self.repository.read(cx).progress().is_some();
        let at = match &self.showing {
            Showing::Commit(id) => Some(*id),
            _ => None,
        };
        let colors = cx.theme();
        range
            .filter_map(|ix| {
                let row = self.rows.get(ix)?;
                let is_selected = self.selected.as_ref() == Some(&row.path);
                let (name, folder) = row.name();
                let (letter, color) = letter(row.change, cx);
                let toggled = row.clone();
                let element = h_flex()
                    .id(SharedString::from(row.path.clone()))
                    .test_support()
                    .w_full()
                    .h(theme::FILE_ROW_HEIGHT)
                    .pl_2p5()
                    .pr_3()
                    .gap_2()
                    .text_sm()
                    .border_l_2()
                    .border_color(colors.transparent)
                    .map(|element| selected(element, is_selected, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.select(ix, cx);
                    }))
                    .when(is_working && !row.is_conflicted(), |element| {
                        element.child(
                            Checkbox::new(SharedString::from(format!("stage {}", row.path)))
                                .checked(row.staged == Staged::Yes)
                                .indeterminate(row.staged == Staged::Partly)
                                .on_click(move |_, window, cx| Self::toggle(&toggled, window, cx)),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .w_3()
                            .font_family(colors.mono_font_family.clone())
                            .text_size(theme::SMALL_TEXT)
                            .text_color(color)
                            .child(letter),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex_none()
                                    .max_w_full()
                                    .truncate()
                                    .when(row.change == Change::Deleted, |name| {
                                        name.line_through().text_color(colors.muted_foreground)
                                    })
                                    .child(name.to_owned()),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(colors.muted_foreground)
                                    .child(folder.to_owned()),
                            ),
                    )
                    .children(row.counts.map(|counts| render_counts(counts, cx)));
                Some(file_menu(element, row, is_working, is_paused, at).into_any_element())
            })
            .collect()
    }

    fn render_working_header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let repository = self.repository.read(cx);
        let (count, staged) = (self.rows.len(), self.staged_count());
        let conflicts = self.conflict_count();
        let is_whole = self.rows.iter().all(|row| row.staged == Staged::Yes);
        let paths: Vec<_> = self.rows.iter().flat_map(Row::paths).collect();
        let title: SharedString = match (repository.unfinished_title(), repository.progress()) {
            (Some(title), Some(_)) => format!("{title}, paused").into(),
            (None, Some(progress)) => format!("{} in progress", progress.title()).into(),
            _ => "Changes".into(),
        };
        let note: SharedString = if conflicts > 0 {
            format!("{conflicts} in conflict").into()
        } else if count == 0 {
            "Nothing to commit".into()
        } else {
            format!("{staged} of {count} in commit").into()
        };
        header(cx)
            .when(count > 0 && conflicts == 0, |header| {
                header.child(
                    Checkbox::new("stage all")
                        .checked(is_whole)
                        .indeterminate(!is_whole && staged > 0)
                        .on_click(move |_, window, cx| {
                            let paths = paths.clone();
                            let operation = if is_whole {
                                Operation::Unstage { paths }
                            } else {
                                Operation::Stage { paths }
                            };
                            window.dispatch_action(Box::new(Perform(operation)), cx);
                        }),
                )
            })
            .child(div().flex_none().font_semibold().child(title))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(if conflicts > 0 {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(note),
            )
    }

    /// The text about a commit opens and changes its height smoothly: the files below it glide.
    fn animate(&mut self, window: &Window, cx: &App) {
        let passed = self.drawn.elapsed().as_secs_f32().min(0.05);
        self.drawn = Instant::now();
        if self.showing == Showing::Working {
            return;
        }
        let height = f32::from(self.about_height.get());
        // The height is known once the text has been laid out.
        if motion::approach(&mut self.about_open, height, passed, 14., cx) || height == 0. {
            window.request_animation_frame();
        }
    }

    fn render_commit_header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let total = total(&self.rows);
        let id_button = |label: SharedString, id: ObjectId| {
            Button::new(SharedString::from(format!("go {id}")))
                .link()
                .xsmall()
                .label(label)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(FilesEvent::Reveal(id))))
        };
        let about = match (&self.showing, &self.details) {
            (Showing::Between { from, to }, _) => v_flex()
                .gap_1()
                .child(div().text_lg().font_medium().child("Comparison"))
                .child(
                    h_flex()
                        .gap_1()
                        .text_sm()
                        .text_color(colors.muted_foreground)
                        .child("from")
                        .child(id_button(from.1.clone(), from.0))
                        .child("to")
                        .child(id_button(to.1.clone(), to.0)),
                ),
            (
                Showing::Request {
                    request,
                    checks,
                    words,
                    ..
                },
                _,
            ) => render_request(request, *checks, *words, cx),
            (_, Some(details)) => {
                let id = details.id;
                let hash = id.to_string();
                // The others hold parts of the stash and have no row.
                let stashes = self.repository.read(cx).stashes();
                let stash = stashes.iter().find(|stash| stash.id == id);
                let parents = if stash.is_some() { 1 } else { usize::MAX };
                let subject = stash.map_or(&*details.subject, |stash| stash.title());
                v_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .relative()
                            .text_lg()
                            .font_medium()
                            .child(subject.to_owned())
                            .with_animation(
                                SharedString::from(format!("title {id}")),
                                Animation::new(APPEAR).with_easing(motion::settle),
                                |title, part| title.opacity(part).left(theme::ENTRY * (1. - part)),
                            ),
                    )
                    .when(!details.body.is_empty(), |about| {
                        about.child(appear(
                            format!("body {id}"),
                            div()
                                .id("body")
                                .max_h_24()
                                .overflow_y_scroll()
                                .text_sm()
                                .text_color(colors.muted_foreground)
                                .child(details.body.clone()),
                        ))
                    })
                    .child(appear(
                        format!("about {id}"),
                        h_flex()
                            .flex_wrap()
                            .gap_x_3()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(
                                div()
                                    .id("author")
                                    .tooltip({
                                        let email = SharedString::from(details.email.clone());
                                        move |window, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(
                                                email.clone(),
                                            )
                                            .build(window, cx)
                                        }
                                    })
                                    .child(details.author.clone()),
                            )
                            .child(time::moment(details.time, details.offset))
                            .child(
                                Button::new("copy hash")
                                    .link()
                                    .xsmall()
                                    .label(id.to_hex_with_len(7).to_string())
                                    .tooltip("Copy the full hash")
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            hash.clone(),
                                        ));
                                    }),
                            )
                            .children(details.parents.iter().take(parents).map(|parent| {
                                let label = format!("parent {}", parent.to_hex_with_len(7));
                                id_button(label.into(), *parent)
                            })),
                    ))
            }
            _ => v_flex(),
        };
        let height = self.about_height.clone();
        v_flex()
            .flex_none()
            .child(
                v_flex()
                    .flex_none()
                    .h(Pixels::from(self.about_open.round()))
                    .overflow_hidden()
                    .border_b_1()
                    .border_color(colors.border)
                    .child(
                        about.relative().flex_none().px_3().py_2p5().child(
                            canvas(move |at, _, _| height.set(at.size.height), |_, (), _, _| ())
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                        ),
                    ),
            )
            .child(
                header(cx)
                    .child(div().font_semibold().child(files(self.rows.len())))
                    .child(render_counts(total, cx)),
            )
    }

    fn render_composer(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let repository = self.repository.read(cx);
        let is_busy = repository.busy().is_some();
        let progress = repository.progress();
        let (staged, conflicts) = (self.staged_count(), self.conflict_count());
        // Without a message the button leads to its field: a grey one would not say what is missing.
        let is_ready = !is_busy
            && conflicts == 0
            && (!self.rows.is_empty() || self.amend || progress.is_some());
        let label: SharedString = match (progress, conflicts) {
            (_, 1..) => format!("Conflicts left: {conflicts}").into(),
            (Some(Progress::Merge), _) => "Commit merge".into(),
            _ if self.amend => "Amend commit".into(),
            _ if staged == 0 => format!("Commit all {}", files(self.rows.len())).into(),
            _ => format!("Commit {}", files(staged)).into(),
        };
        let perform = |id: &'static str, label: &'static str, operation: Operation| {
            controls::action(id)
                .label(label)
                .disabled(is_busy)
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(Perform(operation.clone())), cx);
                })
        };
        let buttons = match progress {
            Some(progress) if progress != Progress::Merge => h_flex()
                .child(
                    controls::main_action("continue")
                        .flex_1()
                        .label(if conflicts > 0 {
                            label
                        } else {
                            SharedString::from(format!(
                                "Continue {}",
                                progress.title().to_lowercase()
                            ))
                        })
                        .disabled(is_busy || conflicts > 0)
                        .on_click(move |_, window, cx| {
                            let go_on = Perform(Operation::Continue(progress));
                            window.dispatch_action(Box::new(go_on), cx);
                        }),
                )
                .child(perform("skip", "Skip", Operation::Skip(progress)))
                .child(perform("abort", "Abort", Operation::Abort(progress))),
            progress => h_flex()
                .child(
                    controls::main_action("commit")
                        .flex_1()
                        .label(label)
                        .disabled(!is_ready)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.commit(false, window, cx);
                        })),
                )
                .map(|buttons| match progress {
                    Some(progress) => {
                        buttons.child(perform("abort", "Abort", Operation::Abort(progress)))
                    }
                    None => buttons.child(
                        controls::action("commit and push")
                            .label("and push")
                            .disabled(!is_ready || repository.remotes().is_empty())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.commit(true, window, cx);
                            })),
                    ),
                }),
        };
        let needs_message = progress.is_none_or(|progress| progress == Progress::Merge);
        v_flex()
            .flex_none()
            .p_3()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .when(needs_message, |composer| {
                composer
                    .child(
                        Input::new(&self.subject)
                            .h(theme::CONTROL_HEIGHT)
                            .font_medium(),
                    )
                    .child(Textarea::new(&self.body).h(theme::DESCRIPTION_HEIGHT))
            })
            .when(progress.is_none(), |composer| {
                composer.child(
                    Checkbox::new("amend")
                        .label("Amend last commit")
                        .checked(self.amend)
                        .on_click(cx.listener(|this, checked: &bool, window, cx| {
                            this.set_amend(*checked, window, cx);
                        })),
                )
            })
            .child(buttons.gap_2())
    }
}

/// A bar above a list, the same everywhere.
pub fn header(cx: &App) -> gpui_kit::Div {
    h_flex()
        .flex_none()
        .h(theme::HEADER_HEIGHT)
        .px_3()
        .gap_2()
        .text_sm()
        .border_b_1()
        .border_color(cx.theme().border)
}

/// The one look of a selected row.
pub fn selected<E: gpui_kit::InteractiveElement + gpui_kit::Styled>(
    row: E,
    is_selected: bool,
    cx: &App,
) -> E {
    let colors = cx.theme();
    if is_selected {
        row.bg(colors.list_active)
            .border_color(colors.list_active_border)
    } else {
        row.hover(|row| row.bg(colors.list_hover))
    }
}

pub fn files(count: usize) -> String {
    format!("{count} {}", if count == 1 { "file" } else { "files" })
}

pub fn total(rows: &[Row]) -> Counts {
    let counts = rows.iter().filter_map(|row| row.counts);
    counts.fold(Counts::default(), |sum, counts| Counts {
        added: sum.added.saturating_add(counts.added),
        removed: sum.removed.saturating_add(counts.removed),
    })
}

pub fn render_counts(counts: Counts, cx: &App) -> gpui_kit::Div {
    let colors = cx.theme();
    h_flex()
        .flex_none()
        .gap_1p5()
        .font_family(colors.mono_font_family.clone())
        .text_size(theme::SMALL_TEXT)
        .when(counts.added > 0, |row| {
            row.child(
                div()
                    .text_color(colors.success)
                    .child(format!("+{}", counts.added)),
            )
        })
        .when(counts.removed > 0, |row| {
            row.child(
                div()
                    .text_color(colors.danger)
                    .child(format!("−{}", counts.removed)),
            )
        })
}

fn letter(change: Change, cx: &App) -> (&'static str, gpui_kit::Hsla) {
    let colors = cx.theme();
    match change {
        Change::Added | Change::Untracked => ("A", colors.success),
        Change::Modified => ("M", colors.muted_foreground),
        Change::Deleted => ("D", colors.danger),
        Change::Renamed => ("R", colors.muted_foreground),
        Change::Copied => ("C", colors.muted_foreground),
        Change::TypeChanged => ("T", colors.muted_foreground),
        Change::Conflicted => ("!", colors.danger),
    }
}

fn render_request(
    request: &Request,
    checks: Checks,
    (word, service): (&'static str, &'static str),
    cx: &App,
) -> gpui_kit::Div {
    let colors = cx.theme();
    let number = request.number;
    let step = |label: &'static str, step| {
        Button::new(label)
            .link()
            .small()
            .label(label)
            .on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(OnRequest(number, step)), cx);
            })
    };
    let (note, color) = match checks {
        Checks::None => ("", colors.muted_foreground),
        Checks::Running => ("Checks are running", colors.link),
        Checks::Passed => ("Checks passed", colors.success),
        Checks::Failed => ("Checks failed", colors.danger),
    };
    let draft = if request.is_draft { "Draft " } else { "" };
    v_flex()
        .gap_1p5()
        .child(div().text_lg().font_medium().child(request.title.clone()))
        .child(
            div()
                .text_sm()
                .text_color(colors.muted_foreground)
                .child(format!(
                    "{draft}{word} #{number} by {}, {} into {}",
                    request.author, request.from, request.into
                )),
        )
        .when(!note.is_empty(), |about| {
            about.child(div().text_sm().text_color(color).child(note))
        })
        .child(
            h_flex()
                .flex_wrap()
                .gap_x_3()
                .child(step("Check out", RequestStep::CheckOut))
                .child(step("Merge", RequestStep::Merge))
                .child(step("Close", RequestStep::Close))
                .child(
                    Button::new("open online")
                        .link()
                        .small()
                        .label(format!("Open on {service}"))
                        .on_click(move |_, window, cx| {
                            let page = OpenPage(Page::Request(number));
                            window.dispatch_action(Box::new(page), cx);
                        }),
                ),
        )
}

fn file_menu(
    element: impl ParentElement + gpui_kit::Styled + InteractiveElement + IntoElement + 'static,
    row: &Row,
    is_working: bool,
    is_paused: bool,
    at: Option<ObjectId>,
) -> impl IntoElement {
    let row = row.clone();
    element.context_menu(move |menu, _, _| {
        let path = row.path.clone();
        let paths = row.paths();
        let show = |view| {
            Box::new(ShowFile {
                path: path.clone(),
                view,
            })
        };
        let take = |side| {
            Box::new(Perform(Operation::TakeSide {
                path: path.clone(),
                side,
                is_deleted: false,
            }))
        };
        let menu = if is_working && row.is_conflicted() {
            menu.menu("Take Our Version", take(Side::Ours))
                .menu("Take Their Version", take(Side::Theirs))
                .menu(
                    "Mark as Resolved",
                    Box::new(Perform(Operation::Stage {
                        paths: paths.clone(),
                    })),
                )
                .menu(
                    "Delete File",
                    Box::new(Perform(Operation::TakeSide {
                        path: path.clone(),
                        side: Side::Ours,
                        is_deleted: true,
                    })),
                )
                .separator()
        } else if is_working {
            let menu = if is_paused {
                menu.menu(
                    "Bring Conflicts Back…",
                    Box::new(Perform(Operation::Reopen { path: path.clone() })),
                )
                .separator()
            } else {
                menu
            };
            let menu = if row.staged == Staged::Yes {
                menu.menu(
                    "Exclude from Commit",
                    Box::new(Perform(Operation::Unstage {
                        paths: paths.clone(),
                    })),
                )
            } else {
                menu.menu(
                    "Include in Commit",
                    Box::new(Perform(Operation::Stage {
                        paths: paths.clone(),
                    })),
                )
            };
            menu.menu_with_enable(
                "Discard Changes…",
                Box::new(Perform(Operation::Discard {
                    paths: paths.clone(),
                })),
                !is_paused,
            )
            .separator()
        } else {
            menu
        };
        let menu = menu
            .menu("Show Changes", show(FileView::Diff))
            .menu_with_enable(
                "Blame",
                show(FileView::Blame),
                row.change != Change::Untracked && row.change != Change::Deleted,
            )
            .menu_with_enable(
                "File History",
                show(FileView::History),
                row.change != Change::Untracked,
            )
            .separator();
        let menu = match at {
            Some(commit) => menu.menu(
                "Restore This Version…",
                Box::new(Perform(Operation::RestoreFile {
                    path: path.clone(),
                    commit,
                })),
            ),
            None => menu,
        };
        let open = |how| Box::new(OpenFile::new(&path, how));
        menu.menu("Open", open(crate::actions::OpenHow::Default))
            .menu("Show in Folder", open(crate::actions::OpenHow::Reveal))
            .separator()
            .menu("Copy Path", Box::new(crate::actions::Copy::new(&path)))
            .menu(
                "Copy Full Path",
                Box::new(crate::actions::CopyFullPath(path.clone())),
            )
            .when(is_working && !is_paused, |menu| {
                menu.separator()
                    .menu("Stash All Changes…", Box::new(Ask(Question::Stash)))
            })
    })
}

impl Focusable for FilePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Text that comes in after its title.
fn appear<E>(id: String, text: E) -> impl IntoElement + use<E>
where
    E: IntoElement + gpui_kit::Styled + 'static,
{
    text.with_animation(
        SharedString::from(id),
        Animation::new(APPEAR + APPEAR / 2).with_easing(|part| motion::settle(part * 1.5 - 0.5)),
        gpui_kit::Styled::opacity,
    )
}

impl Render for FilePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.animate(window, cx);
        let is_working = self.showing == Showing::Working;
        let is_clean = is_working && self.rows.is_empty();
        let is_paused = self.repository.read(cx).progress().is_some();
        v_flex()
            .size_full()
            .key_context(if self.conflict_count() > 0 {
                "Merge List"
            } else {
                LIST
            })
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_selection(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &ToggleFile, window, cx| {
                this.toggle_selected(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Commit, window, cx| this.commit(false, window, cx)))
            .on_action(cx.listener(|this, _: &CommitAndPush, window, cx| {
                this.commit(true, window, cx);
            }))
            .map(|panel| {
                if is_working {
                    panel.child(self.render_working_header(cx))
                } else {
                    panel.child(self.render_commit_header(cx))
                }
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "files",
                            self.rows.len(),
                            cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
                        )
                        .track_scroll(&self.scroll)
                        .size_full()
                        .py_1(),
                    )
                    .vertical_scrollbar(&self.scroll)
                    .when(is_clean && !is_paused, |list| {
                        list.child(
                            v_flex()
                                .absolute()
                                .size_full()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(gpui_kit::component::Icon::new(IconName::Check))
                                .child("Everything is committed"),
                        )
                    }),
            )
            .when(
                is_working && (!is_clean || is_paused || self.amend),
                |panel| panel.child(self.render_composer(cx)),
            )
    }
}
