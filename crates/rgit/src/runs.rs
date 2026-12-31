//! What the service has built and tested: the runs of the repository, the jobs of a run, and what
//! a job has printed, side by side.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, ClipboardItem, Context,
    Div, ElementId, Entity, EventEmitter, FocusHandle, Focusable, HighlightStyle, Hsla,
    InteractiveElement as _, InteractiveText, IntoElement, MouseButton, MouseMoveEvent,
    ParentElement as _, Pixels, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task,
    TestSupportExt as _, UnderlineStyle, UniformListScrollHandle, Window,
    assets::IconName,
    canvas, combine_highlights,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, PopupMenuItem},
        resizable::resizable_panel,
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    relative, uniform_list,
};
use rgit_core::{ObjectId, Tree};
use rgit_hosting::{Job, Project, Run, RunState, Runs, Service};

use crate::{
    actions::{
        ConnectAccount, CopySelection, Dismiss, FindInHistory, FoldItem, NextChange, OpenSelected,
        PreviousChange, Refresh, SelectNext, SelectPrevious, UnfoldItem,
    },
    activity::{self, Mark},
    controls::{self, OnPick},
    dialogs,
    files::{header, selected},
    graph::first_visible,
    hosting::Problem,
    motion,
    repository::Repository,
    terminal::{letter_width, look, wrapped},
    theme, time,
};

pub mod log;
mod map;
pub mod watch;

use log::{Kind, Line, Link, Log};
use watch::{SOON, Watch};

/// Its keys work here, but not while something is typed.
pub const KEYS: &str = "Runs";
/// Whoever leafs through the runs does not need to know what is in each of them.
const PATIENCE: Duration = Duration::from_millis(140);
/// So long the button that reads again turns at least.
const SEEN: Duration = Duration::from_millis(450);
/// So many finished runs are remembered with their jobs.
const REMEMBERED: usize = 30;
/// So many bars show how the last runs went.
const PULSE: usize = 30;
/// The map of a run draws itself in this time.
const DRAWING: Duration = Duration::from_millis(850);
/// The line that was gone to glows this long.
const GLOW: Duration = Duration::from_millis(900);
/// The light needs this long to a job that runs, and through it.
const FLOW: Duration = Duration::from_millis(2600);
/// New lines of a log come in one after another, up to this one.
const FRESH: usize = 24;

/// What was asked about a job's output.
enum Said {
    Log(Box<Log>),
    /// There is none, and why.
    Nothing(SharedString),
}

/// One row of the log. A long line needs more than one.
#[derive(Clone, Debug)]
struct Row {
    line: usize,
    range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    Runs,
    Jobs,
}

/// A run as the list had it, and what it is in full.
type Known = (Run, Run, Vec<Job>);

pub enum RunsEvent {
    /// Shows a commit in the graph.
    Reveal(ObjectId),
    /// To a line of a file in a commit.
    Go {
        commit: ObjectId,
        path: String,
        line: u32,
    },
    /// The same line in the editor.
    Edit {
        path: String,
        line: u32,
    },
    Failed(SharedString),
    Close,
}

impl EventEmitter<RunsEvent> for RunsView {}

pub struct RunsView {
    repository: Entity<Repository>,
    watch: Entity<Watch>,
    which: Runs,
    /// The answer to anything but [`Runs::All`], which the watch has.
    listed: Option<Vec<Run>>,
    listed_at: i64,
    listing: Option<Task<()>>,
    /// The chosen one, and the one whose jobs are here. They differ while the jobs are read.
    run: Option<u64>,
    details: Option<(Run, Vec<Job>)>,
    detailed_at: i64,
    detailing: Option<Task<()>>,
    known: HashMap<u64, Known>,
    job: Option<u64>,
    /// Somebody has chosen the job. Otherwise the one that matters most is shown.
    is_picked: bool,
    said: Option<(u64, Said)>,
    logged_at: i64,
    logging: Option<Task<()>>,
    /// How the button that reads again looks, and what puts it back.
    refreshed: Mark,
    refreshing: Option<Task<()>>,
    /// The files of the commit, to know which words of the log are one of them.
    tree: Option<(ObjectId, Arc<Tree>)>,
    visible: Vec<usize>,
    rows: Vec<Row>,
    columns: usize,
    /// Marked lines, from where to where.
    marked: Option<(usize, usize)>,
    is_marking: bool,
    /// The line that was gone to, until somebody scrolls: another width must not lose it.
    aim: Option<usize>,
    search: Entity<InputState>,
    found: Vec<usize>,
    column: Column,
    is_open: bool,
    focus: FocusHandle,
    runs_scroll: UniformListScrollHandle,
    log_scroll: UniformListScrollHandle,
    place: Rc<Cell<Bounds<Pixels>>>,
    entrance: motion::Entrance<Option<u64>>,
    log_entrance: motion::Entrance<Option<u64>>,
    list_entrance: motion::Entrance<Runs>,
    steps_entrance: motion::Entrance<Option<u64>>,
    /// Since when the map of the run draws itself.
    drawing: Option<Instant>,
    drawn_at: Option<Instant>,
    /// Jobs whose state has just changed.
    changed: HashMap<u64, Instant>,
    glow: Option<Instant>,
    /// Lines that were not there a moment ago.
    fresh: Option<(Range<usize>, Instant)>,
    _subscriptions: [Subscription; 2],
}

impl RunsView {
    pub fn new(
        repository: Entity<Repository>,
        watch: Entity<Watch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find in the log"));
        let subscriptions = [
            cx.observe(&watch, |this, _, cx| this.list_changed(cx)),
            cx.subscribe(&search, |this, _, event, cx| match event {
                InputEvent::Change => this.find(cx),
                InputEvent::PressEnter { shift, .. } => this.go_to_found(!shift, cx),
                InputEvent::Focus | InputEvent::Blur => {}
            }),
        ];
        Self {
            repository,
            watch,
            which: Runs::All,
            listed: None,
            listed_at: 0,
            listing: None,
            run: None,
            details: None,
            detailed_at: 0,
            detailing: None,
            known: HashMap::new(),
            job: None,
            is_picked: false,
            said: None,
            logged_at: 0,
            logging: None,
            refreshed: Mark::Usual,
            refreshing: None,
            tree: None,
            visible: Vec::new(),
            rows: Vec::new(),
            columns: 100,
            marked: None,
            is_marking: false,
            aim: None,
            search,
            found: Vec::new(),
            column: Column::Runs,
            is_open: false,
            focus: cx.focus_handle(),
            runs_scroll: UniformListScrollHandle::new(),
            log_scroll: UniformListScrollHandle::new(),
            place: Rc::default(),
            entrance: motion::Entrance::default(),
            log_entrance: motion::Entrance::default(),
            list_entrance: motion::Entrance::default(),
            steps_entrance: motion::Entrance::default(),
            drawing: None,
            drawn_at: None,
            changed: HashMap::new(),
            glow: None,
            fresh: None,
            _subscriptions: subscriptions,
        }
    }

    // What is on the screen

    fn list<'a>(&'a self, cx: &'a App) -> &'a [Run] {
        match self.which {
            Runs::All => self.watch.read(cx).list(),
            _ => self.listed.as_deref().unwrap_or_default(),
        }
    }

    pub fn chosen(&self) -> Option<u64> {
        self.run
    }

    pub fn chosen_job(&self) -> Option<&Job> {
        let (_, jobs) = self.details.as_ref()?;
        jobs.iter().find(|job| Some(job.id) == self.job)
    }

    fn log(&self) -> Option<&Log> {
        match &self.said {
            Some((_, Said::Log(log))) => Some(log),
            _ => None,
        }
    }

    fn log_mut(&mut self) -> Option<&mut Log> {
        match &mut self.said {
            Some((_, Said::Log(log))) => Some(log),
            _ => None,
        }
    }

    /// The lines of the log that can be seen. For tests.
    pub fn text(&self) -> Vec<&str> {
        let lines = self.visible.iter();
        lines
            .filter_map(|ix| Some(&*self.log()?.lines.get(*ix)?.text))
            .collect()
    }

    /// The marked line. For tests.
    pub fn marked_text(&self) -> Option<&str> {
        let (_, line) = self.marked?;
        Some(&self.log()?.lines.get(line)?.text)
    }

    pub fn set_open(&mut self, is_open: bool, cx: &mut Context<Self>) {
        self.is_open = is_open;
        if is_open {
            let watch = self.watch.clone();
            watch.update(cx, |watch, cx| watch.tick(SOON, cx));
            self.list_changed(cx);
        }
        cx.notify();
    }

    /// Shows the runs of a branch, of a commit or of a pull request.
    pub fn show(&mut self, which: Runs, cx: &mut Context<Self>) {
        if self.which != which {
            self.which = which;
            self.listed = None;
            self.listing = None;
            self.run = None;
            self.details = None;
            self.job = None;
            self.said = None;
            self.lay_out();
        }
        self.read_list(cx);
        self.list_changed(cx);
        cx.notify();
    }

    /// Called every few seconds, while the window can be seen.
    pub fn tick(&mut self, cx: &mut Context<Self>) {
        if !self.is_open {
            return;
        }
        let now = time::now();
        let is_hurried = self.watch.read(cx).is_hurried();
        let is_going = |state: RunState| state.is_going() || is_hurried;
        if self.which != Runs::All && now - self.listed_at >= SOON {
            self.read_list(cx);
        }
        let goes = self
            .details
            .as_ref()
            .is_some_and(|(run, _)| is_going(run.state));
        if goes && now - self.detailed_at >= SOON {
            self.read_details(false, cx);
        }
        let prints = self.chosen_job().map(|job| job.state) == Some(RunState::Running);
        if prints && now - self.logged_at >= SOON {
            self.read_log(cx);
        }
    }

