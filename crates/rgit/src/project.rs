//! One open repository: its panels, and the one place where its actions are decided.

use std::{path::PathBuf, time::Duration};

use gpui_kit::{
    Action, AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, ModifiersChangedEvent, MouseButton,
    NavigationDirection, ParentElement as _, Pixels, Render, SharedString, Styled as _,
    Subscription, Task, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenu},
        notification::Notification,
        resizable::resizable_panel,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rgit_core::{
    Branch, Choice, Comparison, Editor, Error, FileStatus, Head, LineKind, ObjectId, Operation,
    Planned, PlannedAction, Sent, Side, Since, Step,
};
use rgit_hosting::{Decision, Merged, Request, RunState, Runs, Stacked, suggestion};

use crate::{
    actions::{
        Ask, Browse, CloseFolder, Compare, ForcePush, OnRequest, OpenFile, OpenHow, OpenPage,
        OpenPath, Page, Perform, Pull, Push, PushOptions, PushWithTags, Question, Redo, RedoSteps,
        RequestStep, Say, Saying, ShowClashes, ShowFile, ShowPalette, StashAll, TakeBoth, TakeOurs,
        TakeTheirs, ToggleOverview, Undo, UndoSteps,
    },
    activity::{self, Kind},
    additions,
    clashes::{self, Trial},
    controls,
    dialogs::{self, Answers, Field, Questions},
    diff::{DiffEvent, DiffView, FileView, Target},
    discussion::{About, Discussion},
    doubts,
    effects::{self, Cue},
    explorer::{Explorer, ExplorerEvent},
    files::{FilePanel, FilesEvent, News, Showing},
    history::{self, HistoryEvent, HistoryList, Selection},
    hosting::{self, Requests, RequestsEvent},
    hunt,
    inbox::{self, Goal},
    merge::{MergeEvent, MergeView},
    motion,
    overview::{Overview, OverviewEvent},
    push,
    rail::{Screen, rail},
    repository::{CONTEXT_LINES, Repository, RepositoryEvent},
    runs::{
        RunsEvent, RunsView,
        watch::{self, Watch},
    },
    search::{self, Mode, Search},
    services,
    session::{self, EditorChoice},
    sidebar::{Sidebar, SidebarEvent},
    split::{SplitEvent, SplitView},
    stacks::{
        self, StackEvent, StackView,
        send::{self, Agreed},
    },
    stage::{Stage, StageEvent},
    state::ProjectState,
    summary::{Summary, SummaryEvent},
    terminal::{Terminal, TerminalEvent},
    theme, time,
    trail::{Place, Trail},
    worktrees,
};

/// A pull request that was on the screen for this long counts as looked at.
const LOOK: Duration = Duration::from_secs(4);
/// How often an open repository looks for changes made elsewhere, while its window is in front.
const LOOK_SECONDS: u32 = 4;
const LOOK_AROUND: Duration = Duration::from_secs(LOOK_SECONDS as u64);
/// So many looks after a repository was opened its uncommitted files are copied for the first time.
const FIRST_COPY: u32 = 8;
/// Commits that are marked because they have changed the same files.
const RELATED: usize = 50;

