//! Makes several commits out of one heap of changes: the pieces lie in the commits that they will
//! be a part of, and can be moved from one to the other.

use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash as _, Hasher as _},
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{Styled as _, prelude::FluentBuilder as _, *};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
        resizable::resizable_panel,
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
        v_flex,
    },
};
use rgit_core::{Counts, LineKind, Operation, Piece, Portion, Status, propose};

use crate::{
    actions::{
        Commit, Dismiss, MoveEarlier, MoveLater, SelectAllFiles, SelectNext, SelectPrevious,
    },
    controls,
    files::{letter, render_counts},
    graph, motion, patch,
    repository::{Repository, RepositoryEvent},
    stacks::counted,
    theme, wording,
};

/// Its keys work here.
pub const KEYS: &str = "Split";
/// A piece that has just come to its commit takes so long to settle there.
const LANDING: Duration = Duration::from_millis(260);
/// A commit comes in this long, each a little later than the one before it.
const COMING: Duration = Duration::from_millis(320);
const COLUMN_DELAY: Duration = Duration::from_millis(45);
/// So many commits at once are enough for anybody.
const MOST: usize = 20;

pub enum SplitEvent {
    /// Make these commits.
    Make(Operation),
    Close,
}

impl EventEmitter<SplitEvent> for SplitView {}

/// What a piece is known by when everything was read again.
type Key = (String, u64);

struct Column {
    id: usize,
    subject: Entity<InputState>,
    body: Entity<TextareaState>,
    pieces: Vec<Key>,
    scroll: UniformListScrollHandle,
    /// When it came to the screen.
    came: Instant,
    /// How far it still is from its place, after it has changed it.
    aside: f32,
    /// From 0 to 1, when it gets a message.
    light: f32,
    _subscription: Subscription,
}

/// A piece, and how many lines it changes: they are shown again and again.
struct Known {
    piece: Piece,
    counts: Counts,
}

/// Pieces on their way to another commit.
#[derive(Clone)]
struct Dragged(Rc<Vec<Key>>, SharedString);

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        div()
            .px_2()
            .py_1()
            .rounded(theme::CHIP_RADIUS)
            .border_1()
            .border_color(colors.input)
            .bg(colors.popover)
            .text_sm()
            .child(self.1.clone())
    }
}

/// Moves pieces: to this commit, to a new one behind the others, or out of all of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    Commit(usize),
    New,
    Nowhere,
}