    fn list_changed(&mut self, cx: &mut Context<Self>) {
        if !self.is_open {
            return;
        }
        let list = self.list(cx);
        if self.run.is_none()
            && let Some(first) = list.first().map(|run| {
                // Whoever comes from a mark that says it failed wants to see that.
                let failed = list.iter().find(|run| run.state == RunState::Failed);
                let is_about = matches!(self.which, Runs::Commit(_) | Runs::Request(..));
                failed.filter(|_| is_about).unwrap_or(run).id
            })
        {
            return self.choose(first, cx);
        }
        // It has gone on since its jobs were read.
        let listed = list.iter().find(|run| Some(run.id) == self.run);
        if let (Some(listed), Some((shown, _))) = (listed, &self.details)
            && shown.id == listed.id
            && shown.state != listed.state
        {
            self.read_details(false, cx);
        }
        cx.notify();
    }

    fn read_list(&mut self, cx: &mut Context<Self>) {
        let watch = self.watch.read(cx);
        let Some((project, account)) = watch.about(cx).filter(|_| watch.may_ask()) else {
            return;
        };
        if self.which == Runs::All {
            return self.watch.update(cx, Watch::refresh);
        }
        self.listed_at = time::now();
        let which = self.which.clone();
        let read = watch
            .connection()
            .call(account, cx, move |client| client.runs(&project, &which));
        self.listing = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.listing = None;
                match result {
                    Ok(list) => {
                        this.listed = Some(list);
                        this.list_changed(cx);
                        cx.notify();
                    }
                    Err(problem) => this.failed(problem, cx),
                }
            });
        }));
    }

    /// Reads everything on the page once more, and the button says how that went.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing.is_some() {
            return;
        }
        self.watch.update(cx, Watch::refresh);
        if self.which != Runs::All {
            self.read_list(cx);
        }
        self.read_details(false, cx);
        if self.chosen_job().map(|job| job.state) == Some(RunState::Running) {
            self.read_log(cx);
        }
        self.refreshed = Mark::Running;
        self.refreshing = Some(cx.spawn(async move |this, cx| {
            // A quick answer must be seen, too.
            cx.background_executor().timer(SEEN).await;
            while let Ok(true) = this.read_with(cx, |this, cx| {
                this.watch.read(cx).is_reading()
                    || this.listing.is_some()
                    || this.detailing.is_some()
            }) {
                cx.background_executor().timer(PATIENCE).await;
            }
            let _ = this.update(cx, |this, cx| {
                let is_refused = this.watch.read(cx).problem().is_some();
                this.refreshed = if is_refused { Mark::Failed } else { Mark::Done };
                cx.notify();
            });
            cx.background_executor().timer(SEEN * 3).await;
            let _ = this.update(cx, |this, cx| {
                this.refreshed = Mark::Usual;
                this.refreshing = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_refresh(&self, cx: &Context<Self>) -> Button {
        let button = controls::icon("refresh runs")
            .flex_none()
            .accessibility_label("Refresh")
            .tooltip_with_action("Read again", &Refresh, None)
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        activity::dressed(button, IconName::RefreshCw, self.refreshed, cx)
    }

    fn failed(&mut self, problem: Problem, cx: &mut Context<Self>) {
        self.watch.update(cx, |watch, cx| watch.failed(problem, cx));
    }

    pub fn choose(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.run == Some(id) {
            return;
        }
        self.run = Some(id);
        self.job = None;
        self.is_picked = false;
        self.logging = None;
        if let Some(ix) = self.list(cx).iter().position(|run| run.id == id) {
            self.runs_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
        let listed = self.list(cx).iter().find(|run| run.id == id);
        let known = self.known.get(&id);
        match known.filter(|(as_listed, ..)| Some(as_listed) == listed) {
            Some((_, run, jobs)) => {
                self.detailing = None;
                let (run, jobs) = (run.clone(), jobs.clone());
                self.arrived(run, jobs, cx);
            }
            None => self.read_details(true, cx),
        }
        cx.notify();
    }

    fn read_details(&mut self, is_patient: bool, cx: &mut Context<Self>) {
        let watch = self.watch.read(cx);
        let about = watch.about(cx).filter(|_| watch.may_ask());
        let (Some((project, account)), Some(id)) = (about, self.run) else {
            return;
        };
        self.detailed_at = time::now();
        let connection = watch.connection().clone();
        self.detailing = Some(cx.spawn(async move |this, cx| {
            if is_patient {
                cx.background_executor().timer(PATIENCE).await;
            }
            let read = this.update(cx, |_, cx| {
                connection.call(account, cx, move |client| client.run(&project, id))
            });
            let Ok(read) = read else {
                return;
            };
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.detailing = None;
                match result {
                    Ok((run, jobs)) => {
                        let listed = this.list(cx).iter().find(|run| run.id == id).cloned();
                        if let Some(listed) = listed.filter(|_| !run.state.is_going()) {
                            if this.known.len() >= REMEMBERED {
                                this.known.clear();
                            }
                            this.known.insert(id, (listed, run.clone(), jobs.clone()));
                        }
                        this.arrived(run, jobs, cx);
                    }
                    Err(problem) => this.failed(problem, cx),
                }
            });
        }));
    }

    /// The jobs of the chosen run are here, for the first time or once more.
    pub fn arrived(&mut self, run: Run, jobs: Vec<Job>, cx: &mut Context<Self>) {
        let state_before = self.chosen_job().map(|job| job.state);
        self.run = Some(run.id);
        let commit = run.commit.parse().ok();
        self.note_changes(&run, &jobs, cx);
        self.details = Some((run, jobs));
        let shown = self.chosen_job();
        // Nobody is taken away from a job that still prints, or that they have chosen.
        let stays = shown.is_some_and(|job| self.is_picked || job.state == RunState::Running);
        if !stays {
            let jobs = self.details.as_ref().map(|(_, jobs)| jobs.as_slice());
            self.job = jobs.and_then(most_important);
        }
        let state = self.chosen_job().map(|job| job.state);
        let is_here = self.said.as_ref().map(|(id, _)| *id) == self.job;
        if !is_here || state != state_before {
            self.read_log(cx);
        }
        if let Some(commit) = commit {
            self.read_tree(commit, cx);
        }
        cx.notify();
    }

    /// Another run draws its map. The same one shows what has happened to it.
    fn note_changes(&mut self, run: &Run, jobs: &[Job], cx: &App) {
        let now = Instant::now();
        let before = self
            .details
            .as_ref()
            .filter(|(shown, _)| shown.id == run.id);
        if let Some((_, before)) = before {
            let changed = jobs.iter().filter(|job| {
                let before = before.iter().find(|one| one.id == job.id);
                before.is_none_or(|before| before.state != job.state)
            });
            if motion::is_smooth(cx) {
                self.changed.extend(changed.map(|job| (job.id, now)));
            }
            return;
        }
        self.changed.clear();
        // Whoever leafs through wants to see it at once.
        let is_leafing = self.drawn_at.is_some_and(|at| at.elapsed() < DRAWING / 2);
        self.drawing = (motion::is_smooth(cx) && !is_leafing).then_some(now);
        self.drawn_at = Some(now);
    }

    /// How much of the map is drawn.
    fn drawn(&self) -> f32 {
        self.drawing.map_or(1., |since| {
            // Slows down at the end, but reaches it.
            1. - (1. - motion::part(since.elapsed(), DRAWING)).powi(2)
        })
    }

    /// Forgets what is over, and says whether anything still moves.
    fn move_on(&mut self) -> bool {
        self.drawing = self.drawing.filter(|since| since.elapsed() < DRAWING);
        self.changed.retain(|_, at| at.elapsed() < map::WAVE);
        self.glow = self.glow.filter(|since| since.elapsed() < GLOW);
        #[expect(clippy::cast_possible_truncation, reason = "a small constant")]
        let entry = motion::LINE_ENTRY + motion::LINE_DELAY * FRESH as u32;
        self.fresh = self.fresh.take().filter(|(_, at)| at.elapsed() < entry);
        self.drawing.is_some()
            || !self.changed.is_empty()
            || self.glow.is_some()
            || self.fresh.is_some()
    }

    /// How much of a line of the log is there.
    fn line_part(&self, line: usize) -> f32 {
        let Some((lines, since)) = &self.fresh else {
            return 1.;
        };
        if !lines.contains(&line) {
            return 1.;
        }
        #[expect(clippy::cast_possible_truncation, reason = "at most FRESH")]
        let late = motion::LINE_DELAY * (line - lines.start).min(FRESH) as u32;
        let passed = since.elapsed().saturating_sub(late);
        motion::settle(motion::part(passed, motion::LINE_ENTRY))
    }

    fn read_tree(&mut self, commit: ObjectId, cx: &mut Context<Self>) {
        if self.tree.as_ref().is_some_and(|(of, _)| *of == commit) {
            return;
        }
        let read = self
            .repository
            .read(cx)
            .read(move |repo| repo.tree(commit, None), cx);
        cx.spawn(async move |this, cx| {
            // A commit that was not fetched has no files here. Then nothing is a link.
            if let Ok(Some(tree)) = read.await {
                let _ = this.update(cx, |this, cx| {
                    this.tree = Some((commit, Arc::new(tree)));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn choose_job(&mut self, id: u64, cx: &mut Context<Self>) {
        self.is_picked = true;
        if self.job != Some(id) {
            self.job = Some(id);
            self.read_log(cx);
        }
        cx.notify();
    }

    fn read_log(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.chosen_job().cloned() else {
            self.logging = None;
            self.said = None;
            return self.lay_out();
        };
        let watch = self.watch.read(cx);
        let about = watch.about(cx);
        let is_github = about
            .as_ref()
            .is_some_and(|(project, _)| project.service == Service::GitHub);
        let nothing = match job.state {
            RunState::Waiting => Some("It has not started yet."),
            RunState::Manual => Some("It waits for somebody to start or allow it."),
            RunState::Skipped => Some("It was skipped."),
            RunState::Running if is_github => {
                Some("GitHub hands the log out when the job has ended. The steps are up to date.")
            }
            _ => None,
        };
        if let Some(nothing) = nothing {
            self.logging = None;
            return self.log_arrived(job.id, None, nothing, cx);
        }
        let Some((_, account)) = about.filter(|_| watch.may_ask()) else {
            return;
        };
        self.logged_at = time::now();
        let id = job.id;
        let read = watch.connection().call(account, cx, move |client| {
            let log = client.log(&job)?;
            Ok(log.map(|log| Log::read(&log.text, log.is_cut)))
        });
        self.logging = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.logging = None;
                match result {
                    Ok(log) => {
                        let nothing = "There is no log. The service may have deleted it.";
                        this.log_arrived(id, log, nothing, cx);
                    }
                    Err(problem) => this.failed(problem, cx),
                }
            });
        }));
    }

    pub fn log_arrived(
        &mut self,
        job: u64,
        log: Option<Log>,
        nothing: &'static str,
        cx: &mut Context<Self>,
    ) {
        let goes_on = self.said.as_ref().is_some_and(|(of, _)| *of == job);
        let folds = self.log().filter(|_| goes_on).map(Log::folds);
        let was_at_end = self.log_scroll.is_scrolled_to_end().unwrap_or(true);
        let is_running = self.chosen_job().map(|job| job.state) == Some(RunState::Running);
        let known = self.log().filter(|_| goes_on).map(|log| log.lines.len());
        self.fresh = None;
        if !goes_on {
            (self.marked, self.aim) = (None, None);
        }
        self.said = Some((
            job,
            match log {
                Some(log) => Said::Log(Box::new(log)),
                None => Said::Nothing(nothing.into()),
            },
        ));
        if let Some(folds) = &folds
            && let Some(log) = self.log_mut()
        {
            log.fold_like(folds);
        }
        if let (Some(from), Some(log)) = (known, self.log())
            && from < log.lines.len()
            && motion::is_on(cx)
        {
            self.fresh = Some((from..log.lines.len(), Instant::now()));
        }
        let reason = self.log().and_then(Log::reason).filter(|_| !is_running);
        match reason {
            // Whoever has read somewhere else in the same log stays there.
            Some(line) if folds.is_none() || (was_at_end && self.marked.is_none()) => {
                self.go_to_line(line, cx);
            }
            _ => {
                self.lay_out();
                if is_running && was_at_end {
                    self.log_scroll.scroll_to_bottom();
                } else if folds.is_none() {
                    self.log_scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
            }
        }
        self.find(cx);
        cx.notify();
    }

    fn lay_out(&mut self) {
        self.visible = self.log().map(Log::visible).unwrap_or_default();
        let mut rows = Vec::with_capacity(self.visible.len());
        if let Some(log) = self.log() {
            for line in &self.visible {
                let columns = self.columns.saturating_sub(log.depth(*line) * 2).max(20);
                let parts = wrapped(&log.lines[*line].text, columns);
                rows.extend(parts.into_iter().map(|range| Row { line: *line, range }));
            }
        }
        self.rows = rows;
    }

    fn set_columns(&mut self, columns: usize, cx: &mut Context<Self>) {
        if self.columns == columns {
            return;
        }
        let top = first_visible(&self.log_scroll, theme::terminal_row_height());
        let first = self.rows.get(top).map(|row| row.line);
        self.columns = columns;
        self.lay_out();
        if let Some(row) = self.aim.and_then(|line| self.row_of(line)) {
            self.log_scroll.scroll_to_item(row, ScrollStrategy::Center);
        } else if let Some(row) = first.and_then(|line| self.row_of(line)) {
            self.log_scroll.scroll_to_item(row, ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn row_of(&self, line: usize) -> Option<usize> {
        // Sorted, because the lines are.
        let at = self.rows.partition_point(|row| row.line < line);
        (at < self.rows.len()).then_some(at)
    }

    /// Shows a line, wherever it is hidden, and marks it.
    fn go_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        if let Some(log) = self.log_mut() {
            log.uncover(line);
        }
        self.lay_out();
        self.marked = Some((line, line));
        self.aim = Some(line);
        self.glow = motion::is_on(cx).then(Instant::now);
        if let Some(row) = self.row_of(line) {
            self.log_scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn toggle_part(&mut self, part: usize, cx: &mut Context<Self>) {
        let count = self.visible.len();
        if let Some(log) = self.log_mut() {
            log.toggle(part);
            self.lay_out();
            let head = self.log().and_then(|log| {
                let mut lines = log.lines.iter();
                lines.position(|line| line.kind == Kind::Head(part))
            });
            let at = head.and_then(|head| self.visible.binary_search(&head).ok());
            // What was hidden comes in below its heading.
            if let Some(at) = at.filter(|_| motion::is_on(cx) && self.visible.len() > count) {
                let last = self.visible.get(at + self.visible.len() - count);
                let lines = self.visible[at] + 1..last.map_or(0, |last| last + 1);
                self.fresh = Some((lines, Instant::now()));
            }
            cx.notify();
        }
    }

    /// Whether there is an open part, so that a click closes them all.
    fn has_open_part(&self) -> bool {
        self.log().is_some_and(|log| log.folds().contains(&false))
    }

    fn fold_all(&mut self, cx: &mut Context<Self>) {
        let is_folded = self.has_open_part();
        if let Some(log) = self.log_mut() {
            log.fold_all(is_folded);
            self.lay_out();
            self.log_scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value().to_string();
        self.found = self
            .log()
            .map(|log| log.find(text.trim()))
            .unwrap_or_default();
        cx.notify();
    }

    fn go_to_found(&mut self, is_next: bool, cx: &mut Context<Self>) {
        if let Some(line) = next_of(&self.found, self.marked.map(|(_, to)| to), is_next) {
            self.go_to_line(line, cx);
        }
    }

    fn go_to_error(&mut self, is_next: bool, cx: &mut Context<Self>) {
        let errors = self.log().map(|log| log.errors.as_slice());
        let from = self.marked.map(|(_, to)| to);
        if let Some(line) = next_of(errors.unwrap_or_default(), from, is_next) {
            self.go_to_line(line, cx);
        }
    }

    fn step(&mut self, is_next: bool, cx: &mut Context<Self>) {
        let step = |ids: Vec<u64>, id: Option<u64>| {
            let at = ids.iter().position(|one| Some(*one) == id);
            let to = match at {
                None => 0,
                Some(at) if is_next => at + 1,
                Some(at) => at.checked_sub(1)?,
            };
            ids.get(to).copied()
        };
        match self.column {
            Column::Runs => {
                let ids = self.list(cx).iter().map(|run| run.id).collect();
                if let Some(id) = step(ids, self.run) {
                    self.choose(id, cx);
                }
            }
            Column::Jobs => {
                let jobs = self.details.iter().flat_map(|(_, jobs)| jobs);
                let ids = jobs.map(|job| job.id).collect();
                if let Some(id) = step(ids, self.job) {
                    self.choose_job(id, cx);
                }
            }
        }
    }

    fn copy(&self, cx: &mut Context<Self>) {
        let (Some(log), Some((from, to))) = (self.log(), self.marked) else {
            return;
        };
        let lines: HashSet<usize> = (from.min(to)..=from.max(to)).collect();
        let text = log::text_of(log, &self.visible, &lines);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn copy_all(&self, cx: &mut Context<Self>) {
        if let Some(log) = self.log() {
            let lines: Vec<_> = log.lines.iter().map(|line| &*line.text).collect();
            cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
        }
    }

    // What the service is told

    fn tell(
        &mut self,
        done: &'static str,
        cx: &mut Context<Self>,
        job: impl FnOnce(&rgit_hosting::Client, &Project) -> rgit_hosting::Result<()> + Send + 'static,
    ) {
        let watch = self.watch.read(cx);
        let Some((project, account)) = watch.about(cx) else {
            return;
        };
        let told = watch
            .connection()
            .call(account, cx, move |client| job(client, &project));
        cx.spawn(async move |this, cx| {
            let result = told.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    tracing::info!(done, "the service was told");
                    this.known.clear();
                    this.watch.update(cx, Watch::hurry);
                    this.read_details(false, cx);
                }
                Err(problem) => cx.emit(RunsEvent::Failed(problem.text)),
            });
        })
        .detach();
    }

    fn run_again(&mut self, only_failed: bool, cx: &mut Context<Self>) {
        if let Some(id) = self.run {
            self.is_picked = false;
            self.tell("run again", cx, move |client, project| {
                client.run_again(project, id, only_failed)
            });
        }
    }

    fn ask_to_cancel(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((run, _)), Some(project)) = (&self.details, self.watch.read(cx).project(cx))
        else {
            return;
        };
        let (id, view) = (run.id, cx.entity());
        dialogs::confirm_text(
            format!("Stop {} {}", project.service.run(), number(run)),
            format!(
                "It ends on {} for everybody: {project}, {}. RGit cannot undo that.",
                project.service.name(),
                run.branch
            ),
            true,
            move |_, cx| {
                view.update(cx, |view, cx| {
                    view.tell("cancelled", cx, move |client, project| {
                        client.cancel_run(project, id)
                    });
                });
            },
            window,
            cx,
        );
    }

    fn ask_to_start(&self, job: &Job, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((run, _)), Some(project)) = (&self.details, self.watch.read(cx).project(cx))
        else {
            return;
        };
        let (job, view) = (job.clone(), cx.entity());
        dialogs::confirm_text(
            format!("Start {}", job.name),
            format!(
                "It runs on {} for {project}, {}. What it does there, RGit cannot undo.",
                project.service.name(),
                run.branch
            ),
            false,
            move |_, cx| {
                let job = job.clone();
                view.update(cx, |view, cx| {
                    view.tell("started", cx, move |client, _| client.start_job(&job));
                });
            },
            window,
            cx,
        );
    }

    // Drawing

    /// The words of the commit, where the service has none for the run.
    fn title(&self, run: &Run, cx: &App) -> SharedString {
        if !run.title.is_empty() {
            return run.title.clone().into();
        }
        let history = self.repository.read(cx).history();
        let row = run.commit.parse().ok().and_then(|id| history.row_of(id));
        match row.and_then(|row| history.commit(row)) {
            Some(commit) => commit.summary.to_string().into(),
            None => format!("Commit {}", short(&run.commit)).into(),
        }
    }

    fn render_filter(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let branch = self.repository.read(cx).refs();
        let branch = branch.and_then(|refs| refs.head.branch().map(str::to_owned));
        let choice = |label: &'static str, which: Runs| {
            let is_chosen = self.which == which;
            let view = cx.entity();
            let pick: OnPick = Box::new(move |_, _, cx| {
                view.update(cx, |view, cx| view.show(which.clone(), cx));
            });
            (SharedString::from(label), is_chosen, pick)
        };
        let mut choices = vec![choice("All", Runs::All), choice("Failed", Runs::Failed)];
        choices.extend(branch.map(|name| choice("This branch", Runs::Branch(name))));
        let about: Option<SharedString> = match &self.which {
            Runs::Commit(id) => Some(short(id).to_owned().into()),
            Runs::Request(number, _) => Some(format!("#{number}").into()),
            _ => None,
        };
        header(cx)
            .child(controls::segments(choices, cx))
            .children(about.map(|about| {
                Button::new("only")
                    .ghost()
                    .h(theme::FILTER_HEIGHT)
                    .px_2()
                    .icon(IconName::X)
                    .label(about)
                    .tooltip("Show all again")
                    .on_click(cx.listener(|this, _, _, cx| this.show(Runs::All, cx)))
            }))
            .child(div().flex_1())
            .child(self.render_refresh(cx))
    }

    /// How long the runs before this one took, the middle one of them.
    fn usual(&self, run: &Run, cx: &App) -> Option<i64> {
        let lists = [self.list(cx), self.watch.read(cx).list()];
        lists.into_iter().find_map(|list| usual(list, run))
    }

    /// How far a run should be. Nobody knows when it ends, so it never gets there.
    fn expected(&self, run: &Run, now: i64, cx: &App) -> Option<f32> {
        if run.state != RunState::Running {
            return None;
        }
        let usual = self.usual(run, cx)?;
        #[expect(clippy::cast_precision_loss, reason = "a part of a line")]
        let part = (now - run.began).max(0) as f32 / usual.max(1) as f32;
        Some(part.min(0.96))
    }

    /// The last runs as bars, the newest on the right: how long they took, and how they went.
    fn render_pulse(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let now = time::now();
        let colors = cx.theme();
        let runs = self.list(cx).iter().take(PULSE).filter(|run| run.began > 0);
        let runs: Vec<_> = runs.collect();
        let took = |run: &Run| (run.ended.unwrap_or(now) - run.began).max(0);
        // One that hung for hours must not flatten the others.
        let mut lengths: Vec<_> = runs.iter().map(|run| took(run)).collect();
        lengths.sort_unstable();
        let middle = lengths.get(lengths.len() / 2).copied().unwrap_or(1);
        let longest = lengths.last().copied().unwrap_or(1).min(middle * 3).max(1);
        let breath = self
            .flow(cx)
            .map_or(1., |flow| 0.7 + 0.3 * (flow * std::f32::consts::TAU).cos());
        let count = runs.len();
        let bars = runs.into_iter().enumerate().rev().map(|(ix, run)| {
            let id = run.id;
            #[expect(clippy::cast_precision_loss, reason = "a part of a height")]
            let height = (took(run) as f32 / longest as f32).clamp(0.12, 1.);
            let is_chosen = self.run == Some(id);
            let ink = color(run.state, cx).opacity(match run.state {
                _ if is_chosen => 1.,
                RunState::Running => breath,
                _ => 0.5,
            });
            let about = format!(
                "{} {}: {}, {}",
                self.title(run, cx),
                number(run),
                word(run.state).to_lowercase(),
                length(Some(run.began), run.ended, now)
            );
            let late = (count - 1 - ix) / 2;
            h_flex()
                .id(SharedString::from(format!("bar {id}")))
                .test_support()
                .group("bar")
                .flex_1()
                .max_w(theme::PULSE_BAR_WIDTH)
                .h_full()
                .items_end()
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(about.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.column = Column::Runs;
                    this.choose(id, cx);
                }))
                .child(
                    div()
                        .w_full()
                        .h(relative(height * self.list_entrance.part(late)))
                        .rounded_xs()
                        .bg(ink)
                        .group_hover("bar", |bar| bar.opacity(0.8)),
                )
        });
        let bars: Vec<_> = bars.collect();
        h_flex()
            .flex_none()
            .h(theme::PULSE_HEIGHT)
            .px_3()
            .py_2()
            .gap_0p5()
            .justify_end()
            .border_b_1()
            .border_color(colors.border)
            .children(bars)
    }

    /// From 0 to 1 and again, while something may move by itself.
    fn flow(&self, cx: &App) -> Option<f32> {
        (motion::is_smooth(cx) && motion::is_awake(cx))
            .then(|| (motion::clock().as_secs_f32() / FLOW.as_secs_f32()).fract())
    }

    fn render_runs(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme();
        let muted = colors.muted_foreground;
        let small = || div().text_size(theme::SMALL_TEXT).text_color(muted);
        let now = time::now();
        let first = range.start;
        let rows = range.filter_map(|ix| {
            let run = self.list(cx).get(ix)?;
            let id = run.id;
            let done = self.expected(run, now, cx);
            let is_chosen = self.run == Some(id);
            let kind = match &*run.workflow {
                "" => number(run),
                workflow => format!("{workflow} {}", number(run)),
            };
            let row = v_flex()
                .id(SharedString::from(format!("run {id}")))
                .test_support()
                .relative()
                .w_full()
                .h(theme::LOST_ROW_HEIGHT)
                .opacity(self.list_entrance.part(ix - first))
                .justify_center()
                .px_3()
                .border_l_2()
                .border_color(colors.transparent)
                .cursor_pointer()
                .map(|row| selected(row, is_chosen, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.column = Column::Runs;
                    this.choose(id, cx);
                }))
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(sign(run.state, format!("run sign {id}"), cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(self.title(run, cx)),
                        )
                        .child(small().flex_none().child(match run.began {
                            0 => String::new(),
                            began => time::age(began, now),
                        })),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .pl_6()
                        .child(small().min_w_0().truncate().child(run.branch.clone()))
                        .child(small().flex_1().min_w_0().truncate().child(kind))
                        .child(
                            small()
                                .flex_none()
                                .child(length(Some(run.began), run.ended, now)),
                        ),
                )
                // As far as it should be, going by those before it.
                .children(done.map(|part| {
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .h(theme::MARK_WIDTH)
                        .w(relative(part))
                        .rounded_full()
                        .bg(colors.link.opacity(0.7))
                }));
            Some(row.into_any_element())
        });
        rows.collect()
    }

    fn render_run(&self, project: &Project, cx: &Context<Self>) -> Option<AnyElement> {
        let (run, jobs) = self.details.as_ref()?;
        let colors = cx.theme();
        let is_gitlab = project.service == Service::GitLab;
        let is_going = run.state.is_going();
        let has_failed = jobs
            .iter()
            .any(|job| matches!(job.state, RunState::Failed | RunState::Cancelled));
        let commit = run.commit.parse::<ObjectId>().ok();
        let is_known =
            commit.is_some_and(|id| self.repository.read(cx).history().row_of(id).is_some());
        let author = match &*run.author {
            "" => String::new(),
            author => format!(", by {author}"),
        };
        let page = run.page.clone();
        let small = || {
            div()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
        };
        let now = time::now();
        let again = |id: &'static str, label: &'static str, only_failed: bool| {
            controls::action(id)
                .icon(IconName::RotateCcw)
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.run_again(only_failed, cx)))
        };
        let actions = h_flex()
            .flex_none()
            .gap_2()
            .when(is_going, |row| {
                row.child(
                    controls::action("cancel run")
                        .icon(IconName::CircleStop)
                        .label("Stop…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ask_to_cancel(window, cx);
                        })),
                )
            })
            .when(!is_going && has_failed, |row| {
                row.child(again("rerun failed", "Rerun failed", true))
            })
            .when(!is_going && !is_gitlab, |row| {
                row.child(again("rerun all", "Rerun all", false))
            })
            .child(
                controls::icon("run online")
                    .icon(IconName::ExternalLink)
                    .accessibility_label("Open online")
                    .tooltip(format!("Open on {}", project.service.name()))
                    .on_click(move |_, _, cx| open(&page, cx)),
            );
        let took = length(Some(run.began), run.ended, now);
        let word = word(run.state);
        let about = match run.state {
            RunState::Running => match self.usual(run, cx) {
                Some(usual) => format!(
                    "{word} for {took}, usually {}{author}",
                    length(Some(1), Some(1 + usual), now)
                ),
                None => format!("{word} for {took}{author}"),
            },
            state if state.is_going() => format!("{word}{author}"),
            _ => format!("{word} after {took}{author}, {}", time::ago(run.began)),
        };
        let commit_link = Button::new("commit of run")
            .link()
            .xsmall()
            .label(short(&run.commit).to_owned())
            .disabled(!is_known)
            .tooltip(if is_known {
                "Show it in the graph"
            } else {
                "This commit was not fetched"
            })
            .on_click(cx.listener(move |_, _, _, cx| {
                if let Some(id) = commit {
                    cx.emit(RunsEvent::Reveal(id));
                }
            }));
        Some(
            v_flex()
                .flex_none()
                .border_b_1()
                .border_color(colors.border)
                .child(
                    h_flex()
                        .px_3()
                        .pt_2()
                        .pb_1()
                        .gap_3()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .child(sign(run.state, "shown run".into(), cx))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .font_medium()
                                                .child(self.title(run, cx)),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .pl_6()
                                        .child(small().min_w_0().truncate().child(about))
                                        .child(
                                            small()
                                                .flex_none()
                                                .max_w_1_3()
                                                .truncate()
                                                .child(run.branch.clone()),
                                        )
                                        .child(commit_link),
                                ),
                        )
                        .child(actions),
                )
                .child(self.render_map(jobs, cx))
                .into_any_element(),
        )
    }

    /// The way of the run through its jobs. A click shows the log of one.
    fn render_map(&self, jobs: &[Job], cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let columns = map::plan(jobs);
        let rows = columns.iter().map(map::Column::rows).max().unwrap_or(0);
        if rows == 0 {
            return div().into_any_element();
        }
        let has_names = columns.iter().any(|column| !column.name.is_empty());
        let part = self.drawn();
        let count = columns.len();
        let stops = columns.iter().map(|column| {
            let stops = column.jobs.iter().map(|ix| map::Stop {
                state: jobs[*ix].state,
                may_fail: jobs[*ix].may_fail,
                changed: self.changed.get(&jobs[*ix].id).copied(),
            });
            stops.collect()
        });
        let lines = map::Lines {
            columns: stops.collect(),
            part,
            flow: self.flow(cx),
        };
        #[expect(clippy::cast_precision_loss, reason = "a few rows and columns")]
        let (height, least, most) = (
            theme::MAP_ROW_HEIGHT * rows as f32,
            theme::MAP_START + theme::MAP_COLUMN_WIDTH * count as f32,
            theme::MAP_START + theme::MAP_COLUMN_MAX * count as f32,
        );
        let places = |cells: Vec<AnyElement>| {
            h_flex().items_start().pl(theme::MAP_START).children(
                cells
                    .into_iter()
                    .map(|cell| v_flex().flex_1().min_w_0().pl(theme::MAP_GAP).child(cell)),
            )
        };
        let names = has_names.then(|| {
            let names = columns.iter().enumerate().map(|(ix, column)| {
                div()
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .opacity(map::arrival(part, ix, count))
                    .child(column.name.clone())
                    .into_any_element()
            });
            places(names.collect())
        });
        let cells = columns.iter().enumerate().map(|(ix, column)| {
            let shown = column
                .jobs
                .iter()
                .map(|job| self.render_pill(&jobs[*job], cx));
            let more = (!column.more.is_empty()).then(|| {
                let names: Vec<_> = column.more.iter().map(|ix| &*jobs[*ix].name).collect();
                let names = names.join(", ");
                h_flex()
                    .id(SharedString::from(format!("more jobs {ix}")))
                    .h(theme::MAP_ROW_HEIGHT)
                    .px_2()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .tooltip(move |window, cx| Tooltip::new(names.clone()).build(window, cx))
                    .child(format!("and {} more", column.more.len()))
            });
            v_flex()
                .w_full()
                .opacity(map::arrival(part, ix, count))
                .children(shown)
                .children(more)
                .into_any_element()
        });
        let cells = cells.collect();
        div()
            .id("map")
            .test_support()
            .w_full()
            .px_2()
            .pb_2()
            .overflow_x_scroll()
            .child(
                v_flex()
                    .w_full()
                    .min_w(least)
                    .max_w(most)
                    .children(names)
                    .child(
                        div()
                            .relative()
                            .h(height)
                            .child(map::lines(lines))
                            .child(places(cells).relative()),
                    ),
            )
            .into_any_element()
    }

    fn render_pill(&self, job: &Job, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let id = job.id;
        let is_chosen = self.job == Some(id);
        let ink = color(job.state, cx);
        let is_dashed = matches!(
            job.state,
            RunState::Waiting | RunState::Manual | RunState::Skipped
        );
        let time = match job.state {
            RunState::Skipped => String::new(),
            _ => length(job.began, job.ended, time::now()),
        };
        h_flex()
            .h(theme::MAP_ROW_HEIGHT)
            .child(
                h_flex()
                    .id(SharedString::from(format!("pill {id}")))
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .h(theme::MAP_PILL_HEIGHT)
                    .px_2()
                    .gap_1p5()
                    .rounded(theme::CHIP_RADIUS)
                    .border_1()
                    .when(is_dashed, |pill| pill.border_dashed())
                    .border_color(if is_chosen {
                        theme::ring()
                    } else {
                        ink.opacity(0.4)
                    })
                    .bg(ink.opacity(if is_chosen { 0.16 } else { 0.07 }))
                    .hover(|pill| pill.bg(ink.opacity(0.2)))
                    .cursor_pointer()
                    .text_size(theme::SMALL_TEXT)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.column = Column::Jobs;
                        this.choose_job(id, cx);
                    }))
                    .child(sign(job.state, format!("pill sign {id}"), cx))
                    .child(div().flex_1().min_w_0().truncate().child(job.name.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_color(colors.muted_foreground)
                            .child(time),
                    ),
            )
            .into_any_element()
    }

    /// The jobs in their stages. The line under each one says when it ran, and for how long.
    fn render_jobs(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some((run, jobs)) = &self.details else {
            return Vec::new();
        };
        let colors = cx.theme();
        let now = time::now();
        let begins = jobs.iter().filter_map(|job| job.began);
        let first = begins.min().unwrap_or(run.began);
        let ends = jobs
            .iter()
            .filter_map(|job| job.began.map(|_| job.ended.unwrap_or(now)));
        let span = (ends.max().unwrap_or(now) - first).max(1);
        let mut rows = Vec::new();
        let mut stage = "";
        for (ix, job) in jobs.iter().enumerate() {
            if job.stage != stage {
                stage = &job.stage;
                rows.push(
                    div()
                        .flex_none()
                        .px_3()
                        .pt_2()
                        .pb_1()
                        .text_size(theme::SMALL_TEXT)
                        .font_medium()
                        .text_color(colors.muted_foreground)
                        .child(stage.to_owned())
                        .into_any_element(),
                );
            }
            rows.push(self.render_job(job, (first, span, now), ix, cx));
            if Some(job.id) == self.job {
                rows.extend(self.render_steps(job, now, cx));
            }
        }
        rows
    }

    fn render_job(
        &self,
        job: &Job,
        (first, span, now): (i64, i64, i64),
        ix: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme();
        let id = job.id;
        let ran = job.began.filter(|_| job.state != RunState::Skipped);
        let bar = ran.map(|began| {
            let part = |seconds: i64| (seconds as f32 / span as f32).clamp(0., 1.);
            let (from, to) = (part(began - first), part(job.ended.unwrap_or(now) - first));
            div()
                .absolute()
                .bottom_0()
                .left(relative(from))
                // Grows from its beginning when the run is opened.
                .w(relative((to - from).max(0.01) * self.entrance.part(ix)))
                .h(theme::MARK_WIDTH)
                .rounded_full()
                .bg(color(job.state, cx).opacity(0.7))
        });
        let (waiting, is_manual) = (job.clone(), job.state == RunState::Manual);
        let is_gitlab = self
            .watch
            .read(cx)
            .project(cx)
            .is_some_and(|project| project.service == Service::GitLab);
        let row = h_flex()
            .id(SharedString::from(format!("job {id}")))
            .test_support()
            .relative()
            .flex_none()
            .h(theme::sidebar_row_height())
            .px_3()
            .gap_2()
            .border_l_2()
            .border_color(colors.transparent)
            .text_sm()
            .cursor_pointer()
            .map(|row| selected(row, self.job == Some(id), cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.column = Column::Jobs;
                this.choose_job(id, cx);
            }))
            .child(sign(job.state, format!("job sign {id}"), cx))
            .child(div().flex_1().min_w_0().truncate().child(job.name.clone()))
            .when(job.may_fail && job.state == RunState::Failed, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child("may fail"),
                )
            })
            .when(is_manual && is_gitlab, |row| {
                row.child(
                    controls::text(SharedString::from(format!("start {id}")), true, cx)
                        .label("Start…")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.ask_to_start(&waiting, window, cx);
                        })),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .when(job.state != RunState::Skipped, |time| {
                        time.child(length(job.began, job.ended, now))
                    }),
            )
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_3()
                    .right_3()
                    .h(theme::MARK_WIDTH)
                    .children(bar),
            );
        row.into_any_element()
    }

    /// The steps of the chosen job. Each leads to the lines that were printed since it began.
    fn render_steps(&self, job: &Job, now: i64, cx: &Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme();
        let steps = job.steps.iter().enumerate().map(|(ix, step)| {
            // They push the jobs below away step by step.
            let part = self.steps_entrance.part(ix / 2);
            let began = step.began;
            let has_log = self.log().is_some() && began.is_some();
            h_flex()
                .id(SharedString::from(format!(
                    "step {} {}",
                    job.id, step.number
                )))
                .test_support()
                .flex_none()
                .h(theme::file_row_height() * part)
                .overflow_hidden()
                .opacity(part)
                .pl_8()
                .pr_3()
                .gap_2()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
                .when(has_log, |row| {
                    row.cursor_pointer()
                        .hover(|row| row.bg(colors.list_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let line = this.log().zip(began).and_then(|(log, at)| log.at(at));
                            if let Some(line) = line {
                                this.go_to_line(line, cx);
                            }
                        }))
                })
                .child(sign(
                    step.state,
                    format!("step sign {} {}", job.id, step.number),
                    cx,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(step.state == RunState::Failed, |name| {
                            name.text_color(colors.foreground)
                        })
                        .child(step.name.clone()),
                )
                .child(div().flex_none().child(length(step.began, step.ended, now)))
                .into_any_element()
        });
        steps.collect()
    }

    fn render_log_header(&self, job: &Job, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let errors = self.log().map_or(0, |log| log.errors.len());
        let at = self.marked.and_then(|(_, line)| {
            let errors = &self.log()?.errors;
            errors.iter().position(|error| *error == line)
        });
        let count = match (errors, at) {
            (1, _) => "1 error".to_owned(),
            (_, Some(at)) => format!("{} of {errors} errors", at + 1),
            _ => format!("{errors} errors"),
        };
        let has_log = self.log().is_some();
        let has_parts = self.log().is_some_and(Log::has_parts);
        let (fold_icon, fold_hint) = if self.has_open_part() {
            (IconName::ChevronsDownUp, "Close all parts")
        } else {
            (IconName::ChevronsUpDown, "Open all parts")
        };
        let found = (!self.search.read(cx).value().is_empty()).then(|| {
            let at = self
                .marked
                .and_then(|(_, line)| self.found.binary_search(&line).ok());
            match (self.found.len(), at) {
                (0, _) => "none".to_owned(),
                (count, Some(at)) => format!("{} of {count}", at + 1),
                (count, None) => count.to_string(),
            }
        });
        let small = || {
            div()
                .flex_none()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
        };
        header(cx)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_medium()
                    .child(job.name.clone()),
            )
            .when(errors > 0, |row| {
                row.child(small().text_color(colors.danger).child(count))
                    .child(
                        controls::icon("previous error")
                            .icon(IconName::ArrowUp)
                            .accessibility_label("Previous error")
                            .tooltip_with_action("Previous error", &PreviousChange, Some(KEYS))
                            .on_click(cx.listener(|this, _, _, cx| this.go_to_error(false, cx))),
                    )
                    .child(
                        controls::icon("next error")
                            .icon(IconName::ArrowDown)
                            .accessibility_label("Next error")
                            .tooltip_with_action("Next error", &NextChange, Some(KEYS))
                            .on_click(cx.listener(|this, _, _, cx| this.go_to_error(true, cx))),
                    )
            })
            .child(div().flex_1())
            .children(found.map(|found| small().child(found)))
            .child(
                div().w(theme::LOG_SEARCH_WIDTH).min_w_0().child(
                    Input::new(&self.search)
                        .h(theme::FILTER_HEIGHT)
                        .cleanable(true)
                        .disabled(!has_log)
                        .prefix(
                            Icon::new(IconName::Search)
                                .xsmall()
                                .text_color(colors.muted_foreground),
                        ),
                ),
            )
            .child(
                controls::icon("fold log")
                    .icon(fold_icon)
                    .disabled(!has_parts)
                    .accessibility_label(fold_hint)
                    .tooltip(fold_hint)
                    .on_click(cx.listener(|this, _, _, cx| this.fold_all(cx))),
            )
            .child(
                controls::icon("copy log")
                    .icon(IconName::Copy)
                    .disabled(!has_log)
                    .accessibility_label("Copy the whole log")
                    .tooltip("Copy the whole log")
                    .on_click(cx.listener(|this, _, _, cx| this.copy_all(cx))),
            )
            .child({
                let page = job.page.clone();
                controls::icon("job online")
                    .icon(IconName::ExternalLink)
                    .disabled(page.is_empty())
                    .accessibility_label("Open the job online")
                    .tooltip("Open the job online")
                    .on_click(move |_, _, cx| open(&page, cx))
            })
    }

    fn render_log(&self, cx: &mut Context<Self>) -> AnyElement {
        let note = |text: SharedString, cx: &App| {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .p_6()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text)
                .into_any_element()
        };
        match &self.said {
            _ if self.job.is_none() => return div().flex_1().into_any_element(),
            // The log of the job before is not the one of this job.
            Some((of, _)) if Some(*of) != self.job => return note("Reading the log…".into(), cx),
            None => return note("Reading the log…".into(), cx),
            Some((_, Said::Nothing(why))) => return note(why.clone(), cx),
            Some((_, Said::Log(log))) if log.lines.is_empty() => {
                return note("Nothing was printed.".into(), cx);
            }
            Some(_) => {}
        }
        let is_cut = self.log().is_some_and(|log| log.is_cut);
        let place = self.place.clone();
        let view = cx.entity().downgrade();
        v_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .font_family(cx.theme().mono_font_family.clone())
            .font_features(theme::plain_letters())
            .text_size(cx.theme().mono_font_size)
            .child(
                // Breaks the lines anew when there is another width.
                canvas(
                    move |bounds, window, cx| {
                        place.set(bounds);
                        let room = bounds.size.width - theme::LINE_NUMBER_WIDTH - theme::LOG_EDGE;
                        let columns = (room / letter_width(window, cx)).max(20.);
                        #[expect(
                            clippy::cast_possible_truncation,
                            clippy::cast_sign_loss,
                            reason = "a positive number of letters"
                        )]
                        let columns = columns as usize;
                        let view = view.clone();
                        window.defer(cx, move |_, cx| {
                            let _ = view.update(cx, |view, cx| view.set_columns(columns, cx));
                        });
                    },
                    |_, (), _, _| (),
                )
                .absolute()
                .size_full(),
            )
            .when(is_cut, |page| {
                page.child(
                    div()
                        .flex_none()
                        .px_3()
                        .py_1()
                        .font_family(theme::FONT)
                        .text_size(theme::SMALL_TEXT)
                        .text_color(cx.theme().muted_foreground)
                        .child("The log is very long. Only its end is here."),
                )
            })
            .child(
                uniform_list(
                    "log",
                    self.rows.len(),
                    cx.processor(|this, range: Range<usize>, _, cx| this.render_lines(range, cx)),
                )
                .track_scroll(&self.log_scroll)
                .py_1()
                .flex_1()
                .min_h_0(),
            )
            .on_scroll(cx.listener(|this, _, _, _| this.aim = None))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.is_marking = false),
            )
            .vertical_scrollbar(&self.log_scroll)
            .into_any_element()
    }

    fn render_lines(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(log) = self.log() else {
            return Vec::new();
        };
        let marked = self.marked.map(|(from, to)| from.min(to)..=from.max(to));
        let search = self.search.read(cx).value().trim().to_lowercase();
        let rows = range.filter_map(|ix| {
            let row = self.rows.get(ix)?;
            let line = log.lines.get(row.line)?;
            let colors = cx.theme();
            let at = row.line;
            let is_first = row.range.start == 0;
            let is_marked = marked.as_ref().is_some_and(|marked| marked.contains(&at));
            let tint = match line.kind {
                Kind::Error => Some(colors.danger),
                Kind::Warning => Some(colors.warning),
                _ => None,
            };
            let part = match line.kind {
                Kind::Head(part) => Some(part),
                _ => None,
            };
            let links = self.links(line);
            let first_link = links.first().cloned();
            let element = h_flex()
                .id(SharedString::from(format!("log {at} {}", row.range.start)))
                .test_support()
                .w_full()
                .h(theme::terminal_row_height())
                .pr_3()
                .when_some(tint, |row, tint| row.bg(tint.opacity(0.07)))
                .when(is_marked, |row| {
                    let glow = self.glow.filter(|_| self.aim == Some(at));
                    row.bg(match glow {
                        Some(since) => {
                            let rest = 1. - motion::part(since.elapsed(), GLOW);
                            let light = tint.unwrap_or(colors.link).opacity(0.4 * rest);
                            colors.list_active.blend(light)
                        }
                        None => colors.list_active,
                    })
                })
                .opacity(self.line_part(at))
                .when(!is_marked, |row| row.hover(|row| row.bg(colors.list_hover)))
                .when(part.is_some(), |row| row.cursor_pointer())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
                        this.focus.focus(window, cx);
                        let from = match this.marked {
                            Some((from, _)) if event.modifiers.shift => from,
                            _ => at,
                        };
                        this.marked = Some((from, at));
                        this.is_marking = true;
                        if let Some(part) = part.filter(|_| !event.modifiers.shift) {
                            this.is_marking = false;
                            this.toggle_part(part, cx);
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        let is_inside = this
                            .marked
                            .is_some_and(|(from, to)| (from.min(to)..=from.max(to)).contains(&at));
                        if !is_inside {
                            this.marked = Some((at, at));
                            cx.notify();
                        }
                    }),
                )
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    let is_held = event.pressed_button == Some(MouseButton::Left);
                    if this.is_marking
                        && is_held
                        && let Some((_, to)) = &mut this.marked
                        && *to != at
                    {
                        *to = at;
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex_none()
                        .w(theme::LINE_NUMBER_WIDTH)
                        .pr_3()
                        .text_right()
                        .text_color(colors.muted_foreground.opacity(0.6))
                        .when(is_first, |number| number.child((at + 1).to_string())),
                )
                .child(
                    div()
                        .flex_none()
                        .w(theme::LOG_FOLD_WIDTH)
                        .ml(theme::TERMINAL_INDENT * log.depth(at) as f32)
                        .when_some(part.filter(|_| is_first), |place, part| {
                            place.child(
                                Icon::new(if log.is_folded(part) {
                                    IconName::ChevronRight
                                } else {
                                    IconName::ChevronDown
                                })
                                .xsmall()
                                .text_color(colors.muted_foreground),
                            )
                        }),
                )
                .child(self.render_text(ix, line, &row.range, links, &search, cx));
            let view = cx.entity();
            Some(
                element
                    .context_menu(move |menu, _, _| {
                        let (copying, going, editing) = (view.clone(), view.clone(), view.clone());
                        let menu =
                            menu.item(PopupMenuItem::new("Copy").icon(IconName::Copy).on_click(
                                move |_, _, cx| copying.update(cx, |this, cx| this.copy(cx)),
                            ));
                        let Some(link) = first_link.clone() else {
                            return menu;
                        };
                        let place = format!("{}:{}", link.path, link.line);
                        let (there, file) = (link.clone(), link);
                        menu.separator()
                            .item(PopupMenuItem::new(format!("Show {place}")).on_click(
                                move |_, _, cx| {
                                    going.update(cx, |this, cx| this.follow(&there, cx))
                                },
                            ))
                            .item(
                                PopupMenuItem::new("Open in Editor").on_click(move |_, _, cx| {
                                    editing.update(cx, |_, cx| {
                                        cx.emit(RunsEvent::Edit {
                                            path: file.path.clone(),
                                            line: file.line,
                                        });
                                    });
                                }),
                            )
                    })
                    .into_any_element(),
            )
        });
        rows.collect()
    }

    fn links(&self, line: &Line) -> Vec<Link> {
        match &self.tree {
            Some((_, tree)) => log::links(&line.text, tree),
            None => Vec::new(),
        }
    }

    fn follow(&mut self, link: &Link, cx: &mut Context<Self>) {
        if let Some((commit, _)) = &self.tree {
            cx.emit(RunsEvent::Go {
                commit: *commit,
                path: link.path.clone(),
                line: link.line,
            });
        }
    }

    fn render_text(
        &self,
        ix: usize,
        line: &Line,
        range: &Range<usize>,
        links: Vec<Link>,
        search: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme();
        let text = line.text.get(range.clone()).unwrap_or_default().to_owned();
        // The part of a range of the line that is in this row.
        let within = |part: &Range<usize>| {
            let start = part.start.max(range.start);
            let end = part.end.min(range.end);
            (start < end).then(|| start - range.start..end - range.start)
        };
        let looks = line.looks.iter().filter_map(|(part, style)| {
            let is_plain = *style == crate::ansi::Style::default();
            within(part)
                .filter(|_| !is_plain)
                .map(|part| (part, look(*style, cx)))
        });
        let looks: Vec<_> = looks.collect();
        let mut clicks = Vec::new();
        let mut targets = Vec::new();
        for link in links {
            if let Some(part) = within(&link.at) {
                clicks.push(part);
                targets.push(link);
            }
        }
        let underline = HighlightStyle {
            underline: Some(UnderlineStyle {
                thickness: theme::HAIRLINE,
                color: Some(colors.muted_foreground),
                wavy: false,
            }),
            ..HighlightStyle::default()
        };
        let underlined = clicks.iter().map(|part| (part.clone(), underline));
        let looks: Vec<_> = combine_highlights(looks, underlined.collect::<Vec<_>>()).collect();
        // Small letters may have another length. Then nothing is marked, and the line is found.
        let small = text.to_lowercase();
        let hits = (!search.is_empty() && small.len() == text.len()).then(|| {
            let mark = HighlightStyle {
                background_color: Some(colors.warning.opacity(0.35)),
                ..HighlightStyle::default()
            };
            let hits = small.match_indices(search);
            hits.map(|(at, hit)| (at..at + hit.len(), mark))
                .collect::<Vec<_>>()
        });
        let looks = combine_highlights(looks, hits.unwrap_or_default());
        let looks: Vec<_> = looks
            .filter(|(part, _)| {
                text.is_char_boundary(part.start) && text.is_char_boundary(part.end)
            })
            .collect();
        let ink = match line.kind {
            Kind::Error if line.looks.iter().all(|(_, style)| style.ink.is_none()) => {
                Some(colors.danger)
            }
            Kind::Warning => Some(colors.warning),
            Kind::Command => Some(colors.link),
            _ => None,
        };
        let styled = StyledText::new(text).with_highlights(looks);
        let words = if clicks.is_empty() {
            styled.into_any_element()
        } else {
            let view = cx.entity();
            InteractiveText::new(ElementId::named_usize("line", ix), styled)
                .on_click(clicks, move |at, _, cx| {
                    if let Some(link) = targets.get(at) {
                        view.update(cx, |view, cx| view.follow(link, cx));
                    }
                })
                .into_any_element()
        };
        div()
            .flex_none()
            .whitespace_nowrap()
            .when_some(ink, |text, ink| text.text_color(ink))
            .when(matches!(line.kind, Kind::Head(_)), |text| {
                text.font_medium()
            })
            .child(words)
            .into_any_element()
    }

    /// Why there is nothing to see, and what to do about it.
    fn render_nothing(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let watch = self.watch.read(cx);
        if !watch.list().is_empty() || self.listed.is_some() || self.details.is_some() {
            return None;
        }
        let page = v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .text_sm()
            .text_color(cx.theme().muted_foreground);
        let Some(project) = watch.project(cx) else {
            return Some(
                page.child("The remote is on no service that RGit knows.")
                    .into_any_element(),
            );
        };
        let name = project.service.name();
        let address = project.runs_page();
        let online = controls::action("runs online")
            .icon(IconName::ExternalLink)
            .label(format!("Open on {name}"))
            .on_click(move |_, _, cx| open(&address, cx));
        if !project.service.has_runs() {
            let text =
                format!("RGit cannot read the pipelines of {name} yet. They open in the browser.");
            return Some(page.child(text).child(online).into_any_element());
        }
        if watch.about(cx).is_none() {
            return Some(
                page.child(format!(
                    "Connect {} to see what {name} builds and tests.",
                    project.host
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            controls::main_action("connect")
                                .label("Connect account…")
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(ConnectAccount), cx);
                                }),
                        )
                        .child(online),
                )
                .into_any_element(),
            );
        }
        if let Some(problem) = watch.problem() {
            return Some(
                page.child(div().max_w_1_2().text_center().child(problem.clone()))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(self.render_refresh(cx))
                            .child(online),
                    )
                    .into_any_element(),
            );
        }
        let text = if watch.is_read() {
            format!("{name} has not built or tested anything here yet.")
        } else {
            format!("Reading the {}s…", project.service.run())
        };
        let again = watch.is_read().then(|| self.render_refresh(cx));
        Some(page.child(text).children(again).into_any_element())
    }

    fn render_list(&self, project: &Project, cx: &mut Context<Self>) -> AnyElement {
        let count = self.list(cx).len();
        let watch = self.watch.read(cx);
        let problem = watch.problem().cloned();
        let muted = cx.theme().muted_foreground;
        let page = project.runs_page();
        let word = project.service.run();
        let list = if count == 0 {
            let is_reading = self.listing.is_some() || self.listed.is_none();
            div()
                .flex_1()
                .p_4()
                .text_sm()
                .text_color(muted)
                .child(if is_reading {
                    format!("Reading the {word}s…")
                } else {
                    format!("There is no such {word}.")
                })
                .into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list(
                        "runs",
                        count,
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            this.render_runs(range, cx)
                        }),
                    )
                    .track_scroll(&self.runs_scroll)
                    .size_full(),
                )
                .vertical_scrollbar(&self.runs_scroll)
                .into_any_element()
        };
        v_flex()
            .size_full()
            .child(self.render_filter(cx))
            .child(self.render_pulse(cx))
            // What was read before is still there, and this says why it is not newer.
            .children(problem.map(|problem| {
                h_flex()
                    .id("runs problem")
                    .test_support()
                    .flex_none()
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(cx.theme().warning)
                    .child(Icon::new(IconName::TriangleAlert).xsmall())
                    .child(div().flex_1().min_w_0().child(problem))
            }))
            .child(list)
            .child(
                h_flex()
                    .flex_none()
                    .px_1()
                    .py_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        controls::text("older runs", true, cx)
                            .icon(IconName::ExternalLink)
                            .label(format!("Older ones on {}", project.service.name()))
                            .on_click(move |_, _, cx| open(&page, cx)),
                    ),
            )
            .into_any_element()
    }
}