pub struct Project {
    repository: Entity<Repository>,
    history: Entity<HistoryList>,
    sidebar: Entity<Sidebar>,
    files: Entity<FilePanel>,
    diff: Entity<DiffView>,
    merge: Entity<MergeView>,
    search: Option<Entity<Search>>,
    stage: Entity<Stage>,
    requests: Entity<Requests>,
    discussion: Entity<Discussion>,
    overview: Option<Entity<Overview>>,
    /// Kept when it is closed: what it has counted is good for the next time.
    summary: Option<Entity<Summary>>,
    shows_summary: bool,
    explorer: Entity<Explorer>,
    shows_explorer: bool,
    watch: Entity<Watch>,
    runs: Entity<RunsView>,
    shows_runs: bool,
    trail: Trail,
    /// A commit in the explorer that has no row in the history, such as one of a hidden branch, and
    /// the commit that was selected then. Another selection ends it.
    apart: Option<(ObjectId, Option<ObjectId>)>,
    /// Its tab is the chosen one.
    is_on_screen: bool,
    terminal: Entity<Terminal>,
    /// Whether it is open: what is in it comes in when that changes.
    terminal_entrance: motion::Entrance<bool>,
    /// Something that waits for the repository to be read.
    waiting: Option<Subscription>,
    /// Where to go as soon as the service has told enough, and then to the newest remark of this
    /// request.
    awaited: Option<inbox::Target>,
    awaited_remark: Option<u64>,
    /// A repository was created on a service. The branch follows as soon as its remote is there.
    is_publishing: bool,
    /// For the page that stands in for the panels, when Git cannot work here.
    aside: FocusHandle,
    /// The filter gets the focus as soon as the history is on the screen.
    finds: bool,
    /// The page with the changes, or the one with the stack.
    was_on: [bool; 3],
    /// Whether it is the page with the changes, whether a conflict has it all, and whether it is
    /// the page with the stack.
    entrance: motion::Entrance<[bool; 4]>,
    screen_entrance: motion::Entrance<Screen>,
    /// The mark of the shown screen in the bar.
    slider: motion::Slider,
    stack: Entity<StackView>,
    /// The stack has the place of the graph. It is there as soon as its files are.
    shows_stack: bool,
    /// The stack of this branch is shown as soon as it is known.
    awaited_stack: Option<String>,
    split: Entity<SplitView>,
    /// Clicked before the repository was there.
    postponed: Option<Postponed>,
    /// The page that makes several commits has the place of the graph.
    shows_split: bool,
    /// After so many looks the uncommitted files are copied.
    copy_in: u32,
    /// The conflicts of this stack are being settled. After that it is on the screen again.
    unsettled_stack: Option<String>,
    /// What follows after the branches were pushed.
    sending: Option<Vec<Stacked>>,
    _subscriptions: Vec<Subscription>,
    /// Until the request on the screen counts as looked at.
    looking_at: Option<Task<()>>,
    _looking: Task<()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Postponed {
    Fetch,
    Pull,
    Push { force: bool, tags: bool },
}

impl Project {
    /// With `is_asleep` nothing is read before somebody looks at it, or its turn has come.
    pub fn new(
        path: PathBuf,
        is_asleep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = session::session(cx).project(&path).cloned();
        let state = state.unwrap_or_default();
        let scope = state.scope.clone();
        let repository = cx.new(|cx| {
            if is_asleep {
                Repository::asleep(path, scope, cx)
            } else {
                Repository::new(path, scope, cx)
            }
        });
        let requests = cx.new(|cx| {
            let mut requests = Requests::new(repository.clone(), cx);
            requests.restore_looks(state.looks.clone());
            requests
        });
        let watch = cx.new(|cx| Watch::new(requests.clone(), cx));
        let runs = cx.new(|cx| RunsView::new(repository.clone(), watch.clone(), window, cx));
        let history = cx.new(|cx| HistoryList::new(repository.clone(), watch.clone(), window, cx));
        let sidebar = cx.new(|cx| {
            Sidebar::new(
                repository.clone(),
                requests.clone(),
                watch.clone(),
                window,
                cx,
            )
        });
        let discussion = cx.new(|_| {
            let mut discussion = Discussion::default();
            discussion.restore(state.drafts.clone());
            discussion
        });
        let files = cx.new(|cx| FilePanel::new(repository.clone(), discussion.clone(), window, cx));
        let diff = cx.new(|cx| {
            let mut diff = DiffView::new(repository.clone(), cx);
            diff.discuss(discussion.clone(), cx);
            diff
        });
        let merge = cx.new(|cx| MergeView::new(repository.clone(), cx));
        let stage = cx.new(|cx| Stage::new(repository.clone(), files.clone(), cx));
        let terminal = cx.new(|cx| Terminal::new(repository.clone(), window, cx));
        let stack =
            cx.new(|cx| StackView::new(repository.clone(), requests.clone(), watch.clone(), cx));
        let split = cx.new(|cx| SplitView::new(repository.clone(), window, cx));
        let awaited_stack = state.stack.clone();
        let commit = state.commit.as_ref().and_then(|id| id.parse().ok());
        let author = state.author.clone().map(Into::into);
        history.update(cx, |history, cx| {
            history.restore(commit, state.is_on_changes, author, cx);
        });
        sidebar.update(cx, |sidebar, cx| sidebar.restore(&state, cx));
        let showing = match commit.filter(|_| !state.is_on_changes) {
            Some(id) => Showing::Commit(id),
            None => Showing::Working,
        };
        files.update(cx, |files, cx| files.restore(&state, showing, window, cx));
        let (shows_summary, shows_explorer) = (state.shows_summary, state.shows_explorer);
        let shows_runs = state.shows_runs;
        let explorer = cx.new(|cx| Explorer::new(repository.clone(), &state, window, cx));
        merge.update(cx, |merge, _| merge.restore(state));
        let activity = repository.read(cx).activity().clone();
        let subscriptions = vec![
            cx.observe_in(&repository, window, |this, _, window, cx| {
                this.await_stack(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&stack, window, |this, _, event, window, cx| match event {
                StackEvent::Selected(showing) => {
                    if this.shows_stack {
                        let showing = showing.clone();
                        this.files.update(cx, |files, cx| files.show(showing, cx));
                    }
                }
                StackEvent::Resolve => {
                    let branch = this.stack.read(cx).branch().map(ToOwned::to_owned);
                    this.leave_stack(cx);
                    this.unsettled_stack = branch;
                    this.history
                        .update(cx, |history, cx| history.go_to_changes(cx));
                }
                StackEvent::Send => this.ask_to_send(window, cx),
                StackEvent::Close => this.leave_stack(cx),
            }),
            cx.subscribe_in(&split, window, |this, _, event, window, cx| match event {
                SplitEvent::Make(operation) => {
                    let operation = operation.clone();
                    this.files
                        .update(cx, |files, cx| files.inspect(operation, false, cx));
                }
                SplitEvent::Close => {
                    this.leave_split(cx);
                    this.focus_handle(cx).focus(window, cx);
                }
            }),
            cx.subscribe_in(&repository, window, Self::repository_event),
            cx.subscribe(&history, |this, _, event, cx| {
                let HistoryEvent::Selected(selection) = event;
                if !this.shows_stack {
                    let showing = showing_of(Some(selection));
                    this.files.update(cx, |files, cx| files.show(showing, cx));
                }
                this.lead_explorer(cx);
            }),
            cx.subscribe_in(
                &explorer,
                window,
                |this, _, event, window, cx| match event {
                    ExplorerEvent::Reveal(id) => {
                        this.reveal(*id, window, cx);
                        this.browse_commit(*id, cx);
                    }
                    ExplorerEvent::Step { is_newer } => this
                        .history
                        .update(cx, |history, cx| history.step_commit(*is_newer, cx)),
                    ExplorerEvent::Go {
                        commit,
                        path,
                        line,
                        from,
                    } => this.jump(*commit, path, *line, *from, window, cx),
                    ExplorerEvent::Close => this.close_page(window, cx),
                },
            ),
            cx.subscribe_in(&sidebar, window, |this, _, event, window, cx| match event {
                SidebarEvent::Reveal(id) => this.reveal(*id, window, cx),
                SidebarEvent::ShowCommits => {
                    this.close_page(window, cx);
                    this.leave_stack(cx);
                    this.history.update(cx, |history, cx| {
                        history.go_to_commits(window, cx);
                    });
                    this.page_turned(window, cx);
                    cx.notify();
                }
                SidebarEvent::ShowStash(id) => {
                    let history = this.repository.read(cx).history();
                    if history.row_of(*id).is_some() {
                        return this.reveal(*id, window, cx);
                    }
                    this.close_page(window, cx);
                    this.leave_stack(cx);
                    let showing = Showing::Commit(*id);
                    this.files.update(cx, |files, cx| files.show(showing, cx));
                }
            }),
            cx.observe(&watch, |_, _, cx| cx.notify()),
            cx.observe(&activity, |_, _, cx| cx.notify()),
            cx.observe_in(&requests, window, |this, _, window, cx| {
                this.arrive(window, cx)
            }),
            cx.observe(&discussion, |this, _, cx| this.arrive_at_remark(cx)),
            cx.observe(&files, |this, _, cx| this.arrive_at_remark(cx)),
            cx.subscribe_in(&runs, window, |this, _, event, window, cx| match event {
                RunsEvent::Reveal(id) => this.reveal(*id, window, cx),
                // Back leads to the log again.
                RunsEvent::Go { commit, path, line } => {
                    this.jump(*commit, path, *line, 1, window, cx);
                }
                RunsEvent::Edit { path, line } => this.edit(path, Some(*line), window, cx),
                RunsEvent::Failed(problem) => {
                    fail("The service refused", problem.clone(), window, cx);
                }
                RunsEvent::Close => this.close_page(window, cx),
            }),
            cx.subscribe_in(&requests, window, |_, _, event, window, cx| {
                let RequestsEvent::Failed(problem) = event;
                window.push_notification(Notification::warning(problem.clone()), cx);
            }),
            cx.observe_global_in::<session::Session>(window, Self::page_turned),
            cx.observe_in(&files, window, |this, _, window, cx| {
                this.page_turned(window, cx);
                this.explorer.update(cx, Explorer::content_read);
                cx.notify();
            }),
            cx.subscribe_in(&files, window, |this, _, event, window, cx| match event {
                FilesEvent::Selected(target) => {
                    this.show_target(target.clone(), window, cx);
                }
                FilesEvent::Reveal(id) => this.reveal(*id, window, cx),
                FilesEvent::Discuss(thread) => {
                    let thread = thread.clone();
                    this.diff.update(cx, |diff, cx| diff.look_at(thread, cx));
                }
                FilesEvent::Push => this.push(false, window, cx),
                FilesEvent::Commit(operation) => {
                    this.perform(&Perform(operation.clone()), window, cx);
                }
                FilesEvent::Doubt(doubts) => doubts::open(doubts.clone(), window, cx),
            }),
            cx.subscribe_in(&diff, window, |this, _, event, window, cx| match event {
                DiffEvent::Reveal(id) => this.reveal(*id, window, cx),
                DiffEvent::MakeRoom => this.merge.update(cx, |merge, cx| merge.set_wide(false, cx)),
                DiffEvent::Go {
                    commit,
                    path,
                    line,
                    from,
                } => this.jump(*commit, path, *line, *from, window, cx),
                // Only the view in the explorer says that.
                DiffEvent::Version(..) | DiffEvent::OpenFolder(_) | DiffEvent::Save => {}
            }),
            cx.subscribe(&merge, |_, _, _: &MergeEvent, cx| cx.notify()),
            cx.subscribe_in(
                &terminal,
                window,
                |this, _, event, window, cx| match event {
                    TerminalEvent::Reveal(id) => this.reveal(*id, window, cx),
                    TerminalEvent::Leave => this.focus_handle(cx).focus(window, cx),
                },
            ),
            cx.subscribe(&stage, |this, _, event, cx| {
                let StageEvent::Selected(path) = event;
                this.files
                    .update(cx, |files, cx| files.select_path(path, cx));
            }),
        ];
        let looking = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK_AROUND).await;
                let looked = this.update_in(cx, |this, window, cx| {
                    if window.is_window_active() {
                        this.look_around(cx);
                    }
                    this.copy_changes(cx);
                    // Somebody may watch a run while they work in another window.
                    if window.is_visible() && this.is_on_screen {
                        let age = if this.shows_runs {
                            watch::SOON
                        } else {
                            watch::NEAR
                        };
                        this.watch.update(cx, |watch, cx| watch.tick(age, cx));
                        this.runs.update(cx, RunsView::tick);
                    }
                });
                if looked.is_err() {
                    return;
                }
            }
        });
        history.focus_handle(cx).focus(window, cx);
        let mut this = Self {
            aside: cx.focus_handle(),
            repository,
            history,
            sidebar,
            files,
            diff,
            merge,
            search: None,
            stage,
            requests,
            discussion,
            overview: None,
            summary: None,
            shows_summary: false,
            explorer,
            shows_explorer: false,
            watch,
            runs,
            shows_runs: false,
            trail: Trail::default(),
            apart: None,
            is_on_screen: false,
            terminal,
            terminal_entrance: motion::Entrance::default(),
            waiting: None,
            awaited: None,
            awaited_remark: None,
            is_publishing: false,
            finds: false,
            entrance: motion::Entrance::default(),
            screen_entrance: motion::Entrance::default(),
            slider: motion::Slider::default(),
            stack,
            shows_stack: false,
            split,
            shows_split: false,
            postponed: None,
            // Soon, but not while everything is still being read.
            copy_in: FIRST_COPY,
            awaited_stack,
            unsettled_stack: None,
            sending: None,
            was_on: [false; 3],
            _subscriptions: subscriptions,
            _looking: looking,
            looking_at: None,
        };
        if shows_summary {
            this.toggle_summary(window, cx);
        } else if shows_explorer {
            this.toggle_explorer(window, cx);
        } else if shows_runs {
            this.open_runs(window, cx);
        }
        this
    }

    /// How this repository is now, to find it like that the next time.
    pub fn state(&self, cx: &App) -> ProjectState {
        let repository = self.repository.read(cx);
        let (commit, is_on_changes) = self.history.read(cx).place_to_keep();
        let mut state = ProjectState {
            path: repository.path().to_owned(),
            scope: repository.scope().clone(),
            collapsed: self.sidebar.read(cx).collapsed().collect(),
            commit: commit.map(|id| id.to_string()),
            author: self.history.read(cx).highlighted_author().map(Into::into),
            is_on_changes,
            shows_summary: self.shows_summary,
            shows_explorer: self.shows_explorer,
            shows_runs: self.shows_runs,
            stack: if self.shows_stack {
                self.stack.read(cx).branch().map(ToOwned::to_owned)
            } else {
                self.awaited_stack.clone()
            },
            looks: self.requests.read(cx).looks().to_vec(),
            drafts: self.discussion.read(cx).drafts().to_vec(),
            ..ProjectState::default()
        };
        self.files.read(cx).keep_in(&mut state, cx);
        self.merge.read(cx).keep_in(&mut state, cx);
        self.explorer.read(cx).keep_in(&mut state);
        state
    }

    /// A file in conflict has a page of its own.
    fn show_target(&mut self, target: Option<Target>, window: &mut Window, cx: &mut Context<Self>) {
        let was_active = self.merge.read(cx).is_active();
        let conflict = target
            .as_ref()
            .filter(|target| target.is_conflicted)
            .map(|target| target.path.clone());
        let is_active = conflict.is_some();
        self.merge.update(cx, |merge, cx| merge.show(conflict, cx));
        // The file from before must not show up again when the conflict goes.
        let target = target.filter(|_| !is_active);
        self.diff.update(cx, |diff, cx| diff.show(target, cx));
        // The panel with the focus has gone: shortcuts would go nowhere.
        if is_active != was_active {
            self.focus_handle(cx).focus(window, cx);
            cx.notify();
        }
    }

    /// Whether the uncommitted changes have the screen for themselves.
    pub fn is_on_changes(&self, cx: &App) -> bool {
        session::settings(cx).separate_changes
            && *self.files.read(cx).showing() == Showing::Working
            && !self.history.read(cx).awaits_commit()
    }

    /// Whether the files have the place of the history: two versions side by side need all the room
    /// there is. It depends on the repository and not on the chosen file, so going from file to file
    /// moves nothing.
    pub fn is_wide(&self, cx: &App) -> bool {
        let mut files = self.repository.read(cx).status().files.iter();
        !self.is_on_changes(cx)
            && self.merge.read(cx).is_wide()
            && *self.files.read(cx).showing() == Showing::Working
            && files.any(rgit_core::FileStatus::is_conflicted)
    }

    /// The keys go with the page: its list gets them, whatever was clicked to turn it.
    fn page_turned(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_on_changes = self.is_on_changes(cx);
        let is_on = [is_on_changes, self.is_on_stack(cx), self.shows_split];
        if std::mem::replace(&mut self.was_on, is_on) == is_on {
            return;
        }
        if !is_on_changes && std::mem::take(&mut self.finds) {
            self.focus_filter(window, cx);
        } else if !window.has_active_dialog(cx) && !self.terminal.read(cx).is_focused(window, cx) {
            self.focus_handle(cx).focus(window, cx);
        }
    }

    /// Leads to the filter of the history, from whatever page.
    pub fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shows_explorer {
            let filter = self.explorer.read(cx).filter().clone();
            return filter.update(cx, |filter, cx| filter.focus(window, cx));
        }
        self.close_page(window, cx);
        self.leave_stack(cx);
        if self.is_on_changes(cx) {
            self.finds = self
                .history
                .update(cx, |history, cx| history.go_to_commits(window, cx));
            self.page_turned(window, cx);
        } else {
            self.focus_filter(window, cx);
        }
    }

    fn focus_filter(&self, window: &mut Window, cx: &mut Context<Self>) {
        let filter = self.history.read(cx).filter().clone();
        filter.update(cx, |filter, cx| filter.focus(window, cx));
    }

    fn decide(&self, choice: Choice, cx: &mut Context<Self>) {
        self.merge
            .update(cx, |merge, cx| merge.choose(Some(choice), cx));
    }

    pub fn merge(&self) -> &Entity<MergeView> {
        &self.merge
    }

    pub fn repository(&self) -> &Entity<Repository> {
        &self.repository
    }

    pub fn history(&self) -> &Entity<HistoryList> {
        &self.history
    }

    pub fn files(&self) -> &Entity<FilePanel> {
        &self.files
    }

    pub fn discussion(&self) -> &Entity<Discussion> {
        &self.discussion
    }

    pub fn diff(&self) -> &Entity<DiffView> {
        &self.diff
    }

    /// Tells whether its tab is the chosen one.
    pub fn set_on_screen(&mut self, is_on_screen: bool, cx: &App) {
        self.is_on_screen = is_on_screen;
        // An overview on its way out would go on with that when the tab comes back.
        if !is_on_screen && !self.has_overview(cx) {
            self.overview = None;
        }
    }

    /// Reads again what may have been changed in an editor or a terminal.
    pub fn look_around(&mut self, cx: &mut Context<Self>) {
        let comparison = self.files.read(cx).showing().comparison();
        if self.discussion.read(cx).about(comparison).is_some() {
            self.discussion.update(cx, Discussion::look_around);
        }
        self.repository.update(cx, |repository, cx| {
            let is_free = !repository.is_reading() && repository.running().is_none();
            if is_free && repository.distrusted().is_none() {
                repository.refresh(cx);
            }
        });
    }

    fn repository_event(
        &mut self,
        _: &Entity<Repository>,
        event: &RepositoryEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note = match event {
            RepositoryEvent::Opened => return self.catch_up(window, cx),
            RepositoryEvent::ContentRead => {
                self.explorer.update(cx, Explorer::content_read);
                return self.diff.update(cx, DiffView::content_read);
            }
            RepositoryEvent::StatusRead => {
                self.diff.update(cx, DiffView::refresh);
                self.merge.update(cx, MergeView::refresh);
                return;
            }
            RepositoryEvent::HistoryReplaced => {
                self.lead_explorer(cx);
                let commit = self
                    .history
                    .update(cx, |history, cx| history.change_arrived(cx));
                if let Some(at) = commit.filter(|_| self.is_on_screen && !self.shows_stack) {
                    effects::play(Cue::Committed(at), cx);
                }
                return;
            }
            RepositoryEvent::Performed {
                operation,
                undoable,
                is_routine,
            } => {
                self.history
                    .update(cx, |history, cx| history.performed(operation, cx));
                match &**operation {
                    // This starts pipelines, and the service needs a moment to list them.
                    Operation::Push { .. } | Operation::SendStack { .. } => {
                        self.watch.update(cx, Watch::hurry);
                    }
                    Operation::Fetch | Operation::Pull { .. } => {
                        self.watch
                            .update(cx, |watch, cx| watch.tick(watch::SOON, cx));
                    }
                    _ => {}
                }
                if matches!(**operation, Operation::AddRemote { .. })
                    && std::mem::take(&mut self.is_publishing)
                {
                    self.push_when_ready(window, cx);
                }
                // Nobody waits for the answer.
                if *is_routine {
                    return;
                }
                self.light_up(operation, window, cx);
                match &**operation {
                    // The page of the stack, or the way back to it, stays as it is otherwise.
                    Operation::StackBranch { name, .. } => {
                        self.awaited_stack = Some(name.clone());
                    }
                    Operation::Link { links } => {
                        let placed = links.iter().rev().find(|link| link.on.is_some());
                        if let Some(link) = placed.filter(|_| !self.shows_stack) {
                            self.awaited_stack = Some(link.branch.clone());
                        }
                    }
                    Operation::SendStack { .. } => self.send_requests(window, cx),
                    // It was made to work in it.
                    Operation::AddWorktree { path, .. } => {
                        window.dispatch_action(Box::new(OpenPath(path.into())), cx);
                    }
                    Operation::RemoveWorktree { path } => {
                        window.dispatch_action(Box::new(CloseFolder(path.into())), cx);
                    }
                    _ => {}
                }
                let text = match &**operation {
                    Operation::Fetch => Some(activity::told(self.repository.read(cx).news())),
                    Operation::Pull { .. } if !undoable => Some("Already up to date".into()),
                    Operation::Push { .. } if !undoable => {
                        Some("Nothing to push. The server has it all".into())
                    }
                    operation => done(operation),
                };
                let Some(text) = text else {
                    return;
                };
                let note = Notification::success(text);
                let repository = self.repository.read(cx);
                let step = repository.journal().next_undo().filter(|_| *undoable);
                if let Some(step) = step.cloned() {
                    let project = cx.entity();
                    note.action(move |_, _, cx| {
                        let (project, step) = (project.clone(), step.clone());
                        Button::new("undo it")
                            .link()
                            .label("Undo")
                            .on_click(cx.listener(move |note, _, window, cx| {
                                note.dismiss(window, cx);
                                project.update(cx, |project, cx| {
                                    project.undo_only(&step, window, cx);
                                });
                            }))
                    })
                } else {
                    note
                }
            }
            RepositoryEvent::FoldersGone(folders) => {
                for folder in folders {
                    window.dispatch_action(Box::new(CloseFolder(folder.clone())), cx);
                }
                return;
            }
            RepositoryEvent::Paused { title, .. } => {
                effects::play(Cue::Paused, cx);
                // The stack tells itself what to do next.
                if !self.shows_stack {
                    self.history
                        .update(cx, |history, cx| history.go_to_changes(cx));
                }
                Notification::warning("Resolve the conflicts, then go on or abort.")
                    .title(format!("{title} is paused"))
            }
            RepositoryEvent::Stopped(title) => {
                self.is_publishing = false;
                self.sending = None;
                Notification::info("The server may have got a part of it. Fetch shows how it is.")
                    .title(format!("{title} was stopped"))
            }
            RepositoryEvent::Refused(running) => {
                struct Refused;
                Notification::info(format!("This runs first: {running}"))
                    .title("One moment")
                    .id::<Refused>()
            }
            RepositoryEvent::Failed { title, said } => {
                tracing::warn!(%title, %said, "failed");
                effects::play(Cue::Failed, cx);
                self.is_publishing = false;
                self.sending = None;
                Notification::error(said.clone())
                    .title(title.clone())
                    .autohide(false)
            }
        };
        window.push_notification(note, cx);
    }

    /// The window answers to what was done, where it was done. New commits have their own light.
    fn light_up(&self, operation: &Operation, window: &Window, cx: &mut Context<Self>) {
        if !self.is_on_screen {
            return;
        }
        let head = self.history.read(cx).head_place(cx);
        // On the page of a stack there is no graph where that could be.
        let head = head.filter(|_| !self.shows_stack);
        let changes = self.history.read(cx).changes_place(cx);
        let mouse = (!window.last_input_was_keyboard()).then(|| window.mouse_position());
        let cue = match operation {
            Operation::Push { .. } | Operation::PushTag { .. } | Operation::SendStack { .. } => {
                head.map(|at| Cue::Pushed(at, history::CHARGE))
            }
            Operation::Switch { .. }
            | Operation::StackBranch { .. }
            | Operation::Tidy { .. }
            | Operation::Track { .. }
            | Operation::Checkout { .. }
            | Operation::StartBisect { .. }
            | Operation::Judge { .. }
            | Operation::EndBisect
            | Operation::Fetch
            | Operation::Pull { .. } => Some(Cue::Turned),
            Operation::Stage { .. }
            | Operation::StageLines(_)
            | Operation::TakeSide { .. }
            | Operation::Settle { .. } => mouse.map(|at| Cue::Added(at, changes)),
            Operation::Unstage { .. } | Operation::Reopen { .. } => {
                mouse.map(|at| Cue::PutBack(at, changes))
            }
            Operation::Discard { .. }
            | Operation::DropStash { .. }
            | Operation::DeleteBranch { .. }
            | Operation::DeleteTag { .. }
            | Operation::RemoveWorktree { .. }
            | Operation::DeleteRemoteBranch { .. } => mouse.map(Cue::Removed),
            _ => None,
        };
        if let Some(cue) = cue {
            effects::play(cue, cx);
        }
    }

    fn is_on_stack(&self, cx: &App) -> bool {
        self.shows_stack && matches!(self.files.read(cx).showing(), Showing::Branch(_))
    }

    pub fn stack(&self) -> &Entity<StackView> {
        &self.stack
    }

    /// Copies the uncommitted files from time to time, so that nothing gets lost that was not
    /// committed. Other tabs and a window in the background are no exception.
    fn copy_changes(&mut self, cx: &mut Context<Self>) {
        let minutes = session::settings(cx).snapshot_minutes;
        let wanted = minutes.saturating_mul(60) / LOOK_SECONDS;
        // A shorter time that was just chosen counts at once.
        self.copy_in = self.copy_in.min(wanted).saturating_sub(1);
        let repository = self.repository.read(cx);
        let is_free = repository.running().is_none() && repository.distrusted().is_none();
        if minutes == 0 || self.copy_in > 0 || !is_free {
            return;
        }
        self.copy_in = wanted;
        let copy = repository.read(|repo| repo.take_snapshot(), cx);
        cx.background_spawn(async move {
            if let Err(error) = copy.await {
                tracing::warn!(%error, "could not copy the local changes");
            }
        })
        .detach();
    }

    pub fn split(&self) -> &Entity<SplitView> {
        &self.split
    }

    /// The page that makes several commits out of the uncommitted changes.
    pub fn show_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repository = self.repository.read(cx);
        let refusal = if let Some(progress) = repository.progress() {
            Some(format!(
                "Finish the {} first",
                progress.title().to_lowercase()
            ))
        } else if repository.status().files.is_empty() {
            Some("There is nothing to commit".to_owned())
        } else {
            None
        };
        if let Some(refusal) = refusal {
            return window.push_notification(Notification::info(refusal), cx);
        }
        self.close_page(window, cx);
        self.leave_stack(cx);
        self.shows_split = true;
        self.split.update(cx, |split, cx| split.open(window, cx));
        self.split.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn leave_split(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.shows_split) {
            cx.notify();
        }
    }

    /// Back to the graph, or to the changes: whatever was chosen there.
    pub fn leave_stack(&mut self, cx: &mut Context<Self>) {
        self.leave_split(cx);
        self.awaited_stack = None;
        self.unsettled_stack = None;
        if !std::mem::take(&mut self.shows_stack) {
            return;
        }
        self.stack.update(cx, |stack, _| stack.close());
        let showing = showing_of(self.history.read(cx).selected().as_ref());
        self.files.update(cx, |files, cx| files.show(showing, cx));
        cx.notify();
    }

    fn enter_stack(&mut self, branch: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Before it is opened: it says then what stands beside it.
        let was_shown = std::mem::replace(&mut self.shows_stack, true);
        let is_there = self.stack.update(cx, |stack, cx| stack.open(branch, cx));
        if is_there {
            self.shows_split = false;
            self.awaited_stack = None;
            self.unsettled_stack = None;
            self.stack.focus_handle(cx).focus(window, cx);
        } else {
            self.shows_stack = was_shown;
        }
        cx.notify();
        is_there
    }

    /// The repository was read again.
    fn await_stack(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(branch) = self.awaited_stack.clone() {
            self.enter_stack(&branch, window, cx);
        }
        let repository = self.repository.read(cx);
        let is_settled = repository.progress().is_none() && repository.running().is_none();
        if is_settled && let Some(branch) = self.unsettled_stack.take() {
            self.enter_stack(&branch, window, cx);
        }
    }

    /// The stack of a branch, or of the current one. When there is none, a way to begin one.
    pub fn show_stack(
        &mut self,
        branch: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repository = self.repository.read(cx);
        let head = repository.refs().and_then(|refs| refs.head.branch());
        // In the middle of a move there is no current branch, but there is a stack.
        let shown = self.stack.read(cx).branch();
        let only = || {
            let first = repository.stacks().first()?;
            first.floors.last().map(|floor| floor.branch.as_str())
        };
        let Some(branch) = branch.or(head).or(shown).or_else(only) else {
            let note = Notification::warning("Switch to a branch first.");
            return window.push_notification(note.title("No stack here"), cx);
        };
        let branch = branch.to_owned();
        let offered = repository.offered_stack().to_vec();
        self.close_page(window, cx);
        if self.enter_stack(&branch, window, cx) {
            return;
        }
        if offered.iter().any(|link| link.branch == branch) {
            let names: Vec<_> = offered.iter().map(|link| link.branch.as_str()).collect();
            let text = format!(
                "They already stand on each other: {}. RGit keeps them together from now on. No \
                 commit changes.",
                names.join(", ")
            );
            let view = cx.entity();
            let title = "Make it a stack".to_owned();
            return dialogs::confirm_text(
                title,
                text,
                false,
                move |window, cx| {
                    let link = Perform(Operation::Link {
                        links: offered.clone(),
                    });
                    view.update(cx, |this, cx| this.perform(&link, window, cx));
                },
                window,
                cx,
            );
        }
        self.ask_floor(branch, window, cx);
    }

    /// A new branch on top of another one, as a part of its stack.
    fn ask_floor(&mut self, on: String, window: &mut Window, cx: &mut Context<Self>) {
        let repository = self.repository.read(cx);
        let Some(main) = repository.main_branch().map(ToOwned::to_owned) else {
            let note = "RGit does not know which branch the stack goes into in the end.";
            return window.push_notification(Notification::warning(note), cx);
        };
        let below = on.clone();
        let read = repository.read(
            move |repo| {
                let refs = repo.refs()?;
                let at = refs.branch(&below).map(|branch| branch.id);
                Ok(at.zip(Some(repo.foundation(&refs, &below, &main)?)))
            },
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let found = read.await;
            let _ = this.update_in(cx, |_, window, cx| {
                let (at, links) = match found {
                    Ok(Some(found)) => found,
                    Ok(None) => {
                        let note = Notification::warning(format!("{on} is not there any more."));
                        return window.push_notification(note, cx);
                    }
                    Err(error) => {
                        let note = Notification::error(error.to_string());
                        return window.push_notification(note, cx);
                    }
                };
                let view = cx.entity();
                dialogs::ask(
                    format!("New branch on top of {on}"),
                    "Create branch",
                    Questions {
                        fields: vec![Field::new("Name", "feature/name", "")],
                        ..Questions::default()
                    },
                    move |answers, window, cx| {
                        let operation = Operation::StackBranch {
                            name: branch_name(answers)?,
                            on: on.clone(),
                            at,
                            links: links.clone(),
                        };
                        view.update(cx, |this, cx| {
                            this.perform(&Perform(operation), window, cx);
                        });
                        Ok(())
                    },
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    /// Shows what goes to the server, before it does.
    fn ask_to_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stack) = self.stack.read(cx).stack().cloned() else {
            return;
        };
        let (repository, requests) = (self.repository.read(cx), self.requests.read(cx));
        let word = requests
            .project()
            .map_or("pull request", |project| project.service.request());
        let has_account = requests.account(cx).is_some();
        let rows = send::rows(
            &stack,
            word,
            |branch| {
                let request = requests.of_branch(branch)?;
                Some((request.number, request.into.clone()))
            },
            |branch| stacks::known_there(repository, branch),
        );
        let view = cx.entity();
        let trunk = stacks::on_server(&stack.trunk, &stack).to_owned();
        let send = move |agreed, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| {
                this.send_stack(agreed, trunk.clone(), window, cx);
            });
        };
        send::open(&stack, rows, word, has_account, send, window, cx);
    }

    /// Requests that would look as if they were merged step aside first. Then all branches go, and
    /// then the requests follow.
    fn send_stack(
        &mut self,
        Agreed { branches, floors }: Agreed,
        trunk: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remotes = self.repository.read(cx).remotes().iter();
        let mut names = remotes.map(|(name, _)| name);
        let first = names.clone().next().cloned();
        let origin = names.find(|name| *name == "origin").cloned();
        let Some(remote) = origin.or(first) else {
            return;
        };
        let requests = self.requests.read(cx);
        let push = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if branches.is_empty() {
                this.send_requests(window, cx);
            } else {
                // The dialog has said what is replaced.
                this.run(Operation::SendStack { remote, branches }, cx);
            }
        };
        let (Some(account), Some(project)) = (requests.account(cx), requests.project().cloned())
        else {
            return push(self, window, cx);
        };
        self.sending = Some(floors.clone());
        let ready = hosting::call(account, cx, move |client| {
            client.make_way(&project, &trunk, &floors)
        });
        cx.spawn_in(window, async move |this, cx| {
            let ready = ready.await;
            let _ = this.update_in(cx, |this, window, cx| match ready {
                Ok(()) => push(this, window, cx),
                Err(problem) => {
                    this.sending = None;
                    fail("Nothing was sent", problem, window, cx);
                }
            });
        })
        .detach();
    }

    /// The branches have arrived: now their requests.
    fn send_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(floors) = self.sending.take() else {
            return;
        };
        let requests = self.requests.read(cx);
        let (Some(account), Some(project)) = (requests.account(cx), requests.project().cloned())
        else {
            return;
        };
        let word = project.service.request();
        let done = hosting::call(account, cx, move |client| {
            client.stack_requests(&project, &floors)
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match done {
                    Ok(created) if created.is_empty() => {}
                    Ok(created) => {
                        let names: Vec<_> = created.iter().map(|one| format!("#{one}")).collect();
                        let text = format!("Created {word} {}", names.join(", "));
                        window.push_notification(Notification::success(text), cx);
                    }
                    Err(problem) => {
                        let text = format!(
                            "{}. The branches are on the server. Send again to finish the \
                             requests.",
                            problem.trim_end_matches('.')
                        );
                        fail("Not all requests are done", text.into(), window, cx);
                    }
                }
                this.requests
                    .update(cx, |requests, cx| requests.refresh(true, cx));
            });
        })
        .detach();
    }

    pub fn reveal(&mut self, id: ObjectId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_statistics(window, cx);
        self.leave_stack(cx);
        self.history
            .update(cx, |history, cx| history.reveal(id, window, cx));
    }

    /// Runs the operation, or asks first when it would destroy something.
    pub fn perform(
        &mut self,
        Perform(operation): &Perform,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let operation = operation.clone();
        if operation == Operation::Fetch && self.postpone(Postponed::Fetch, cx) {
            return;
        }
        let risks = self
            .repository
            .read_with(cx, |repository, cx| repository.risks(operation.clone(), cx));
        cx.spawn_in(window, async move |this, cx| {
            let risks = risks.await;
            // An error here means that the window was closed meanwhile.
            let _ = this.update_in(cx, |this, window, cx| match risks {
                Ok(risks) if risks.is_empty() => this.run(operation, cx),
                Ok(risks) => {
                    let (view, run) = (cx.entity(), operation.clone());
                    dialogs::confirm(
                        &operation,
                        &risks,
                        move |_, cx| view.update(cx, |this, cx| this.run(run.clone(), cx)),
                        window,
                        cx,
                    );
                }
                Err(error) => window.push_notification(Notification::error(error.to_string()), cx),
            });
        })
        .detach();
    }

    fn run(&mut self, operation: Operation, cx: &mut Context<Self>) {
        self.history
            .update(cx, |history, cx| history.expect_change(cx));
        self.repository
            .update(cx, |repository, cx| repository.perform(operation, cx));
    }

    /// Takes back this step and no other. A notification stays for a while, and by then the newest
    /// step may be a different one.
    fn undo_only(&mut self, step: &Step, window: &mut Window, cx: &mut Context<Self>) {
        let journal = self.repository.read(cx).journal();
        if journal.next_undo() == Some(step) {
            return self.undo(1, window, cx);
        }
        let note = if journal.undoable().any(|one| one == step) {
            "Other changes came after it. The list beside Undo takes back several at once."
        } else {
            "It is undone already."
        };
        let note = Notification::info(note).title(step.title().to_owned());
        window.push_notification(note, cx);
    }

    /// Takes back so many steps. What they have changed on a server is asked about first.
    pub fn undo(&mut self, count: usize, window: &mut Window, cx: &mut Context<Self>) {
        let repository = self.repository.read(cx);
        let on_server = repository.undo_on_server(count);
        if on_server.is_empty() {
            return self.go_back(count, false, cx);
        }
        let title = match repository.journal().next_undo() {
            Some(step) if count == 1 => format!("Undo “{}”?", step.title()),
            _ => format!("Undo {count} steps?"),
        };
        let view = cx.entity();
        let answer = move |leaves_servers, _: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.go_back(count, leaves_servers, cx));
        };
        dialogs::confirm_on_server(title, on_server.join(" "), true, answer, window, cx);
    }

    fn go_back(&mut self, count: usize, leaves_servers: bool, cx: &mut Context<Self>) {
        let head = self.history.read(cx).head_place(cx);
        if let Some(at) = head.filter(|_| !self.shows_stack) {
            effects::play(Cue::Undone(at), cx);
        }
        self.history
            .update(cx, |history, cx| history.expect_change(cx));
        self.repository.update(cx, |repository, cx| {
            repository.undo(count, leaves_servers, cx);
        });
    }

    pub fn redo(&mut self, count: usize, window: &mut Window, cx: &mut Context<Self>) {
        let on_server = self.repository.read(cx).redo_on_server(count);
        let view = cx.entity();
        let run = move |cx: &mut App| {
            view.update(cx, |this, cx| {
                this.history
                    .update(cx, |history, cx| history.expect_change(cx));
                this.repository
                    .update(cx, |repository, cx| repository.redo(count, cx));
            });
        };
        if on_server.is_empty() {
            // This view is being changed right now, so it takes its turn after that.
            return cx.defer(run);
        }
        let title = match self.repository.read(cx).journal().next_redo() {
            Some(step) if count == 1 => format!("Redo “{}”?", step.title()),
            _ => format!("Redo {count} steps?"),
        };
        let answer = move |_, _: &mut Window, cx: &mut App| run(cx);
        dialogs::confirm_on_server(title, on_server.join(" "), false, answer, window, cx);
    }

    pub fn push(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.push_as(force, false, window, cx);
    }

    pub fn push_with_tags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push_as(false, true, window, cx);
    }

    /// The current branch, when its commits have moved with its stack. The server would refuse a
    /// push then, and a pull would bring the old ones back beside the new ones.
    fn moved_branch(&self, cx: &App) -> Option<String> {
        let repository = self.repository.read(cx);
        let head = repository.refs()?.head.branch()?;
        let mut floors = repository.stacks().iter().flat_map(|stack| &stack.floors);
        let floor = floors.find(|floor| floor.branch == head)?;
        matches!(floor.sent, Sent::Replaces { .. }).then(|| head.to_owned())
    }

    fn push_as(&mut self, force: bool, tags: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.postpone(Postponed::Push { force, tags }, cx) {
            return;
        }
        if !force && let Some(branch) = self.moved_branch(cx) {
            self.show_stack(Some(&branch), window, cx);
            return self.ask_to_send(window, cx);
        }
        let repository = self.repository.read(cx);
        let branch = repository.refs().and_then(|refs| refs.current());
        let Some(source) = branch.and_then(|branch| self.destination(branch, cx)) else {
            let note = if repository.remotes().is_empty() {
                self.ask(&Ask(Question::Publish), window, cx);
                return;
            } else {
                Notification::warning("Switch to a branch first.").title("Nothing to push")
            };
            return window.push_notification(note, cx);
        };
        let operation = Operation::Push {
            remote: source.remote,
            branch: source.branch,
            to: source.to,
            force,
            tags,
        };
        self.perform(&Perform(operation), window, cx);
    }

    /// Where the branch was pushed before, or the first remote when it never was.
    fn destination(&self, branch: &Branch, cx: &App) -> Option<push::Source> {
        let remotes = self.repository.read(cx).remotes();
        let own = branch.upstream.as_ref().and_then(|upstream| {
            // The name of a remote may contain a slash itself.
            let mut names = remotes.iter().map(|(name, _)| name);
            names.find_map(|name| {
                let to = upstream.name.strip_prefix(&format!("{name}/"))?;
                Some((name.clone(), to.to_owned()))
            })
        });
        let (remote, to) = own.or_else(|| {
            let (name, _) = remotes.first()?;
            Some((name.clone(), branch.name.clone()))
        })?;
        Some(push::Source {
            branch: branch.name.clone(),
            remote,
            to,
        })
    }

    fn push_options(&mut self, branch: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let repository = self.repository.read(cx);
        let Some(refs) = repository.refs() else {
            return;
        };
        let sources: Vec<_> = refs
            .branches
            .iter()
            .filter_map(|branch| self.destination(branch, cx))
            .collect();
        if sources.is_empty() {
            return self.push(false, window, cx);
        }
        let branch = branch.or_else(|| refs.head.branch());
        let mut names = sources.iter();
        let chosen = names.position(|source| Some(&*source.branch) == branch);
        let remotes = repository.remotes().iter().map(|(name, _)| name.clone());
        let remotes = remotes.collect();
        push::open(sources, remotes, chosen.unwrap_or(0), window, cx);
    }

    /// What needs the branches and servers waits until they are known, and says so. `false` when
    /// they are.
    fn postpone(&mut self, what: Postponed, cx: &mut Context<Self>) -> bool {
        if self.repository.read(cx).opening().is_none() {
            return false;
        }
        let (kind, words) = match what {
            Postponed::Fetch => (Kind::Fetch, "Fetching"),
            Postponed::Pull => (Kind::Pull, "Pulling"),
            Postponed::Push { .. } => (Kind::Push, "Pushing"),
        };
        self.postponed = Some(what);
        self.repository.update(cx, |repository, cx| {
            repository.promise(kind, words.into(), cx);
        });
        true
    }

    /// The repository is there: does what was clicked before.
    fn catch_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(what) = self.postponed.take() else {
            return;
        };
        let repository = self.repository.read(cx);
        let has_remote = !repository.remotes().is_empty();
        repository
            .activity()
            .clone()
            .update(cx, |activity, cx| activity.end(activity::End::Quiet, cx));
        match what {
            Postponed::Push { force, tags } => self.push_as(force, tags, window, cx),
            _ if !has_remote => {
                let note = "This repository has no server yet. Push adds one.";
                window.push_notification(Notification::info(note), cx);
            }
            Postponed::Fetch => self.perform(&Perform(Operation::Fetch), window, cx),
            Postponed::Pull => self.pull(&Pull, window, cx),
        }
    }

    pub fn pull(&mut self, _: &Pull, window: &mut Window, cx: &mut Context<Self>) {
        if self.postpone(Postponed::Pull, cx) {
            return;
        }
        if let Some(branch) = self.moved_branch(cx) {
            let note = format!(
                "The commits of {branch} have moved, and the server has the old ones. Send the \
                 stack instead."
            );
            self.show_stack(Some(&branch), window, cx);
            return window.push_notification(Notification::warning(note), cx);
        }
        let rebase = session::settings(cx).pull_with_rebase;
        self.perform(&Perform(Operation::Pull { rebase }), window, cx);
    }

    /// Where a new branch or tag begins: at the selected commit, or at `HEAD`.
    pub fn here(&self, cx: &App) -> Option<ObjectId> {
        match self.history.read(cx).selected() {
            Some(Selection::Commit { id, .. }) => Some(id),
            _ => self.repository.read(cx).refs()?.head.id(),
        }
    }

    pub fn ask(&mut self, Ask(question): &Ask, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity();
        let run = move |operation: Operation, window: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.perform(&Perform(operation), window, cx));
        };
        match question.clone() {
            Question::NewBranch { at } => dialogs::ask(
                "New branch",
                "Create branch",
                Questions {
                    fields: vec![Field::new("Name", "feature/name", "")],
                    option: Some(("Switch to it", true)),
                    ..Questions::default()
                },
                move |answers, window, cx| {
                    let name = branch_name(answers)?;
                    let switch = answers.option;
                    run(Operation::CreateBranch { name, at, switch }, window, cx);
                    Ok(())
                },
                window,
                cx,
            ),
            Question::NewFloor { on } => self.ask_floor(on, window, cx),
            Question::RenameBranch { name: from } => dialogs::ask(
                format!("Rename {from}"),
                "Rename branch",
                Questions {
                    fields: vec![Field::new("New name", "", from.clone())],
                    option: None,
                    ..Questions::default()
                },
                move |answers, window, cx| {
                    let (from, to) = (from.clone(), branch_name(answers)?);
                    run(Operation::RenameBranch { from, to }, window, cx);
                    Ok(())
                },
                window,
                cx,
            ),
            Question::NewTag { at } => dialogs::ask(
                "New tag",
                "Create tag",
                Questions {
                    fields: vec![
                        Field::new("Name", "v1.0", ""),
                        Field::new("Message", "Optional", ""),
                    ],
                    option: None,
                    ..Questions::default()
                },
                move |answers, window, cx| {
                    let name = branch_name(answers)?;
                    let message = Some(answers.text(1).to_owned()).filter(|text| !text.is_empty());
                    run(Operation::CreateTag { name, at, message }, window, cx);
                    Ok(())
                },
                window,
                cx,
            ),
            Question::Stash => dialogs::ask(
                "Stash changes",
                "Stash changes",
                Questions {
                    fields: vec![Field::new("Message", "Optional", "")],
                    option: None,
                    ..Questions::default()
                },
                move |answers, window, cx| {
                    let message = answers.text(0).to_owned();
                    run(Operation::Stash { message }, window, cx);
                    Ok(())
                },
                window,
                cx,
            ),
            Question::AddRemote => {
                let has_origin = self
                    .repository
                    .read(cx)
                    .remotes()
                    .iter()
                    .any(|(name, _)| name == "origin");
                dialogs::ask(
                    "Add remote",
                    "Add remote",
                    Questions {
                        fields: vec![
                            Field::new("Address", "https://github.com/name/project.git", ""),
                            Field::new("Name", "origin", if has_origin { "" } else { "origin" }),
                        ],
                        option: None,
                        ..Questions::default()
                    },
                    move |answers, window, cx| {
                        let url = answers.required(0, "Enter an address.")?;
                        let name = answers.required(1, "Enter a name.")?;
                        run(Operation::AddRemote { name, url }, window, cx);
                        Ok(())
                    },
                    window,
                    cx,
                );
            }
            Question::AddTo { paths } => self.ask_commit(paths, window, cx),
            Question::Bisect => {
                let repository = self.repository.clone();
                let is_free = repository.read(cx).progress().is_none();
                let is_free = is_free && repository.read(cx).bisect().is_none();
                let was_asked = is_free
                    && repository.update(cx, |repository, cx| hunt::ask(repository, window, cx));
                if !was_asked {
                    let note = if is_free {
                        "There is no earlier commit to compare with."
                    } else {
                        "Finish what Git has begun first."
                    };
                    window.push_notification(Notification::warning(note), cx);
                }
            }
            Question::NewWorktree { branch, from } => {
                let repository = self.repository.read(cx);
                let read = repository.read(move |repo| repo.main_root(), cx);
                cx.spawn_in(window, async move |_, cx| {
                    let main = read.await;
                    let _ = cx.update(|window, cx| match main {
                        Ok(main) => worktrees::ask(main, branch, from, run, window, cx),
                        Err(error) => {
                            window.push_notification(Notification::error(error.to_string()), cx);
                        }
                    });
                })
                .detach();
            }
            Question::Publish => self.publish(window, cx),
            Question::Push { branch } => self.push_options(branch.as_deref(), window, cx),
            Question::NewRequest { branch } => self.new_request(branch, window, cx),
            Question::Confirm(operation) => {
                // It says what there is to decide, and asks as well.
                if let Some(show) = self.clashing(&operation, cx) {
                    return self.show_clashes(&show, window, cx);
                }
                let asked = operation.clone();
                dialogs::confirm(
                    &operation,
                    &[],
                    move |window, cx| run(asked.clone(), window, cx),
                    window,
                    cx,
                );
            }
            Question::EditMessage { commit } => self.with_line(commit, window, cx, {
                move |_, base, line, window, cx| {
                    let old = line.first().map(|(_, message)| message.clone());
                    let old = old.unwrap_or_default();
                    let (subject, body) = old.split_once('\n').unwrap_or((&old, ""));
                    let fields = vec![
                        Field::new("Message", "", subject.to_owned()),
                        Field::new("Description", "Optional", body.trim().to_owned()).long(),
                    ];
                    dialogs::ask(
                        "Edit message",
                        "Save message",
                        Questions {
                            fields,
                            option: None,
                            ..Questions::default()
                        },
                        move |answers, window, cx| {
                            let subject = answers.required(0, "Enter a message.")?;
                            let message = format!("{subject}\n\n{}", answers.text(1));
                            let message = message.trim().to_owned();
                            let plan = line.iter().map(|(id, _)| Planned {
                                commit: *id,
                                action: if *id == commit {
                                    PlannedAction::Reword(message.clone())
                                } else {
                                    PlannedAction::Keep
                                },
                            });
                            let plan = plan.collect();
                            run(Operation::Rearrange { base, plan }, window, cx);
                            Ok(())
                        },
                        window,
                        cx,
                    );
                }
            }),
            Question::Rearrange { from } => self.with_line(from, window, cx, {
                move |_, base, line, window, cx| {
                    dialogs::rearrange(base, line, run, window, cx);
                }
            }),
        }
    }

    /// Lets the user choose the commit that some changes belong to.
    fn ask_commit(
        &mut self,
        paths: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repository = self.repository.read(cx);
        if !repository.can_add() {
            let note = Notification::warning(if repository.progress().is_some() {
                "Finish or abort what Git has begun first."
            } else {
                "There are no changes that could go into a commit."
            });
            return window.push_notification(note, cx);
        }
        let paths = paths.or_else(|| repository.next_files());
        let names = paths.clone().unwrap_or_else(|| {
            let files = repository.status().files.iter();
            let staged = files.filter(|file| file.staged.is_some());
            staged.map(FileStatus::name).collect()
        });
        let read = repository.read(move |repo| repo.changed_by(&names, RELATED), cx);
        cx.spawn_in(window, async move |this, cx| {
            // Without them the list is only longer to look through.
            let related = read.await.unwrap_or_default().into_iter().collect();
            let _ = this.update_in(cx, |this, window, cx| {
                let line: Vec<_> = additions::line(this.repository.read(cx))
                    .into_iter()
                    .cloned()
                    .collect();
                if line.is_empty() {
                    let note = "The last commit is a merge, which cannot take changes.";
                    return window.push_notification(Notification::warning(note), cx);
                }
                additions::open(&line, &related, &paths, window, cx);
            });
        })
        .detach();
    }

    /// Creates an empty repository on a service and pushes the current branch there.
    fn publish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let refs = self.repository.read(cx).refs();
        if refs.is_none_or(|refs| refs.current().is_none()) {
            let note = Notification::warning("Make a commit on a branch first.");
            return window.push_notification(note.title("Nothing to push"), cx);
        }
        let accounts = session::session(cx).accounts.clone();
        if accounts.is_empty() {
            return self.ask(&Ask(Question::AddRemote), window, cx);
        }
        let choices = accounts.iter().map(|account| {
            SharedString::from(format!("{}: {}", services::label(account), account.name))
        });
        let questions = Questions {
            choices: choices.collect(),
            fields: vec![Field::new("Name", "", self.repository.read(cx).name())],
            option: Some(("Private", true)),
            ..Questions::default()
        };
        let view = cx.entity();
        dialogs::ask(
            "Publish repository",
            "Publish",
            questions,
            move |answers, window, cx| {
                let name = branch_name(answers)?;
                let is_private = answers.option;
                let account = accounts.get(answers.choice).cloned();
                let account = account.ok_or("Choose an account.")?;
                let create = hosting::call(account, cx, move |client| {
                    client.create_project(&name, is_private)
                });
                view.update(cx, |_, cx| {
                    cx.spawn_in(window, async move |this, cx| {
                        let created = create.await;
                        let _ = this.update_in(cx, |this, window, cx| match created {
                            Ok(created) => {
                                let running = this.repository.read(cx).running().cloned();
                                if let Some(title) = running {
                                    let problem = format!(
                                        "{} was created, but {title} is running. Add it as a \
                                         remote afterwards.",
                                        created.url
                                    );
                                    let title = "Not pushed yet";
                                    return fail(title, problem.into(), window, cx);
                                }
                                this.is_publishing = true;
                                this.run(
                                    Operation::AddRemote {
                                        name: "origin".into(),
                                        url: created.url,
                                    },
                                    cx,
                                );
                            }
                            Err(problem) => fail("Could not publish", problem, window, cx),
                        });
                    })
                    .detach();
                });
                Ok(())
            },
            window,
            cx,
        );
    }

    /// Pushes as soon as the new remote is known.
    fn push_when_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.waiting = Some(cx.observe_in(
            &self.repository.clone(),
            window,
            |this, repository, window, cx| {
                let repository = repository.read(cx);
                if !repository.remotes().is_empty() && repository.running().is_none() {
                    this.waiting = None;
                    this.push(false, window, cx);
                }
            },
        ));
    }

    fn new_request(&mut self, branch: String, window: &mut Window, cx: &mut Context<Self>) {
        let requests = self.requests.read(cx);
        let Some(project) = requests.project().cloned() else {
            let note = Notification::warning("The remote is on no service that RGit knows.");
            return window.push_notification(note, cx);
        };
        // Without an account the page of the service does the same job.
        let Some(account) = requests.account(cx) else {
            return cx.open_url(&project.new_request_page(&branch));
        };
        let is_there = |name: &str| self.known_remote_branch(name, cx).is_some();
        if !is_there(&branch) {
            let note = Notification::warning(format!("Push {branch} first."));
            return window.push_notification(note, cx);
        }
        let mains = ["main", "master", "develop"];
        let into = mains
            .into_iter()
            .find(|name| *name != branch && is_there(name));
        let title = branch
            .rsplit('/')
            .next()
            .unwrap_or(&branch)
            .replace(['-', '_'], " ");
        let questions = Questions {
            fields: vec![
                Field::new("Title", "", title),
                Field::new("Description", "Optional", "").long(),
                Field::new("Into branch", "main", into.unwrap_or_default()),
            ],
            ..Questions::default()
        };
        let view = cx.entity();
        let word = project.service.request();
        dialogs::ask(
            format!("New {word} from {branch}"),
            format!("Create {word}"),
            questions,
            move |answers, window, cx| {
                let title = answers.required(0, "Enter a title.")?;
                let into = answers.required(2, "Enter the branch it goes into.")?;
                let (text, from) = (answers.text(1).to_owned(), branch.clone());
                let project = project.clone();
                let create = hosting::call(account.clone(), cx, move |client| {
                    client.create_request(&project, &title, &text, &from, &into)
                });
                view.update(cx, |_, cx| {
                    cx.spawn_in(window, async move |this, cx| {
                        let created = create.await;
                        let _ = this.update_in(cx, |this, window, cx| match created {
                            Ok(request) => {
                                let text = format!("Created {word} #{}", request.number);
                                window.push_notification(Notification::success(text), cx);
                                this.requests
                                    .update(cx, |requests, cx| requests.refresh(true, cx));
                            }
                            Err(problem) => fail("Could not create it", problem, window, cx),
                        });
                    })
                    .detach();
                });
                Ok(())
            },
            window,
            cx,
        );
    }

    /// To a request or a run. A repository that has just been opened knows neither yet.
    pub fn lead_to(&mut self, target: inbox::Target, window: &mut Window, cx: &mut Context<Self>) {
        let number = match target.goal {
            Goal::Request(number) | Goal::Remark(number) => Some(number),
            Goal::Checks(..) | Goal::Run(_) => None,
        };
        let is_known = number.is_none_or(|number| self.requests.read(cx).find(number).is_some());
        self.awaited = Some(target);
        if !is_known {
            self.requests
                .update(cx, |requests, cx| requests.refresh(true, cx));
        }
        self.arrive(window, cx);
    }

    fn arrive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let requests = self.requests.read(cx);
        let is_ready = |target: &mut inbox::Target| {
            let is_here = requests
                .project()
                .is_some_and(|project| inbox::is_same(project, &target.project));
            is_here
                && match target.goal {
                    Goal::Request(number) | Goal::Remark(number) => {
                        requests.find(number).is_some() || requests.is_settled()
                    }
                    Goal::Checks(..) | Goal::Run(_) => true,
                }
        };
        let Some(target) = self.awaited.take_if(is_ready) else {
            return;
        };
        match target.goal {
            Goal::Run(id) => {
                self.show_runs(Runs::All, window, cx);
                self.runs.update(cx, |runs, cx| runs.choose(id, cx));
            }
            Goal::Checks(number, head) => {
                self.show_runs(Runs::Request(number, head), window, cx);
            }
            Goal::Request(number) | Goal::Remark(number) => {
                let request = self.requests.read(cx).find(number).cloned();
                let Some(request) = request else {
                    // It is closed by now, or the service does not answer.
                    return open_page(&target.page, cx);
                };
                let is_remark = matches!(target.goal, Goal::Remark(_));
                self.awaited_remark = is_remark.then_some(number);
                self.show_request(request, window, cx);
            }
        }
    }

    /// To the line of the newest remark, as soon as both the remarks and the files are there.
    fn arrive_at_remark(&mut self, cx: &mut Context<Self>) {
        let Some(number) = self.awaited_remark else {
            return;
        };
        let files = self.files.read(cx);
        let comparison = files.showing().comparison();
        let discussion = self.discussion.read(cx);
        let is_it = discussion.subject().is_some_and(|(_, one)| one == number);
        let review = discussion.review(comparison);
        let Some(review) = review.filter(|_| is_it && !discussion.is_reading()) else {
            return;
        };
        let newest = review
            .threads
            .iter()
            .max_by_key(|thread| thread.remarks.last().map(|remark| remark.time));
        let Some(place) = newest.and_then(|thread| thread.place.clone()) else {
            // It is about the whole request, and stands beside the files.
            self.awaited_remark = None;
            return;
        };
        if !files.has(&place.path) {
            return;
        }
        self.awaited_remark = None;
        self.files
            .update(cx, |files, cx| files.select_path(&place.path, cx));
        if let Some(line) = place.new {
            self.diff.update(cx, |diff, cx| {
                diff.land_in(comparison, place.path, line, cx);
            });
        }
    }

    pub fn on_request(
        &mut self,
        &OnRequest(number, step): &OnRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(request) = self.requests.read(cx).find(number).cloned() else {
            return;
        };
        match step {
            RequestStep::Show => self.show_request(request, window, cx),
            RequestStep::CheckOut => {
                let refs = self.repository.read(cx).refs();
                let is_local =
                    refs.is_some_and(|refs| refs.branches.iter().any(|b| b.name == request.from));
                let operation = if is_local {
                    Operation::Switch {
                        branch: request.from,
                    }
                } else {
                    Operation::Track {
                        remote_branch: self.remote_branch(&request.from, cx),
                    }
                };
                self.perform(&Perform(operation), window, cx);
            }
            RequestStep::Merge | RequestStep::Close => self.finish(request, step, window, cx),
        }
    }

    /// Asks, and then merges or closes a request.
    fn finish(
        &mut self,
        request: Request,
        step: RequestStep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let requests = self.requests.read(cx);
        let (Some(project), Some(account)) = (requests.project().cloned(), requests.account(cx))
        else {
            return;
        };
        let is_on_other = requests.of_branch(&request.into).is_some();
        if step != RequestStep::Merge || !is_on_other {
            return self.ask_to_finish(request, step, &[], window, cx);
        }
        // On GitHub those below it may go along. That has to be said before.
        let number = request.number;
        let below = hosting::call(account, cx, move |client| {
            client.merged_along(&project, number)
        });
        cx.spawn_in(window, async move |this, cx| {
            let below = below.await;
            let _ = this.update_in(cx, |this, window, cx| match below {
                Ok(below) => this.ask_to_finish(request, step, &below, window, cx),
                Err(problem) => fail("The service refused", problem, window, cx),
            });
        })
        .detach();
    }

    fn ask_to_finish(
        &mut self,
        request: Request,
        step: RequestStep,
        below: &[u64],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let number = request.number;
        let is_merge = step == RequestStep::Merge;
        let verb = if is_merge { "Merge" } else { "Close" };
        let requests = self.requests.read(cx);
        let (Some(project), Some(account)) = (requests.project().cloned(), requests.account(cx))
        else {
            return;
        };
        let text = if is_merge && !below.is_empty() {
            let names: Vec<_> = below.iter().map(|one| format!("#{one}")).collect();
            format!(
                "It is part of a stack, so {} on {} with it. RGit cannot undo that.",
                match names.as_slice() {
                    [one] => format!("{one} is merged"),
                    all => format!("{} are merged", all.join(", ")),
                },
                project.service.name()
            )
        } else if is_merge {
            format!(
                "{} goes into {} on {}. RGit cannot undo that.",
                request.from,
                request.into,
                project.service.name()
            )
        } else {
            "Nothing is merged. It can be opened again on the service.".to_owned()
        };
        let view = cx.entity();
        dialogs::confirm_text(
            format!("{verb} #{number}"),
            text,
            false,
            move |window, cx| {
                let (project, request) = (project.clone(), request.clone());
                let done = hosting::call(account.clone(), cx, move |client| {
                    if is_merge {
                        client.merge_request(&project, &request)
                    } else {
                        client
                            .close_request(&project, request.number)
                            .map(|()| Merged::Done)
                    }
                });
                view.update(cx, |_, cx| {
                    cx.spawn_in(window, async move |this, cx| {
                        let result = done.await;
                        let _ = this.update_in(cx, |this, window, cx| match result {
                            Ok(merged) => {
                                let is_merge = is_merge.then_some(merged);
                                this.request_done(is_merge, number, window, cx);
                            }
                            Err(problem) => {
                                fail("The service refused", problem, window, cx);
                            }
                        });
                    })
                    .detach();
                });
            },
            window,
            cx,
        );
    }

    fn request_done(
        &mut self,
        merged: Option<Merged>,
        number: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = match merged {
            Some(Merged::Done) => format!("Merged #{number}"),
            Some(Merged::Queued) => format!("#{number} waits for its turn to be merged"),
            None => format!("Closed #{number}"),
        };
        window.push_notification(Notification::success(text), cx);
        self.requests
            .update(cx, |requests, cx| requests.refresh(true, cx));
        // The stack stays: it says what comes next.
        if !self.shows_stack {
            self.history
                .update(cx, |history, cx| history.go_to_changes(cx));
            self.files
                .update(cx, |files, cx| files.show(Showing::Working, cx));
        }
        if merged.is_some() {
            self.run(Operation::Fetch, cx);
        }
    }

    /// The name under which this computer knows a branch of the service.
    fn remote_branch(&self, branch: &str, cx: &App) -> String {
        let known = self.known_remote_branch(branch, cx);
        known.unwrap_or_else(|| format!("origin/{branch}"))
    }

    fn known_remote_branch(&self, branch: &str, cx: &App) -> Option<String> {
        let repository = self.repository.read(cx);
        let refs = repository.refs()?;
        // `origin` first: that is the one whose requests are shown. The name of a remote may
        // contain a slash, so it cannot be cut off at the first one.
        let remotes = repository.remotes().iter().map(|(name, _)| name.as_str());
        let mut names = std::iter::once("origin")
            .chain(remotes)
            .map(|remote| format!("{remote}/{branch}"));
        names.find(|name| refs.remotes.iter().any(|remote| remote.name == *name))
    }

    /// Shows what a pull request changes. Its commits may have to be fetched before.
    fn show_request(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let requests = self.requests.read(cx);
        let Some(project) = requests.project() else {
            return;
        };
        let words = (project.service.request(), project.service.name());
        let account = requests
            .account(cx)
            .map(|account| (project.clone(), account));
        let checks = requests.checks(&request);
        let look = requests.look(request.number).cloned();
        let into = self.remote_branch(&request.into, cx);
        let refs = self.repository.read(cx).refs();
        let into = refs.and_then(|refs| {
            let mut remotes = refs.remotes.iter();
            remotes.find(|remote| remote.name == into).map(|r| r.id)
        });
        let Some(into) = into else {
            let note = Notification::warning("Fetch first: its branches are not known here yet.");
            return window.push_notification(note, cx);
        };
        let read = self.repository.read(cx).read(
            {
                // Bitbucket only tells the beginning of its name.
                let head = request.head.clone();
                move |repo| {
                    let Some(head) = repo.commit_named(&head) else {
                        return Ok(None);
                    };
                    let Some(base) = repo.merge_base(into, head)? else {
                        return Ok(None);
                    };
                    let name = head.to_string();
                    let before = look.as_ref().and_then(|look| look.before(&name));
                    let news = before.map(|(version, is_unseen)| {
                        let seen = repo.commit_named(&version.head);
                        // All changes can be shown without it.
                        let since = seen.and_then(|seen| {
                            let since = repo.since(seen, head, into);
                            since
                                .inspect_err(|error| tracing::warn!(%error, "what is new?"))
                                .ok()
                        });
                        let news = News {
                            seen_at: version.seen_at,
                            since,
                        };
                        (news, is_unseen)
                    });
                    Ok(Some((base, head, news)))
                }
            },
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let found = read.await;
            let _ = this.update_in(cx, |this, window, cx| match found {
                Ok(Some((base, head, news))) => {
                    let (news, is_unseen) = news.unzip();
                    let since = news.as_ref().and_then(|news| news.since.as_ref());
                    let since = since.filter(|since| !since.is_empty);
                    // The way to a remark may lead to a line that is not new.
                    let is_only_new =
                        is_unseen == Some(true) && since.is_some() && this.awaited_remark.is_none();
                    let news_shown = since.map(Since::comparison);
                    let number = request.number;
                    if let Some((project, account)) = account {
                        let about = About {
                            project,
                            account,
                            request: request.clone(),
                            comparison: Comparison::Between(base, head),
                            news: news_shown,
                        };
                        this.discussion.update(cx, |discussion, cx| {
                            discussion.begin(about, cx);
                            discussion.read(cx);
                        });
                        this.follow_draft(base, head, cx);
                    }
                    let showing = Showing::Request {
                        request: Box::new(request),
                        checks,
                        base,
                        head,
                        words,
                        news: news.map(Box::new),
                        is_only_new,
                    };
                    this.close_page(window, cx);
                    this.leave_stack(cx);
                    this.files.update(cx, |files, cx| files.show(showing, cx));
                    this.look_at_request(number, head, cx);
                }
                _ => window.push_notification(
                    Notification::warning("Fetch first: its commits are not on this computer yet."),
                    cx,
                ),
            });
        })
        .detach();
    }

    /// The request has other commits than when remarks were written: they go along to their lines.
    fn follow_draft(&mut self, base: ObjectId, head: ObjectId, cx: &mut Context<Self>) {
        let draft = self.discussion.read(cx).draft().cloned();
        let Some(draft) = draft.filter(|draft| !draft.is_about(base, head)) else {
            return;
        };
        let before = draft.clone();
        let read = self
            .repository
            .read(cx)
            .read(move |repo| Ok(draft.follow(repo, base, head)), cx);
        cx.spawn(async move |this, cx| {
            let Ok(now) = read.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.discussion
                    .update(cx, |discussion, cx| discussion.moved(&before, now, cx));
            });
        })
        .detach();
    }

    /// Remembers this version as the one the user knows, once it was on the screen for a moment.
    fn look_at_request(&mut self, number: u64, version: ObjectId, cx: &mut Context<Self>) {
        self.looking_at = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LOOK).await;
            let _ = this.update(cx, |this, cx| {
                let is_there = matches!(
                    this.files.read(cx).showing(),
                    Showing::Request { request, head, .. }
                        if request.number == number && *head == version
                );
                if is_there {
                    this.requests.update(cx, |requests, cx| {
                        requests.looked_at(number, &version.to_string(), cx);
                    });
                }
            });
        }));
    }

    /// Asks for the words, and sends them. They come back when the service does not take them.
    pub fn say(&mut self, Say(saying): &Say, window: &mut Window, cx: &mut Context<Self>) {
        let comparison = self.files.read(cx).showing().comparison();
        let discussion = self.discussion.read(cx);
        let Some(about) = discussion.about(comparison) else {
            return;
        };
        let number = about.request.number;
        let (meant, is_news) = (about.comparison, discussion.is_news(comparison));
        let (saying, begun) = match saying {
            Saying::Suggest(place, line) => (
                Saying::Remark(Some(place.clone())),
                suggestion(about.project.service, line),
            ),
            saying => (saying.clone(), String::new()),
        };
        let saying = &saying;
        if let (Saying::Remark(Some(place)), true) = (saying, is_news) {
            return self.remark_on_news(place.clone(), begun, meant, window, cx);
        }
        let (title, verb) = match saying {
            Saying::Approve | Saying::Settle(..) => {
                if discussion.is_sending() {
                    return;
                }
                return self.send(saying.clone(), window, cx);
            }
            Saying::Refuse => (
                format!("What has to change in #{number}?"),
                "Request changes",
            ),
            Saying::Remark(None) => (format!("Comment on #{number}"), "Comment"),
            Saying::Remark(Some(place)) => (title_of(place), "Comment"),
            Saying::Answer(id) => {
                let thread = discussion.thread(id);
                let last = thread.and_then(|thread| thread.remarks.last());
                let whom = last.map_or("the remark", |remark| &remark.author);
                (format!("Reply to {whom}"), "Reply")
            }
            Saying::Edit(id) => return self.edit_note(*id, window, cx),
            Saying::Discard(id) => return self.discard_note(*id, window, cx),
            Saying::Finish => return self.finish_review(window, cx),
            // It has become a remark above.
            Saying::Suggest(..) => return,
        };
        self.ask_for_words(title, verb, saying.clone(), (begun, None), window, cx);
    }

    /// The service wants to know the line by its place among all changes of the request.
    fn remark_on_news(
        &mut self,
        place: rgit_hosting::Place,
        begun: String,
        comparison: Comparison,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let meant = self.discussion.read(cx).subject();
        let read = self.repository.read(cx).read(
            move |repo| {
                let changes = repo.changes(comparison)?;
                let Some(file) = changes.into_iter().find(|file| file.path == place.path) else {
                    return Ok(None);
                };
                let from = file.from;
                let diff = repo.diff(comparison, &file.path, from.as_deref(), CONTEXT_LINES)?;
                let mut lines = diff.hunks.iter().flat_map(|hunk| &hunk.lines);
                let line = lines.find(|line| line.new.is_some() && line.new == place.new);
                Ok(line.map(|line| rgit_hosting::Place {
                    old: line.old.filter(|_| line.kind != LineKind::Added),
                    from,
                    ..place
                }))
            },
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let found = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.discussion.read(cx).subject() != meant {
                    return;
                }
                let Ok(Some(place)) = found else {
                    let note = "This line is as it was before the request, so nobody can comment \
                                on it there.";
                    return window.push_notification(Notification::warning(note), cx);
                };
                let title = title_of(&place);
                let saying = Saying::Remark(Some(place));
                this.ask_for_words(title, "Comment", saying, (begun, None), window, cx);
            });
        })
        .detach();
    }

    fn ask_for_words(
        &mut self,
        title: String,
        verb: &'static str,
        saying: Saying,
        (text, problem): (String, Option<SharedString>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hint = "Everybody who can see the request can read it";
        let is_remark = matches!(saying, Saying::Remark(Some(_)));
        // Whoever has begun a review goes on with it.
        let has_draft = self.discussion.read(cx).draft().is_some();
        let questions = Questions {
            fields: vec![Field::new("Text", hint, text).long()],
            option: is_remark.then_some(("Keep it for my review, to send all at once", has_draft)),
            problem,
            ..Questions::default()
        };
        let view = cx.entity();
        // Words for this request must not go to another one that was opened meanwhile.
        let meant = self.discussion.read(cx).subject();
        dialogs::ask(
            title.clone(),
            verb,
            questions,
            move |answers, window, cx| {
                let text = answers.required(0, "Write something first.")?;
                if view.read(cx).discussion.read(cx).subject() != meant {
                    return Err(
                        "Another request is open by now. Copy your text and go back.".into(),
                    );
                }
                if let (Saying::Remark(Some(place)), true) = (&saying, answers.option) {
                    let discussion = view.read(cx).discussion.clone();
                    let is_kept = discussion.update(cx, |discussion, cx| {
                        discussion.keep(place.clone(), text.clone(), cx)
                    });
                    return if is_kept {
                        Ok(())
                    } else {
                        Err("Your other remarks are still being prepared. Try again.".into())
                    };
                }
                let (saying, title, meant) = (saying.clone(), title.clone(), meant.clone());
                view.update(cx, |this, cx| {
                    let sent = this.discussion.update(cx, |discussion, cx| {
                        discussion.say(&saying, text.clone(), cx)
                    });
                    cx.spawn_in(window, async move |this, cx| {
                        let result = sent.await;
                        let _ = this.update_in(cx, |this, window, cx| match result {
                            Ok(()) => {
                                window.push_notification(Notification::success("Sent"), cx);
                            }
                            // Nobody wants to write it again.
                            Err(problem)
                                if !window.has_active_dialog(cx)
                                    && this.discussion.read(cx).subject() == meant =>
                            {
                                let refused = (text, Some(problem));
                                this.ask_for_words(title, verb, saying, refused, window, cx);
                            }
                            Err(problem) => {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                                let problem = format!("{problem}. Your text is in the clipboard.");
                                fail("Could not send it", problem.into(), window, cx);
                            }
                        });
                    })
                    .detach();
                });
                Ok(())
            },
            window,
            cx,
        );
    }

    /// Sends what needs no words.
    fn edit_note(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = self.discussion.read(cx).note(id).cloned() else {
            return;
        };
        let questions = Questions {
            fields: vec![
                Field::new("Text", "Sent together with your review", note.text.clone()).long(),
            ],
            ..Questions::default()
        };
        let discussion = self.discussion.clone();
        let save = move |answers: &Answers, _: &mut Window, cx: &mut App| {
            let text = answers.required(0, "Write something first.")?;
            discussion.update(cx, |discussion, cx| discussion.rewrite(id, Some(text), cx));
            Ok(())
        };
        dialogs::ask(title_of(&note.place()), "Save", questions, save, window, cx);
    }

    fn discard_note(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = self.discussion.read(cx).note(id).cloned() else {
            return;
        };
        let discussion = self.discussion.clone();
        dialogs::confirm_text(
            "Discard this remark".to_owned(),
            note.text,
            true,
            move |_, cx| {
                discussion.update(cx, |discussion, cx| discussion.rewrite(id, None, cx));
            },
            window,
            cx,
        );
    }

    /// Sends the remarks that wait, with a verdict and maybe some words about the whole.
    fn finish_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let discussion = self.discussion.read(cx);
        let comparison = self.files.read(cx).showing().comparison();
        let Some(about) = discussion.about(comparison) else {
            return;
        };
        let draft = discussion.draft().cloned().unwrap_or_default();
        let count = draft.remarks.len();
        // The others go with the summary, and that may have been emptied.
        let has_lines = draft.remarks.iter().any(crate::drafts::Note::has_line);
        let mut verdicts = vec![
            (Decision::Comment, "Only comment"),
            (Decision::Approve, "Approve"),
        ];
        if rgit_hosting::Client::can_refuse(about.project.service) {
            verdicts.push((Decision::Refuse, "Request changes"));
        }
        let title = format!(
            "Send {} on #{}",
            stacks::counted(count, "remark"),
            about.request.number
        );
        let meant = discussion.subject();
        let hint = "About the whole request (optional)";
        let questions = Questions {
            fields: vec![Field::new("Summary", hint, draft.summary()).long()],
            choices: verdicts.iter().map(|(_, label)| (*label).into()).collect(),
            ..Questions::default()
        };
        let view = cx.entity();
        let submit = move |answers: &Answers, window: &mut Window, cx: &mut App| {
            let verdict = verdicts
                .get(answers.choice)
                .map_or(Decision::Comment, |one| one.0);
            let text = answers.text(0).to_owned();
            if text.is_empty() && (verdict == Decision::Refuse || !has_lines) {
                return Err("Write what this is about.".into());
            }
            if view.read(cx).discussion.read(cx).subject() != meant {
                return Err("Another request is open by now.".into());
            }
            view.update(cx, |this, cx| {
                let sent = this.discussion.update(cx, |discussion, cx| {
                    discussion.finish(text.clone(), verdict, cx)
                });
                cx.spawn_in(window, async move |this, cx| {
                    let result = sent.await;
                    let _ = this.update_in(cx, |_, window, cx| match result {
                        Ok(()) => {
                            window.push_notification(Notification::success("Review sent"), cx);
                        }
                        Err(problem) => {
                            let text = format!(
                                "{}. What did not arrive is still here.",
                                problem.trim_end_matches('.')
                            );
                            fail("Not all of the review was sent", text.into(), window, cx);
                        }
                    });
                })
                .detach();
            });
            Ok(())
        };
        dialogs::ask(title, "Send review", questions, submit, window, cx);
    }

    fn send(&mut self, saying: Saying, window: &mut Window, cx: &mut Context<Self>) {
        let done = match saying {
            Saying::Settle(_, true) => "Resolved",
            Saying::Settle(_, false) => "Opened again",
            _ => "Approved",
        };
        let sent = self.discussion.update(cx, |discussion, cx| {
            discussion.say(&saying, String::new(), cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = sent.await;
            let _ = this.update_in(cx, |_, window, cx| match result {
                Ok(()) => window.push_notification(Notification::success(done), cx),
                Err(problem) => fail("The service refused", problem, window, cx),
            });
        })
        .detach();
    }

    pub fn open_page(
        &mut self,
        OpenPage(page): &OpenPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let requests = self.requests.read(cx);
        let Some(project) = requests.project() else {
            let note = Notification::warning("The remote is on no service that RGit knows.");
            return window.push_notification(note, cx);
        };
        let url = match page {
            Page::Repository => project.page(),
            Page::Commit(id) => project.commit_page(&id.to_string()),
            Page::Branch(name) => project.branch_page(name),
            Page::Request(number) => match requests.find(*number) {
                Some(request) => request.page.clone(),
                None => return,
            },
        };
        // The address comes from a server. Anything but a web page has no business here.
        if url.starts_with("https://") || url.starts_with("http://") {
            cx.open_url(&url);
        }
    }

    /// Reads the commits from `first` to `HEAD` and what they stand on.
    fn with_line(
        &mut self,
        first: ObjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(
            &mut Self,
            Option<ObjectId>,
            Vec<(ObjectId, String)>,
            &mut Window,
            &mut Context<Self>,
        ) + 'static,
    ) {
        let read = self.repository.read(cx).read(
            move |repo| {
                let base = repo.details(first)?.parents.first().copied();
                Ok((base, repo.line_from(first)?))
            },
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((base, line)) => then(this, base, line, window, cx),
                Err(error @ Error::HasMerges) => {
                    window.push_notification(Notification::warning(error.to_string()), cx);
                }
                Err(error) => window.push_notification(Notification::error(error.to_string()), cx),
            });
        })
        .detach();
    }

    pub fn compare(&mut self, compare: &Compare, window: &mut Window, cx: &mut Context<Self>) {
        self.close_page(window, cx);
        self.leave_stack(cx);
        let Compare { from, to } = compare.clone();
        let showing = Showing::Between { from, to };
        self.files.update(cx, |files, cx| files.show(showing, cx));
    }

    /// Searches the files of a commit: those on the screen, or else the newest ones.
    pub fn search(
        &mut self,
        mode: Mode,
        commit: Option<ObjectId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let explored = self.explorer.read(cx).commit();
        let explored = explored.filter(|_| self.shows_explorer);
        let newest = || self.repository.read(cx).refs()?.head.id();
        let Some(commit) = commit.or(explored).or_else(newest) else {
            return;
        };
        if window.has_active_dialog(cx) {
            return;
        }
        let repository = self.repository.clone();
        let last = self.search.take();
        self.search = Some(search::open(last, repository, commit, mode, window, cx));
    }

    /// The search that is open, or was the last one.
    pub fn last_search(&self) -> Option<&Entity<Search>> {
        self.search.as_ref()
    }

    /// Opens a place that was found. The way back leads here.
    pub fn visit(
        &mut self,
        commit: ObjectId,
        path: &str,
        line: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.trail.leave(self.place(None, cx));
        let place = Place::File {
            commit,
            path: path.to_owned(),
            line,
        };
        self.go_to(place, window, cx);
    }

    pub fn show_clashes(
        &mut self,
        ShowClashes { id, name }: &ShowClashes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repository = self.repository.read(cx);
        let files = repository.clashes(*id).to_vec();
        let head = repository.refs().map(|refs| &refs.head);
        let Some(ours) = head.and_then(rgit_core::Head::id) else {
            return;
        };
        let branch = head.and_then(|head| head.branch()).unwrap_or("HEAD");
        let branch = SharedString::from(branch.to_owned());
        // Meanwhile the branch may have been changed so that nothing clashes any more.
        if files.is_empty() || window.has_active_dialog(cx) {
            return;
        }
        let trial = Trial {
            ours: (ours, branch),
            theirs: (*id, name.clone()),
            files,
        };
        let repository = self.repository.clone();
        clashes::open(trial, &repository, window, cx);
    }

    /// The branch, when merging it would stop at conflicts.
    fn clashing(&self, operation: &Operation, cx: &App) -> Option<ShowClashes> {
        let Operation::Merge { branch } = operation else {
            return None;
        };
        let repository = self.repository.read(cx);
        let id = repository.refs()?.branch(branch)?.id;
        (!repository.clashes(id).is_empty()).then(|| ShowClashes {
            id,
            name: branch.clone().into(),
        })
    }

    /// Goes to a line among the uncommitted changes.
    pub fn show_change(&mut self, path: &str, line: Option<u32>, cx: &mut Context<Self>) {
        self.files
            .update(cx, |files, cx| files.select_path(path, cx));
        if let Some(line) = line {
            self.diff.update(cx, |diff, cx| {
                diff.land_in_changes(path.to_owned(), line, cx);
            });
        }
    }

    pub fn show_file(&mut self, show: &ShowFile, _: &mut Window, cx: &mut Context<Self>) {
        self.files
            .update(cx, |files, cx| files.select_path(&show.path, cx));
        self.diff
            .update(cx, |diff, cx| diff.show_view(show.view, cx));
    }

    pub fn full_path(&self, path: &str, cx: &App) -> PathBuf {
        let root = self.repository.read(cx).path();
        // Windows does not find a path with slashes of both kinds.
        path.split('/')
            .filter(|part| !part.is_empty())
            .fold(root.to_owned(), |root, part| root.join(part))
    }

    /// Opens what is on the screen where it can be changed, at the line somebody is at.
    pub fn open_in_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.viewer(cx).read(cx).place();
        if let Some((path, line)) = place {
            let open = OpenFile::new(path, OpenHow::Editor { line });
            self.open_file(&open, window, cx);
        }
    }

    /// The file as it is now: an editor cannot change what an old commit has.
    fn edit(&self, path: &str, line: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.full_path(path, cx);
        let root = self.repository.read(cx).path().to_owned();
        let choice = session::settings(cx).editor.clone();
        let name = path.to_owned();
        let opened = cx.background_spawn({
            let file = file.clone();
            async move {
                if !file.exists() {
                    return Err(format!("{name} is not in the folder any more."));
                }
                let editor = match choice {
                    EditorChoice::Automatic => Editor::installed().into_iter().next(),
                    EditorChoice::System => None,
                    EditorChoice::Own(editor) => Some(editor),
                };
                let Some(editor) = editor else {
                    return Ok(false);
                };
                editor.open(&root, &file, line).map_err(|error| {
                    format!(
                        "{} could not be started: {error}. Choose the editor in the settings.",
                        editor.name
                    )
                })?;
                Ok(true)
            }
        });
        cx.spawn_in(window, async move |_, cx| {
            let opened = opened.await;
            let _ = cx.update(|window, cx| match opened {
                Ok(true) => {}
                Ok(false) => cx.open_with_system(&file),
                Err(problem) => {
                    window.push_notification(Notification::error(problem), cx);
                }
            });
        })
        .detach();
    }

    pub fn open_file(&mut self, open: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.full_path(&open.path, cx);
        match open.how {
            OpenHow::Editor { line } => self.edit(&open.path, line, window, cx),
            OpenHow::Default => cx.open_with_system(&path),
            OpenHow::Reveal => cx.reveal_path(&path),
        }
    }

    pub fn copy_full_path(&mut self, path: &str, cx: &mut Context<Self>) {
        let path = self.full_path(path, cx).display().to_string();
        cx.write_to_clipboard(ClipboardItem::new_string(path));
    }

    pub fn toggle_overview(
        &mut self,
        _: &ToggleOverview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_open = !self.has_overview(cx);
        if is_open {
            self.close_page(window, cx);
            self.leave_stack(cx);
            let selected = match self.history.read(cx).selected() {
                Some(Selection::Commit { id, .. }) => Some(id),
                _ => None,
            };
            let repository = self.repository.clone();
            let list = self.history.read(cx).place(cx);
            let overview = cx.new(|cx| Overview::new(repository, selected, list, cx));
            overview.focus_handle(cx).focus(window, cx);
            self.show_overview(overview, window, cx);
        } else if let Some(overview) = &self.overview {
            overview.update(cx, |overview, cx| overview.set_open(false, cx));
            self.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn show_overview(
        &mut self,
        overview: Entity<Overview>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(&overview, window, |this, overview, event, window, cx| {
            match event {
                OverviewEvent::Open(id) => {
                    if this.has_overview(cx) {
                        this.toggle_overview(&ToggleOverview, window, cx);
                    }
                    if let Some(id) = id {
                        this.reveal(*id, window, cx);
                    }
                }
                OverviewEvent::Closed => {
                    // Another one may have been opened in the meantime.
                    if this.overview.as_ref() == Some(overview) {
                        this.overview = None;
                        cx.notify();
                    }
                }
            }
        })
        .detach();
        self.overview = Some(overview);
    }

    pub fn shows_summary(&self) -> bool {
        self.shows_summary
    }

    pub fn summary(&self) -> Option<&Entity<Summary>> {
        self.summary.as_ref()
    }

    pub fn toggle_summary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shows_summary {
            return self.close_page(window, cx);
        }
        if self.has_overview(cx) {
            self.toggle_overview(&ToggleOverview, window, cx);
        }
        let summary = match &self.summary {
            Some(summary) => summary.clone(),
            None => {
                let summary = cx.new(|cx| Summary::new(self.repository.clone(), cx));
                cx.subscribe_in(&summary, window, |this, _, event, window, cx| match event {
                    SummaryEvent::Reveal(id) => this.reveal(*id, window, cx),
                    SummaryEvent::Find(path) => {
                        this.close_page(window, cx);
                        this.leave_stack(cx);
                        this.history.update(cx, |history, cx| {
                            history.go_to_commits(window, cx);
                            history.find_text(path, window, cx);
                        });
                    }
                    SummaryEvent::Close => this.close_page(window, cx),
                })
                .detach();
                self.summary = Some(summary.clone());
                summary
            }
        };
        self.close_page(window, cx);
        self.shows_summary = true;
        summary.update(cx, |summary, cx| summary.set_open(true, cx));
        summary.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub fn screen(&self) -> Screen {
        if self.shows_summary {
            Screen::Summary
        } else if self.shows_explorer {
            Screen::Files
        } else if self.shows_runs {
            Screen::Runs
        } else {
            Screen::Git
        }
    }

    pub fn show_screen(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        match screen {
            _ if screen == self.screen() => {}
            Screen::Git => self.close_page(window, cx),
            Screen::Files => self.toggle_explorer(window, cx),
            Screen::Summary => self.toggle_summary(window, cx),
            Screen::Runs => self.open_runs(window, cx),
        }
    }

    pub fn runs(&self) -> &Entity<RunsView> {
        &self.runs
    }

    pub fn requests(&self) -> &Entity<Requests> {
        &self.requests
    }

    pub fn watch(&self) -> &Entity<Watch> {
        &self.watch
    }

    fn open_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_overview(cx) {
            self.toggle_overview(&ToggleOverview, window, cx);
        }
        self.close_page(window, cx);
        self.shows_runs = true;
        self.runs.update(cx, |runs, cx| runs.set_open(true, cx));
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// The runs of a branch, a commit or a pull request.
    pub fn show_runs(&mut self, which: Runs, window: &mut Window, cx: &mut Context<Self>) {
        self.show_screen(Screen::Runs, window, cx);
        self.runs.update(cx, |runs, cx| runs.show(which, cx));
    }

    /// Back to the graph from the summary or the explorer. Does nothing on another page.
    pub fn close_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_statistics(window, cx);
        if std::mem::take(&mut self.shows_explorer) {
            self.apart = None;
            self.explorer
                .update(cx, |explorer, cx| explorer.set_open(false, cx));
            self.focus_handle(cx).focus(window, cx);
            cx.notify();
        }
    }

    /// Closes the summary and the runs. The explorer stays: it goes along to another commit.
    pub fn close_statistics(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.shows_runs) {
            self.runs.update(cx, |runs, cx| runs.set_open(false, cx));
            self.focus_handle(cx).focus(window, cx);
            cx.notify();
        }
        if !std::mem::take(&mut self.shows_summary) {
            return;
        }
        if let Some(summary) = &self.summary {
            summary.update(cx, |summary, cx| summary.set_open(false, cx));
        }
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub fn shows_explorer(&self) -> bool {
        self.shows_explorer
    }

    pub fn explorer(&self) -> &Entity<Explorer> {
        &self.explorer
    }

    /// The view of a file that is on the screen.
    pub fn viewer<'a>(&'a self, cx: &'a App) -> &'a Entity<DiffView> {
        if self.shows_explorer {
            self.explorer.read(cx).viewer()
        } else {
            &self.diff
        }
    }

    pub fn toggle_explorer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shows_explorer {
            return self.close_page(window, cx);
        }
        if self.has_overview(cx) {
            self.toggle_overview(&ToggleOverview, window, cx);
        }
        self.close_page(window, cx);
        self.shows_explorer = true;
        self.lead_explorer(cx);
        self.explorer
            .update(cx, |explorer, cx| explorer.set_open(true, cx));
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub fn browse(&mut self, browse: &Browse, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = browse.commit {
            if self.here(cx) != Some(id) {
                self.reveal(id, window, cx);
            }
            self.browse_commit(id, cx);
        }
        self.explorer
            .update(cx, |explorer, cx| explorer.open(&browse.path, cx));
        if !self.shows_explorer {
            self.toggle_explorer(window, cx);
        }
    }

    /// Follows a name in the code from line `from` of the file on the screen.
    fn jump(
        &mut self,
        commit: ObjectId,
        path: &str,
        line: u32,
        from: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.trail.leave(self.place(Some(from), cx));
        let place = Place::File {
            commit,
            path: path.to_owned(),
            line,
        };
        self.go_to(place, window, cx);
    }

    /// Where the user is, to come back.
    fn place(&self, line: Option<u32>, cx: &App) -> Place {
        let explorer = self.explorer.read(cx);
        match explorer.commit().filter(|_| self.shows_explorer) {
            Some(commit) => Place::File {
                commit,
                path: explorer.path().to_owned(),
                line: line.unwrap_or_else(|| explorer.viewer().read(cx).line()),
            },
            None if self.shows_runs => Place::Runs,
            None => Place::Git,
        }
    }

    /// Back to where the last name was followed, or forward again.
    pub fn go_along(&mut self, is_back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.place(None, cx);
        let place = if is_back {
            self.trail.go_back(here)
        } else {
            self.trail.go_ahead(here)
        };
        if let Some(place) = place {
            self.go_to(place, window, cx);
        }
    }

    fn go_to(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        match place {
            Place::Git => self.show_screen(Screen::Git, window, cx),
            Place::Runs => self.show_screen(Screen::Runs, window, cx),
            Place::File { commit, path, line } => {
                let viewer = self.explorer.read(cx).viewer().clone();
                viewer.update(cx, |viewer, cx| {
                    viewer.land(commit, path.clone(), line, cx);
                });
                if self.here(cx) != Some(commit) {
                    self.reveal(commit, window, cx);
                }
                self.browse_commit(commit, cx);
                self.explorer
                    .update(cx, |explorer, cx| explorer.jump(&path, window, cx));
                self.show_screen(Screen::Files, window, cx);
                viewer.focus_handle(cx).focus(window, cx);
            }
        }
        let ways = self.trail.ways();
        self.explorer
            .update(cx, |explorer, cx| explorer.set_ways(ways, cx));
    }

    /// The whole file instead of its changes.
    pub fn show_content(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.files.read(cx).selected().map(ToOwned::to_owned);
        if !self.shows_explorer
            && let Some(path) = path
        {
            self.browse(&Browse { commit: None, path }, window, cx);
        }
        self.viewer(cx)
            .clone()
            .update(cx, |viewer, cx| viewer.show_view(FileView::Content, cx));
    }

    fn browse_commit(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        let has_row = self.repository.read(cx).history().row_of(id).is_some();
        self.apart = (!has_row).then(|| (id, self.here(cx)));
        self.lead_explorer(cx);
    }

    /// The explorer shows the selected commit, or the newest one of the branch.
    fn lead_explorer(&mut self, cx: &mut Context<Self>) {
        let here = self.here(cx);
        self.apart = self.apart.filter(|(_, selected)| *selected == here);
        let commit = self.apart.map(|(id, _)| id).or(here);
        self.explorer
            .update(cx, |explorer, cx| explorer.show(commit, cx));
    }

    pub fn terminal(&self) -> &Entity<Terminal> {
        &self.terminal
    }

    /// Opens the terminal or goes there. From there it closes it.
    pub fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_open = session::settings(cx).shows_terminal;
        let closes = is_open && self.terminal.read(cx).is_focused(window, cx);
        if is_open == closes {
            session::update(cx, |session| session.settings.shows_terminal = !closes);
        }
        if closes {
            self.focus_handle(cx).focus(window, cx);
        } else {
            self.terminal.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub fn has_overview(&self, cx: &App) -> bool {
        self.overview
            .as_ref()
            .is_some_and(|overview| overview.read(cx).is_open())
    }

    pub fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The branches are on one screen only. Whoever asks for them elsewhere wants to see them.
        let was_elsewhere = self.screen() != Screen::Git;
        self.close_page(window, cx);
        session::update(cx, |session| {
            let look = &mut session.settings.look;
            look.shows_sidebar = was_elsewhere || !look.shows_sidebar;
        });
    }

    pub fn toggle_layers(&self, cx: &mut Context<Self>) {
        session::update(cx, |session| {
            let look = &mut session.settings.look;
            look.shows_layers = !look.shows_layers;
        });
    }

    /// The last step, and beside it the list of all that can be taken back.
    fn render_undo(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let repository = self.repository.read(cx);
        let is_busy = repository.busy().is_some();
        let has_shift = controls::has_shift(window);
        let journal = repository.journal();
        let next = if has_shift {
            journal.next_redo()
        } else {
            journal.next_undo()
        };
        let is_empty = journal.next_undo().is_none() && journal.next_redo().is_none();
        let listed = |step: &Step| (SharedString::from(step.title().to_owned()), step.time());
        let undoable: Vec<_> = journal.undoable().map(listed).collect();
        let redoable: Vec<_> = journal.redoable().map(listed).collect();
        h_flex()
            .flex_none()
            .child(
                controls::tool("undo")
                    .rounded_r_none()
                    .icon(if has_shift {
                        IconName::Redo2
                    } else {
                        IconName::Undo2
                    })
                    .accessibility_label(if has_shift { "Redo" } else { "Undo" })
                    .child(controls::word("Undo".into(), has_shift.then_some("Redo")))
                    .disabled(next.is_none() || is_busy)
                    .when_some(next.map(|step| step.title().to_owned()), |button, title| {
                        let verb = if has_shift { "Redo" } else { "Undo" };
                        button.tooltip(format!("{verb}: {title}"))
                    })
                    .on_click(|event, window, cx| {
                        if event.modifiers().shift {
                            window.dispatch_action(Box::new(Redo), cx);
                        } else {
                            window.dispatch_action(Box::new(Undo), cx);
                        }
                    }),
            )
            .child(
                controls::tool("undo steps")
                    .rounded_l_none()
                    .px_0()
                    .w(theme::ICON_BUTTON)
                    .disabled(is_empty || is_busy)
                    .icon(Icon::new(IconName::ChevronDown).small())
                    .accessibility_label("Steps to undo")
                    .dropdown_menu(move |menu, _, _| {
                        let menu = menu.scrollable(true).max_h(theme::STEPS_HEIGHT);
                        let menu = if undoable.is_empty() {
                            menu
                        } else {
                            menu.label("Undo everything back to")
                        };
                        let menu = undoable.iter().enumerate().fold(menu, |menu, (ix, step)| {
                            listed_step(menu, Box::new(UndoSteps(ix + 1)), step)
                        });
                        if redoable.is_empty() {
                            return menu;
                        }
                        let menu = if undoable.is_empty() {
                            menu
                        } else {
                            menu.separator()
                        };
                        redoable
                            .iter()
                            .enumerate()
                            .fold(menu.label("Redo up to"), |menu, (ix, step)| {
                                listed_step(menu, Box::new(RedoSteps(ix + 1)), step)
                            })
                    }),
            )
    }

    fn render_toolbar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let repository = self.repository.read(cx);
        let is_busy = repository.busy().is_some();
        let is_paused = repository.progress().is_some();
        // Nobody knows yet: what is clicked now is done as soon as that is known.
        let is_opening = repository.opening().is_some();
        let has_remote = is_opening || !repository.remotes().is_empty();
        let head = match repository.refs().map(|refs| &refs.head) {
            Some(Head::Detached { id }) => format!("at {}", id.to_hex_with_len(7)),
            Some(head) => head.branch().unwrap_or_default().to_owned(),
            None if is_opening => "Opening…".into(),
            None => String::new(),
        };
        let has_shift = controls::has_shift(window);
        let divergence = repository.divergence().unwrap_or_default();
        let is_new = repository
            .refs()
            .and_then(|refs| refs.current())
            .is_some_and(|branch| branch.upstream.is_none());
        let branches: Vec<_> = repository
            .refs()
            .map(|refs| {
                let current = refs.head.branch();
                let names = refs.branches.iter().map(|branch| branch.name.clone());
                names.map(|name| (current == Some(&name), name)).collect()
            })
            .unwrap_or_default();
        let tool = |id: &'static str, label: String, icon: IconName| {
            controls::tool(id).icon(icon).label(label)
        };
        let activity = repository.activity();
        let mark = |kind| activity.read(cx).mark(kind);
        h_flex()
            .flex_none()
            .h(theme::TOOLBAR_HEIGHT)
            .px_2p5()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                controls::action("branch")
                    .font_semibold()
                    .max_w(theme::SIDEBAR_WIDTH)
                    .icon(IconName::GitBranch)
                    .label(head)
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        let menu = branches.iter().fold(
                            menu.scrollable(true),
                            |menu, (is_current, name)| {
                                menu.menu_with_check(
                                    name.clone(),
                                    *is_current,
                                    Box::new(Perform(Operation::Switch {
                                        branch: name.clone(),
                                    })),
                                )
                            },
                        );
                        menu.separator()
                            .menu("New Branch…", Box::new(crate::actions::NewBranchHere))
                    }),
            )
            .child(
                controls::tool("fetch")
                    .label("Fetch")
                    .disabled(is_busy || !has_remote)
                    .map(|button| {
                        let mark = mark(Kind::Fetch);
                        activity::dressed(button, IconName::RefreshCw, mark, cx)
                    })
                    .tooltip("Look what is new on the server")
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(Perform(Operation::Fetch)), cx);
                    }),
            )
            .child(
                controls::tool("pull")
                    .label(counted("Pull", divergence.behind))
                    .disabled(is_busy || is_paused || !has_remote || is_new)
                    .map(|button| {
                        activity::dressed(button, IconName::ArrowDown, mark(Kind::Pull), cx)
                    })
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(Pull), cx)),
            )
            .child(
                // Two buttons that touch. They light up together when there is something to push.
                h_flex()
                    .flex_none()
                    .child(
                        controls::tool("push now")
                            .rounded_r_none()
                            .disabled(is_busy || is_paused)
                            .accessibility_label("Push")
                            .when(has_shift, |button| {
                                button.tooltip("Push the branch with all tags")
                            })
                            .child(controls::word(
                                if is_new && has_remote {
                                    "Publish".into()
                                } else {
                                    counted("Push", divergence.ahead)
                                },
                                (has_shift && has_remote && !is_new).then_some("Tags"),
                            ))
                            .when(divergence.ahead > 0, |button| {
                                controls::lit(button, cx).font_semibold()
                            })
                            .map(|button| {
                                activity::dressed(button, IconName::ArrowUp, mark(Kind::Push), cx)
                            })
                            .on_click(move |event, window, cx| {
                                if event.modifiers().shift && has_remote && !is_new {
                                    window.dispatch_action(Box::new(PushWithTags), cx);
                                } else {
                                    window.dispatch_action(Box::new(Push), cx);
                                }
                            }),
                    )
                    .child(
                        controls::tool("push options")
                            .rounded_l_none()
                            .px_0()
                            .w(theme::ICON_BUTTON)
                            .disabled(is_busy || is_paused)
                            .icon(Icon::new(IconName::ChevronDown).small())
                            .accessibility_label("Push options")
                            .when(divergence.ahead > 0, |button| controls::lit(button, cx))
                            .dropdown_menu(move |menu, _, _| {
                                menu.menu("Push", Box::new(Push))
                                    .menu_with_enable(
                                        "Push with All Tags",
                                        Box::new(PushWithTags),
                                        has_remote,
                                    )
                                    .menu_with_enable(
                                        "Force Push…",
                                        Box::new(ForcePush),
                                        has_remote,
                                    )
                                    .separator()
                                    .menu_with_enable("Push To…", Box::new(PushOptions), has_remote)
                            }),
                    ),
            )
            .child(
                tool("stash", "Stash".into(), IconName::Archive)
                    .disabled(
                        is_busy
                            || is_paused
                            || (repository.status().is_clean()
                                && repository.awaits_status().is_none()),
                    )
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(StashAll), cx)),
            )
            .child(self.render_undo(window, cx))
            .child(
                tool("overview", "Overview".into(), IconName::Waypoints)
                    .when(self.has_overview(cx), |button| controls::lit(button, cx))
                    .tooltip_with_action(
                        "The whole history at a glance",
                        &ToggleOverview,
                        Some(crate::actions::LIST),
                    )
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(ToggleOverview), cx);
                    }),
            )
            .child(activity::note(activity, self.repository.clone(), cx))
            .child(
                Button::new("palette")
                    .outline()
                    .h(theme::CONTROL_HEIGHT)
                    .w(theme::SEARCH_WIDTH)
                    .min_w(theme::SEARCH_MIN_WIDTH)
                    .flex_shrink(1.)
                    .overflow_hidden()
                    .px_2p5()
                    .accessibility_label("Search or run a command")
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .text_color(cx.theme().muted_foreground)
                            .child(Icon::new(IconName::Search))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child("Search or run a command"),
                            )
                            .child(div().flex_none().child("Ctrl K")),
                    )
                    .tooltip_with_action("Everything RGit can do", &ShowPalette, None)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowPalette), cx)),
            )
    }
}

