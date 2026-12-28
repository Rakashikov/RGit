//! One file: its changes, its conflicts, who wrote it, and how it got here.

use std::{
    cell::Cell as Shared,
    collections::{HashMap, HashSet},
    ops::{Range, RangeInclusive},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, ClipboardItem, Context, Entity,
    EventEmitter, FocusHandle, Focusable, HighlightStyle, Hsla, Image, ImageFormat,
    InteractiveElement as _, IntoElement, ListHorizontalSizingBehavior, MouseButton,
    MouseDownEvent, MouseMoveEvent, ObjectFit, ParentElement as _, Pixels, Point, Render,
    ScrollEvent, ScrollStrategy, SharedString, Size, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, StyledText, Subscription, Task, TestSupportExt as _, UniformListScrollHandle,
    Window,
    assets::IconName,
    combine_highlights,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
        checkbox::Checkbox,
        h_flex,
        menu::ContextMenuExt as _,
        scroll::{ScrollableElement as _, Scrollbar, ScrollbarHandle, ScrollbarMode},
        v_flex,
    },
    div, img, point,
    prelude::FluentBuilder as _,
    uniform_list,
};
use rgit_core::{
    BlameLine, Comparison, FileBody, FileContent, FileDiff, FileVersion, Line, LineKind, ObjectId,
    Operation, StageLines,
};
use serde::{Deserialize, Serialize};

use crate::{
    actions::{
        CopySelection, FindUsages, GoToDefinition, LIST, NextChange, OpenFile, OpenHow,
        OpenInEditor, Perform, PreviousChange, SelectNext, SelectPrevious, ToggleFile,
        ToggleSpaces,
    },
    controls::{self, OnPick},
    discussion::Discussion,
    explorer,
    files::{header, render_counts, selected},
    graph,
    motion::{self, Motion},
    repository::{CONTEXT_LINES, Repository},
    session,
    syntax::{self, Language},
    theme, time,
};

/// Lines that are compared again at once. More of them take a moment, in the background.
const FEW_LINES: usize = 1000;
/// How long the light needs to run over a line.
const FLASH: Duration = Duration::from_millis(620);
/// Lines that come in one after another when a file is opened. The rest is just there.
const ENTERING: usize = 34;

mod links;
mod picture;
mod story;
mod talk;

use links::{Code, Links};
pub use picture::PictureView;
use picture::{Curtain, Pictures};
use story::Story;
use talk::{Talk, Threads};

pub struct DiffView {
    repository: Entity<Repository>,
    target: Option<Target>,
    /// The file in the header. It changes together with the lines, not before them.
    shown: Option<Target>,
    /// The next content begins at its top.
    starts_over: bool,
    /// The file has the page without the history: a button leads back.
    is_alone: bool,
    /// The file whose lines are on the screen: the next one may still be on its way.
    drawn: Option<String>,
    view: FileView,
    /// Lines whose function is told about, instead of the whole file.
    passage: Option<RangeInclusive<u32>>,
    /// The view comes from the file before, nobody has asked for it here.
    is_carried: bool,
    content: Content,
    /// Why the content could not be read.
    failure: Option<SharedString>,
    marked: Option<Marked>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    aside: Aside,
    reading: Option<Task<()>>,
    /// When another file came in. Its lines follow one another.
    appeared: Option<Instant>,
    /// The next content belongs to another file.
    is_new: bool,
    /// The content comes with that of all uncommitted files.
    is_waiting: bool,
    /// It shows any file of a commit, changed or not, and as a whole. The other one shows changes.
    is_browsing: bool,
    hides_spaces: bool,
    /// Lines of the whole file that its commit has written.
    added: Rc<HashSet<u32>>,
    links: Links,
    curtain: Curtain,
    /// Threads that have just come between the lines, and when.
    told: HashMap<String, Instant>,
    discussion: Option<Entity<Discussion>>,
    discussing: Option<Subscription>,
    /// A thread to go to once its file is there.
    wanted: Option<String>,
    _subscription: Subscription,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub comparison: Comparison,
    pub path: String,
    pub from: Option<String>,
    pub is_conflicted: bool,
    /// Never committed: it has no authors and no history.
    pub is_new: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileView {
    /// The whole file. Only for a view that browses.
    Content,
    Diff,
    Blame,
    History,
}

pub enum DiffEvent {
    Reveal(ObjectId),
    /// The same, and the file had this name back then.
    Version(ObjectId, String),
    /// To this folder of the commit. An empty path is the root.
    OpenFolder(String),
    /// The file on the screen should be saved somewhere.
    Save,
    /// To a line of a file in a commit, from this line.
    Go {
        commit: ObjectId,
        path: String,
        line: u32,
        from: u32,
    },
    /// The history should come back beside the file.
    MakeRoom,
}

impl EventEmitter<DiffEvent> for DiffView {}

enum Content {
    Empty,
    Text(Rc<Text>),
    Picture(Arc<Image>, u64),
    /// Before and after a change.
    Pictures(Rc<Pictures>),
    /// Why there is nothing to see, and how big it is.
    Note(SharedString, u64),
    Diff(Rc<Prepared>),
    Blame(Rc<Vec<BlameLine>>),
    History(Rc<Vec<FileVersion>>),
    Story(Rc<Story>),
}

/// A whole file.
struct Text {
    lines: Vec<Box<str>>,
    widest: usize,
    size: u64,
    /// Git LFS keeps it.
    is_large: bool,
    language: Option<Language>,
}

/// How far the code in two columns is scrolled to the side. Both columns share it, so the same
/// place of a line stays opposite itself.
#[derive(Clone)]
pub struct Aside {
    list: UniformListScrollHandle,
    /// The length of the longest line.
    text: Rc<Shared<Pixels>>,
    /// Zero or less, as everywhere in the framework.
    at: Rc<Shared<Pixels>>,
}

impl Aside {
    pub fn new(list: UniformListScrollHandle) -> Self {
        Self {
            list,
            text: Rc::default(),
            at: Rc::default(),
        }
    }

    pub fn set_text(&self, length: Pixels) {
        self.text.set(length);
    }

    /// Moves by a turn of the wheel. Returns whether there was a turn to the side.
    pub fn scroll(&self, event: &ScrollEvent, window: &Window) -> bool {
        let by = event.delta.pixel_delta(window.line_height()).x;
        let at = self.offset();
        self.set_offset(point(at.x + by, at.y));
        by != Pixels::ZERO
    }

    /// What does not fit into a column.
    fn hidden(&self) -> Pixels {
        let column = self.list.viewport_bounds().size.width / 2.;
        let fixed = theme::LINE_NUMBER_WIDTH + theme::SIGN_WIDTH + theme::CODE_END;
        (self.text.get() + fixed - column).max(Pixels::ZERO)
    }

    pub fn at(&self) -> Pixels {
        self.at.get().clamp(-self.hidden(), Pixels::ZERO)
    }
}

impl ScrollbarHandle for Aside {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.list.viewport_bounds()
    }

    fn offset(&self) -> Point<Pixels> {
        point(self.at(), Pixels::ZERO)
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.at.set(offset.x.clamp(-self.hidden(), Pixels::ZERO));
    }

    fn content_size(&self) -> Size<Pixels> {
        let mut size = self.viewport_bounds().size;
        size.width += self.hidden();
        size
    }
}

/// A diff as a flat list of rows.
struct Prepared {
    diff: FileDiff,
    /// What is said about the file. Some of it may have no line here.
    threads: Threads,
    rows: Vec<Row>,
    /// The row with the longest text, which decides how far one can scroll to the side.
    widest: usize,
    is_split: bool,
    /// How long that text is, once it was measured.
    length: Shared<Option<Pixels>>,
    language: Option<Language>,
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    Hunk(usize),
    One(Cell),
    Two(Option<Cell>, Option<Cell>),
    Talk(Talk),
}

#[derive(Clone, Debug, PartialEq)]
struct Cell {
    hunk: usize,
    line: usize,
    /// The part that differs from the line it replaces.
    changed: Option<Range<usize>>,
}