/// How long the finished runs of the same kind took: the middle one. One alone says nothing.
fn usual(list: &[Run], run: &Run) -> Option<i64> {
    let alike = list.iter().filter(|one| {
        one.id != run.id && one.workflow == run.workflow && one.state == RunState::Passed
    });
    let mut lengths: Vec<_> = alike
        .filter_map(|one| Some(one.ended? - one.began).filter(|length| *length > 0))
        .collect();
    lengths.sort_unstable();
    (lengths.len() > 1).then(|| lengths[lengths.len() / 2])
}

/// The job somebody wants to see first: what broke the run, then what runs.
fn most_important(jobs: &[Job]) -> Option<u64> {
    let find = |is: fn(&Job) -> bool| jobs.iter().find(|job| is(job));
    find(|job| job.state == RunState::Failed && !job.may_fail)
        .or_else(|| find(|job| job.state == RunState::Running))
        .or_else(|| find(|job| job.state == RunState::Failed))
        .or(jobs.first())
        .map(|job| job.id)
}

/// The next one after a line, or the one before. At the end it begins again.
fn next_of(lines: &[usize], from: Option<usize>, is_next: bool) -> Option<usize> {
    let Some(from) = from else {
        return lines.first().copied();
    };
    if is_next {
        let next = lines.iter().find(|line| **line > from);
        next.or(lines.first()).copied()
    } else {
        let previous = lines.iter().rev().find(|line| **line < from);
        previous.or(lines.last()).copied()
    }
}