fn counted(label: &str, count: usize) -> String {
    if count > 0 {
        format!("{label} {count}")
    } else {
        label.to_owned()
    }
}

/// What stands below the graph for what is chosen in it.
fn showing_of(selection: Option<&Selection>) -> Showing {
    match selection {
        Some(Selection::Commit { id, .. }) => Showing::Commit(*id),
        _ => Showing::Working,
    }
}

fn fail(title: &'static str, problem: SharedString, window: &mut Window, cx: &mut App) {
    let note = Notification::error(problem).title(title).autohide(false);
    window.push_notification(note, cx);
}

/// Spaces become dashes: that is what everybody means.
pub fn branch_name(answers: &Answers) -> Result<String, SharedString> {
    let name = answers.required(0, "Enter a name.")?;
    Ok(name.replace(' ', "-"))
}

/// A step in the menu: what was done, and when.
fn listed_step(menu: PopupMenu, action: Box<dyn Action>, step: &(SharedString, i64)) -> PopupMenu {
    let (title, time) = step.clone();
    menu.menu_element(action, move |_, cx| {
        h_flex()
            .w(theme::STEPS_WIDTH)
            .gap_3()
            .child(div().flex_1().min_w_0().truncate().child(title.clone()))
            .child(
                div()
                    .flex_none()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(cx.theme().muted_foreground)
                    .child(time::age(time, time::now())),
            )
    })
}

