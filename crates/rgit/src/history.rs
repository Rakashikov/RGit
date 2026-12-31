//! The history: the graph with one commit per row.

use std::{
    cell::Cell,
    cmp::Ordering,
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement, IntoElement, MouseMoveEvent, ParentElement, Pixels,
    Point, Render, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled as _,
    Subscription, Task, TestSupportExt as _, UniformListScrollHandle, Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
        button::Button,
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, DropdownMenu as _},
        tooltip::Tooltip,
        v_flex,
    },
    div, fill, linear_color_stop, linear_gradient, point,
    prelude::FluentBuilder as _,
    size, uniform_list,
};
use rgit_core::{Commit, ObjectId, Operation, PAGE_ROWS, Page, ResetMode, Verdict, WorktreeFrom};

use crate::{
    actions::{
        self, Ask, Compare, Copy, GoToChanges, GoToHead, Highlight, LIST, NextOfAuthor, OpenPage,
        OpenPath, OpenStack, Perform, PreviousOfAuthor, Question, Scope, SelectNext,
        SelectPrevious, ShowOnly,
    },
    additions::{self, DraggedFiles},
    clashes, controls,
    files::{files, header},
    graph::{self, Drift, Look, Uncommitted},
    hosting,
    hunt::{self, Hunt},
    loading::{self, Shape},
    motion::{self, Charge, Motion, Wave},
    panorama::{self, ListPlace},
    repository::{Label, LabelKind, Repository, RepositoryEvent},
    runs::{self, watch::Watch},
    session, sidebar,
    spotlight::{self, Spotlight},
    stacks, theme, time,
};

/// Labels per row. The rest is counted, because the message matters more.
const MAX_LABELS: usize = 3;
/// How long rows need to reach their new places.
const SETTLE: Duration = Duration::from_millis(450);
/// How long the mark of the selected row needs to reach another one.
const SLIDE: Duration = Duration::from_millis(110);
/// How long a wave runs, and how long commits need to reach the server.
const WAVE: Duration = Duration::from_millis(660);
pub const CHARGE: Duration = Duration::from_millis(420);
/// Rows that have to travel further than the screen is high just appear.
const MAX_TRAVEL: usize = 30;
/// Rows whose lanes are compared with those before a change.
const MAX_DRIFT: usize = 400;
/// Time between two pictures of the running line. It is slow on purpose, and costs little.
const PULSE: Duration = Duration::from_millis(33);

/// A commit from the last time is looked for in so many rows.
const MAX_WAIT: usize = 20_000;
/// So many commits above and below are read before they are needed.
const AROUND: usize = 24;

pub struct HistoryList {
    repository: Entity<Repository>,
    watch: Entity<Watch>,
    selected: Option<Selection>,
    /// The commit that was selected last, to come back to from the page with the changes.
    last: Option<ObjectId>,
    /// What was selected when RGit was closed, until it has been read.
    wanted: Option<Selection>,
    /// The list item around which commits were read last.
    leafed: Option<usize>,
    /// The row of `HEAD`, once it was read.
    head: Option<usize>,
    filter: Entity<InputState>,
    /// The rows that match the filter. `None` without a filter.
    matches: Option<Vec<usize>>,
    /// How many rows there were when the filter was applied.
    found_in: usize,
    /// Commits that touch a file with the text of the filter in its path.
    touching: HashSet<ObjectId>,
    finding: Option<Task<()>>,
    settling: Option<Settling>,
    /// Where the line of commits that wait for a push is on its way, from 0 to 1.
    phase: f32,
    /// There are such commits.
    runs: bool,
    /// Where the lights on all branches are, from 0 to 1.
    flow: f32,
    pulse: Option<Task<()>>,
    /// The branch under the mouse. Everything else steps back.
    highlighted: Option<usize>,
    /// The last highlighted branch, and how much the others have stepped back.
    dimmed: (usize, f32),
    /// The author whose commits stand out.
    spotlight: Spotlight,
    hunt: Hunt,
    /// Where the mark of the selection comes from, as a list item.
    slide: Option<(f32, Instant)>,
    waves: Vec<(ObjectId, Instant)>,
    /// The commit after the next reading gets a wave: it is new.
    expects_wave: bool,
    charge: Option<(ObjectId, ObjectId, Instant)>,
    mouse: Option<Point<Pixels>>,
    drawn: Instant,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// Where the rows were painted last.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    _subscriptions: [Subscription; 5],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    Uncommitted,
    /// The id is the identity. The row is where it was last seen.
    Commit {
        id: ObjectId,
        row: usize,
    },
}

pub enum HistoryEvent {
    Selected(Selection),
}

impl EventEmitter<HistoryEvent> for HistoryList {}

/// Rows on their way from where they were before the last operation.
struct Settling {
    since: Instant,
    /// The row of every commit near the top before the change.
    before: HashMap<ObjectId, Before>,
    /// The width of the graph before the change.
    width: Pixels,
    /// Known as soon as the new rows are there.
    drift: Rc<HashMap<usize, f32>>,
}

#[derive(Clone, Copy)]
struct Before {
    row: usize,
    lane: u16,
}

impl Settling {
    fn left(&self) -> f32 {
        1. - motion::settle(motion::part(self.since.elapsed(), SETTLE))
    }

    fn drift(&self) -> Drift {
        Drift {
            from: self.drift.clone(),
            left: self.left(),
        }
    }
}