fn number(run: &Run) -> String {
    format!("#{}", run.number)
}

fn short(id: &str) -> &str {
    id.get(..7).unwrap_or(id)
}

/// The address comes from a server. Anything but a web page has no business here.
fn open(page: &str, cx: &App) {
    if page.starts_with("https://") || page.starts_with("http://") {
        cx.open_url(page);
    }
}

/// `45 s`, `3 m 05 s` or `1 h 12 m`. Empty for what has not begun.
fn length(began: Option<i64>, ended: Option<i64>, now: i64) -> String {
    let Some(began) = began.filter(|began| *began > 0) else {
        return String::new();
    };
    let seconds = (ended.unwrap_or(now) - began).max(0);
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} m {:02} s", seconds / 60, seconds % 60),
        _ => format!("{} h {:02} m", seconds / 3600, seconds % 3600 / 60),
    }
}

pub fn word(state: RunState) -> &'static str {
    match state {
        RunState::Waiting => "Waiting",
        RunState::Running => "Running",
        RunState::Passed => "Passed",
        RunState::Failed => "Failed",
        RunState::Cancelled => "Cancelled",
        RunState::Skipped => "Skipped",
        RunState::Manual => "Waits for somebody",
    }
}

fn color(state: RunState, cx: &App) -> Hsla {
    let colors = cx.theme();
    match state {
        RunState::Passed => colors.success,
        RunState::Failed => colors.danger,
        RunState::Running => colors.link,
        RunState::Manual => colors.warning,
        RunState::Waiting | RunState::Cancelled | RunState::Skipped => colors.muted_foreground,
    }
}