pub struct SplitView {
    repository: Entity<Repository>,
    pieces: HashMap<Key, Arc<Known>>,
    /// The keys in the order of the files.
    order: Vec<Key>,
    columns: Vec<Column>,
    /// What stays uncommitted.
    left: Vec<Key>,
    left_scroll: UniformListScrollHandle,
    next_id: usize,
    chosen: HashSet<Key>,
    /// The last one that was clicked. Shift reaches from here.
    anchor: Option<Key>,
    landed: HashMap<Key, Instant>,
    preview: Rc<Vec<patch::Row>>,
    preview_scroll: UniformListScrollHandle,
    across: ScrollHandle,
    status: Status,
    /// It was read at least once, so what is new now was not there before.
    has_read: bool,
    /// Everything is sorted anew as soon as it was read.
    wants_proposal: bool,
    /// How far the plates behind the commits still are from their place.
    tail: f32,
    drawn: Instant,
    reading: Option<Task<()>>,
    problem: Option<SharedString>,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl Focusable for SplitView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Names every piece by what it changes. The same change twice in a file is counted.
fn named(pieces: Vec<Piece>) -> Vec<(Key, Arc<Known>)> {
    let mut seen: HashMap<Key, u64> = HashMap::new();
    let name = |piece: Piece| {
        let mut hasher = DefaultHasher::new();
        if !piece.share.is_whole() {
            let lines = piece.hunks.iter().flat_map(|hunk| &hunk.lines);
            for line in lines.filter(|line| line.kind != LineKind::Context) {
                (line.kind == LineKind::Added, &line.text).hash(&mut hasher);
            }
        }
        let first = (piece.share.path.clone(), hasher.finish());
        let count = seen.entry(first.clone()).or_default();
        *count += 1;
        let key = (first.0, first.1.wrapping_add(*count - 1));
        let counts = counts(&piece);
        (key, Arc::new(Known { piece, counts }))
    };
    pieces.into_iter().map(name).collect()
}

fn counts(piece: &Piece) -> Counts {
    let count = |kind| {
        let lines = piece.hunks.iter().flat_map(|hunk| &hunk.lines);
        u32::try_from(lines.filter(|line| line.kind == kind).count()).unwrap_or(u32::MAX)
    };
    Counts {
        added: count(LineKind::Added),
        removed: count(LineKind::Removed),
    }
}

/// Where a part of a file is: its first changed line.
fn line_of(piece: &Piece) -> Option<u32> {
    if piece.share.is_whole() {
        return None;
    }
    let lines = piece.hunks.iter().flat_map(|hunk| &hunk.lines);
    let mut changed = lines.filter(|line| line.kind != LineKind::Context);
    changed.find_map(|line| line.new.or(line.old))
}

fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// From one commit to the next.
fn step_width() -> f32 {
    f32::from(theme::SPLIT_WIDTH + theme::SPLIT_GAP)
}

impl SplitView {
    pub fn new(
        repository: Entity<Repository>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.observe_in(&repository, window, |this, repository, window, cx| {
                let status = repository.read(cx).status();
                if this.has_read && this.status != *status {
                    this.status = status.clone();
                    this.read(window, cx);
                }
                cx.notify();
            }),
            cx.subscribe_in(
                &repository,
                window,
                |this, _, event, window, cx| match event {
                    // The files may be others than those on the screen.
                    RepositoryEvent::Failed { .. } if this.has_read => this.read(window, cx),
                    RepositoryEvent::Performed { operation, .. }
                        if matches!(**operation, Operation::Split { .. }) =>
                    {
                        this.clear();
                        cx.emit(SplitEvent::Close);
                    }
                    _ => {}
                },
            ),
        ];
        Self {
            repository,
            pieces: HashMap::new(),
            order: Vec::new(),
            columns: Vec::new(),
            left: Vec::new(),
            left_scroll: UniformListScrollHandle::new(),
            next_id: 0,
            chosen: HashSet::new(),
            anchor: None,
            landed: HashMap::new(),
            preview: Rc::default(),
            preview_scroll: UniformListScrollHandle::new(),
            across: ScrollHandle::new(),
            status: Status::default(),
            has_read: false,
            wants_proposal: false,
            tail: 0.,
            drawn: Instant::now(),
            reading: None,
            problem: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn clear(&mut self) {
        self.columns.clear();
        self.left.clear();
        self.pieces.clear();
        self.order.clear();
        self.chosen.clear();
        self.anchor = None;
        self.preview = Rc::default();
        self.has_read = false;
        self.wants_proposal = false;
        self.reading = None;
    }

    /// Shows what there is now. What was arranged before stays.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.status = self.repository.read(cx).status().clone();
        self.wants_proposal |= !self.has_read;
        for (column, late) in self.columns.iter_mut().zip(0..) {
            column.came = Instant::now() + COLUMN_DELAY * late;
        }
        self.read(window, cx);
        cx.notify();
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = self.repository.read(cx).read(|repo| repo.pieces(), cx);
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let found = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.arrived(found, cx);
                if this.wants_proposal && this.problem.is_none() {
                    this.propose(window, cx);
                }
            });
        }));
    }

    fn arrived(&mut self, found: rgit_core::Result<Vec<Piece>>, cx: &mut Context<Self>) {
        self.reading = None;
        cx.notify();
        let found = match found {
            Ok(found) => named(found),
            Err(error) => {
                self.problem = Some(error.to_string().into());
                return;
            }
        };
        self.problem = None;
        self.has_read = true;
        self.order = found.iter().map(|(key, _)| key.clone()).collect();
        self.pieces = found.into_iter().collect();
        let mut placed = HashSet::new();
        for column in &mut self.columns {
            column.pieces.retain(|key| self.pieces.contains_key(key));
            placed.extend(column.pieces.iter().cloned());
        }
        // Nobody has said yet where new changes belong.
        self.left = self.order.clone();
        self.left.retain(|key| !placed.contains(key));
        self.chosen.retain(|key| self.pieces.contains_key(key));
        self.show_chosen();
    }

    fn new_column(&mut self, window: &mut Window, cx: &mut Context<Self>) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        let subject = cx.new(|cx| InputState::new(window, cx).placeholder("Commit message"));
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 4)
                .placeholder("Description (optional)")
        });
        let subscription = cx.subscribe(&subject, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        self.columns.push(Column {
            id,
            subject,
            body,
            pieces: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            came: Instant::now(),
            aside: 0.,
            light: 0.,
            _subscription: subscription,
        });
        self.tail -= step_width();
        self.columns.len() - 1
    }

    /// An empty commit behind the others, ready for its message.
    fn begin_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.columns.len() >= MOST {
            return;
        }
        let ix = self.new_column(window, cx);
        self.reveal(ix);
        let subject = self.columns[ix].subject.clone();
        subject.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Scrolls until the whole commit is on the screen.
    fn reveal(&self, ix: usize) {
        #[expect(clippy::cast_precision_loss, reason = "at most MOST")]
        let left = theme::SPLIT_GAP + Pixels::from(step_width() * ix as f32);
        let right = left + theme::SPLIT_WIDTH + theme::SPLIT_GAP * 2.;
        let (width, at) = (self.across.bounds().size.width, self.across.offset());
        if width <= Pixels::ZERO {
            return;
        }
        let x = if left + at.x < Pixels::ZERO {
            -left
        } else {
            at.x.min(width - right)
        };
        self.across.set_offset(point(x.min(Pixels::ZERO), at.y));
    }

    /// Finds out what belongs together, and puts it there.
    fn propose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wants_proposal = true;
        let known = self.order.iter().filter_map(|key| self.pieces.get(key));
        let known: Vec<_> = known.cloned().collect();
        let sorted = cx.background_spawn(async move {
            let pieces: Vec<_> = known.iter().map(|one| one.piece.clone()).collect();
            let groups = propose(&pieces).into_iter().map(|group| {
                let is_spaces = group.iter().all(|ix| pieces[*ix].is_only_spaces());
                (group, is_spaces)
            });
            groups.collect::<Vec<_>>()
        });
        // When the files are read again meanwhile, this one is dropped and begins anew.
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let groups = sorted.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.reading = None;
                this.arrange(groups, window, cx);
            });
        }));
        cx.notify();
    }

    /// Makes a commit of every group. A message goes where most of its changes are now.
    fn arrange(
        &mut self,
        groups: Vec<(Vec<usize>, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.wants_proposal = false;
        self.left.clear();
        let has_words = |column: &Column, cx: &App| {
            let body = column.body.read(cx).value();
            !column.subject.read(cx).value().trim().is_empty() || !body.trim().is_empty()
        };
        let before = std::mem::take(&mut self.columns);
        let (written, mut empty): (Vec<_>, Vec<_>) =
            before.into_iter().partition(|one| has_words(one, cx));
        let groups: Vec<(Vec<Key>, bool)> = groups
            .into_iter()
            .map(|(group, is_spaces)| {
                let keys = group.iter().filter_map(|ix| self.order.get(*ix)).cloned();
                (keys.collect(), is_spaces)
            })
            .collect();
        let mut places: Vec<Option<Column>> = groups.iter().map(|_| None).collect();
        let mut surplus = Vec::new();
        for column in written {
            let shared = |ix: usize| {
                let own: HashSet<_> = column.pieces.iter().collect();
                groups[ix].0.iter().filter(|key| own.contains(key)).count()
            };
            let free = (0..groups.len()).filter(|ix| places[*ix].is_none());
            // The first one of several that are equally good.
            let best = free.rev().max_by_key(|ix| shared(*ix));
            match best.filter(|ix| shared(*ix) > 0) {
                Some(ix) => places[ix] = Some(column),
                None => surplus.push(column),
            }
        }
        for ((keys, is_spaces), place) in groups.into_iter().zip(places) {
            let column = place.or_else(|| empty.pop());
            let at = match column {
                Some(column) => {
                    self.columns.push(column);
                    self.columns.len() - 1
                }
                None => self.new_column(window, cx),
            };
            let column = &mut self.columns[at];
            column.pieces = keys;
            if is_spaces && column.subject.read(cx).value().is_empty() {
                column.subject.update(cx, |input, cx| {
                    input.set_value("Clean up spaces", window, cx);
                });
            }
        }
        // One with a message is somebody's plan, also without anything in it.
        for mut column in surplus {
            column.pieces.clear();
            self.columns.push(column);
        }
        self.tail = 0.;
        let now = Instant::now();
        for (column, late) in self.columns.iter_mut().zip(0..) {
            column.came = now + COLUMN_DELAY * late;
            column.aside = 0.;
            for (key, down) in column.pieces.iter().zip(0..) {
                let late = COLUMN_DELAY * late + Duration::from_millis(12) * u32::min(down, 20);
                self.landed.insert(key.clone(), now + late);
            }
        }
        let first = self
            .columns
            .first()
            .and_then(|column| column.pieces.first());
        self.chosen = first.cloned().into_iter().collect();
        self.anchor = first.cloned();
        self.show_chosen();
        cx.notify();
    }

    /// The pieces in the order of the files, wherever they are.
    fn list(&self, at: Goal) -> &[Key] {
        match at {
            Goal::Commit(ix) => self.columns.get(ix).map_or(&[], |column| &column.pieces),
            Goal::Nowhere => &self.left,
            Goal::New => &[],
        }
    }

    fn place_of(&self, key: &Key) -> Goal {
        let ix = self.columns.iter().position(|one| one.pieces.contains(key));
        ix.map_or(Goal::Nowhere, Goal::Commit)
    }

    /// Moves pieces to another commit.
    pub fn put(
        &mut self,
        keys: &[(String, u64)],
        goal: Goal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let goal = match goal {
            Goal::New if self.columns.len() >= MOST => return,
            Goal::New => Goal::Commit(self.new_column(window, cx)),
            goal => goal,
        };
        let moved: HashSet<&Key> = keys
            .iter()
            .filter(|key| self.pieces.contains_key(key) && self.place_of(key) != goal)
            .collect();
        for column in &mut self.columns {
            column.pieces.retain(|key| !moved.contains(key));
        }
        self.left.retain(|key| !moved.contains(key));
        let into = match goal {
            Goal::Commit(ix) => match self.columns.get_mut(ix) {
                Some(column) => &mut column.pieces,
                None => &mut self.left,
            },
            _ => &mut self.left,
        };
        into.extend(moved.iter().map(|key| (*key).clone()));
        let places: HashMap<_, _> = self.order.iter().zip(0..).collect();
        into.sort_by_key(|key| places.get(key).copied().unwrap_or(usize::MAX));
        let now = Instant::now();
        self.landed
            .extend(moved.into_iter().map(|key| (key.clone(), now)));
        cx.notify();
    }

    fn put_chosen(&mut self, is_later: bool, window: &mut Window, cx: &mut Context<Self>) {
        let keys: Vec<_> = self.chosen.iter().cloned().collect();
        let Some(anchor) = self.anchor.clone().or_else(|| keys.first().cloned()) else {
            return;
        };
        let goal = match (self.place_of(&anchor), is_later) {
            (Goal::Commit(0), false) => return,
            (Goal::Commit(ix), false) => Goal::Commit(ix - 1),
            (Goal::Commit(ix), true) if ix + 1 < self.columns.len() => Goal::Commit(ix + 1),
            (Goal::Commit(_), true) => Goal::Nowhere,
            (_, false) => match self.columns.len().checked_sub(1) {
                Some(last) => Goal::Commit(last),
                None => Goal::New,
            },
            (_, true) => return,
        };
        self.put(&keys, goal, window, cx);
    }

    fn remove(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(ix) = self.columns.iter().position(|one| one.id == id) else {
            return;
        };
        let column = self.columns.remove(ix);
        // Those behind it close the gap.
        for later in &mut self.columns[ix..] {
            later.aside += step_width();
        }
        self.tail += step_width();
        self.left.extend(column.pieces);
        let places: HashMap<_, _> = self.order.iter().zip(0..).collect();
        self.left
            .sort_by_key(|key| places.get(key).copied().unwrap_or(usize::MAX));
        cx.notify();
    }

    fn swap(&mut self, id: usize, is_later: bool, cx: &mut Context<Self>) {
        let Some(ix) = self.columns.iter().position(|one| one.id == id) else {
            return;
        };
        let other = if is_later { ix + 1 } else { ix.wrapping_sub(1) };
        if other < self.columns.len() {
            self.columns.swap(ix, other);
            let way = if is_later {
                step_width()
            } else {
                -step_width()
            };
            self.columns[other].aside -= way;
            self.columns[ix].aside += way;
            self.reveal(other);
            cx.notify();
        }
    }

    fn click(&mut self, key: &Key, modifiers: Modifiers, cx: &mut Context<Self>) {
        let list = self.list(self.place_of(key)).to_vec();
        let at = |key: &Key| list.iter().position(|one| one == key);
        let from = self.anchor.as_ref().and_then(at);
        if let (true, Some(from), Some(to)) = (modifiers.shift, from, at(key)) {
            let range = from.min(to)..=from.max(to);
            self.chosen = list[range].iter().cloned().collect();
        } else if modifiers.secondary(cx) {
            if !self.chosen.remove(key) {
                self.chosen.insert(key.clone());
            }
            self.anchor = Some(key.clone());
        } else {
            self.chosen = HashSet::from([key.clone()]);
            self.anchor = Some(key.clone());
        }
        self.show_chosen();
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(anchor) = self.anchor.clone() else {
            return;
        };
        let list = self.list(self.place_of(&anchor));
        let at = list.iter().position(|key| *key == anchor);
        let Some(next) = at.and_then(|at| at.checked_add_signed(delta)) else {
            return;
        };
        if let Some(key) = list.get(next).cloned() {
            let scroll = match self.place_of(&key) {
                Goal::Commit(ix) => &self.columns[ix].scroll,
                _ => &self.left_scroll,
            };
            scroll.scroll_to_item(next, ScrollStrategy::Nearest);
            self.click(&key, Modifiers::default(), cx);
        }
    }

    fn choose_all(&mut self, cx: &mut Context<Self>) {
        let Some(anchor) = &self.anchor else {
            return;
        };
        self.chosen = self.list(self.place_of(anchor)).iter().cloned().collect();
        self.show_chosen();
        cx.notify();
    }

    fn show_chosen(&mut self) {
        let mut rows = Vec::new();
        for key in self.order.iter().filter(|key| self.chosen.contains(key)) {
            if let Some(piece) = self.pieces.get(key) {
                let piece = &piece.piece;
                patch::add_file(&mut rows, piece.share.path.clone(), piece.hunks.clone());
            }
            if rows.len() > 5_000 {
                break;
            }
        }
        self.preview = Rc::new(rows);
        self.preview_scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    /// Those with something in them.
    fn filled(&self) -> impl Iterator<Item = &Column> {
        self.columns.iter().filter(|one| !one.pieces.is_empty())
    }

    /// What will be done, or the commit that has no message yet.
    fn operation(&self, cx: &App) -> Result<Operation, Option<Entity<InputState>>> {
        let mut portions = Vec::new();
        for column in self.filled() {
            let subject = column.subject.read(cx).value().trim().to_owned();
            if subject.is_empty() {
                return Err(Some(column.subject.clone()));
            }
            let body = column.body.read(cx).value();
            let message = format!("{subject}\n\n{}", body.trim());
            let shares = column.pieces.iter().filter_map(|key| self.pieces.get(key));
            portions.push(Portion {
                message: message.trim().to_owned(),
                shares: shares.map(|one| one.piece.share.clone()).collect(),
            });
        }
        if portions.is_empty() {
            return Err(None);
        }
        Ok(Operation::Split { portions })
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading.is_some() || self.repository.read(cx).busy().is_some() {
            return;
        }
        match self.operation(cx) {
            Ok(operation) => cx.emit(SplitEvent::Make(operation)),
            Err(Some(subject)) => {
                subject.update(cx, |input, cx| input.focus(window, cx));
            }
            Err(None) => {}
        }
    }

    /// The names of the pieces in every commit, for tests.
    pub fn arrangement(&self) -> Vec<Vec<&str>> {
        let names = |keys: &[Key]| -> Vec<&str> { vec![""; keys.len()] };
        let mut all: Vec<_> = self.columns.iter().map(|one| names(&one.pieces)).collect();
        for (names, column) in all.iter_mut().zip(&self.columns) {
            for (name, key) in names.iter_mut().zip(&column.pieces) {
                *name = &key.0;
            }
        }
        all
    }

    pub fn keys(&self, ix: usize) -> Vec<(String, u64)> {
        self.list(Goal::Commit(ix)).to_vec()
    }

    pub fn subject(&self, ix: usize) -> Option<&Entity<InputState>> {
        self.columns.get(ix).map(|column| &column.subject)
    }

    fn dragged(&self, key: &Key) -> Dragged {
        let keys: Vec<_> = if self.chosen.contains(key) {
            let chosen = self.order.iter().filter(|key| self.chosen.contains(key));
            chosen.cloned().collect()
        } else {
            vec![key.clone()]
        };
        let label = match keys.len() {
            1 => name_of(&key.0).to_owned(),
            count => counted(count, "change"),
        };
        Dragged(Rc::new(keys), label.into())
    }

    fn render_pieces(
        &self,
        goal: Goal,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let colors = cx.theme();
        let now = Instant::now();
        let smooth = motion::is_smooth(cx);
        let titles: Vec<SharedString> = self
            .columns
            .iter()
            .enumerate()
            .map(|(ix, column)| {
                let subject = column.subject.read(cx).value();
                let count = ix + 1;
                if subject.is_empty() {
                    format!("Commit {count}").into()
                } else {
                    format!("{count}  {subject}").into()
                }
            })
            .collect();
        let rows = range.filter_map(|ix| {
            let key = self.list(goal).get(ix)?.clone();
            let Known { piece, counts } = &**self.pieces.get(&key)?;
            let (sign, color) = letter(piece.change, cx);
            let part = self.landed.get(&key).map_or(1., |at| {
                motion::settle(motion::part(now.saturating_duration_since(*at), LANDING))
            });
            let part = if motion::is_on(cx) { part } else { 1. };
            let way = if smooth { 1. - part } else { 0. };
            let is_chosen = self.chosen.contains(&key);
            let place = line_of(piece).map(|line| format!(":{line}"));
            let around = piece.hunks.first().filter(|_| place.is_some());
            let around = around.map(|hunk| hunk.place.to_string());
            let hint: SharedString = match around.filter(|text| !text.is_empty()) {
                Some(around) => format!("{}, in {around}", key.0).into(),
                None => key.0.clone().into(),
            };
            let dragged = self.dragged(&key);
            let moved = dragged.0.clone();
            let (clicked, menu) = (key.clone(), titles.clone());
            let view = cx.entity();
            let row = h_flex()
                .id(SharedString::from(format!("piece {} {}", key.0, key.1)))
                .test_support()
                .w_full()
                .h(theme::file_row_height())
                .px_2()
                .gap_2()
                .text_sm()
                .cursor_pointer()
                .relative()
                .top(theme::ENTRY * way)
                .opacity(part)
                .map(|row| crate::files::selected(row, is_chosen, cx))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.click(&clicked, event.modifiers(), cx);
                }))
                .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                .child(
                    div()
                        .flex_none()
                        .text_size(theme::SMALL_TEXT)
                        .font_semibold()
                        .text_color(color)
                        .child(sign),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().min_w_0().truncate().child(name_of(&key.0).to_owned()))
                        .children(place.map(|place| {
                            div()
                                .flex_none()
                                .text_color(colors.muted_foreground)
                                .child(place)
                        }))
                        .child(
                            // Two files with the same name are not rare.
                            div()
                                .flex_1()
                                .min_w_0()
                                .pl_2()
                                .truncate()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(colors.muted_foreground)
                                .child(folder_of(&key.0).to_owned()),
                        ),
                )
                .child(render_counts(*counts, cx));
            let row = row.context_menu(move |popup, _, _| {
                let item = |popup: PopupMenu, label: SharedString, to: Goal| {
                    let (view, keys) = (view.clone(), moved.clone());
                    let put = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        view.update(cx, |this, cx| this.put(&keys, to, window, cx));
                    };
                    let item = PopupMenuItem::new(label).disabled(to == goal).on_click(put);
                    popup.item(item)
                };
                let commits = menu.iter().enumerate();
                let popup = commits.fold(popup, |popup, (ix, title)| {
                    item(popup, format!("Move to {title}").into(), Goal::Commit(ix))
                });
                let popup = item(popup, "Move to a New Commit".into(), Goal::New);
                item(popup, "Leave Uncommitted".into(), Goal::Nowhere)
            });
            Some(row.into_any_element())
        });
        rows.collect()
    }

    /// The frame of a commit. Pieces can be dropped anywhere in it.
    fn plate(&self, id: SharedString, goal: Goal, cx: &Context<Self>) -> Stateful<Div> {
        let colors = cx.theme();
        let (over, edge) = (colors.list_active, colors.primary);
        v_flex()
            .id(id)
            .flex_none()
            .w(theme::SPLIT_WIDTH)
            .h_full()
            .rounded(colors.radius)
            .border_1()
            .border_color(colors.border)
            .bg(colors.background)
            .overflow_hidden()
            .drag_over::<Dragged>(move |plate, _, _, _| plate.bg(over).border_color(edge))
            .on_drop(cx.listener(move |this, dragged: &Dragged, window, cx| {
                this.put(&dragged.0, goal, window, cx);
            }))
    }

    fn render_list(&self, goal: Goal, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.list(goal).len();
        let (id, scroll) = match goal {
            Goal::Commit(ix) => {
                let column = &self.columns[ix];
                (format!("pieces {}", column.id), &column.scroll)
            }
            _ => ("pieces left".to_owned(), &self.left_scroll),
        };
        let muted = cx.theme().muted_foreground;
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .when(count == 0, |list| {
                let text = match goal {
                    Goal::Commit(_) => "Drag changes here",
                    _ => "Nothing is left out",
                };
                list.child(
                    h_flex()
                        .size_full()
                        .justify_center()
                        .text_sm()
                        .text_color(muted)
                        .child(text),
                )
            })
            .when(count > 0, |list| {
                list.child(
                    uniform_list(
                        SharedString::from(id),
                        count,
                        cx.processor(move |this, range, _, cx| this.render_pieces(goal, range, cx)),
                    )
                    .track_scroll(scroll)
                    .size_full(),
                )
                .vertical_scrollbar(scroll)
            })
    }

    /// How much of a commit has come to the screen.
    fn arrival(&self, ix: usize, cx: &App) -> f32 {
        let passed = |came| Instant::now().saturating_duration_since(came);
        let column = self.columns.get(ix).filter(|_| motion::is_on(cx));
        column.map_or(1., |column| {
            motion::settle(motion::part(passed(column.came), COMING))
        })
    }

    /// Moves everything a little. Says whether it has to go on.
    fn animate(&mut self, cx: &App) -> bool {
        let now = Instant::now();
        let passed = now.duration_since(self.drawn).as_secs_f32().min(0.05);
        self.drawn = now;
        self.landed.retain(|_, at| *at + LANDING > now);
        let mut goes_on = !self.landed.is_empty();
        for column in &mut self.columns {
            let has_message = !column.subject.read(cx).value().trim().is_empty();
            let light = if has_message { 1. } else { 0. };
            goes_on |= column.came + COMING > now;
            goes_on |= motion::approach(&mut column.aside, 0., passed, 14., cx);
            goes_on |= motion::approach(&mut column.light, light, passed, 9., cx);
        }
        goes_on |= motion::approach(&mut self.tail, 0., passed, 14., cx);
        goes_on && motion::is_on(cx)
    }

    /// The line that the commits will stand on, with a dot for this one. The line grows from one
    /// to the next, and a dot fills when its commit gets a message.
    fn render_node(&self, ix: usize, cx: &App) -> impl IntoElement + use<> {
        let color = theme::branch(0);
        let back = cx.theme().background;
        let is_last = ix + 1 == self.columns.len();
        let (light, part) = (self.columns[ix].light, self.arrival(ix, cx));
        let is_smooth = motion::is_smooth(cx);
        div()
            .flex_none()
            .h(theme::SPLIT_NODE_HEIGHT)
            .w(theme::SPLIT_WIDTH + theme::SPLIT_GAP)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        let middle = bounds.center().y;
                        let at = point(bounds.left() + theme::SPLIT_NODE_LEFT, middle);
                        let left = if ix == 0 { at.x } else { bounds.left() };
                        let right = if is_last { at.x } else { bounds.right() };
                        let line = Bounds::from_corners(
                            point(left, middle - theme::LINE_WIDTH / 2.),
                            point(
                                left + (right - left) * part,
                                middle + theme::LINE_WIDTH / 2.,
                            ),
                        );
                        window.paint_quad(fill(line, color));
                        // It swells on its way and comes to rest as big as it was.
                        let swell = (light * std::f32::consts::PI).sin();
                        let swell = if is_smooth { swell.max(0.) } else { 0. };
                        if swell > 0. {
                            let ring = theme::NODE_RADIUS * (1. + light * 3.);
                            graph::ring(window, at, ring, color.opacity(0.7 * (1. - light)));
                        }
                        let radius = theme::NODE_RADIUS + theme::HAIRLINE;
                        let radius = radius * (1. + 0.3 * swell) * part;
                        let dot = Bounds::from_corners(
                            point(at.x - radius, at.y - radius),
                            point(at.x + radius, at.y + radius),
                        );
                        // Hollow until it has a name, like a branch that was not sent.
                        window.paint_quad(
                            fill(dot, back)
                                .corner_radii(radius)
                                .border_widths(theme::LINE_WIDTH)
                                .border_color(color),
                        );
                        window.paint_quad(fill(dot, color.opacity(light)).corner_radii(radius));
                    },
                )
                .size_full(),
            )
    }

    fn render_column(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let column = &self.columns[ix];
        let id = column.id;
        let count = self.columns.len();
        let total = column.pieces.iter().filter_map(|key| self.pieces.get(key));
        let total = total
            .map(|piece| piece.counts)
            .fold(Counts::default(), |all, one| Counts {
                added: all.added.saturating_add(one.added),
                removed: all.removed.saturating_add(one.removed),
            });
        let fields = wording::Fields {
            subject: column.subject.clone(),
            body: column.body.clone(),
        };
        let refs = self.repository.read(cx).refs();
        let branch = refs
            .and_then(|refs| refs.head.branch())
            .map(ToOwned::to_owned);
        let step = |name: &str, icon, tip: &'static str| {
            controls::icon(SharedString::from(format!("{name} {id}")))
                .xsmall()
                .icon(icon)
                .tooltip(tip)
        };
        let part = self.arrival(ix, cx);
        let way = if motion::is_smooth(cx) { 1. - part } else { 0. };
        let head = h_flex()
            .h(theme::HEADER_HEIGHT)
            .flex_none()
            .pl_3()
            .pr_1()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_semibold()
                    .child(format!("Commit {}", ix + 1)),
            )
            .child(render_counts(total, cx))
            .child(
                step("earlier", IconName::ChevronLeft, "Make it earlier")
                    .disabled(ix == 0)
                    .on_click(cx.listener(move |this, _, _, cx| this.swap(id, false, cx))),
            )
            .child(
                step("later", IconName::ChevronRight, "Make it later")
                    .disabled(ix + 1 == count)
                    .on_click(cx.listener(move |this, _, _, cx| this.swap(id, true, cx))),
            )
            .child(
                step(
                    "remove",
                    IconName::X,
                    "Remove it. Its changes stay uncommitted",
                )
                .on_click(cx.listener(move |this, _, _, cx| this.remove(id, cx))),
            );
        self.plate(
            SharedString::from(format!("commit {id}")),
            Goal::Commit(ix),
            cx,
        )
        .test_support()
        .relative()
        .left(Pixels::from(column.aside))
        .top(theme::ENTRY * way)
        .opacity(part)
        .child(head)
        .child(
            v_flex()
                .flex_none()
                .px_2()
                .pb_2()
                .gap_1p5()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    Input::new(&column.subject)
                        .h(theme::CONTROL_HEIGHT)
                        .font_medium()
                        .suffix(wording::suffix(
                            &format!("{id}"),
                            &fields,
                            branch.as_deref(),
                            cx,
                        )),
                )
                .child(Textarea::new(&column.body)),
        )
        .child(self.render_list(Goal::Commit(ix), cx))
        .into_any_element()
    }

    fn render_head(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let is_busy = self.repository.read(cx).busy().is_some();
        let count = self.filled().count();
        let unnamed = self.filled().filter(|one| {
            let subject = one.subject.read(cx).value();
            subject.trim().is_empty()
        });
        let unnamed = unnamed.count();
        let note = match (count, unnamed, self.left.len()) {
            (0, ..) => "Drag changes into a commit".to_owned(),
            (_, 1, _) => "One commit needs a message".to_owned(),
            (_, 2.., _) => format!("{unnamed} commits need a message"),
            (_, _, 0) => "Everything gets committed".to_owned(),
            (_, _, left) => format!("{} stay uncommitted", counted(left, "change")),
        };
        h_flex()
            .flex_none()
            .h(theme::TOOLBAR_HEIGHT)
            .px_4()
            .gap_2()
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex_none()
                    .font_semibold()
                    .child("Split into commits"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .child(note),
            )
            .child(
                controls::tool("propose")
                    .icon(IconName::Shuffle)
                    .label("Suggest again")
                    .tooltip("Sorts all changes anew by what belongs together")
                    .disabled(is_busy || self.order.is_empty() || self.reading.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.propose(window, cx))),
            )
            .child(
                controls::action("leave split")
                    .label("Cancel")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SplitEvent::Close))),
            )
            .child(
                controls::main_action("make commits")
                    .label(match count {
                        0 | 1 => "Make 1 commit".to_owned(),
                        count => format!("Make {count} commits"),
                    })
                    .disabled(is_busy || count == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.make(window, cx))),
            )
    }

    fn render_commits(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let (muted, dashes) = (colors.muted_foreground, colors.border);
        let count = self.columns.len();
        let nodes: Vec<_> = (0..count)
            .map(|ix| self.render_node(ix, cx).into_any_element())
            .collect();
        let tail = Pixels::from(self.tail);
        let plates: Vec<_> = (0..count).map(|ix| self.render_column(ix, cx)).collect();
        let fresh = self
            .plate("new commit".into(), Goal::New, cx)
            .test_support()
            .relative()
            .left(tail)
            .w(theme::SPLIT_NEW_WIDTH)
            .border_dashed()
            .border_color(dashes)
            .bg(cx.theme().transparent)
            .items_center()
            .justify_center()
            .gap_1()
            .cursor_pointer()
            .text_sm()
            .text_color(muted)
            .hover(|plate| plate.border_color(muted))
            .on_click(cx.listener(|this, _, window, cx| {
                this.begin_column(window, cx);
            }))
            .child(Icon::new(IconName::Plus))
            .child("New commit");
        let left = self
            .plate("left out".into(), Goal::Nowhere, cx)
            .test_support()
            .relative()
            .left(tail)
            .child(
                h_flex()
                    .h(theme::HEADER_HEIGHT)
                    .flex_none()
                    .px_3()
                    .text_sm()
                    .child(
                        div()
                            .flex_1()
                            .font_semibold()
                            .text_color(muted)
                            .child("Stays uncommitted"),
                    ),
            )
            .child(self.render_list(Goal::Nowhere, cx));
        div()
            .relative()
            .size_full()
            .child(graph::backdrop())
            .child(
                v_flex()
                    .id("commits")
                    .size_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.across)
                    .child(
                        v_flex()
                            .h_full()
                            .flex_none()
                            .px_4()
                            .pb_4()
                            .child(h_flex().flex_none().children(nodes))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_h_0()
                                    .items_start()
                                    .gap(theme::SPLIT_GAP)
                                    .children(plates)
                                    .child(fresh)
                                    .child(left),
                            ),
                    ),
            )
            .horizontal_scrollbar(&self.across)
    }

    fn render_preview(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let rows = self.preview.clone();
        let has_lines = rows.iter().any(|row| !matches!(row, patch::Row::File(_)));
        div()
            .relative()
            .size_full()
            .border_t_1()
            .border_color(colors.border)
            .font_family(colors.mono_font_family.clone())
            .text_size(colors.mono_font_size)
            .when(!has_lines, |place| {
                let text = if rows.is_empty() {
                    "Choose a change to look at it"
                } else {
                    "Nothing to show as text"
                };
                place.child(
                    h_flex()
                        .size_full()
                        .justify_center()
                        .font_family(theme::FONT)
                        .text_sm()
                        .text_color(colors.muted_foreground)
                        .child(text),
                )
            })
            .when(has_lines, |place| {
                place.child(
                    uniform_list("piece", rows.len(), move |range, _, cx| {
                        patch::render(&rows, range, |_| None, cx)
                    })
                    .track_scroll(&self.preview_scroll)
                    .size_full(),
                )
            })
            .vertical_scrollbar(&self.preview_scroll)
    }
}