impl HistoryList {
    pub fn new(
        repository: Entity<Repository>,
        watch: Entity<Watch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Message, author, file or hash"));
        let subscriptions = [
            cx.observe(&watch, |_, _, cx| cx.notify()),
            cx.observe(&repository, |this, repository, cx| {
                if this.head.is_none() {
                    this.head = head_row(repository.read(cx));
                }
                if this.matches.is_some() && this.found_in != repository.read(cx).history().len() {
                    this.find(false, cx);
                }
                if this.selected.is_none() && repository.read(cx).refs().is_some() {
                    this.begin(cx);
                }
                this.spotlight.read(repository.read(cx).history());
                if let Some(id) = this.hunt.read(repository.read(cx)) {
                    this.follow(id, cx);
                }
                this.keep_pulse(cx);
                cx.notify();
            }),
            cx.subscribe(&repository, |this, repository, event, cx| {
                if *event == RepositoryEvent::HistoryReplaced {
                    this.replaced(&repository, cx);
                    // The first selection may be older than the first commit.
                    let ix = this.selected_ix(cx).unwrap_or(0);
                    this.read_ahead(ix, cx);
                }
            }),
            // The animations may have been changed.
            cx.observe_global::<session::Session>(Self::keep_pulse),
            cx.subscribe(&filter, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.touching.clear();
                    this.find(true, cx);
                }
            }),
        ];
        Self {
            repository,
            watch,
            selected: None,
            last: None,
            wanted: None,
            leafed: None,
            head: None,
            filter,
            matches: None,
            found_in: 0,
            touching: HashSet::new(),
            finding: None,
            settling: None,
            phase: 0.,
            runs: false,
            flow: 0.,
            pulse: None,
            highlighted: None,
            dimmed: (0, 0.),
            spotlight: Spotlight::default(),
            hunt: Hunt::default(),
            slide: None,
            waves: Vec::new(),
            expects_wave: false,
            charge: None,
            mouse: None,
            drawn: Instant::now(),
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            bounds: Rc::default(),
            _subscriptions: subscriptions,
        }
    }

    /// Goes back to where the user was, as soon as that has been read.
    pub fn restore(
        &mut self,
        commit: Option<ObjectId>,
        is_on_changes: bool,
        author: Option<SharedString>,
        cx: &App,
    ) {
        let history = self.repository.read(cx).history();
        self.spotlight.set(author, history);
        self.last = commit;
        self.wanted = if is_on_changes {
            Some(Selection::Uncommitted)
        } else {
            commit.map(|id| Selection::Commit { id, row: 0 })
        };
    }

    /// The commit to come back to, and whether the changes are selected instead.
    pub fn place_to_keep(&self) -> (Option<ObjectId>, bool) {
        let selected = self.selected.or(self.wanted);
        (self.last, selected == Some(Selection::Uncommitted))
    }

    /// The first selection.
    fn begin(&mut self, cx: &mut Context<Self>) {
        match self.wanted {
            Some(Selection::Uncommitted) => {
                self.wanted = None;
                return self.go_to_changes(cx);
            }
            Some(Selection::Commit { id, .. }) => {
                let history = self.repository.read(cx).history();
                if let Some(row) = history.row_of(id) {
                    self.wanted = None;
                    self.selected = Some(Selection::Commit { id, row });
                    self.scroll_to_selected(ScrollStrategy::Center, cx);
                    return self.announce(cx);
                }
                // Somebody who already reads must not be taken somewhere else.
                if !history.is_complete() && history.len() < MAX_WAIT {
                    return;
                }
                self.wanted = None;
            }
            None => {}
        }
        if let Some(home) = self.home(cx) {
            self.select(home, cx);
            self.scroll.scroll_to_item(home, ScrollStrategy::Nearest);
        }
    }

    pub fn selected(&self) -> Option<Selection> {
        self.selected
    }

    /// Where the rows are now. The overview grows out of them, and goes back into them.
    pub fn place(&self, cx: &App) -> ListPlace {
        ListPlace {
            bounds: self.bounds.get(),
            offset: -self.scroll.0.borrow().base_handle.offset().y,
            first: self.first(cx),
        }
    }

    pub fn filter(&self) -> &Entity<InputState> {
        &self.filter
    }

    /// The rows on the screen, if a filter hides some.
    pub fn matches(&self) -> Option<&[usize]> {
        self.matches.as_deref()
    }

    fn replaced(&mut self, repository: &Entity<Repository>, cx: &mut Context<Self>) {
        let repository = repository.read(cx);
        let history = repository.history();
        self.head = head_row(repository);
        self.spotlight.forget();
        self.spotlight.read(history);
        let mut gone = false;
        if let Some(Selection::Commit { id, .. }) = self.selected {
            let row = history.row_of(id);
            gone = row.is_none() && history.is_complete();
            if let Some(row) = row {
                self.selected = Some(Selection::Commit { id, row });
            }
        }
        if gone {
            self.select(self.home(cx).unwrap_or(0), cx);
        }
        if self.matches.is_some() {
            self.find(false, cx);
        }
    }

    /// Call before an operation: remembers where the rows are, so they can move from there.
    pub fn expect_change(&mut self, cx: &App) {
        if !motion::is_on(cx) {
            return;
        }
        let top = graph::first_visible(&self.scroll, theme::row_height());
        let history = self.repository.read(cx).history();
        let rows = top.saturating_sub(MAX_TRAVEL)..top + 3 * MAX_TRAVEL;
        self.settling = Some(Settling {
            since: Instant::now(),
            before: rows
                .filter_map(|row| {
                    let (page, ix) = history.locate(row)?;
                    let lane = page.graph.get(ix)?.lane;
                    Some((page.commits.get(ix)?.id, Before { row, lane }))
                })
                .collect(),
            width: graph::width(history.width()),
            drift: Rc::default(),
        });
    }

    /// Starts the movement: the new rows are there.
    fn settle(&mut self, window: &Window) {
        if let Some(settling) = &self.settling {
            if settling.since.elapsed() < SETTLE {
                window.request_animation_frame();
            } else {
                self.settling = None;
            }
        }
    }

    /// Returns where the new commit is, if there is one on the screen.
    pub fn change_arrived(&mut self, cx: &mut Context<Self>) -> Option<Point<Pixels>> {
        if let Some(settling) = &mut self.settling {
            settling.since = Instant::now();
            let history = self.repository.read(cx).history();
            let mut drift = HashMap::new();
            for row in 0..history.len().min(MAX_DRIFT) {
                let Some((page, ix)) = history.locate(row) else {
                    break;
                };
                let (Some(commit), Some(place)) = (page.commits.get(ix), page.graph.get(ix)) else {
                    continue;
                };
                if let Some(before) = settling.before.get(&commit.id) {
                    let lanes = f32::from(before.lane) - f32::from(place.lane);
                    drift.entry(place.color.index()).or_insert(lanes);
                }
            }
            settling.drift = Rc::new(drift);
            cx.notify();
        }
        if !std::mem::take(&mut self.expects_wave) {
            return None;
        }
        let head = self.repository.read(cx).refs()?.head.id()?;
        self.waves.push((head, Instant::now()));
        self.head_place(cx)
    }

    /// Where the changes that are not committed are in the graph. `None` when they are not there.
    pub fn changes_place(&self, cx: &App) -> Option<Point<Pixels>> {
        let place = self.place(cx);
        let at = point(
            place.bounds.left() + theme::LANE_WIDTH * 0.75,
            place.bounds.top() + theme::row_height() * 0.5 - place.offset,
        );
        (place.first > 0 && place.bounds.contains(&at)).then_some(at)
    }

    /// Where the current commit is on the screen. `None` when it is not there.
    pub fn head_place(&self, cx: &App) -> Option<Point<Pixels>> {
        let head = self.repository.read(cx).refs()?.head.id()?;
        self.node_at(head, cx)
            .filter(|at| self.bounds.get().contains(at))
    }

    /// The graph answers to what was done.
    pub fn performed(&mut self, operation: &Operation, cx: &mut Context<Self>) {
        if !motion::is_smooth(cx) {
            return;
        }
        match operation {
            Operation::Push { .. } => {
                let repository = self.repository.read(cx);
                let history = repository.history();
                let head = repository.refs().and_then(|refs| refs.head.id());
                // The rows are still those from before: this is where the server has stopped.
                let known = (0..history.len().min(MAX_TRAVEL * 4))
                    .filter_map(|ix| history.commit(ix))
                    .find(|commit| commit.is_current && commit.is_published);
                if let (Some(head), Some(known)) = (head, known) {
                    self.charge = Some((known.id, head, Instant::now()));
                }
            }
            Operation::Fetch | Operation::Stage { .. } | Operation::Unstage { .. } => {}
            _ => self.expects_wave = true,
        }
        cx.notify();
    }

    /// The branch under the mouse: only beside the graph, never while reading the list.
    fn line_at(&self, at: Point<Pixels>, cx: &App) -> Option<usize> {
        let history = self.repository.read(cx).history();
        let lanes = if self.matches.is_some() {
            1
        } else {
            history.width()
        };
        let bounds = self.bounds.get();
        if at.x > bounds.left() + graph::width(lanes) {
            return None;
        }
        let offset = self.scroll.0.borrow().base_handle.offset().y;
        let place = (at.y - bounds.top() - offset) / theme::row_height();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a row on the screen"
        )]
        let row = self.row_at(place.max(0.) as usize, cx)?;
        let (page, in_page) = history.locate(row)?;
        Some(page.graph.get(in_page)?.color.index())
    }

    /// Where a commit is on the screen.
    fn node_at(&self, id: ObjectId, cx: &App) -> Option<Point<Pixels>> {
        let history = self.repository.read(cx).history();
        let row = history.row_of(id)?;
        let (page, in_page) = history.locate(row)?;
        let node = page.graph.get(in_page)?;
        let drift = self.settling.as_ref().map(Settling::drift);
        let drift = drift.unwrap_or_default().of(node.color.index());
        let place = self.place(cx);
        #[expect(clippy::cast_precision_loss, reason = "a row near the screen")]
        let y = theme::row_height() * ((row + place.first) as f32 + 0.5) - place.offset;
        Some(point(
            place.bounds.left() + theme::LANE_WIDTH * (f32::from(node.lane) + 0.75) + drift,
            place.bounds.top() + y,
        ))
    }

    /// One step of everything that moves by itself.
    fn animate(&mut self, window: &Window, cx: &App) -> (Vec<Wave>, Option<Charge>) {
        let passed = self.drawn.elapsed().as_secs_f32().min(0.05);
        self.drawn = Instant::now();
        if let Some(highlighted) = self.highlighted {
            self.dimmed.0 = highlighted;
        }
        let wanted = if self.highlighted.is_some() { 1. } else { 0. };
        let mut goes_on = motion::approach(&mut self.dimmed.1, wanted, passed, 10., cx);
        goes_on |= self.spotlight.animate(passed, cx);
        goes_on |= self.hunt.animate(passed, cx);
        if self
            .slide
            .is_some_and(|(_, since)| since.elapsed() >= SLIDE)
        {
            self.slide = None;
        }
        if let Some((_, head, since)) = self.charge
            && since.elapsed() >= CHARGE
        {
            self.charge = None;
            self.waves.push((head, Instant::now()));
        }
        self.waves.retain(|(_, since)| since.elapsed() < WAVE);
        goes_on |= self.slide.is_some() || self.charge.is_some() || !self.waves.is_empty();
        if goes_on {
            window.request_animation_frame();
        }
        let waves = self.waves.iter().filter_map(|(id, since)| {
            Some(Wave {
                center: self.node_at(*id, cx)?,
                part: motion::part(since.elapsed(), WAVE),
            })
        });
        let charge = self.charge.and_then(|(from, to, since)| {
            Some(Charge {
                from: self.node_at(from, cx)?,
                to: self.node_at(to, cx)?,
                part: panorama::ease(motion::part(since.elapsed(), CHARGE)),
            })
        });
        (waves.collect(), charge)
    }

    /// The mark of the selected row, on its way from the last one.
    fn mark(&self, cx: &App) -> Option<f32> {
        #[expect(clippy::cast_precision_loss, reason = "a row on the screen")]
        let to = self.selected_ix(cx)? as f32;
        Some(match self.slide {
            Some((from, since)) => {
                let part = motion::settle(motion::part(since.elapsed(), SLIDE));
                from + (to - from) * part
            }
            None => to,
        })
    }

    /// How far, in rows, a commit still is from its place. New commits come from above.
    fn travel(&self, id: ObjectId, row: usize) -> f32 {
        let Some(settling) = &self.settling else {
            return 0.;
        };
        let before = settling.before.get(&id).map(|before| before.row);
        let distance = match before {
            Some(before) if before.abs_diff(row) > MAX_TRAVEL => 0.,
            #[expect(clippy::cast_precision_loss, reason = "at most MAX_TRAVEL")]
            Some(before) if before > row => (before - row) as f32,
            #[expect(clippy::cast_precision_loss, reason = "at most MAX_TRAVEL")]
            Some(before) => -((row - before) as f32),
            None if row < 3 => -1.,
            None => 0.,
        };
        distance * settling.left()
    }

    /// A commit that has just come in is not quite there yet.
    fn presence(&self, id: ObjectId, row: usize) -> f32 {
        match &self.settling {
            Some(settling) if row < 3 && !settling.before.contains_key(&id) => 1. - settling.left(),
            _ => 1.,
        }
    }

    /// Commits that wait for a push run along their line, as long as somebody can see it.
    fn keep_pulse(&mut self, cx: &mut Context<Self>) {
        let ahead = self.repository.read(cx).divergence();
        self.runs = ahead.is_some_and(|divergence| divergence.ahead > 0) && motion::is_smooth(cx);
        if !self.runs && motion::level(cx) != Motion::Wild {
            self.pulse = None;
        } else if self.pulse.is_none() {
            self.pulse = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(PULSE).await;
                    let updated = this.update(cx, |this, cx| {
                        let is_near_top =
                            graph::first_visible(&this.scroll, theme::row_height()) < MAX_TRAVEL;
                        let is_wild = motion::level(cx) == Motion::Wild;
                        if motion::is_awake(cx) && (is_near_top || is_wild) {
                            this.phase = (this.phase + 0.06) % 1.;
                            this.flow = (this.flow + 0.012) % 1.;
                            cx.notify();
                        }
                    });
                    if updated.is_err() {
                        return;
                    }
                }
            }));
        }
    }

    /// The lights that run along all branches, if they do.
    fn flow(&self, cx: &App) -> Option<f32> {
        (motion::level(cx) == Motion::Wild).then_some(self.flow)
    }

    /// Selects the commit and scrolls to it. Does nothing while it was not read yet.
    pub fn reveal(&mut self, id: ObjectId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.repository.read(cx).history().row_of(id) else {
            return;
        };
        let is_hidden = self
            .matches
            .as_ref()
            .is_some_and(|matches| matches.binary_search(&row).is_err());
        if is_hidden {
            self.filter
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.matches = None;
        }
        self.follow(id, cx);
    }

    /// Selects a commit if it can be seen.
    fn follow(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        let Some(row) = self.repository.read(cx).history().row_of(id) else {
            return;
        };
        self.selected = Some(Selection::Commit { id, row });
        self.scroll_to_selected(ScrollStrategy::Center, cx);
        self.announce(cx);
    }

    /// Shows only what matches `text`, as if it had been typed.
    pub fn find_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |input, cx| {
            input.set_value(text.to_owned(), window, cx);
        });
        self.touching.clear();
        self.find(true, cx);
    }

    /// To the commit above or below. Never to the uncommitted changes.
    pub fn step_commit(&mut self, is_up: bool, cx: &mut Context<Self>) {
        let first = self.first(cx);
        let ix = match self.selected_ix(cx) {
            Some(ix) if is_up => ix.saturating_sub(1).max(first),
            // From the uncommitted changes: they stand for the newest commit.
            Some(ix) => ix.max(self.head.map_or(first, |head| head + first)) + 1,
            None => first,
        };
        if ix < self.len(cx) && self.selected_ix(cx) != Some(ix) {
            self.select(ix, cx);
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
    }

    pub fn highlighted_author(&self) -> Option<&str> {
        self.spotlight.author().map(|author| &**author)
    }

    /// Lets the commits of `author` stand out. A second time ends it.
    pub fn highlight(&mut self, author: &SharedString, cx: &mut Context<Self>) {
        let is_same = self.spotlight.author() == Some(author);
        let author = (!is_same).then(|| author.clone());
        let history = self.repository.read(cx).history();
        self.spotlight.set(author, history);
        cx.notify();
    }

    /// The same for whoever has made the selected commit.
    pub fn highlight_selected(&mut self, cx: &mut Context<Self>) {
        let commit = match self.selected {
            Some(Selection::Commit { row, .. }) => self.repository.read(cx).history().commit(row),
            _ => None,
        };
        let author = commit.map(|commit| SharedString::from(commit.author.clone()));
        if let Some(author) = author.or_else(|| self.spotlight.author().cloned()) {
            self.highlight(&author, cx);
        }
    }

    /// Goes to the next commit of the highlighted author, below or above.
    pub fn step_author(&mut self, is_down: bool, cx: &mut Context<Self>) {
        let row = match self.selected {
            Some(Selection::Commit { row, .. }) => Some(row),
            _ => None,
        };
        let is_shown = |row: usize| {
            let matches = self.matches.as_ref();
            matches.is_none_or(|matches| matches.binary_search(&row).is_ok())
        };
        let Some(row) = self.spotlight.next(row, is_down, is_shown) else {
            return;
        };
        let ix = match &self.matches {
            Some(matches) => matches.binary_search(&row).ok(),
            None => Some(row + self.first(cx)),
        };
        if let Some(ix) = ix {
            self.select(ix, cx);
            // Somewhere else in the history, its surroundings are worth seeing too.
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
    }

    pub fn go_to_changes(&mut self, cx: &mut Context<Self>) {
        self.selected = Some(Selection::Uncommitted);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.announce(cx);
    }

    /// Back to the commit that was selected last. `false` when there are no commits.
    pub fn go_to_commits(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let repository = self.repository.read(cx);
        let history = repository.history();
        let head = repository.refs().and_then(|refs| refs.head.id());
        let id = [self.last, head]
            .into_iter()
            .flatten()
            .find(|id| history.row_of(*id).is_some())
            .or_else(|| history.commit(0).map(|commit| commit.id));
        if let Some(id) = id {
            self.reveal(id, window, cx);
            return true;
        }
        if history.is_complete() {
            return false;
        }
        // The page turns now, and the commit is chosen as soon as it is there.
        self.selected = None;
        self.wanted = self.last.map(|id| Selection::Commit { id, row: 0 });
        cx.notify();
        true
    }

    /// The commits are asked for, but not read yet.
    pub fn awaits_commit(&self) -> bool {
        self.selected.is_none() && self.wanted != Some(Selection::Uncommitted)
    }

    /// The item to begin with. `None` while it has not been read.
    fn home(&self, cx: &App) -> Option<usize> {
        let history = self.repository.read(cx).history();
        if !session::settings(cx).separate_changes || self.matches.is_some() {
            Some(0)
        } else if !history.is_empty() {
            Some(self.head.unwrap_or(0) + self.first(cx))
        } else {
            history.is_complete().then_some(0)
        }
    }

    fn scroll_to_selected(&self, strategy: ScrollStrategy, cx: &App) {
        if let Some(ix) = self.selected_ix(cx) {
            self.scroll.scroll_to_item(ix, strategy);
        }
    }

    fn selected_ix(&self, cx: &App) -> Option<usize> {
        let first = self.first(cx);
        match self.selected? {
            Selection::Uncommitted => Some(0),
            Selection::Commit { row, .. } => match &self.matches {
                Some(matches) => matches.binary_search(&row).ok(),
                None => Some(row + first),
            },
        }
    }

    /// Moves the selection by `delta` rows and keeps it visible.
    pub fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(last) = self.len(cx).checked_sub(1) else {
            return;
        };
        let ix = self
            .selected_ix(cx)
            .map_or(0, |ix| ix.saturating_add_signed(delta).min(last));
        // The changes are another page then. An arrow key does not turn pages.
        let ix = if session::settings(cx).separate_changes {
            ix.max(self.first(cx)).min(last)
        } else {
            ix
        };
        self.select(ix, cx);
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let selected = if ix < self.first(cx) {
            Some(Selection::Uncommitted)
        } else {
            self.row_at(ix, cx).and_then(|row| {
                let commit = self.repository.read(cx).history().commit(row)?;
                Some(Selection::Commit { id: commit.id, row })
            })
        };
        if let Some(selected) = selected {
            let from = self.mark(cx).filter(|_| motion::is_on(cx));
            self.slide = from.map(|from| (from, Instant::now()));
            self.selected = Some(selected);
            self.announce(cx);
        }
    }

    fn announce(&mut self, cx: &mut Context<Self>) {
        if let Some(selected) = self.selected {
            if let Selection::Commit { id, .. } = selected {
                self.last = Some(id);
            }
            cx.emit(HistoryEvent::Selected(selected));
            if let Some(ix) = self.selected_ix(cx) {
                self.read_ahead(ix, cx);
            }
        }
        cx.notify();
    }

    /// The commits around list item `ix`, the nearest first. Whoever goes in one direction will
    /// go on with that.
    fn around(&self, ix: usize, cx: &App) -> Vec<ObjectId> {
        let history = self.repository.read(cx).history();
        let (above, below) = match self.leafed.map(|before| ix.cmp(&before)) {
            Some(Ordering::Greater) => (AROUND / 4, AROUND * 3),
            Some(Ordering::Less) => (AROUND * 3, AROUND / 4),
            _ => (AROUND, AROUND),
        };
        let mut near: Vec<_> = (ix.saturating_sub(above)..=ix + below).collect();
        near.sort_by_key(|other| other.abs_diff(ix));
        near.into_iter()
            .filter_map(|ix| Some(history.commit(self.row_at(ix, cx)?)?.id))
            .collect()
    }

    /// Whoever is here will soon want to see what is next to it.
    fn read_ahead(&mut self, ix: usize, cx: &mut Context<Self>) {
        let near = self.around(ix, cx);
        self.leafed = Some(ix);
        let is_open = matches!(self.selected, Some(Selection::Commit { .. }))
            && self.selected_ix(cx) == Some(ix);
        self.repository.update(cx, |repository, cx| {
            repository.read_ahead(near, is_open, cx)
        });
    }

    /// The history row of list item `ix`.
    fn row_at(&self, ix: usize, cx: &App) -> Option<usize> {
        match &self.matches {
            Some(matches) => matches.get(ix).copied(),
            None => ix.checked_sub(self.first(cx)),
        }
    }

    /// Items before the first commit: the uncommitted changes, unless a filter is set.
    fn first(&self, cx: &App) -> usize {
        usize::from(self.matches.is_none() && self.repository.read(cx).refs().is_some())
    }

    fn len(&self, cx: &App) -> usize {
        match &self.matches {
            Some(matches) => matches.len(),
            None => self.first(cx) + self.repository.read(cx).history().len(),
        }
    }

    fn find(&mut self, with_files: bool, cx: &mut Context<Self>) {
        let text = self.filter.read(cx).value().trim().to_lowercase();
        if text.is_empty() {
            self.matches = None;
            self.finding = None;
            self.scroll_to_selected(ScrollStrategy::Center, cx);
            cx.notify();
            return;
        }
        let pages: Vec<_> = self.repository.read(cx).history().pages().to_vec();
        self.found_in = self.repository.read(cx).history().len();
        let touching = std::mem::take(&mut self.touching);
        let files = with_files.then(|| {
            let text = text.clone();
            self.repository
                .read(cx)
                .read(move |repo| repo.commits_touching(&text), cx)
        });
        self.finding = Some(cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let look = |touching: HashSet<ObjectId>| {
                let (pages, text) = (pages.clone(), text.clone());
                executor.spawn(async move {
                    let matches = find_rows(&pages, &text, &touching);
                    (matches, touching)
                })
            };
            let (matches, touching) = look(touching).await;
            let is_alive = this.update(cx, |this, cx| {
                this.matches = Some(matches);
                this.touching = touching;
                cx.notify();
            });
            // Git needs longer to look into every commit, so its answers come second.
            let Some(files) = files.filter(|_| is_alive.is_ok()) else {
                return;
            };
            if let Ok(ids) = files.await
                && !ids.is_empty()
            {
                let (matches, touching) = look(ids.into_iter().collect()).await;
                let _ = this.update(cx, |this, cx| {
                    this.matches = Some(matches);
                    this.touching = touching;
                    cx.notify();
                });
            }
        }));
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let repository = self.repository.read(cx);
        let history = repository.history();
        let is_filtered = self.matches.is_some();
        let has_changes = !repository.status().is_clean() || repository.progress().is_some();
        let mut graph_width = graph::width(if is_filtered { 1 } else { history.width() });
        let mut drift = Drift::default();
        if let Some(settling) = self.settling.as_ref().filter(|_| !is_filtered) {
            drift = settling.drift();
            graph_width += (settling.width - graph_width) * drift.left;
        }
        let now = time::now();
        // A narrow list needs the room for the words.
        let width = self.bounds.get().size.width;
        let has_room = width == Pixels::ZERO || width >= theme::AUTHOR_FROM;
        let marks = self.watch.read(cx);
        let marks = (has_room && marks.has_marks(cx)).then_some(marks);
        let is_paused = repository.progress().is_some();
        let current = repository
            .refs()
            .and_then(|refs| refs.head.branch())
            .map(SharedString::new);
        range
            .filter_map(|ix| {
                let Some(row) = self.row_at(ix, cx) else {
                    return Some(self.render_uncommitted(ix, has_changes, graph_width, cx));
                };
                let (page, ix_in_page) = history.locate(row)?;
                let commit = page.commits.get(ix_in_page)?;
                let line = page.graph.get(ix_in_page)?.color.index();
                let uncommitted = match self.head {
                    _ if !has_changes || is_filtered => Uncommitted::None,
                    Some(head) if row > head => Uncommitted::None,
                    Some(head) if row == head => Uncommitted::Ends,
                    _ => Uncommitted::Through,
                };
                let selection = Selection::Commit { id: commit.id, row };
                let is_selected = self.selected == Some(selection);
                let light = match self.hunt.on(&commit.id) {
                    Some(part) => Some((false, part)),
                    None => self.spotlight.on(&commit.author),
                };
                // The others step back, but can still be read.
                let rest = match light {
                    Some((false, part)) => 1. - 0.6 * part,
                    _ => 1.,
                };
                let look = Look {
                    uncommitted,
                    is_selected,
                    is_alone: is_filtered,
                    phase: self.runs.then_some(self.phase),
                    flow: self.flow(cx),
                    highlighted: (self.dimmed.1 > 0.).then_some(self.dimmed),
                    author: light,
                    files: repository.size_of(commit.id),
                    drift: drift.clone(),
                };
                let id = SharedString::from(commit.id.to_string()).into();
                let colors = cx.theme();
                let is_dim = !commit.is_current;
                let takes_files = additions::can_take(commit) && !is_paused;
                let taker = commit.clone();
                let element = self
                    .render_row(id, ix, selection, cx)
                    // Files from the list of changes become a part of the commit.
                    .can_drop(move |dragged, _, _| takes_files && dragged.is::<DraggedFiles>())
                    .drag_over::<DraggedFiles>({
                        let color = colors.list_active;
                        move |row, _, _, _| row.bg(color)
                    })
                    .on_drop(move |dragged: &DraggedFiles, window, cx| {
                        let operation = additions::add_to(&taker, Some(dragged.paths.to_vec()));
                        window.dispatch_action(Box::new(Perform(operation)), cx);
                    })
                    .relative()
                    .top(theme::row_height() * self.travel(commit.id, row))
                    .opacity(self.presence(commit.id, row))
                    .when_some(
                        light.filter(|(is_theirs, _)| *is_theirs),
                        |row, (_, part)| row.child(marker(part)),
                    )
                    .child(
                        div()
                            .h_full()
                            .flex_none()
                            .w(graph_width)
                            .overflow_hidden()
                            .child(graph::row(page.clone(), ix_in_page, look)),
                    )
                    .children(hunt::mark(repository.bisect(), commit.id, cx))
                    .children(render_labels(
                        repository.labels(commit.id),
                        repository,
                        line,
                        cx,
                    ))
                    .children(marks.map(|watch| runs::mark(commit.id, watch, "row", cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .opacity(rest)
                            .when(is_dim, |text| text.text_color(colors.muted_foreground))
                            .child(SharedString::from(commit.summary.to_string())),
                    )
                    .children(
                        render_details(
                            commit,
                            now,
                            self.bounds.get().size.width,
                            light.is_some_and(|(is_theirs, _)| is_theirs),
                            cx,
                        )
                        .into_iter()
                        .map(|column| column.opacity(rest)),
                    );
                Some(
                    commit_menu(
                        element,
                        commit,
                        repository,
                        current.clone(),
                        self.highlighted_author() == Some(&*commit.author),
                        cx,
                    )
                    .into_any_element(),
                )
            })
            .collect()
    }

    fn render_uncommitted(
        &self,
        ix: usize,
        has_changes: bool,
        graph_width: gpui_kit::Pixels,
        cx: &Context<Self>,
    ) -> AnyElement {
        let repository = self.repository.read(cx);
        let count = repository.status().files.len();
        let colors = cx.theme();
        let title: SharedString = match repository.progress() {
            Some(progress) => format!("{} in progress", progress.title()).into(),
            None if has_changes => "Uncommitted changes".into(),
            None if repository.awaits_status().is_some() => "Looking for changes…".into(),
            None => "Nothing to commit".into(),
        };
        self.render_row("uncommitted".into(), ix, Selection::Uncommitted, cx)
            .child(
                div()
                    .h_full()
                    .flex_none()
                    .w(graph_width)
                    .when(has_changes, |graph| {
                        let is_selected = self.selected == Some(Selection::Uncommitted);
                        graph.child(graph::uncommitted_row(is_selected, self.phase))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .when(!has_changes, |text| {
                        text.text_color(colors.muted_foreground)
                    })
                    .child(title),
            )
            .when(count > 0, |row| {
                row.child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(files(count)),
                )
            })
            .context_menu(|menu, _, _| menu.menu("Stash Changes…", Box::new(Ask(Question::Stash))))
            .into_any_element()
    }

    fn render_row(
        &self,
        id: ElementId,
        ix: usize,
        selection: Selection,
        cx: &Context<Self>,
    ) -> impl StatefulInteractiveElement + ParentElement + gpui_kit::Styled + IntoElement + use<>
    {
        h_flex()
            .id(id)
            .test_support()
            .w_full()
            .h(theme::row_height())
            .pr_3()
            .gap_2()
            .pl_0p5()
            .when(self.selected != Some(selection), |row| {
                row.hover(|row| row.bg(cx.theme().list_hover))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.select(ix, cx);
            }))
    }

    /// Whose commits stand out, with the way to the next one. Without anybody: whom to choose.
    fn render_authors(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let repository = self.repository.clone();
        let author = self.spotlight.author().cloned();
        let shown = author.clone();
        let choose = move |button: Button| {
            button.dropdown_menu(move |menu, _, cx| {
                let authors = spotlight::authors(repository.read(cx).history());
                let menu = menu.scrollable(true).max_h(theme::LIST_HEIGHT);
                authors.into_iter().fold(menu, |menu, (author, count)| {
                    menu.menu_with_check(
                        format!("{author}  {count}"),
                        shown.as_ref() == Some(&author),
                        Box::new(Highlight(author)),
                    )
                })
            })
        };
        let Some(author) = author else {
            let button = controls::icon("authors")
                .icon(IconName::Highlighter)
                .accessibility_label("Highlight an author")
                .tooltip("Highlight the commits of an author");
            return choose(button).into_any_element();
        };
        let rows = self.spotlight.rows();
        let at = match self.selected {
            Some(Selection::Commit { row, .. }) => rows.binary_search(&row).ok(),
            _ => None,
        };
        let count = match at {
            Some(at) => format!("{} of {}", at + 1, rows.len()),
            None => rows.len().to_string(),
        };
        let widest = format!("{0} of {0}", rows.len());
        // The search needs the room more. The keys work without the buttons.
        let is_wide = self.bounds.get().size.width >= theme::AUTHOR_FROM;
        let color = theme::author();
        let step = |id: &'static str, icon, hint, is_down| {
            controls::icon(id)
                .icon(Icon::new(icon).small())
                .h(theme::FILTER_HEIGHT)
                .accessibility_label(hint)
                .on_click(cx.listener(move |this, _, _, cx| this.step_author(is_down, cx)))
        };
        let name = controls::tool("authors")
            .h(theme::FILTER_HEIGHT)
            .text_color(color)
            .icon(Icon::new(IconName::Highlighter).small())
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .max_w(theme::AUTHOR_WIDTH)
                            .truncate()
                            .child(author.clone()),
                    )
                    .children(is_wide.then(|| {
                        // As wide as the longest count, so that a step moves nothing.
                        div()
                            .relative()
                            .text_size(theme::SMALL_TEXT)
                            .child(div().invisible().child(widest))
                            .child(div().absolute().inset_0().text_right().child(count))
                    })),
            );
        h_flex()
            .flex_none()
            .rounded(cx.theme().radius)
            .bg(color.opacity(0.1))
            .child(choose(name))
            .when(is_wide, |chip| {
                chip.child(
                    step(
                        "previous of author",
                        IconName::ChevronUp,
                        "Their commit above",
                        false,
                    )
                    .tooltip_with_action(
                        "Their commit above",
                        &PreviousOfAuthor,
                        Some(LIST),
                    ),
                )
                .child(
                    step(
                        "next of author",
                        IconName::ChevronDown,
                        "Their commit below",
                        true,
                    )
                    .tooltip_with_action(
                        "Their commit below",
                        &NextOfAuthor,
                        Some(LIST),
                    ),
                )
            })
            .child(
                controls::icon("no author")
                    .icon(Icon::new(IconName::X).small())
                    .h(theme::FILTER_HEIGHT)
                    .accessibility_label("Stop highlighting")
                    .tooltip("Stop highlighting")
                    .on_click(cx.listener(move |this, _, _, cx| this.highlight(&author, cx))),
            )
            .into_any_element()
    }

    fn render_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let repository = self.repository.read(cx);
        let scope = repository.scope().clone();
        let label: SharedString = match &scope {
            Scope::All => "All branches".into(),
            Scope::Current => "Current branch".into(),
            Scope::Branch(name) => name.clone().into(),
        };
        let found = self.matches.as_ref().map(Vec::len);
        header(cx)
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.filter)
                        .h(theme::FILTER_HEIGHT)
                        .cleanable(true)
                        .prefix(
                            Icon::new(IconName::Search)
                                .xsmall()
                                .text_color(cx.theme().muted_foreground),
                        ),
                ),
            )
            .children(found.map(|count| {
                div()
                    .flex_none()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{count} found"))
            }))
            .child(self.render_authors(cx))
            .child(
                controls::tool("scope")
                    .h(theme::FILTER_HEIGHT)
                    .text_color(cx.theme().muted_foreground)
                    .label(label)
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        let menu = menu
                            .menu_with_check(
                                "All Branches",
                                scope == Scope::All,
                                Box::new(ShowOnly(Scope::All)),
                            )
                            .menu_with_check(
                                "Current Branch",
                                scope == Scope::Current,
                                Box::new(ShowOnly(Scope::Current)),
                            );
                        match &scope {
                            Scope::Branch(name) => menu.menu_with_check(
                                name.clone(),
                                true,
                                Box::new(ShowOnly(scope.clone())),
                            ),
                            _ => menu,
                        }
                    }),
            )
    }
}