/// How it went, as a small picture. What runs turns.
pub fn sign(state: RunState, id: String, cx: &App) -> AnyElement {
    let icon = Icon::new(match state {
        RunState::Waiting => IconName::Clock,
        RunState::Running => IconName::LoaderCircle,
        RunState::Passed => IconName::CircleCheck,
        RunState::Failed => IconName::CircleX,
        RunState::Cancelled => IconName::Ban,
        RunState::Skipped => IconName::CircleSlash,
        RunState::Manual => IconName::Hand,
    });
    let icon = icon.small().flex_none().text_color(color(state, cx));
    if state != RunState::Running || !motion::is_smooth(cx) || !motion::is_awake(cx) {
        return icon.into_any_element();
    }
    icon.with_animation(
        SharedString::from(id),
        Animation::new(Duration::from_millis(1200)).repeat(),
        |icon, part| icon.rotate(gpui_kit::percentage(part)),
    )
    .into_any_element()
}

/// The sign of a commit in a list. A click shows its runs.
pub fn mark(commit: ObjectId, watch: &Watch, place: &str, cx: &App) -> Div {
    let slot = div().flex_none().w(theme::SMALL_SIGN);
    let Some(state) = watch.state(commit) else {
        return slot;
    };
    let id = format!("{place} checks {commit}");
    slot.child(
        div()
            .id(SharedString::from(id.clone()))
            .test_support()
            .cursor_pointer()
            .child(sign(state, format!("{id} sign"), cx))
            .tooltip(move |window, cx| {
                Tooltip::new(format!("Checks: {}", word(state).to_lowercase())).build(window, cx)
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                let which = Runs::Commit(commit.to_string());
                window.dispatch_action(Box::new(crate::actions::ShowRunsOf(which)), cx);
            }),
    )
}