/// What to say when it worked. `None` when it can be seen anyway.
fn done(operation: &Operation) -> Option<String> {
    Some(match operation {
        Operation::Fetch => "Fetched".into(),
        Operation::Pull { .. } => "Pulled".into(),
        Operation::Push { branch, to, .. } if branch != to => format!("Pushed {branch} to {to}"),
        Operation::Push { branch, .. } => format!("Pushed {branch}"),
        Operation::PushTag { name, .. } => format!("Pushed tag {name}"),
        Operation::StackBranch { name, on, .. } => format!("{name} stands on {on}"),
        Operation::Restack { floors, .. } => {
            format!("Restacked {}", stacks::counted(floors.len(), "branch"))
        }
        Operation::Tidy { gone, .. } if gone.is_empty() => "Took over what the server has".into(),
        Operation::Tidy { gone, .. } => format!("Tidied up {}", gone.join(", ")),
        Operation::SendStack { branches, .. } => {
            format!("Sent {}", stacks::counted(branches.len(), "branch"))
        }
        Operation::Merge { branch } => format!("Merged {branch}"),
        Operation::Rebase { onto } => format!("Rebased onto {onto}"),
        Operation::Rearrange { .. } => "History rewritten".into(),
        Operation::AddTo { commit, .. } => {
            format!("Added to {}", commit.to_hex_with_len(7))
        }
        Operation::AddWorktree { branch, .. } => format!("Added a worktree for {branch}"),
        Operation::RemoveWorktree { .. } => "Worktree removed".into(),
        Operation::Ignore { .. } => "Added to .gitignore".into(),
        Operation::TrackLarge { pattern, .. } => format!("{pattern} goes into Git LFS"),
        Operation::PullLarge => "Large files downloaded".into(),
        Operation::UpdateModules { .. } => "Submodules updated".into(),
        Operation::EndBisect => "Search ended".into(),
        Operation::DeleteBranch { name } | Operation::DeleteTag { name } => {
            format!("Deleted {name}")
        }
        Operation::DeleteRemoteBranch { remote, branch } => format!("Deleted {remote}/{branch}"),
        Operation::Reset { .. } => operation.title(),
        Operation::Discard { .. } => "Changes discarded".into(),
        Operation::Stash { .. } => "Changes stashed".into(),
        Operation::DropStash { .. } => "Stash deleted".into(),
        Operation::StoreStash { .. } => "The stash is back on the list".into(),
        Operation::Abort(_) => operation.title(),
        Operation::AddRemote { name, .. } => format!("Added remote {name}"),
        Operation::RemoveRemote { name } => format!("Removed remote {name}"),
        Operation::SetAuthor { name, email } => {
            format!("Commits here are from {name}, {email}")
        }
        Operation::Split { portions } => {
            format!("Made {}", stacks::counted(portions.len(), "commit"))
        }
        Operation::BringBack { paths, .. } => {
            format!("Brought back {}", stacks::counted(paths.len(), "file"))
        }
        Operation::Suggest(_) => "Suggestion applied. It is not committed yet".into(),
        Operation::UnsetAuthor { .. } => "Commits here carry your usual name again".to_owned(),
        _ => return None,
    })
}