/// Behind a row of the highlighted author, like the stroke of a text marker.
fn marker(part: f32) -> impl IntoElement {
    let color = theme::author();
    div().absolute().inset_0().bg(linear_gradient(
        90.,
        linear_color_stop(color.opacity(0.16 * part), 0.),
        linear_color_stop(color.opacity(0.02 * part), 1.),
    ))
}

/// Rows whose commit contains `text`, or is one of `touching`.
fn find_rows(pages: &[Arc<Page>], text: &str, touching: &HashSet<ObjectId>) -> Vec<usize> {
    let is_hash = text.len() >= 4 && text.chars().all(|c| c.is_ascii_hexdigit());
    let has = |commit: &Commit| {
        commit.summary.to_lowercase().contains(text)
            || commit.author.to_lowercase().contains(text)
            || is_hash && commit.id.to_string().starts_with(text)
            || touching.contains(&commit.id)
    };
    pages
        .iter()
        .enumerate()
        .flat_map(|(page_ix, page)| {
            let rows = page.commits.iter().enumerate();
            rows.map(move |(ix, commit)| (page_ix * PAGE_ROWS + ix, commit))
        })
        .filter(|(_, commit)| has(commit))
        .map(|(row, _)| row)
        .collect()
}

fn head_row(repository: &Repository) -> Option<usize> {
    repository.history().row_of(repository.refs()?.head.id()?)
}