impl Render for SplitView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.animate(cx) {
            window.request_animation_frame();
        }
        let note: Option<SharedString> = match &self.problem {
            Some(problem) => Some(problem.clone()),
            None if !self.has_read || (self.wants_proposal && self.columns.is_empty()) => {
                Some("Sorting your changes…".into())
            }
            None if self.order.is_empty() => Some("There is nothing to commit".into()),
            None => None,
        };
        let page = v_flex()
            .id("split")
            .test_support()
            .key_context(KEYS)
            .track_focus(&self.focus)
            .size_full()
            .min_w_0()
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectAllFiles, _, cx| this.choose_all(cx)))
            .on_action(cx.listener(|this, _: &MoveLater, window, cx| {
                this.put_chosen(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveEarlier, window, cx| {
                this.put_chosen(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Commit, window, cx| this.make(window, cx)))
            // Out of a message first, so that the whole plan does not go away with it.
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if this.focus.is_focused(window) {
                    cx.emit(SplitEvent::Close);
                } else {
                    this.focus.focus(window, cx);
                    cx.notify();
                }
            }))
            .child(self.render_head(cx));
        if let Some(note) = note {
            return page.child(
                h_flex()
                    .flex_1()
                    .justify_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(note),
            );
        }
        page.child(
            div().flex_1().min_h_0().child(
                controls::rows("split", cx)
                    .child(resizable_panel().child(self.render_commits(cx)))
                    .child(
                        resizable_panel()
                            .size(controls::size("split", theme::SPLIT_PREVIEW_HEIGHT, cx))
                            .size_range(theme::TERMINAL_RANGE)
                            .child(self.render_preview(cx)),
                    ),
            ),
        )
    }
}