impl Focusable for Project {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        let repository = self.repository.read(cx);
        if repository.distrusted().is_some() || repository.failure().is_some() {
            return self.aside.clone();
        }
        if let Some(summary) = self.summary.as_ref().filter(|_| self.shows_summary) {
            return summary.focus_handle(cx);
        }
        if self.shows_explorer {
            return self.explorer.focus_handle(cx);
        }
        if self.shows_runs {
            return self.runs.focus_handle(cx);
        }
        match &self.overview {
            // One that folds away has nothing more to say.
            Some(overview) if overview.read(cx).is_open() => overview.focus_handle(cx),
            _ if self.shows_split => self.split.focus_handle(cx),
            _ if self.is_on_stack(cx) => self.stack.focus_handle(cx),
            _ if self.merge.read(cx).is_active() => self.merge.focus_handle(cx),
            _ if self.is_on_changes(cx) => self.files.focus_handle(cx),
            _ => self.history.focus_handle(cx),
        }
    }
}

impl Render for Project {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let overview = self.overview.clone();
        let mut panels = 1.;
        let mut is_covered = false;
        if let Some(overview) = &overview {
            let list = self.history.read(cx).place(cx);
            overview.update(cx, |overview, _| overview.set_list(list));
            let overview = overview.read(cx);
            (panels, is_covered) = (overview.panels(), overview.covers());
        }
        let is_on_changes = self.is_on_changes(cx);
        let is_wide = self.is_wide(cx);
        self.merge
            .update(cx, |merge, _| merge.set_alone(is_on_changes));
        self.diff.update(cx, |diff, _| diff.set_alone(is_wide));
        let screen = self.screen();
        let is_on_stack = self.is_on_stack(cx);
        self.entrance.update(
            [is_on_changes, is_wide, is_on_stack, self.shows_split],
            window,
            cx,
        );
        self.screen_entrance.update(screen, window, cx);
        self.sidebar.update(cx, |sidebar, _| {
            sidebar.set_on_changes(is_on_changes || self.shows_split);
        });
        let branch = self.stack.read(cx).branch().filter(|_| is_on_stack);
        let branch = branch.map(|branch| SharedString::from(branch.to_owned()));
        self.sidebar
            .update(cx, |sidebar, _| sidebar.set_on_stack(branch));
        self.files
            .update(cx, |files, _| files.set_composer_apart(is_on_changes));
        let summary = self.summary.clone().filter(|_| self.shows_summary);
        let shown = if let Some(summary) = summary {
            summary.into_any_element()
        } else if self.shows_explorer {
            self.explorer.clone().into_any_element()
        } else if self.shows_runs {
            self.runs.clone().into_any_element()
        } else {
            let panels = if self.shows_split {
                self.split.clone().into_any_element()
            } else if is_on_stack {
                self.render_stack(cx)
            } else if is_on_changes {
                self.render_changes(window, cx)
            } else {
                self.render_panels(window, cx)
            };
            // The branches stay where they are, whatever is beside them.
            controls::columns("columns", cx)
                .child(
                    controls::panel("columns", cx)
                        .visible(session::settings(cx).look.shows_sidebar)
                        .child(self.sidebar.clone()),
                )
                .child(resizable_panel().child(self.entrance.page(div().size_full()).child(panels)))
                .into_any_element()
        };
        let page = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            // Buttons say what they do while Shift is held.
            .on_modifiers_changed(
                cx.listener(|this, event: &ModifiersChangedEvent, window, cx| {
                    // And names in the code are links while Ctrl is.
                    let viewer = this.viewer(cx).clone();
                    viewer.update(cx, |viewer, cx| viewer.hold(&event.modifiers, window, cx));
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.go_along(true, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.go_along(false, window, cx)),
            );
        // The list of files has the focus: the keys still decide the conflict beside it.
        let page = page
            .on_action(cx.listener(|this, _: &TakeOurs, _, cx| {
                this.decide(Choice::Take(Side::Ours), cx);
            }))
            .on_action(cx.listener(|this, _: &TakeTheirs, _, cx| {
                this.decide(Choice::Take(Side::Theirs), cx);
            }))
            .on_action(cx.listener(|this, _: &TakeBoth, _, cx| this.decide(Choice::Both, cx)));
        let above = div()
            .relative()
            .size_full()
            .when(!is_covered, |page| {
                page.child(div().size_full().opacity(panels).child(shown))
            })
            .children(overview.map(|overview| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .child(overview)
            }));
        let above = self
            .screen_entrance
            .page(v_flex().size_full())
            .when(screen == Screen::Git, |page| {
                page.child(self.render_toolbar(window, cx))
            })
            .child(div().flex_1().min_h_0().child(above))
            // Over the border of the bar, so nothing gives way to it.
            .children(
                activity::rail(self.repository.read(cx).activity(), cx).map(|rail| {
                    let is_git = screen == Screen::Git;
                    let top = if is_git {
                        theme::TOOLBAR_HEIGHT - theme::MARK_WIDTH
                    } else {
                        Pixels::ZERO
                    };
                    div().absolute().left_0().right_0().top(top).child(rail)
                }),
            );
        let changes = self.repository.read(cx).status().files.len();
        let head = self
            .repository
            .read(cx)
            .refs()
            .and_then(|refs| refs.head.id());
        let state = head.and_then(|head| self.watch.read(cx).state(head));
        let is_broken = state == Some(RunState::Failed);
        let whole = h_flex()
            .size_full()
            .child(rail(screen, changes, is_broken, &self.slider, cx));
        let shows_terminal = session::settings(cx).shows_terminal;
        self.terminal_entrance.update(shows_terminal, window, cx);
        let place = div().flex_1().min_h_0();
        if !shows_terminal {
            return whole.child(page.child(place.child(above)));
        }
        whole.child(
            page.child(
                place.child(
                    controls::rows("terminal", cx)
                        .child(resizable_panel().child(above))
                        .child(
                            controls::panel("terminal", cx).child(
                                self.terminal_entrance
                                    .page(div().size_full())
                                    .child(self.terminal.clone()),
                            ),
                        ),
                ),
            ),
        )
    }
}