/// `line` is the colour of the branch in the graph, which its name shares.
fn render_labels(
    labels: &[Label],
    repository: &Repository,
    line: usize,
    cx: &App,
) -> Vec<AnyElement> {
    let colors = cx.theme();
    let color = theme::branch(line);
    let chip = || {
        h_flex()
            .min_w_8()
            .max_w_48()
            .gap_1()
            .px_1p5()
            .rounded(theme::CHIP_RADIUS)
            .border_1()
            .border_color(colors.transparent)
            .text_size(theme::SMALL_TEXT)
            .font_medium()
    };
    let hidden = labels.len().saturating_sub(MAX_LABELS);
    labels
        .iter()
        .take(MAX_LABELS)
        .map(|label| {
            let (chip, icon) = match label.kind {
                LabelKind::Current => (
                    chip()
                        .bg(colors.primary)
                        .text_color(colors.primary_foreground),
                    None,
                ),
                LabelKind::Branch => (chip().bg(color.opacity(0.2)).text_color(color), None),
                LabelKind::Remote => (
                    chip().border_color(color.opacity(0.4)).text_color(color),
                    Some(IconName::Cloud),
                ),
                LabelKind::Tag => (
                    chip()
                        .border_color(colors.input)
                        .text_color(colors.muted_foreground),
                    Some(IconName::Tag),
                ),
                LabelKind::Stash => (
                    chip()
                        .border_dashed()
                        .border_color(color.opacity(0.6))
                        .text_color(color),
                    Some(IconName::Archive),
                ),
            };
            chip.children(icon.map(|icon| Icon::new(icon).xsmall()))
                .child(div().min_w_0().truncate().child(label.name.clone()))
                .map(|chip| {
                    let is_local = matches!(label.kind, LabelKind::Current | LabelKind::Branch);
                    let place = stacks::place(repository.stacks(), &label.name);
                    let Some((at, count)) = place.filter(|_| is_local) else {
                        return chip.into_any_element();
                    };
                    let branch = SharedString::from(label.name.to_string());
                    let hint = format!("Branch {at} of {count} in its stack. Click to open it");
                    chip.id(SharedString::from(format!("stack of {branch}")))
                        .test_support()
                        .cursor_pointer()
                        .child(
                            div()
                                .flex_none()
                                .opacity(0.7)
                                .child(format!("{at}/{count}")),
                        )
                        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            window.dispatch_action(Box::new(OpenStack(branch.clone())), cx);
                        })
                        .into_any_element()
                })
        })
        .chain((hidden > 0).then(|| {
            chip()
                .text_color(colors.muted_foreground)
                .child(format!("+{hidden}"))
                .into_any_element()
        }))
        .collect()
}