impl Focusable for RunsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for RunsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.details.as_ref().map(|(run, _)| run.id);
        self.entrance.update(shown, window, cx);
        self.log_entrance
            .update(self.said.as_ref().map(|(job, _)| *job), window, cx);
        let has_list = !self.list(cx).is_empty();
        if has_list {
            self.list_entrance.update(self.which.clone(), window, cx);
        }
        self.steps_entrance.update(self.job, window, cx);
        if self.move_on() {
            window.request_animation_frame();
        }
        let project = self.watch.read(cx).project(cx).cloned();
        let content = match (self.render_nothing(cx), project) {
            (Some(nothing), _) => nothing,
            (None, None) => div().into_any_element(),
            (None, Some(project)) => {
                // The jobs of the run before step back until the new ones are here.
                let is_old = shown.is_some() && shown != self.run;
                let jobs = v_flex()
                    .id("jobs")
                    .size_full()
                    .overflow_y_scroll()
                    .py_1()
                    .children(self.render_jobs(cx));
                let job = self.chosen_job().cloned();
                let log = v_flex()
                    .size_full()
                    .min_w_0()
                    .children(job.map(|job| self.render_log_header(&job, cx)))
                    .child(
                        self.log_entrance
                            .page(v_flex().flex_1().min_h_0())
                            .child(self.render_log(cx)),
                    );
                controls::columns("runs", cx)
                    .child(controls::panel("runs", cx).child(self.render_list(&project, cx)))
                    .child(
                        resizable_panel().child(
                            v_flex()
                                .size_full()
                                .min_w_0()
                                .when(is_old, |run| run.opacity(0.45))
                                .children(self.render_run(&project, cx))
                                .child(
                                    div().flex_1().min_h_0().child(
                                        controls::columns("jobs", cx)
                                            .child(controls::panel("jobs", cx).child(jobs))
                                            .child(resizable_panel().child(log)),
                                    ),
                                ),
                        ),
                    )
                    .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .key_context(KEYS)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &UnfoldItem, _, _| this.column = Column::Jobs))
            .on_action(cx.listener(|this, _: &FoldItem, _, _| this.column = Column::Runs))
            .on_action(cx.listener(|this, _: &NextChange, _, cx| this.go_to_error(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousChange, _, cx| this.go_to_error(false, cx)))
            .on_action(cx.listener(|this, _: &CopySelection, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &OpenSelected, _, cx| {
                // Enter follows the line that is marked.
                let line = this
                    .marked
                    .and_then(|(_, line)| this.log()?.lines.get(line).cloned());
                if let Some(link) = line.and_then(|line| this.links(&line).into_iter().next()) {
                    this.follow(&link, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FindInHistory, window, cx| {
                this.search.read(cx).focus_handle(cx).focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                this.refresh(cx);
                cx.propagate();
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if this.focus.is_focused(window) {
                    return cx.emit(RunsEvent::Close);
                }
                this.search
                    .update(cx, |search, cx| search.set_value("", window, cx));
                this.focus.focus(window, cx);
            }))
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_are_short() {
        assert_eq!(length(Some(100), Some(145), 0), "45 s");
        assert_eq!(length(Some(100), None, 285), "3 m 05 s");
        assert_eq!(length(Some(100), Some(4420), 0), "1 h 12 m");
        assert_eq!(length(None, None, 5), "");
    }

    #[test]
    fn the_usual_length_is_the_middle_one() {
        let run = |id: u64, state: RunState, ended: Option<i64>| Run {
            id,
            number: id,
            title: String::new(),
            workflow: "Tests".to_owned(),
            branch: "main".to_owned(),
            commit: String::new(),
            author: String::new(),
            state,
            began: 100,
            ended,
            page: String::new(),
        };
        let now = run(9, RunState::Running, None);
        let mut list = vec![now.clone(), run(1, RunState::Passed, Some(160))];
        assert_eq!(usual(&list, &now), None);
        list.push(run(2, RunState::Failed, Some(101)));
        list.push(run(3, RunState::Passed, Some(9000)));
        list.push(run(4, RunState::Passed, Some(180)));
        assert_eq!(usual(&list, &now), Some(80));
    }

    #[test]
    fn errors_go_round() {
        let errors = [3, 8];
        assert_eq!(next_of(&errors, None, true), Some(3));
        assert_eq!(next_of(&errors, Some(3), true), Some(8));
        assert_eq!(next_of(&errors, Some(8), true), Some(3));
        assert_eq!(next_of(&errors, Some(3), false), Some(8));
        assert_eq!(next_of(&[], Some(3), false), None);
    }
}