impl Project {
    /// The page with the uncommitted changes: files, and beside them the code in full height.
    fn render_changes(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let composer = self.files.update(cx, |files, cx| {
            files.render_composer(window, cx).into_any_element()
        });
        let file = if self.merge.read(cx).is_active() {
            self.merge.clone().into_any_element()
        } else {
            self.diff.clone().into_any_element()
        };
        controls::columns("changes", cx)
            .child(controls::panel("changes", cx).child(self.files.clone()))
            .child(
                resizable_panel().child(
                    v_flex()
                        .size_full()
                        .min_w_0()
                        .child(div().flex_1().min_h_0().child(file))
                        .child(composer),
                ),
            )
            .into_any_element()
    }

    /// The branches on each other, and beside them only what the chosen one adds.
    fn render_stack(&self, cx: &App) -> AnyElement {
        controls::columns("stack", cx)
            .child(
                resizable_panel()
                    .size_range(theme::STACK_WIDTH)
                    .child(self.stack.clone()),
            )
            .child(
                controls::panel("stack", cx).child(
                    controls::rows("stack files", cx)
                        .child(controls::panel("stack files", cx).child(self.files.clone()))
                        .child(resizable_panel().child(self.diff.clone())),
                ),
            )
            .into_any_element()
    }

    fn render_panels(&self, window: &Window, cx: &App) -> AnyElement {
        let file = if self.merge.read(cx).is_active() {
            self.merge.clone().into_any_element()
        } else {
            self.diff.clone().into_any_element()
        };
        if self.is_wide(cx) {
            return controls::columns("merging", cx)
                .child(controls::panel("merging", cx).child(self.files.clone()))
                .child(resizable_panel().child(file))
                .into_any_element();
        }
        controls::rows("rows", cx)
            .child(
                controls::panel("rows", cx).child(
                    controls::columns("above", cx)
                        .child(resizable_panel().child(self.history.clone()))
                        .child(
                            controls::panel("above", cx)
                                .visible(
                                    session::settings(cx).look.shows_layers
                                        && window.viewport_size().width >= theme::LAYERS_FROM,
                                )
                                .child(self.stage.clone()),
                        ),
                ),
            )
            .child(
                resizable_panel().child(
                    controls::columns("below", cx)
                        .child(controls::panel("below", cx).child(self.files.clone()))
                        .child(resizable_panel().child(file)),
                ),
            )
            .into_any_element()
    }
}

/// Only what a browser is for.
pub fn open_page(page: &str, cx: &App) {
    if page.starts_with("https://") || page.starts_with("http://") {
        cx.open_url(page);
    }
}

/// Above the words about a line.
fn title_of(place: &rgit_hosting::Place) -> String {
    let name = place.path.rsplit('/').next().unwrap_or(&place.path);
    let line = place.new.or(place.old).unwrap_or_default();
    format!("Comment on line {line} of {name}")
}