/// Who, which and when. A narrow list keeps only the last of them.
fn render_details(
    commit: &Commit,
    now: i64,
    width: Pixels,
    is_lit: bool,
    cx: &App,
) -> Vec<gpui_kit::Div> {
    let colors = cx.theme();
    let column = || {
        div()
            .flex_none()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
    };
    let is_known = width > Pixels::ZERO;
    let author = !is_known || width >= theme::AUTHOR_FROM;
    let hash = !is_known || width >= theme::HASH_FROM;
    let columns = [
        author.then(|| {
            column()
                .w(theme::AUTHOR_WIDTH)
                .text_sm()
                .truncate()
                .when(is_lit, |author| {
                    author.font_medium().text_color(theme::author())
                })
                .child(SharedString::from(commit.author.clone()))
        }),
        hash.then(|| {
            column()
                .w(theme::HASH_WIDTH)
                .font_family(colors.mono_font_family.clone())
                .child(commit.id.to_hex_with_len(7).to_string())
        }),
        Some(
            column()
                .w(theme::AGE_WIDTH)
                .text_sm()
                .whitespace_nowrap()
                .text_right()
                .child(time::age(commit.time, now)),
        ),
    ];
    columns.into_iter().flatten().collect()
}

fn commit_menu(
    row: impl ParentElement + gpui_kit::Styled + StatefulInteractiveElement + IntoElement + 'static,
    commit: &Commit,
    repository: &Repository,
    current: Option<SharedString>,
    is_lit: bool,
    cx: &App,
) -> impl IntoElement {
    let id = commit.id;
    let author = SharedString::from(commit.author.clone());
    let is_merge = commit.parents.len() > 1;
    let (is_current, is_published) = (commit.is_current, commit.is_published);
    let summary = commit.summary.clone();
    let parent = commit.parents.first().copied();
    let is_paused = repository.progress().is_some();
    let clashes = repository.clashes(id).len();
    let head = repository.refs().and_then(|refs| refs.head.id());
    let is_head = head == Some(id);
    let labels = repository.labels(id).to_vec();
    let service = hosting::project_of(repository, cx).map(|project| project.service.name());
    let stash = repository.stashes().iter().find(|stash| stash.id == id);
    let stash = stash.map(|stash| stash.index);
    let elsewhere = labels
        .iter()
        .filter(|label| label.kind == LabelKind::Branch)
        .filter_map(|label| {
            Some((
                label.name.clone(),
                repository.refs()?.elsewhere(&label.name)?,
            ))
        })
        .map(|(name, there)| (name, there.path.clone()));
    let elsewhere: HashMap<_, _> = elsewhere.collect();
    let next_files = repository.next_files();
    let addition = additions::add_to(commit, next_files.clone());
    let can_add = repository.can_add() && additions::can_take(commit);
    let is_hunting = repository.bisect().is_some();
    let broken = head.filter(|_| is_current && !is_head);
    row.context_menu(move |menu, window, cx| {
        if let Some(index) = stash {
            return sidebar::stash_menu(menu, id, index);
        }
        let short = SharedString::from(id.to_hex_with_len(7).to_string());
        let mut menu = sidebar::browse_menu(menu, id).separator();
        for label in labels
            .iter()
            .filter(|label| label.kind == LabelKind::Branch)
        {
            if let Some(path) = elsewhere.get(&label.name) {
                menu = menu.menu(
                    format!("Open Worktree of {}", label.name),
                    Box::new(OpenPath(path.clone())),
                );
                continue;
            }
            menu = menu.menu_with_enable(
                format!("Switch to {}", label.name),
                Box::new(Perform(Operation::Switch {
                    branch: label.name.to_string(),
                })),
                !is_paused,
            );
        }
        let menu = menu
            .menu_with_enable(
                "Check Out This Commit",
                Box::new(Perform(Operation::Checkout { commit: id })),
                !is_paused,
            )
            .menu(
                "New Branch Here…",
                Box::new(Ask(Question::NewBranch { at: id })),
            )
            .menu("New Tag Here…", Box::new(Ask(Question::NewTag { at: id })))
            .menu(
                "New Worktree Here…",
                Box::new(Ask(Question::NewWorktree {
                    branch: None,
                    from: WorktreeFrom::New(id),
                })),
            )
            .separator();
        let menu = if is_hunting {
            let judge = |verdict| {
                Box::new(Perform(Operation::Judge {
                    commit: id,
                    verdict,
                }))
            };
            menu.menu("Mark as Working", judge(Verdict::Working))
                .menu("Mark as Broken", judge(Verdict::Broken))
                .menu("Skip, Cannot Be Tried", judge(Verdict::Unknown))
                .separator()
        } else if let Some(broken) = broken {
            menu.menu_with_enable(
                "Worked Here: Find What Broke It",
                Box::new(Perform(Operation::StartBisect {
                    working: id,
                    broken,
                })),
                !is_paused,
            )
            .separator()
        } else {
            menu
        };
        let menu = match current.clone() {
            Some(current) if !is_paused => menu
                .menu_with_enable(
                    clashes::told(format!("Merge into {current}"), clashes),
                    Box::new(Perform(Operation::Merge {
                        branch: id.to_string(),
                    })),
                    !is_current,
                )
                .menu_with_enable(
                    format!("Rebase {current} onto This"),
                    Box::new(Perform(Operation::Rebase {
                        onto: id.to_string(),
                    })),
                    !is_head,
                )
                .menu_with_enable(
                    "Cherry-Pick",
                    Box::new(Perform(Operation::CherryPick {
                        commit: id,
                        is_merge,
                    })),
                    !is_current,
                )
                .menu(
                    "Revert",
                    Box::new(Perform(Operation::Revert {
                        commit: id,
                        is_merge,
                    })),
                )
                .separator()
                .menu_with_enable(
                    match (&next_files, is_published) {
                        (None, false) => "Add Staged Changes to This",
                        (None, true) => "Add Staged Changes to This…",
                        (Some(_), false) => "Add All Changes to This",
                        (Some(_), true) => "Add All Changes to This…",
                    },
                    Box::new(Perform(addition.clone())),
                    can_add,
                )
                .menu_with_enable(
                    if is_published {
                        "Edit Message (Already Pushed)…"
                    } else {
                        "Edit Message…"
                    },
                    Box::new(Ask(Question::EditMessage { commit: id })),
                    is_current && !is_merge,
                )
                .menu_with_enable(
                    "Rearrange Commits from Here…",
                    Box::new(Ask(Question::Rearrange { from: id })),
                    is_current && !is_merge,
                )
                .submenu(
                    format!("Reset {current} to Here"),
                    window,
                    cx,
                    move |menu, _, _| {
                        let reset = |mode| Box::new(Perform(Operation::Reset { to: id, mode }));
                        menu.menu("Keep Changes Staged", reset(ResetMode::Soft))
                            .menu("Keep Changes", reset(ResetMode::Mixed))
                            .menu("Discard Changes…", reset(ResetMode::Hard))
                    },
                )
                .separator(),
            _ => menu,
        };
        let menu = match head.filter(|_| !is_head) {
            Some(head) => menu.menu(
                "Compare with Current Branch",
                Box::new(Compare {
                    from: (id, short.clone()),
                    to: (head, current.clone().unwrap_or_else(|| "HEAD".into())),
                }),
            ),
            None => menu,
        };
        let menu = match parent {
            Some(_) => menu,
            None => menu.label("The first commit"),
        };
        let menu = match service.filter(|_| is_published) {
            Some(service) => menu.menu(
                format!("Open on {service}"),
                Box::new(OpenPage(actions::Page::Commit(id))),
            ),
            None => menu,
        };
        let verb = if is_lit {
            "Stop Highlighting"
        } else {
            "Highlight"
        };
        let menu = menu
            .menu(
                format!("{verb} {author}"),
                Box::new(Highlight(author.clone())),
            )
            .separator();
        menu.menu("Copy Hash", Box::new(Copy::new(id.to_string())))
            .menu("Copy Message", Box::new(Copy::new(&*summary)))
    })
}