/// Rows under the mouse, from where the button went down.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Marked {
    from: usize,
    to: usize,
    /// Drawn over the line numbers: these lines go into the next commit, or leave it.
    stage: Option<bool>,
    is_held: bool,
}

impl Marked {
    fn contains(&self, ix: usize) -> bool {
        (self.from.min(self.to)..=self.from.max(self.to)).contains(&ix)
    }
}

impl Prepared {
    fn new(diff: FileDiff, path: &str, is_split: bool, threads: Threads) -> Self {
        let mut rows = Vec::new();
        for (hunk, lines) in diff.hunks.iter().map(|hunk| &hunk.lines).enumerate() {
            rows.push(Row::Hunk(hunk));
            let mut at = 0;
            while let Some(line) = lines.get(at) {
                if line.kind == LineKind::Context {
                    let cell = |line| Cell {
                        hunk,
                        line,
                        changed: None,
                    };
                    rows.push(if is_split {
                        Row::Two(Some(cell(at)), Some(cell(at)))
                    } else {
                        Row::One(cell(at))
                    });
                    at += 1;
                    continue;
                }
                let run = |from: usize, kind| {
                    let lines = lines[from..].iter();
                    from..from + lines.take_while(|line| line.kind == kind).count()
                };
                let removed = run(at, LineKind::Removed);
                let added = run(removed.end, LineKind::Added);
                let mut old: Vec<_> = removed
                    .clone()
                    .map(|line| Cell {
                        hunk,
                        line,
                        changed: None,
                    })
                    .collect();
                let mut new: Vec<_> = added
                    .clone()
                    .map(|line| Cell {
                        hunk,
                        line,
                        changed: None,
                    })
                    .collect();
                for (old, new) in old.iter_mut().zip(&mut new) {
                    let texts = (&*lines[old.line].text, &*lines[new.line].text);
                    if let Some((before, after)) = syntax::difference(texts.0, texts.1) {
                        old.changed = Some(before);
                        new.changed = Some(after);
                    }
                }
                if is_split {
                    let (mut old, mut new) = (old.into_iter(), new.into_iter());
                    loop {
                        match (old.next(), new.next()) {
                            (None, None) => break,
                            (old, new) => rows.push(Row::Two(old, new)),
                        }
                    }
                } else {
                    rows.extend(old.into_iter().chain(new).map(Row::One));
                }
                at = added.end;
            }
        }
        let rows = talk::weave(rows, &threads, |cell| {
            diff.hunks.get(cell.hunk)?.lines.get(cell.line).cloned()
        });
        let mut this = Self {
            threads,
            language: Language::of(path),
            widest: 0,
            is_split,
            length: Shared::new(None),
            rows,
            diff,
        };
        this.widest = (0..this.rows.len())
            .max_by_key(|ix| {
                let cells = this.cells(*ix);
                cells
                    .map(|cell| this.line(cell).map_or(0, |line| line.text.chars().count()))
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        this
    }

    fn length(&self, window: &Window, cx: &App) -> Pixels {
        if let Some(length) = self.length.get() {
            return length;
        }
        let lines = self.cells(self.widest).filter_map(|cell| self.line(cell));
        let longest = lines.max_by_key(|line| line.text.chars().count());
        let length = longest.map_or(Pixels::ZERO, |line| {
            theme::code_width(&line.text, window, cx)
        });
        self.length.set(Some(length));
        length
    }

    fn line(&self, cell: &Cell) -> Option<&Line> {
        self.diff.hunks.get(cell.hunk)?.lines.get(cell.line)
    }

    fn cells(&self, ix: usize) -> impl Iterator<Item = &Cell> {
        let (one, two) = match self.rows.get(ix) {
            Some(Row::One(cell)) => (Some(cell), None),
            // The same line on both sides counts once.
            Some(Row::Two(old, new)) if old == new => (old.as_ref(), None),
            Some(Row::Two(old, new)) => (old.as_ref(), new.as_ref()),
            _ => (None, None),
        };
        one.into_iter().chain(two)
    }

    fn changed_lines(&self, rows: impl Iterator<Item = usize>) -> Vec<&Line> {
        rows.flat_map(|ix| self.cells(ix))
            .filter_map(|cell| self.line(cell))
            .filter(|line| line.kind != LineKind::Context)
            .collect()
    }

    fn stage(&self, target: &Target, lines: &[&Line], include: bool) -> Option<Operation> {
        let lines = lines.iter().filter(|line| line.is_staged != include);
        let (mut added, mut removed) = (Vec::new(), Vec::new());
        for line in lines {
            match line.kind {
                LineKind::Added => added.extend(line.new),
                LineKind::Removed => removed.extend(line.old),
                LineKind::Context => {}
            }
        }
        (!added.is_empty() || !removed.is_empty()).then(|| {
            Operation::StageLines(StageLines {
                path: target.path.clone(),
                from: target.from.clone(),
                include,
                added,
                removed,
                seen: self.diff.seen,
            })
        })
    }
}

impl DiffView {
    pub fn new(repository: Entity<Repository>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe_global::<session::Session>(|this, cx| {
            if !motion::is_on(cx) {
                this.appeared = None;
            }
            let is_split = session::settings(cx).split_diff;
            if let Content::Diff(old) = &this.content
                && old.is_split != is_split
            {
                let path = this.drawn.as_deref().unwrap_or_default();
                let prepared = Prepared::new(old.diff.clone(), path, is_split, old.threads.clone());
                this.content = Content::Diff(Rc::new(prepared));
                this.to_line_start();
                // The rows are others now.
                this.marked = None;
            }
            let hides_spaces = session::settings(cx).hides_spaces;
            if std::mem::replace(&mut this.hides_spaces, hides_spaces) != hides_spaces
                && this.view == FileView::Diff
            {
                this.read(cx);
            }
            cx.notify();
        });
        let scroll = UniformListScrollHandle::new();
        Self {
            repository,
            target: None,
            drawn: None,
            view: FileView::Diff,
            passage: None,
            shown: None,
            starts_over: false,
            is_alone: false,
            is_carried: false,
            content: Content::Empty,
            failure: None,
            marked: None,
            focus: cx.focus_handle(),
            aside: Aside::new(scroll.clone()),
            scroll,
            reading: None,
            appeared: None,
            is_new: false,
            is_waiting: false,
            is_browsing: false,
            hides_spaces: session::settings(cx).hides_spaces,
            added: Rc::default(),
            links: Links::default(),
            curtain: Curtain::default(),
            told: HashMap::new(),
            discussion: None,
            discussing: None,
            wanted: None,
            _subscription: subscription,
        }
    }

    /// A view for any file of a commit.
    pub fn browsing(repository: Entity<Repository>, cx: &mut Context<Self>) -> Self {
        Self {
            is_browsing: true,
            view: FileView::Content,
            ..Self::new(repository, cx)
        }
    }

    /// What there is for every file.
    fn usual(&self) -> FileView {
        if self.is_browsing {
            FileView::Content
        } else {
            FileView::Diff
        }
    }

    /// The lines of the whole file on the screen, or nothing while something else is shown.
    pub fn text(&self) -> Option<&[Box<str>]> {
        match &self.content {
            Content::Text(text) => Some(&text.lines),
            _ => None,
        }
    }

    /// Marks what the commit has written, as soon as that is known.
    pub fn find_added(&mut self, cx: &mut Context<Self>) {
        let target = self.shown.as_ref().filter(|_| self.is_browsing);
        let diff = target.and_then(|target| {
            let Comparison::Commit(id) = target.comparison else {
                return None;
            };
            self.repository.read(cx).content(id)?.diff(&target.path)
        });
        let lines = diff.iter().flat_map(|diff| &diff.hunks);
        let lines = lines.flat_map(|hunk| &hunk.lines);
        let added: HashSet<_> = lines
            .filter(|line| line.kind == LineKind::Added)
            .filter_map(|line| line.new)
            .collect();
        // In a new file that would be all of them, which says nothing.
        let is_new = self.text().is_some_and(|text| text.len() <= added.len());
        self.added = Rc::new(if is_new { HashSet::new() } else { added });
        cx.notify();
    }

    pub fn view(&self) -> FileView {
        self.view
    }

    pub fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    /// The changes on the screen, or nothing while something else is shown.
    pub fn diff(&self) -> Option<&FileDiff> {
        match &self.content {
            Content::Diff(prepared) => Some(&prepared.diff),
            _ => None,
        }
    }

    fn to_line_start(&self) {
        self.aside.at.set(Pixels::ZERO);
        let at = point(Pixels::ZERO, self.scroll.offset().y);
        self.scroll.set_offset(at);
    }

    pub fn set_alone(&mut self, is_alone: bool) {
        self.is_alone = is_alone;
    }

    /// Also called when the file may have changed: then the place in it stays.
    pub fn show(&mut self, target: Option<Target>, cx: &mut Context<Self>) {
        let is_same = match (&self.target, &target) {
            (Some(old), Some(new)) => old.path == new.path && old.comparison == new.comparison,
            (None, None) => return,
            _ => false,
        };
        let has_same_name = match (&self.target, &target) {
            (Some(old), Some(new)) => old.path == new.path,
            _ => false,
        };
        if !is_same && self.is_browsing {
            // The same file in another commit: the eye stays where it is.
            self.starts_over |= !has_same_name;
            self.is_carried = true;
        } else if !is_same {
            self.starts_over = true;
            self.is_carried = true;
            self.view = match &target {
                Some(target) if !target.is_new => session::settings(cx).file_view,
                _ => FileView::Diff,
            };
        }
        let comparison = |target: &Option<Target>| target.as_ref().map(|target| target.comparison);
        // Only another commit makes an entrance. Going through its files stays quiet.
        self.is_new |= !self.is_browsing && comparison(&self.target) != comparison(&target);
        self.target = target;
        if !is_same {
            if self.passage.take().is_some() && self.is_browsing {
                self.view = FileView::Content;
            }
            self.marked = None;
        }
        self.read(cx);
    }

    /// The working tree may have changed under the same list of files.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let target = self.target.as_ref();
        let is_working = target.is_some_and(|target| target.comparison == Comparison::Working);
        if is_working && self.view == FileView::Diff {
            self.read(cx);
        }
    }

    pub fn show_view(&mut self, view: FileView, cx: &mut Context<Self>) {
        if !self.is_browsing {
            session::update(cx, |session| session.settings.file_view = view);
        }
        let was_told = self.passage.take().is_some();
        if self.view != view || was_told {
            self.view = view;
            self.is_carried = false;
            self.starts_over = true;
            self.read(cx);
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        self.is_waiting = false;
        let Some(target) = self.target.clone() else {
            self.put(Content::Empty, cx);
            self.drawn = None;
            self.shown = None;
            self.reading = None;
            cx.notify();
            return;
        };
        let (view, passage) = (self.view, self.passage.clone());
        let at = match target.comparison {
            Comparison::Working => None,
            Comparison::Commit(id) | Comparison::Between(_, id) => Some(id),
        };
        let path = target.path.clone();
        if view == FileView::Diff && picture_format(&path).is_some() {
            return self.read_pictures(target, cx);
        }
        if let (FileView::Diff, Comparison::Commit(id)) = (view, target.comparison)
            && let Some(content) = self.repository.read(cx).content(id)
            && let Some(diff) = content.diff(&path)
        {
            self.reading = None;
            return self.arrived(Ok(Read::Diff(diff)), &path, view, cx);
        }
        let is_working = target.comparison == Comparison::Working;
        // The file may have changed since: this one is shown until it has been read again.
        if is_working
            && view == FileView::Diff
            && self.drawn.as_ref() != Some(&path)
            && let Some(diff) = self.repository.read(cx).uncommitted(&path).cloned()
        {
            self.arrived(Ok(Read::Diff(diff)), &path, view, cx);
        } else if is_working
            && view == FileView::Diff
            && !target.is_new
            && self.drawn.as_ref() != Some(&path)
            && self.repository.read(cx).is_uncommitted_coming()
        {
            // It comes with all the others.
            self.reading = None;
            self.is_waiting = true;
            return;
        }
        let read = self.repository.read(cx).read(
            move |repo| {
                Ok(match view {
                    FileView::Content => {
                        let Some(at) = at else {
                            return Ok(Read::Diff(FileDiff::default()));
                        };
                        let is_picture = picture_format(&target.path).is_some();
                        Read::Content(repo.file(&target.path, at, is_picture)?)
                    }
                    FileView::Diff => Read::Diff(repo.diff(
                        target.comparison,
                        &target.path,
                        target.from.as_deref(),
                        CONTEXT_LINES,
                    )?),
                    FileView::Blame => Read::Blame(repo.blame(&target.path, at)?),
                    FileView::History => match passage {
                        Some(lines) => Read::Story(repo.story(&target.path, at, lines)?),
                        None => Read::History(repo.file_history(&target.path, at)?),
                    },
                })
            },
            cx,
        );
        // The old content stays until the new one is there: no flicker between two files.
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                if let (true, Ok(Read::Diff(diff))) = (is_working, &result) {
                    this.repository.update(cx, |repository, _| {
                        repository.keep_uncommitted(path.clone(), diff.clone());
                    });
                }
                this.arrived(result, &path, view, cx);
            });
        }));
    }

    /// Reads both versions of a picture.
    fn read_pictures(&mut self, target: Target, cx: &mut Context<Self>) {
        let renderer = cx.svg_renderer();
        let path = target.path.clone();
        let read = self.repository.read(cx).read(
            move |repo| {
                let (path, from) = (&*target.path, target.from.as_deref());
                let sides = repo.picture(target.comparison, path, from)?;
                Ok(match Pictures::new(sides, path, from, &renderer) {
                    Some(pictures) => Read::Pictures(pictures),
                    None => Read::Diff(repo.diff(target.comparison, path, from, CONTEXT_LINES)?),
                })
            },
            cx,
        );
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                this.arrived(result, &path, FileView::Diff, cx);
            });
        }));
    }

    /// Changes what is on the screen. A picture that was unpacked takes much memory.
    fn put(&mut self, content: Content, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.content, content);
        if let Content::Pictures(pictures) = old {
            for picture in pictures.drawn() {
                cx.drop_image(picture, None);
            }
        }
    }

    /// The repository has read ahead, and maybe what is waited for.
    pub fn content_read(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.is_waiting) {
            return;
        }
        let path = self.target.as_ref().map(|target| target.path.clone());
        let known = path.and_then(|path| {
            let diff = self.repository.read(cx).uncommitted(&path)?.clone();
            Some((path, diff))
        });
        match known {
            Some((path, diff)) => self.arrived(Ok(Read::Diff(diff)), &path, FileView::Diff, cx),
            None => self.read(cx),
        }
    }

    /// Leaves the changes of spaces out, when nobody wants to see them.
    fn arrived(
        &mut self,
        result: rgit_core::Result<Read>,
        path: &str,
        view: FileView,
        cx: &mut Context<Self>,
    ) {
        let diff = match result {
            Ok(Read::Diff(diff)) if self.hides_spaces => diff,
            other => return self.settle(other, path, view, cx),
        };
        let lines = diff.hunks.iter().map(|hunk| hunk.lines.len());
        if lines.sum::<usize>() <= FEW_LINES {
            let diff = diff.without_spaces(CONTEXT_LINES);
            return self.settle(Ok(Read::Diff(diff)), path, view, cx);
        }
        let compared = cx.background_spawn(async move { diff.without_spaces(CONTEXT_LINES) });
        let path = path.to_owned();
        self.reading = Some(cx.spawn(async move |this, cx| {
            let diff = compared.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                this.settle(Ok(Read::Diff(diff)), &path, view, cx);
            });
        }));
    }

    fn settle(
        &mut self,
        result: rgit_core::Result<Read>,
        path: &str,
        view: FileView,
        cx: &mut Context<Self>,
    ) {
        self.failure = None;
        let is_nothing = match &result {
            Ok(Read::History(versions)) => versions.is_empty(),
            Ok(_) => false,
            Err(_) => true,
        };
        // A deleted file has no authors, for example. Its changes are always there.
        if is_nothing && self.is_carried && view != self.usual() {
            self.view = self.usual();
            return self.read(cx);
        }
        let is_same = self.shown == self.target;
        self.shown.clone_from(&self.target);
        if std::mem::take(&mut self.starts_over) {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            self.to_line_start();
        }
        if std::mem::take(&mut self.is_new) && motion::is_on(cx) {
            self.appeared = Some(Instant::now());
        }
        let threads = self.threads(self.target.as_ref(), cx);
        // The same lines: what is marked in them stays marked, and an open list stays open.
        if let Ok(Read::Diff(diff)) = &result
            && self.drawn.as_deref() == Some(path)
            && self.diff() == Some(diff)
            && matches!(&self.content, Content::Diff(old) if old.threads == threads)
        {
            if !is_same {
                self.forget_links();
            }
            self.look_at_wanted();
            return cx.notify();
        }
        if let Ok(Read::Pictures(new)) = &result
            && self.drawn.as_deref() == Some(path)
            && matches!(&self.content, Content::Pictures(old) if old.is_same(new))
        {
            return cx.notify();
        }
        self.forget_links();
        let content = match result {
            Ok(Read::Pictures(pictures)) => {
                self.marked = None;
                if self.drawn.as_deref() != Some(path) || !self.compares_pictures() {
                    self.curtain.begin(motion::is_on(cx));
                }
                self.drawn = Some(path.to_owned());
                Content::Pictures(Rc::new(pictures))
            }
            Ok(Read::Diff(diff)) => {
                self.marked = None;
                self.drawn = Some(path.to_owned());
                let is_split = session::settings(cx).split_diff;
                Content::Diff(Rc::new(Prepared::new(diff, path, is_split, threads)))
            }
            Ok(Read::Content(content)) => {
                self.marked = None;
                self.drawn = Some(path.to_owned());
                whole(content, path)
            }
            Ok(Read::Blame(lines)) => Content::Blame(Rc::new(lines)),
            Ok(Read::History(versions)) => Content::History(Rc::new(versions)),
            Ok(Read::Story(story)) => Content::Story(Rc::new(Story::new(story))),
            Err(error) => {
                self.failure = Some(error.to_string().into());
                Content::Empty
            }
        };
        self.put(content, cx);
        if self.is_browsing {
            self.find_added(cx);
        }
        self.look_at_wanted();
        self.arrive(cx);
        cx.notify();
    }

    /// Single lines can go into a commit only when all of them are on the screen.
    fn can_stage(&self) -> bool {
        self.is_working() && self.diff().is_some_and(|diff| diff.hidden == 0)
    }

    fn is_working(&self) -> bool {
        let target = self.target.as_ref();
        target.is_some_and(|target| target.comparison == Comparison::Working)
    }

    /// An arrow key: to the next change, or some lines on where there are none.
    fn go_on(&mut self, forward: bool, cx: &mut Context<Self>) {
        if matches!(self.content, Content::Diff(_)) {
            return self.go_to_change(forward, cx);
        }
        let at = self.scroll.offset();
        let step = theme::code_row_height() * if forward { -3. } else { 3. };
        let lowest = -self.scroll.0.borrow().base_handle.max_offset().y;
        self.scroll
            .set_offset(point(at.x, (at.y + step).clamp(lowest, Pixels::ZERO)));
        cx.notify();
    }

    /// Jumps to the next or the previous group of changes.
    pub fn go_to_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Content::Diff(prepared) = &self.content else {
            return;
        };
        let top = graph::first_visible(&self.scroll, theme::code_row_height());
        let is_hunk = |ix: &usize| matches!(prepared.rows.get(*ix), Some(Row::Hunk(_)));
        let next = if forward {
            (top + 1..prepared.rows.len()).find(is_hunk)
        } else {
            (0..top).rev().find(is_hunk)
        };
        if let Some(ix) = next {
            self.scroll.scroll_to_item_strict(ix, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn mark(&mut self, ix: usize, stage: bool, window: &mut Window, cx: &mut Context<Self>) {
        let lines = match &self.content {
            Content::Diff(prepared) => prepared.changed_lines(std::iter::once(ix)),
            Content::Text(_) => Vec::new(),
            _ => return,
        };
        self.focus.focus(window, cx);
        let stage = (stage && self.can_stage() && !lines.is_empty())
            .then(|| lines.iter().any(|line| !line.is_staged));
        self.marked = Some(Marked {
            from: ix,
            to: ix,
            stage,
            is_held: true,
        });
        cx.notify();
    }

    fn drag(&mut self, ix: usize, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button == Some(MouseButton::Left)
            && let Some(marked) = &mut self.marked
            && marked.is_held
            && marked.to != ix
        {
            marked.to = ix;
            cx.notify();
        }
    }

    fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(marked) = &mut self.marked else {
            return;
        };
        marked.is_held = false;
        if let Some(include) = marked.stage {
            self.stage_marked(include, window, cx);
        }
        cx.notify();
    }

    fn stage_marked(&mut self, include: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let (Content::Diff(prepared), Some(marked), Some(target)) =
            (&self.content, self.marked, &self.target)
        {
            let rows = marked.from.min(marked.to)..=marked.from.max(marked.to);
            let lines = prepared.changed_lines(rows);
            if let Some(operation) = prepared.stage(target, &lines, include) {
                window.dispatch_action(Box::new(Perform(operation)), cx);
            }
        }
        self.marked = None;
        cx.notify();
    }

    fn toggle_marked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Content::Diff(prepared), Some(marked), true) =
            (&self.content, self.marked, self.can_stage())
        {
            let rows = marked.from.min(marked.to)..=marked.from.max(marked.to);
            let include = prepared
                .changed_lines(rows)
                .iter()
                .any(|line| !line.is_staged);
            self.stage_marked(include, window, cx);
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let (Content::Text(text), Some(marked)) = (&self.content, self.marked) {
            let rows = marked.from.min(marked.to)..=marked.from.max(marked.to);
            let lines = text.lines.get(rows).unwrap_or_default().join("\n");
            cx.write_to_clipboard(ClipboardItem::new_string(lines));
        }
        if let (Content::Diff(prepared), Some(marked)) = (&self.content, self.marked) {
            let rows = marked.from.min(marked.to)..=marked.from.max(marked.to);
            let lines = rows
                .flat_map(|ix| prepared.cells(ix))
                .filter_map(|cell| prepared.line(cell))
                .map(|line| &*line.text)
                .collect::<Vec<_>>();
            cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
        }
    }

    fn render_header(&self, target: &Target, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (folder, name) = target.path.rsplit_once('/').unwrap_or(("", &target.path));
        let is_split = session::settings(cx).split_diff;
        let is_diff = matches!(self.content, Content::Diff(_));
        let view = |label: &'static str, view| -> (SharedString, bool, OnPick) {
            let pick =
                cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| this.show_view(view, cx));
            (label.into(), self.view == view, Box::new(pick))
        };
        let columns = |label: &'static str, split| -> (SharedString, bool, OnPick) {
            let pick = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                session::update(cx, |session| session.settings.split_diff = split);
            };
            (label.into(), is_split == split, Box::new(pick))
        };
        let spaces = controls::icon("hide spaces")
            .icon(IconName::Pilcrow)
            .selected(self.hides_spaces)
            .tooltip_with_action(
                if self.hides_spaces {
                    "Show changes of spaces"
                } else {
                    "Hide changes of spaces"
                },
                &ToggleSpaces,
                Some(if self.is_browsing {
                    explorer::KEYS
                } else {
                    LIST
                }),
            )
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleSpaces), cx));
        if self.is_browsing {
            let about = match &self.content {
                Content::Text(text) => {
                    let lines = text.lines.len();
                    let word = if lines == 1 { "line" } else { "lines" };
                    let place = if text.is_large { ", Git LFS" } else { "" };
                    Some(format!(
                        "{lines} {word}, {}{place}",
                        explorer::bytes(text.size)
                    ))
                }
                Content::Picture(_, size) => Some(explorer::bytes(*size)),
                Content::Note(_, size) if *size > 0 => Some(explorer::bytes(*size)),
                _ => None,
            };
            // The name and the views need the room more. `S` works without the buttons.
            let width = self.scroll.viewport_bounds().size.width;
            let is_wide = width == Pixels::ZERO || width >= theme::AUTHOR_FROM;
            let root = self.repository.read(cx).name();
            let view_of = cx.entity();
            let open = move |folder: &str, _: &mut Window, cx: &mut App| {
                let folder = folder.to_owned();
                view_of.update(cx, |_, cx| cx.emit(DiffEvent::OpenFolder(folder)));
            };
            return header(cx)
                .child(explorer::crumbs(root, &target.path, open, cx))
                .children(about.filter(|_| is_wide).map(|about| {
                    div()
                        .flex_none()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(cx.theme().muted_foreground)
                        .child(about)
                }))
                .children(self.diff().map(|diff| render_counts(diff.counts(), cx)))
                .child(div().flex_1())
                .when(is_diff && is_wide, |header| {
                    header.child(spaces).child(controls::segments(
                        [columns("Unified", false), columns("Split", true)],
                        cx,
                    ))
                })
                .child(controls::segments(
                    [
                        view("File", FileView::Content),
                        view("Diff", FileView::Diff),
                        view("Blame", FileView::Blame),
                        view("History", FileView::History),
                    ],
                    cx,
                ))
                .child(
                    controls::icon("save version")
                        .icon(IconName::Download)
                        .tooltip("Save this version of the file as…")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DiffEvent::Save))),
                );
        }
        header(cx)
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
                            .font_semibold()
                            .child(name.to_owned()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(match &target.from {
                                Some(from) => format!("{folder}, was {from}"),
                                None => folder.to_owned(),
                            }),
                    )
                    .children(self.diff().map(|diff| render_counts(diff.counts(), cx))),
            )
            .when(!target.is_conflicted, |header| {
                header.child(controls::segments(
                    [
                        view("Diff", FileView::Diff),
                        view("Blame", FileView::Blame),
                        view("History", FileView::History),
                    ],
                    cx,
                ))
            })
            .when(!target.is_conflicted, |header| {
                // Out of sight in the other views, but in place: the buttons beside must not move.
                let tools = h_flex()
                    .gap_2()
                    .when(!is_diff, gpui_kit::Styled::invisible)
                    .child(
                        controls::icon("previous change")
                            .icon(IconName::ArrowUp)
                            .tooltip_with_action("Previous change", &PreviousChange, Some(LIST))
                            .on_click(cx.listener(|this, _, _, cx| this.go_to_change(false, cx))),
                    )
                    .child(
                        controls::icon("next change")
                            .icon(IconName::ArrowDown)
                            .tooltip_with_action("Next change", &NextChange, Some(LIST))
                            .on_click(cx.listener(|this, _, _, cx| this.go_to_change(true, cx))),
                    )
                    .child(spaces)
                    .child(controls::segments(
                        [columns("Unified", false), columns("Split", true)],
                        cx,
                    ));
                header.child(tools)
            })
            .when(self.is_alone, |header| {
                header.child(
                    controls::icon("show history")
                        .icon(IconName::Minimize2)
                        .tooltip("Show the history")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DiffEvent::MakeRoom))),
                )
            })
    }

    fn render_rows(
        &self,
        prepared: &Rc<Prepared>,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        range
            .filter_map(|ix| {
                let row = prepared.rows.get(ix)?;
                let is_marked = self.marked.is_some_and(|marked| marked.contains(ix));
                let element = match row {
                    Row::Hunk(hunk) => {
                        return Some(self.render_hunk(prepared, ix, *hunk, cx).into_any_element());
                    }
                    Row::Talk(talk) => return self.render_talk(prepared, ix, talk, cx),
                    Row::One(cell) => h_flex()
                        .child(self.render_gutter(prepared, ix, [Some(cell), Some(cell)], cx))
                        .child(self.render_code(prepared, ix, Some(cell), None, cx)),
                    Row::Two(old, new) => {
                        let aside_at = self.aside.at();
                        // Half each, whatever is written in them.
                        let side = || h_flex().flex_none().w_1_2().h_full().overflow_hidden();
                        h_flex()
                            .w_full()
                            .child(
                                side()
                                    .child(self.render_gutter(
                                        prepared,
                                        ix,
                                        [old.as_ref(), None],
                                        cx,
                                    ))
                                    .child(self.render_code(
                                        prepared,
                                        ix,
                                        old.as_ref(),
                                        Some((format!("code old {ix}"), aside_at)),
                                        cx,
                                    )),
                            )
                            .child(
                                side()
                                    .border_l_1()
                                    .border_color(cx.theme().border)
                                    .child(self.render_gutter(
                                        prepared,
                                        ix,
                                        [None, new.as_ref()],
                                        cx,
                                    ))
                                    .child(self.render_code(
                                        prepared,
                                        ix,
                                        new.as_ref(),
                                        Some((format!("code new {ix}"), aside_at)),
                                        cx,
                                    )),
                            )
                    }
                };
                let (is_working, view) = (self.is_working(), cx.entity());
                let remark = self.remark_on_row(ix, cx);
                let (light, aside) = self.entry(ix);
                let element = element
                    .relative()
                    .left(aside)
                    .opacity(light)
                    .id(ix)
                    .min_w_full()
                    .h(theme::code_row_height())
                    .children(
                        self.flash(ix, cx)
                            .map(|light| div().absolute().top_0().left_0().size_full().bg(light)),
                    )
                    .when(is_marked, |row| row.bg(cx.theme().list_active))
                    .children(self.landing_light(ix, cx))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            this.mark(ix, false, window, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            if !this.marked.is_some_and(|marked| marked.contains(ix)) {
                                this.mark(ix, false, window, cx);
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, event, _, cx| {
                        this.drag(ix, event, cx);
                    }))
                    .context_menu(move |menu, _, cx| {
                        Self::with_story(&view, Self::with_links(&view, menu, cx), cx)
                            .when_some(remark.clone(), |menu, remark| {
                                let suggest = view.read(cx).suggest_on_row(ix, cx);
                                menu.menu("Comment on This Line…", Box::new(remark))
                                    .when_some(suggest, |menu, suggest| {
                                        menu.menu("Suggest a Change…", Box::new(suggest))
                                    })
                                    .separator()
                            })
                            .when(is_working, |menu| {
                                menu.menu("Include or Exclude Lines", Box::new(ToggleFile))
                                    .separator()
                            })
                            .menu("Open in Editor", Box::new(OpenInEditor))
                            .menu("Copy Lines", Box::new(CopySelection))
                    });
                Some(element.into_any_element())
            })
            .collect()
    }

    /// How visible line `ix` is, and how far it still has to come from the side.
    fn entry(&self, ix: usize) -> (f32, Pixels) {
        let Some(appeared) = self.appeared.filter(|_| ix < ENTERING) else {
            return (1., Pixels::ZERO);
        };
        #[expect(clippy::cast_possible_truncation, reason = "below ENTERING")]
        let late = motion::LINE_DELAY * ix as u32;
        let passed = appeared.elapsed().saturating_sub(late);
        let part = motion::settle(motion::part(passed, motion::LINE_ENTRY));
        (part, theme::ENTRY * (1. - part))
    }

    /// The light that runs over line `ix` once it has come in.
    fn flash(&self, ix: usize, cx: &App) -> Option<Hsla> {
        let appeared = self.appeared.filter(|_| ix < ENTERING)?;
        if motion::level(cx) != Motion::Wild {
            return None;
        }
        #[expect(clippy::cast_possible_truncation, reason = "below ENTERING")]
        let line = ix as u32;
        let passed = appeared.elapsed().checked_sub(motion::LINE_DELAY * line)?;
        let part = motion::part(passed, FLASH);
        #[expect(clippy::cast_precision_loss, reason = "below ENTERING")]
        let color = theme::light(ix as f32 / 34. + part * 0.2);
        // It gets up quickly and goes slowly.
        let light = (part * 6.).min(1.) * (1. - part);
        (part < 1.).then(|| color.opacity(0.16 * light))
    }

    fn render_hunk(
        &self,
        prepared: &Rc<Prepared>,
        ix: usize,
        hunk: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let lines = prepared.diff.hunks.get(hunk);
        let first = lines.and_then(|hunk| {
            let line = hunk
                .lines
                .iter()
                .find(|line| line.kind != LineKind::Context);
            line.and_then(|line| line.new.or(line.old))
        });
        let place = lines.map(|hunk| hunk.place.to_string()).unwrap_or_default();
        let changed = lines.map(|hunk| {
            let changed = hunk
                .lines
                .iter()
                .filter(|line| line.kind != LineKind::Context);
            (
                changed.clone().filter(|line| line.is_staged).count(),
                changed.count(),
            )
        });
        let (staged, count) = changed.unwrap_or_default();
        let target = self.target.clone().filter(|_| self.can_stage());
        let hidden = prepared.diff.hidden;
        let hidden = (hunk == 0 && hidden > 0).then(|| {
            let lines = if hidden == 1 { "line" } else { "lines" };
            let hint = if self.is_working() {
                ". Show them to stage single lines"
            } else {
                ""
            };
            format!("{hidden} {lines} with other spaces hidden{hint}")
        });
        h_flex()
            .id(ix)
            .h(theme::code_row_height())
            .min_w_full()
            .px_3()
            .gap_2()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .when_some(target, |row, target| {
                let prepared = prepared.clone();
                row.child(
                    Checkbox::new(SharedString::from(format!("hunk {hunk}")))
                        .xsmall()
                        .checked(staged == count)
                        .indeterminate(staged > 0 && staged < count)
                        .on_click(move |_, window, cx| {
                            let Some(hunk) = prepared.diff.hunks.get(hunk) else {
                                return;
                            };
                            let lines: Vec<_> = hunk.lines.iter().collect();
                            let operation = prepared.stage(&target, &lines, staged < count);
                            if let Some(operation) = operation {
                                window.dispatch_action(Box::new(Perform(operation)), cx);
                            }
                        }),
                )
            })
            .children(first.map(|line| format!("Line {line}")))
            .child(
                div()
                    .font_family(colors.mono_font_family.clone())
                    .child(place),
            )
            .children(hidden)
    }

    fn render_gutter(
        &self,
        prepared: &Prepared,
        ix: usize,
        cells: [Option<&Cell>; 2],
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let lines = cells.map(|cell| cell.and_then(|cell| prepared.line(cell)));
        let line = lines[0].or(lines[1]);
        let kind = line.map_or(LineKind::Context, |line| line.kind);
        let is_unified = cells[0].is_some() && cells[1].is_some();
        let is_split_new = !is_unified && cells[0].is_none();
        let is_working = self.is_working();
        let is_changed = kind != LineKind::Context;
        let will_stage = self
            .marked
            .filter(|marked| is_changed && marked.contains(ix))
            .and_then(|marked| marked.stage);
        let is_staged = will_stage.unwrap_or(line.is_some_and(|line| line.is_staged));
        let number = |number: Option<u32>| {
            div()
                .w(theme::LINE_NUMBER_WIDTH)
                .pr_2()
                .text_right()
                .children(number.map(|number| number.to_string()))
        };
        let id = if is_split_new { "new" } else { "old" };
        let id = SharedString::from(format!("gutter {id} {ix}"));
        let remark = self.remark_on(line, cx);
        h_flex()
            .id(id.clone())
            .test_support()
            .flex_none()
            .h_full()
            .font_family(colors.mono_font_family.clone())
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .border_l_2()
            .border_color(if is_working && is_changed && is_staged {
                colors.primary
            } else {
                colors.transparent
            })
            .when(is_changed, |gutter| {
                gutter.bg(theme::changed(kind == LineKind::Added, false))
            })
            .when_some(remark, |gutter, remark| {
                gutter
                    .relative()
                    .group(id.clone())
                    .cursor_pointer()
                    .child(
                        div()
                            .absolute()
                            .left_1()
                            .text_color(colors.link)
                            .invisible()
                            .group_hover(id, |sign| sign.visible())
                            .child(Icon::new(IconName::MessageSquarePlus).small()),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        window.dispatch_action(Box::new(remark.clone()), cx);
                    })
            })
            .when(self.can_stage() && is_changed, |gutter| {
                gutter
                    .cursor_pointer()
                    .hover(|gutter| gutter.text_color(colors.foreground))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.mark(ix, true, window, cx);
                        }),
                    )
            })
            .when(is_unified || !is_split_new, |gutter| {
                gutter.child(number(line.and_then(|line| line.old)))
            })
            .when(is_unified || is_split_new, |gutter| {
                gutter.child(number(line.and_then(|line| line.new)))
            })
    }

    fn render_blame(
        &self,
        lines: &[BlameLine],
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let colors = cx.theme();
        let language = self
            .target
            .as_ref()
            .and_then(|target| Language::of(&target.path));
        let now = time::now();
        let first = range.start;
        range
            .filter_map(|ix| {
                let line = lines.get(ix)?;
                let before = ix.checked_sub(1).and_then(|ix| lines.get(ix));
                let begins = before.is_none_or(|before| before.id != line.id);
                let id = line.id;
                let code = whole_line(ix);
                let about = h_flex()
                    .id(ix)
                    .flex_none()
                    .w(theme::BLAME_WIDTH)
                    .h_full()
                    .px_3()
                    .gap_2()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    // Also at the top of the screen, or a long block would be without a name.
                    .when(begins || ix == first, |about| match id {
                        Some(_) => about
                            .child(div().w_16().flex_none().child(time::age(line.time, now)))
                            .child(
                                div()
                                    .w_24()
                                    .flex_none()
                                    .truncate()
                                    .child(line.author.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(colors.foreground)
                                    .child(line.summary.clone()),
                            ),
                        None => about.child("Not committed yet"),
                    })
                    .when_some(id, |about, id| {
                        about
                            .cursor_pointer()
                            .hover(|about| about.bg(colors.list_hover))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(DiffEvent::Reveal(id));
                            }))
                    });
                let path = self.shown.as_ref().map(|shown| shown.path.clone());
                let row = h_flex()
                    .id(("blame", ix))
                    .min_w_full()
                    .h(theme::code_row_height())
                    .when(begins && ix > 0, |row| {
                        row.border_t_1().border_color(colors.border)
                    })
                    .child(about)
                    .child(
                        div()
                            .flex_none()
                            .w(theme::LINE_NUMBER_WIDTH)
                            .pr_3()
                            .text_right()
                            .font_family(colors.mono_font_family.clone())
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child((ix + 1).to_string()),
                    )
                    .child(
                        div()
                            .font_family(colors.mono_font_family.clone())
                            .text_size(colors.mono_font_size)
                            .whitespace_nowrap()
                            .child(self.linked(code, &line.text, language, None, cx)),
                    )
                    .context_menu(move |menu, _, _| {
                        let how = OpenHow::Editor {
                            line: u32::try_from(ix + 1).ok(),
                        };
                        menu.when_some(path.clone(), |menu, path| {
                            menu.menu("Open in Editor", Box::new(OpenFile::new(&path, how)))
                        })
                    });
                Some(row.into_any_element())
            })
            .collect()
    }

    fn render_text(
        &self,
        text: &Text,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let colors = cx.theme();
        range
            .filter_map(|ix| {
                let line = text.lines.get(ix)?;
                let is_added = u32::try_from(ix + 1).is_ok_and(|line| self.added.contains(&line));
                let is_marked = self.marked.is_some_and(|marked| marked.contains(ix));
                let view = cx.entity();
                let row = h_flex()
                    .id(ix)
                    .relative()
                    .min_w_full()
                    .h(theme::code_row_height())
                    .font_family(colors.mono_font_family.clone())
                    .when(is_marked, |row| row.bg(colors.list_active))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            this.mark(ix, false, window, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            if !this.marked.is_some_and(|marked| marked.contains(ix)) {
                                this.mark(ix, false, window, cx);
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, event, _, cx| this.drag(ix, event, cx)))
                    .child(
                        div()
                            .flex_none()
                            .h_full()
                            .w(theme::LINE_NUMBER_WIDTH)
                            .pr_2()
                            .text_right()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .border_l_2()
                            .border_color(if is_added {
                                colors.success
                            } else {
                                colors.transparent
                            })
                            .child((ix + 1).to_string()),
                    )
                    .child(
                        div()
                            .pl_2()
                            .pr(theme::CODE_END)
                            .text_size(colors.mono_font_size)
                            .whitespace_nowrap()
                            .child(self.linked(whole_line(ix), line, text.language, None, cx)),
                    )
                    .children(self.landing_light(ix, cx))
                    .context_menu(move |menu, _, cx| {
                        Self::with_story(&view, Self::with_links(&view, menu, cx), cx)
                            .menu("Open in Editor", Box::new(OpenInEditor))
                            .menu("Copy Lines", Box::new(CopySelection))
                    });
                Some(row.into_any_element())
            })
            .collect()
    }

    fn render_versions(
        &self,
        versions: &[FileVersion],
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let colors = cx.theme();
        let now = time::now();
        range
            .filter_map(|ix| {
                let version = versions.get(ix)?;
                let id = version.id;
                let dim = || {
                    div()
                        .flex_none()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                };
                let row = h_flex()
                    .id(ix)
                    .w_full()
                    .h(theme::file_row_height())
                    .px_3()
                    .gap_3()
                    .text_sm()
                    .border_l_2()
                    .border_color(colors.transparent)
                    .map(|row| selected(row, false, cx))
                    .on_click(cx.listener({
                        let path = version.path.clone();
                        move |this, _, _, cx| {
                            cx.emit(if this.is_browsing {
                                DiffEvent::Version(id, path.clone())
                            } else {
                                DiffEvent::Reveal(id)
                            });
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(version.summary.clone()),
                    )
                    .child(dim().w_32().truncate().child(version.author.clone()))
                    .child(dim().w_20().child(time::age(version.time, now)))
                    .child(
                        dim()
                            .font_family(colors.mono_font_family.clone())
                            .child(id.to_hex_with_len(7).to_string()),
                    );
                Some(row.into_any_element())
            })
            .collect()
    }

    fn render_code(
        &self,
        prepared: &Prepared,
        ix: usize,
        cell: Option<&Cell>,
        // In two columns: a name for the text, and how far it is moved to the side.
        column: Option<(String, Pixels)>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let line = cell.and_then(|cell| prepared.line(cell));
        let kind = line.map_or(LineKind::Context, |line| line.kind);
        let (sign, color) = match kind {
            LineKind::Context => ("", colors.muted_foreground),
            LineKind::Added => ("+", colors.success),
            LineKind::Removed => ("−", colors.danger),
        };
        let marked = cell.and_then(|cell| cell.changed.clone());
        h_flex()
            .flex_1()
            .h_full()
            .when(column.is_none(), |code| code.pr(theme::CODE_END))
            .when(column.is_some(), |code| code.min_w_0())
            .font_family(colors.mono_font_family.clone())
            .text_size(colors.mono_font_size)
            .whitespace_nowrap()
            .when(kind != LineKind::Context, |code| {
                code.bg(theme::changed(kind == LineKind::Added, false))
            })
            .when(line.is_none(), |code| code.bg(colors.muted))
            .child(
                div()
                    .flex_none()
                    .w(theme::SIGN_WIDTH)
                    .pl_1()
                    .text_color(color)
                    .child(sign),
            )
            .children(line.map(|line| {
                let code = Code {
                    row: ix,
                    is_left: column
                        .as_ref()
                        .is_some_and(|(id, _)| id.starts_with("code old")),
                    line: line.new.or(line.old).unwrap_or_default(),
                    is_removed: kind == LineKind::Removed,
                };
                let text = self.linked(
                    code,
                    &line.text,
                    prepared.language,
                    marked.map(|range| (range, theme::changed(kind == LineKind::Added, true))),
                    cx,
                );
                match column {
                    None => text.into_any_element(),
                    Some((id, at)) => div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .id(SharedString::from(id))
                                .test_support()
                                .relative()
                                .left(at)
                                .child(text),
                        )
                        .into_any_element(),
                }
            }))
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let note = |text: SharedString| {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .px_6()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text)
                .into_any_element()
        };
        if let Some(failure) = &self.failure {
            return note(failure.clone());
        }
        match &self.content {
            Content::Empty if self.target.is_some() => div().into_any_element(),
            Content::Note(text, _) => note(text.clone()),
            Content::Picture(picture, _) => {
                let muted = cx.theme().muted_foreground;
                v_flex()
                    .size_full()
                    .p_6()
                    .items_center()
                    .justify_center()
                    .child(
                        img(picture.clone())
                            .max_w_full()
                            .max_h_full()
                            .object_fit(ObjectFit::ScaleDown)
                            .with_fallback(move || {
                                div()
                                    .text_sm()
                                    .text_color(muted)
                                    .child("This picture cannot be shown")
                                    .into_any_element()
                            }),
                    )
                    .into_any_element()
            }
            Content::Pictures(pictures) => self.render_pictures(&pictures.clone(), cx),
            Content::Text(text) if text.lines.is_empty() => note("This file is empty".into()),
            Content::Text(text) => {
                let text = text.clone();
                let widest = text.widest;
                uniform_list(
                    "content",
                    text.lines.len(),
                    cx.processor(move |this, range, _, cx| this.render_text(&text, range, cx)),
                )
                .with_width_from_item(Some(widest))
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .track_scroll(&self.scroll)
                .size_full()
                .into_any_element()
            }
            Content::Empty if self.repository.read(cx).awaits_status().is_some() => {
                note(SharedString::default())
            }
            Content::Empty => note("Select a file to see its changes".into()),
            Content::Diff(prepared) if prepared.diff.large().is_some() => {
                let bytes = explorer::bytes;
                note(
                    match prepared.diff.large() {
                        Some((Some(old), Some(new))) => {
                            format!(
                                "Git LFS keeps this file. It was {} and is now {}",
                                bytes(old),
                                bytes(new)
                            )
                        }
                        Some((None, Some(new))) => format!("New in Git LFS, {}", bytes(new)),
                        Some((Some(old), None)) => format!("Deleted from Git LFS, {}", bytes(old)),
                        _ => String::new(),
                    }
                    .into(),
                )
            }
            Content::Diff(prepared) if prepared.diff.is_binary => {
                note("This file is not text, so there are no lines to compare".into())
            }
            Content::Diff(prepared) if prepared.rows.is_empty() && prepared.diff.hidden > 0 => {
                note("Only spaces have changed in this file. Press W to see them".into())
            }
            Content::Diff(prepared) if prepared.rows.is_empty() && self.is_browsing => {
                note("This commit has changed no lines of this file".into())
            }
            Content::Diff(prepared) if prepared.rows.is_empty() => {
                note("The content is the same. Only the name or the mode has changed".into())
            }
            Content::Diff(prepared) => {
                let prepared = prepared.clone();
                let widest = prepared.widest;
                let is_split = prepared.is_split;
                uniform_list(
                    "diff",
                    prepared.rows.len(),
                    cx.processor(move |this, range, _, cx| this.render_rows(&prepared, range, cx)),
                )
                .when(!is_split, |list| {
                    list.with_width_from_item(Some(widest))
                        .with_horizontal_sizing_behavior(
                            ListHorizontalSizingBehavior::Unconstrained,
                        )
                })
                // Sideways the columns are moved by hand, all rows alike.
                .when(is_split, |mut list| {
                    list.style().restrict_scroll_to_axis = Some(true);
                    list
                })
                .track_scroll(&self.scroll)
                .size_full()
                .into_any_element()
            }
            Content::Blame(lines) => {
                let lines = lines.clone();
                let widest = (0..lines.len()).max_by_key(|ix| lines[*ix].text.len());
                uniform_list(
                    "blame",
                    lines.len(),
                    cx.processor(move |this, range, _, cx| this.render_blame(&lines, range, cx)),
                )
                .with_width_from_item(widest)
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .track_scroll(&self.scroll)
                .size_full()
                .into_any_element()
            }
            Content::Story(story) => self.render_story(&story.clone(), cx).into_any_element(),
            Content::History(versions) => {
                let versions = versions.clone();
                uniform_list(
                    "versions",
                    versions.len(),
                    cx.processor(move |this, range, _, cx| {
                        this.render_versions(&versions, range, cx)
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full()
                .into_any_element()
            }
        }
    }
}

enum Read {
    Content(FileContent),
    Diff(FileDiff),
    Pictures(Pictures),
    Blame(Vec<BlameLine>),
    History(Vec<FileVersion>),
    Story(rgit_core::Story),
}

fn whole(content: FileContent, path: &str) -> Content {
    let size = content.size;
    let note = |text: &str| Content::Note(text.to_owned().into(), size);
    match content.body {
        FileBody::Text(lines) => Content::Text(Rc::new(Text {
            widest: (0..lines.len())
                .max_by_key(|ix| lines[*ix].chars().count())
                .unwrap_or(0),
            lines,
            size,
            is_large: content.is_large,
            language: Language::of(path),
        })),
        FileBody::Binary(bytes) => match picture_format(path) {
            Some(format) => Content::Picture(Arc::new(Image::from_bytes(format, bytes)), size),
            None => note("This file is not text. Save it to open it in another program"),
        },
        FileBody::NotHere => note(
            "Git LFS keeps this file and it was not downloaded. Repository, Download Large Files gets it",
        ),
        FileBody::TooBig => {
            note("This file is too big to be shown. Save it to open it in another program")
        }
        FileBody::Link(to) => note(&format!("A link to {to}")),
        FileBody::Module(id) => note(&format!(
            "A submodule: another repository at commit {}",
            id.to_hex_with_len(7)
        )),
        FileBody::Missing => note("This file is not in this commit"),
    }
}

fn picture_format(path: &str) -> Option<ImageFormat> {
    let (_, extension) = path.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::Webp,
        "gif" => ImageFormat::Gif,
        "bmp" => ImageFormat::Bmp,
        "tif" | "tiff" => ImageFormat::Tiff,
        "ico" => ImageFormat::Ico,
        _ => return None,
    })
}

/// Line `ix` of a file that is shown from its beginning.
fn whole_line(ix: usize) -> Code {
    Code {
        row: ix,
        is_left: false,
        line: u32::try_from(ix + 1).unwrap_or(u32::MAX),
        is_removed: false,
    }
}

/// The bar that moves code to the side. It has a place of its own and never covers a line.
pub fn side_bar(handle: &(impl ScrollbarHandle + Clone + 'static)) -> gpui_kit::Div {
    let bar = Scrollbar::horizontal(handle).mode(ScrollbarMode::Always);
    div()
        .relative()
        .flex_none()
        .h(theme::SIDE_BAR_HEIGHT)
        .child(bar.viewport_from_layout())
}

/// A line of code in its colours. `marked` is the part that has changed, and what is behind it.
pub fn colored(
    text: &str,
    language: Option<Language>,
    marked: Option<(Range<usize>, Hsla)>,
) -> StyledText {
    colored_with(text, language, marked, None)
}

/// The same with several places of one colour.
pub fn colored_all(
    text: &str,
    language: Option<Language>,
    marks: &[Range<usize>],
    color: Hsla,
) -> StyledText {
    let marks = marks.iter().map(|range| (range.clone(), color));
    colored_with(text, language, marks, None)
}

/// The same with a word that looks different.
fn colored_with(
    text: &str,
    language: Option<Language>,
    marked: impl IntoIterator<Item = (Range<usize>, Hsla)>,
    link: Option<(Range<usize>, HighlightStyle)>,
) -> StyledText {
    let tokens = language.map(|language| language.tokens(text));
    let tokens = tokens
        .unwrap_or_default()
        .into_iter()
        .map(|(range, token)| {
            let color = Some(theme::code(token));
            (
                range,
                HighlightStyle {
                    color,
                    ..HighlightStyle::default()
                },
            )
        });
    let marked = marked
        .into_iter()
        .filter(|(range, _)| !range.is_empty())
        .map(|(range, color)| {
            let background_color = Some(color);
            (
                range,
                HighlightStyle {
                    background_color,
                    ..HighlightStyle::default()
                },
            )
        });
    let text = SharedString::from(Arc::<str>::from(text));
    StyledText::new(text)
        .with_highlights(combine_highlights(combine_highlights(tokens, marked), link))
}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Before the first one has been read, its name is better than nothing.
        let target = self.shown.clone().or_else(|| self.target.clone());
        if let Some(appeared) = self.appeared {
            #[expect(clippy::cast_possible_truncation, reason = "a small constant")]
            let length = motion::LINE_ENTRY.max(FLASH) + motion::LINE_DELAY * ENTERING as u32;
            if appeared.elapsed() < length {
                window.request_animation_frame();
            } else {
                self.appeared = None;
            }
        }
        self.move_links(window, cx);
        self.curtain.go_on(window);
        self.told.retain(|_, at| at.elapsed() < talk::TELLING);
        if !self.told.is_empty() {
            window.request_animation_frame();
        }
        let is_split = match &self.content {
            Content::Diff(prepared) if prepared.is_split => {
                self.aside.set_text(prepared.length(window, cx));
                true
            }
            _ => false,
        };
        let has_code = matches!(
            self.content,
            Content::Diff(_) | Content::Blame(_) | Content::Text(_)
        );
        v_flex()
            .size_full()
            .min_w_0()
            .key_context(if self.is_browsing {
                explorer::KEYS
            } else {
                LIST
            })
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextChange, _, cx| this.go_to_change(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousChange, _, cx| {
                this.go_to_change(false, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.go_on(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.go_on(false, cx)))
            .on_action(cx.listener(|this, _: &ToggleFile, window, cx| {
                this.toggle_marked(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopySelection, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &GoToDefinition, window, cx| {
                this.follow_pointed(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FindUsages, window, cx| {
                this.follow_pointed(true, window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.release(window, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.marked.is_some_and(|marked| marked.is_held) {
                        this.release(window, cx);
                    }
                }),
            )
            .children(target.as_ref().map(|target| self.render_header(target, cx)))
            .child(
                div()
                    .id("code")
                    .test_support()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .when(is_split, |code| {
                        code.on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                            if this.aside.scroll(event, window) {
                                cx.notify();
                            }
                        }))
                    })
                    .on_mouse_move(cx.listener(|this, event, _, cx| this.moved(event, cx)))
                    .on_scroll(cx.listener(|this, _, _, cx| this.scrolled(cx)))
                    // Before the text hears of it, which tells the name under the mouse.
                    .capture_any_mouse_down(cx.listener(|this, _, _, _| this.forget_asked()))
                    .child(self.render_content(cx))
                    .vertical_scrollbar(&self.scroll),
            )
            .children(self.render_links(cx))
            .when(has_code, |view| {
                view.child(if is_split {
                    side_bar(&self.aside)
                } else {
                    side_bar(&self.scroll)
                })
            })
    }
}