impl Focusable for HistoryList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for HistoryList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.settle(window);
        let count = self.len(cx);
        let repository = self.repository.read(cx);
        let is_empty = self.matches.as_ref().is_some_and(Vec::is_empty);
        let awaits = repository.awaits_history();
        // The row of the uncommitted changes alone would look like an empty repository.
        let count = if awaits.is_some() { 0 } else { count };
        let is_filtered = self.matches.is_some();
        let pages = repository.history().pages().to_vec();
        let selected = self.selected_ix(cx);
        let first = self.first(cx);
        let bounds = self.bounds.clone();
        let (waves, charge) = self.animate(window, cx);
        let place = self.place(cx);
        let lanes = self.repository.read(cx).history().width();
        let field = graph::width(if is_filtered { 1 } else { lanes }) + theme::FIELD_EDGE;
        let mark = self.mark(cx);
        let (back, line) = (cx.theme().list_active, cx.theme().list_active_border);
        let scroll = self.scroll.clone();
        v_flex()
            .size_full()
            .key_context(LIST)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_selection(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &GoToChanges, _, cx| this.go_to_changes(cx)))
            .on_action(cx.listener(|this, _: &GoToHead, window, cx| {
                let head = this
                    .repository
                    .read(cx)
                    .refs()
                    .and_then(|refs| refs.head.id());
                if let Some(head) = head {
                    this.reveal(head, window, cx);
                }
            }))
            .child(self.render_bar(cx))
            .children(hunt::bar(&self.hunt, self.repository.read(cx), cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .id("rows")
                            .overflow_hidden()
                            .child(
                                canvas(move |at, _, _| bounds.set(at), |_, (), _, _| ())
                                    .absolute()
                                    .size_full(),
                            )
                            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                this.mouse = Some(event.position);
                                this.highlighted = this.line_at(event.position, cx);
                                cx.notify();
                            }))
                            .on_hover(cx.listener(|this, is_over: &bool, _, cx| {
                                if !is_over {
                                    this.mouse = None;
                                    this.highlighted = None;
                                    cx.notify();
                                }
                            }))
                            .child(motion::field(
                                field,
                                place.offset,
                                self.mouse.filter(|_| motion::is_smooth(cx)),
                                waves.clone(),
                                self.flow(cx),
                            ))
                            .children(mark.map(|row| {
                                canvas(
                                    |_, _, _| (),
                                    move |bounds, (), window, _| {
                                        let offset = scroll.0.borrow().base_handle.offset().y;
                                        let top = bounds.top() + theme::row_height() * row + offset;
                                        let place = Bounds::new(
                                            point(bounds.left(), top),
                                            size(bounds.size.width, theme::row_height()),
                                        );
                                        window.paint_quad(fill(place, back));
                                        let edge = size(theme::MARK_WIDTH, theme::row_height());
                                        let edge = Bounds::new(place.origin, edge);
                                        window.paint_quad(fill(edge, line));
                                    },
                                )
                                .absolute()
                                .size_full()
                            }))
                            .child(
                                uniform_list(
                                    "history",
                                    count,
                                    cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
                                )
                                .track_scroll(&self.scroll)
                                .size_full(),
                            )
                            .on_scroll(cx.listener(|this, _, _, cx| {
                                let top = graph::first_visible(&this.scroll, theme::row_height());
                                this.read_ahead(top + AROUND / 2, cx);
                            }))
                            .children(
                                awaits
                                    .map(|since| loading::rows(Shape::Commits, since, window, cx)),
                            )
                            .child(motion::lights(waves, charge))
                            .when(is_empty, |list| {
                                list.child(
                                    v_flex()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .size_full()
                                        .items_center()
                                        .justify_center()
                                        .text_sm()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("No commit matches"),
                                )
                            }),
                    )
                    .when(
                        !is_filtered && session::settings(cx).look.shows_map,
                        |row| {
                            row.child(graph::map(
                                pages,
                                self.scroll.clone(),
                                first,
                                selected,
                                self.spotlight.rows().clone(),
                                self.spotlight.part(),
                            ))
                        },
                    ),
            )
    }
}
