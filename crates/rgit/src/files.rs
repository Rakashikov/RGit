//! The files of the selected commit, or the next commit and what goes into it.

use std::{
    cell::Cell,
    collections::{BTreeSet, HashSet},
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, ClipboardItem, Context, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels,
    Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TestSupportExt as _, UniformListScrollHandle, Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputState, Textarea, TextareaState},
        menu::{ContextMenuExt as _, PopupMenu},
        resizable::resizable_panel,
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use rgit_core::{
    Change, Comparison, Counts, Details, FileChange, FileStatus, ObjectId, Operation, Overlap,
    Progress, Repo, Side, Since,
};
use rgit_hosting::{Checks, Request};

use crate::{
    actions::{
        Ask, Browse, Commit, CommitAndPush, ExtendNext, ExtendPrevious, FoldItem, LIST, OpenFile,
        OpenPath, Perform, Question, RevealCommit, SelectAllFiles, SelectNext, SelectPrevious,
        ShowFile, SnapshotsOf, SplitChanges, ToggleAllFiles, ToggleFile, UnfoldItem,
    },
    additions::DraggedFiles,
    authors::{self, Person},
    controls,
    diff::{FileView, Target},
    discussion::Discussion,
    doubts::Doubts,
    loading::{self, Shape},
    motion,
    repository::{CONTEXT_LINES, Repository, RepositoryEvent},
    session,
    state::ProjectState,
    theme, time, wording,
};

mod branch;
mod folders;
mod request;

pub use branch::Added;
use folders::{Line, List, Opening};
pub use folders::{List as FileList, guides};
pub use request::{draft_buttons, settle_button};

/// The text of a commit comes in this many rows after its title.
const TEXT_AFTER: usize = 6;
/// Files of a request that can be seen, however much is said about it.
const LEAST: usize = 4;
/// Colleagues that a hint names.
const TOLD: usize = 6;

pub struct FilePanel {
    repository: Entity<Repository>,
    showing: Showing,
    /// What the user has asked for. It is read first and then shown in one go, so that nothing
    /// appears in parts.
    wanted: Showing,
    /// Since when what belongs on the page is awaited. The page has turned already.
    awaited: Option<Instant>,
    details: Option<Details>,
    /// In the order in which they are shown.
    rows: Rc<Vec<Row>>,
    /// What stands in the list of all files and in both parts: files, and folders if they are shown.
    lines: [Rc<Vec<Line>>; 3],
    in_folders: bool,
    closed: BTreeSet<(List, String)>,
    opening: Option<Opening>,
    /// The file whose changes are shown.
    selected: Option<String>,
    /// All selected files, the one on the screen too. Empty while there is only that one.
    marked: HashSet<String>,
    /// Where a selection with Shift begins.
    anchor: Option<String>,
    /// The file that was open when RGit was closed, and the list it was in.
    restored: Option<(Showing, String)>,
    subject: Entity<InputState>,
    body: Entity<TextareaState>,
    amend: bool,
    /// The message of the last commit, as it was put into the fields to amend it.
    amended: Option<String>,
    /// The commit that runs now is followed by a push.
    push_after: bool,
    /// People and templates for the message, and when they were read.
    offers: wording::Offers,
    offered: Option<Instant>,
    /// The author changes first, then this commit is made.
    after_author: Option<(Operation, bool)>,
    /// What goes into the next commit is being looked through.
    inspecting: Option<Task<()>>,
    /// The restored message was meant to amend this commit.
    amending: Option<ObjectId>,
    is_merging: bool,
    /// The message Git suggested. It leaves with the merge, unless it was changed.
    prepared: Option<String>,
    reading: Option<Task<()>>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// Where the selected file was chosen: with half of its changes staged it is in both parts.
    part: Part,
    part_scrolls: [UniformListScrollHandle; 2],
    /// The message is written below the code, not below the files.
    is_composer_apart: bool,
    /// How high the text about the commit is, and how much of it has opened.
    about_height: Rc<Cell<Pixels>>,
    about_open: f32,
    entrance: motion::Entrance<Comparison>,
    drawn: Instant,
    discussion: Entity<Discussion>,
    _subscriptions: [Subscription; 5],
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
        news: Option<Box<News>>,
        /// Only what came after the last look is shown.
        is_only_new: bool,
    },
    /// What a branch of a stack adds to the one below it.
    Branch(Box<Added>),
}

/// What has come to a pull request since the user has looked at it.
#[derive(Clone, Debug, PartialEq)]
pub struct News {
    pub seen_at: i64,
    /// `None` when the version of that time is not on this computer any more.
    pub since: Option<Since>,
}

impl Showing {
    fn since(&self) -> Option<&Since> {
        match self {
            Self::Request {
                news: Some(news),
                is_only_new: true,
                ..
            } => news.since.as_ref(),
            _ => None,
        }
    }

    pub fn comparison(&self) -> Comparison {
        if let Some(since) = self.since() {
            return since.comparison();
        }
        match self {
            Self::Working => Comparison::Working,
            Self::Commit(id) => Comparison::Commit(*id),
            Self::Between { from, to } => Comparison::Between(from.0, to.0),
            Self::Request { base, head, .. } => Comparison::Between(*base, *head),
            Self::Branch(added) => Comparison::Between(added.base, added.head),
        }
    }
}

pub enum FilesEvent {
    /// Show this file, or nothing.
    Selected(Option<Target>),
    /// Go to this commit in the history.
    Reveal(ObjectId),
    /// Go to this thread in the file that was just selected.
    Discuss(String),
    /// Make this commit.
    Commit(Operation),
    /// Ask first: something in it looks like an accident.
    Doubt(Doubts),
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

/// The two lists on the page with the uncommitted changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Unstaged,
    Staged,
}

impl Part {
    const ALL: [Self; 2] = [Self::Unstaged, Self::Staged];

    fn has(self, row: &Row) -> bool {
        match self {
            Self::Unstaged => row.staged != Staged::Yes,
            Self::Staged => row.staged != Staged::No,
        }
    }

    /// The file as this list sees it: what can be done here is the way to the other one.
    fn view(self, row: &Row) -> Row {
        Row {
            staged: match self {
                Self::Unstaged => Staged::No,
                Self::Staged => Staged::Yes,
            },
            ..row.clone()
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Unstaged => "unstaged",
            Self::Staged => "staged",
        }
    }
}

impl Row {
    fn working(file: &FileStatus) -> Self {
        Self {
            path: file.name(),
            // The source of a copy is a file of its own, with changes of its own.
            from: file
                .from
                .as_ref()
                .filter(|_| [file.staged, file.unstaged].contains(&Some(Change::Renamed)))
                .map(ToString::to_string),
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
        discussion: Entity<Discussion>,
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
                this.restore_amend(cx);
                this.prepare_message(window, cx);
            }),
            cx.subscribe_in(&repository, window, |this, _, event, window, cx| {
                this.performed(event, window, cx);
            }),
            cx.observe(&subject, |_, _, cx| cx.notify()),
            cx.observe(&discussion, |_, _, cx| cx.notify()),
            cx.observe_global::<session::Session>(Self::settings_changed),
        ];
        let mut this = Self {
            repository,
            showing: Showing::Working,
            wanted: Showing::Working,
            awaited: None,
            details: None,
            rows: Rc::default(),
            lines: Default::default(),
            in_folders: session::settings(cx).files_in_folders,
            closed: BTreeSet::new(),
            opening: None,
            selected: None,
            marked: HashSet::new(),
            anchor: None,
            restored: None,
            amending: None,
            subject,
            body,
            amend: false,
            amended: None,
            push_after: false,
            offers: wording::Offers::default(),
            offered: None,
            after_author: None,
            inspecting: None,
            is_merging: false,
            prepared: None,
            reading: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            part: Part::Unstaged,
            part_scrolls: Default::default(),
            is_composer_apart: false,
            about_height: Rc::default(),
            about_open: 0.,
            entrance: motion::Entrance::default(),
            drawn: Instant::now(),
            discussion,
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

    pub fn set_composer_apart(&mut self, is_apart: bool) {
        self.is_composer_apart = is_apart;
    }

    /// Staged and unstaged files stand in lists of their own.
    fn is_parted(&self, cx: &App) -> bool {
        self.showing == Showing::Working && session::settings(cx).separate_changes
    }

    /// The rows of one part.
    pub fn listed(&self, part: Part) -> Vec<usize> {
        let rows = self.rows.iter().enumerate();
        rows.filter(|(_, row)| part.has(row))
            .map(|(ix, _)| ix)
            .collect()
    }

    /// The part in which the selected file is marked.
    pub fn selected_part(&self) -> Option<Part> {
        let row = self.rows.get(self.selected_ix()?)?;
        [self.part, Part::Unstaged, Part::Staged]
            .into_iter()
            .find(|part| part.has(row))
    }

    fn select_in(&mut self, part: Part, ix: usize, cx: &mut Context<Self>) {
        self.part = part;
        self.select(ix, cx);
        self.scroll_to(Some(part), ix);
    }

    pub fn show(&mut self, showing: Showing, cx: &mut Context<Self>) {
        if self.wanted == showing {
            return;
        }
        // Only the words above the files are different, such as the number of its request.
        if self.reading.is_none()
            && matches!(
                (&self.showing, &showing),
                (Showing::Branch(_), Showing::Branch(_))
            )
            && self.showing.comparison() == showing.comparison()
        {
            self.showing = showing.clone();
            self.wanted = showing;
            return cx.notify();
        }
        self.restored.take_if(|(list, _)| *list != showing);
        self.wanted = showing.clone();
        self.reading = None;
        self.awaited = None;
        if showing == Showing::Working {
            if self.showing == showing {
                return;
            }
            self.showing = showing;
            self.details = None;
            self.about_open = 0.;
            self.selected = None;
            self.repository_changed(cx);
            // Even with the same files these are other lists.
            self.lay_out();
            self.select_first(cx);
            return;
        }
        let comparison = showing.comparison();
        // Usually it was read before anybody came here.
        if let Comparison::Commit(id) = comparison
            && let Some(content) = self.repository.read(cx).content(id).cloned()
        {
            let details = Some(content.details.clone());
            return self.fill(showing, details, content.changes.clone(), cx);
        }
        // Another page answers the click at once. In a list the last commit stays until then.
        if self.showing == Showing::Working && session::settings(cx).separate_changes {
            self.fill_later(showing.clone(), cx);
        }
        // It comes with the commits around it, see `content_read`.
        if !matches!(comparison, Comparison::Commit(id) if self.repository.read(cx).is_content_coming(id))
        {
            self.read_alone(showing, cx);
        }
    }

    /// Commits have arrived, and maybe the one that is waited for.
    fn content_read(&mut self, cx: &mut Context<Self>) {
        let Showing::Commit(id) = self.wanted else {
            return;
        };
        if (self.showing == self.wanted && self.awaited.is_none()) || self.reading.is_some() {
            return;
        }
        let repository = self.repository.read(cx);
        if let Some(content) = repository.content(id).cloned() {
            let details = Some(content.details.clone());
            self.fill(self.wanted.clone(), details, content.changes.clone(), cx);
        } else if !repository.is_content_coming(id) {
            self.read_alone(self.wanted.clone(), cx);
        }
    }

    fn read_alone(&mut self, showing: Showing, cx: &mut Context<Self>) {
        let comparison = showing.comparison();
        let read = self.repository.read(cx).read(
            move |repo| {
                let Comparison::Commit(id) = comparison else {
                    return Ok((None, None, repo.changes(comparison)?));
                };
                if let Some(content) = repo.contents(&[id], CONTEXT_LINES)?.read.pop() {
                    let (details, changes) = (content.details.clone(), content.changes.clone());
                    return Ok((Some(content), Some(details), changes));
                }
                Ok((None, Some(repo.details(id)?), repo.changes(comparison)?))
            },
            cx,
        );
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                let (content, details, changes) = result.unwrap_or_else(|error| {
                    tracing::warn!(%error, "could not read the commit");
                    (None, None, Vec::new())
                });
                if let Some(content) = content {
                    this.repository
                        .update(cx, |repository, _| repository.keep_content(content));
                }
                this.fill(showing, details, changes, cx);
            });
        }));
    }

    /// Shows an empty list in place of the uncommitted files, until the right one is there.
    fn fill_later(&mut self, showing: Showing, cx: &mut Context<Self>) {
        self.showing = showing;
        self.awaited = Some(Instant::now());
        self.details = None;
        self.rows = Rc::default();
        self.lay_out();
        self.selected = None;
        self.marked.clear();
        self.anchor = None;
        self.announce(cx);
    }

    fn fill(
        &mut self,
        showing: Showing,
        details: Option<Details>,
        changes: Vec<FileChange>,
        cx: &mut Context<Self>,
    ) {
        self.showing = showing;
        self.awaited = None;
        self.details = details;
        // Another commit has other folders. Those of the uncommitted files stay as they are.
        self.closed.retain(|(list, _)| *list != List::Commit);
        let mut rows: Vec<_> = changes.into_iter().map(Row::committed).collect();
        folders::arrange(&mut rows, self.in_folders, false);
        self.rows = Rc::new(rows);
        self.lay_out();
        self.select_first(cx);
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
        folders::arrange(&mut rows, self.in_folders, true);
        // `git rm --cached` reports a file twice: deleted, and new.
        rows.dedup_by(|a, b| a.path == b.path);
        if *self.rows == rows {
            return;
        }
        let was_at = self.selected_ix();
        // A file on its way to the other part. The next one takes its turn, unless single lines
        // were staged: then the user is still busy with this file.
        let left = self
            .selected_part()
            .filter(|_| self.is_parted(cx))
            .filter(|_| {
                let path = self.selected.as_deref().unwrap_or_default();
                self.repository.read(cx).pending(path).is_some()
            })
            .and_then(|part| {
                let listed = self.listed(part);
                let is_first = |ix: &usize| {
                    let row = self.rows.get(*ix);
                    row.is_some_and(|row| self.is_marked(&row.path))
                };
                Some((part, listed.iter().position(is_first)?))
            });
        let is_conflicted = |rows: &[Row], ix: usize| rows.get(ix).is_some_and(Row::is_conflicted);
        let was_conflicted = was_at.is_some_and(|ix| is_conflicted(&self.rows, ix));
        self.rows = Rc::new(rows);
        self.lay_out();
        // What left the list is no longer selected.
        let part = self.current_part(cx);
        let here = self
            .rows
            .iter()
            .filter(|row| part.is_none_or(|part| part.has(row)));
        let here: HashSet<_> = here.map(|row| row.path.as_str()).collect();
        self.marked.retain(|path| here.contains(path.as_str()));
        if self.marked.len() < 2 {
            self.marked.clear();
        }
        let is_resolved = self
            .selected_ix()
            .is_some_and(|ix| was_conflicted && !is_conflicted(&self.rows, ix));
        // One conflict less: on to the next one.
        if is_resolved && self.conflict_count() > 0 {
            return self.select_first(cx);
        }
        if let Some((part, at)) = left
            && self.selected_part().is_some_and(|now| now != part)
        {
            let listed = self.listed(part);
            if let Some(next) = listed.get(at).or(listed.last()) {
                return self.select_in(part, *next, cx);
            }
        }
        if self.selected_ix().is_none() && !self.restore_file(cx) {
            // The file was committed or discarded: go on with the one that took its place.
            let next = was_at.map(|ix| ix.min(self.rows.len().saturating_sub(1)));
            self.select(next.unwrap_or(0), cx);
        } else if !is_pending {
            self.announce(cx);
        }
    }

    fn performed(&mut self, event: &RepositoryEvent, window: &mut Window, cx: &mut Context<Self>) {
        if *event == RepositoryEvent::ContentRead {
            return self.content_read(cx);
        }
        if *event == RepositoryEvent::HistoryReplaced {
            self.read_offers(cx);
        }
        let RepositoryEvent::Performed { operation, .. } = event else {
            if matches!(
                event,
                RepositoryEvent::Failed { .. } | RepositoryEvent::Paused { .. }
            ) {
                self.push_after = false;
                self.after_author = None;
            }
            return;
        };
        if matches!(**operation, Operation::SetAuthor { .. })
            && let Some((commit, push)) = self.after_author.take()
        {
            return self.send(commit, push, cx);
        }
        if matches!(
            **operation,
            Operation::Commit { .. } | Operation::Continue(_)
        ) {
            self.amend = false;
            self.amended = None;
            // While hooks run there is time to begin the next message. That one stays.
            let is_next = match &**operation {
                Operation::Commit { message, .. } => *message != self.message(cx),
                _ => false,
            };
            if !is_next {
                self.write_message("", window, cx);
            }
            if std::mem::take(&mut self.push_after) {
                cx.emit(FilesEvent::Push);
            }
        }
    }

    fn read_offers(&mut self, cx: &mut Context<Self>) {
        // They hardly change, and Git has to look through many commits for them.
        const FRESH: Duration = Duration::from_secs(600);
        if self.offered.is_some_and(|at| at.elapsed() < FRESH) {
            return;
        }
        self.offered = Some(Instant::now());
        let look = |repo: &Repo| Ok((repo.colleagues()?, repo.message_template()));
        let read = self.repository.read(cx).read(look, cx);
        cx.spawn(async move |this, cx| {
            let Ok((people, template)) = read.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.offers = wording::Offers {
                    people: people.into(),
                    template: template.map(Into::into),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn fields(&self) -> wording::Fields {
        wording::Fields {
            subject: self.subject.clone(),
            body: self.body.clone(),
        }
    }

    /// Whether this file is among the changed ones.
    pub fn has(&self, path: &str) -> bool {
        self.rows.iter().any(|row| row.path == path)
    }

    fn selected_ix(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows.iter().position(|row| row.path == *selected)
    }

    fn select_first(&mut self, cx: &mut Context<Self>) {
        if self.restore_file(cx) {
            return;
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        // Conflicts have to be settled before anything else.
        let first = |part: Option<Part>| {
            let list = self.list(part);
            let is_conflicted = |ix: &usize| self.rows.get(*ix).is_some_and(Row::is_conflicted);
            let conflict = list.iter().copied().find(is_conflicted);
            let seen = conflict.or_else(|| self.in_sight(part).next());
            seen.or(list.first().copied())
        };
        if self.is_parted(cx)
            && let Some(ix) = first(Some(Part::Unstaged))
        {
            return self.select_in(Part::Unstaged, ix, cx);
        }
        let ix = first(None).unwrap_or(0);
        self.select(ix, cx);
        if ix > 0 {
            self.scroll_to(None, ix);
        }
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = self.rows.get(ix).map(|row| row.path.clone());
        self.marked.clear();
        self.anchor.clone_from(&self.selected);
        self.announce(cx);
    }

    pub fn select_path(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(ix) = self.rows.iter().position(|row| row.path == path) {
            self.select(ix, cx);
            let part = self.current_part(cx);
            self.open_around(part, path);
            self.scroll_to(part, ix);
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
        // Both parts are one way for the arrow keys.
        let lists = if self.is_parted(cx) {
            Part::ALL.map(Some).to_vec()
        } else {
            vec![None]
        };
        let places = lists.into_iter();
        let places = places.flat_map(|part| self.in_sight(part).map(move |ix| (part, ix)));
        let places: Vec<_> = places.collect();
        let now = self.selected_ix().map(|ix| (self.current_part(cx), ix));
        let at = places.iter().position(|place| Some(*place) == now);
        let at = match (at, now) {
            (Some(at), _) => at.saturating_add_signed(delta),
            // It is in a closed folder: go on from there.
            (None, Some((part, ix))) => {
                let order = |part: Option<Part>| part.map_or(0, |part| part as usize);
                let now = (order(part), ix);
                let next = places.partition_point(|(part, ix)| (order(*part), *ix) < now);
                if delta > 0 {
                    next
                } else {
                    next.saturating_sub(1)
                }
            }
            (None, None) => 0,
        };
        if let Some((part, ix)) = places.get(at).or(places.last()) {
            self.select_only(*part, *ix, cx);
            self.scroll_to(*part, *ix);
        }
    }

    /// The part whose list has the selection. `None` when all files stand in one list.
    fn current_part(&self, cx: &App) -> Option<Part> {
        self.selected_part().filter(|_| self.is_parted(cx))
    }

    /// The rows of a list, in their order.
    fn list(&self, part: Option<Part>) -> Vec<usize> {
        match part {
            Some(part) => self.listed(part),
            None => (0..self.rows.len()).collect(),
        }
    }

    /// Selects one row, in whichever list it is.
    fn select_only(&mut self, part: Option<Part>, ix: usize, cx: &mut Context<Self>) {
        match part {
            Some(part) => self.select_in(part, ix, cx),
            None => self.select(ix, cx),
        }
    }

    /// Selects everything between the row chosen first and this one.
    fn select_through(&mut self, part: Option<Part>, ix: usize, cx: &mut Context<Self>) {
        let list = self.list(part);
        let place = |path: &str| {
            let is_it = |ix: &usize| self.rows.get(*ix).is_some_and(|row| row.path == path);
            list.iter().position(is_it)
        };
        let from = self.anchor.as_deref().and_then(place);
        let to = list.iter().position(|row| *row == ix);
        let (Some(from), Some(to), true) = (from, to, part == self.current_part(cx)) else {
            return self.select_only(part, ix, cx);
        };
        let between = list.get(from.min(to)..=from.max(to)).unwrap_or_default();
        let paths = between.iter().filter_map(|ix| self.rows.get(*ix));
        self.marked = paths.map(|row| row.path.clone()).collect();
        self.lead(part, ix, cx);
    }

    /// Adds one row to the selection, or takes it out.
    fn select_also(&mut self, part: Option<Part>, ix: usize, cx: &mut Context<Self>) {
        let Some(path) = self.rows.get(ix).map(|row| row.path.clone()) else {
            return;
        };
        if part != self.current_part(cx) || self.selected.is_none() {
            return self.select_only(part, ix, cx);
        }
        self.marked.extend(self.selected.clone());
        if !self.marked.remove(&path) {
            self.marked.insert(path.clone());
            self.anchor = Some(path);
            return self.lead(part, ix, cx);
        }
        // The file on the screen was taken out: another one of the selection is shown.
        if self.selected.as_ref() == Some(&path) {
            let is_marked = |ix: &usize| {
                let row = self.rows.get(*ix);
                row.is_some_and(|row| self.marked.contains(&row.path))
            };
            match self.list(part).into_iter().find(is_marked) {
                Some(next) => self.lead(part, next, cx),
                None => return self.select_only(part, ix, cx),
            }
        }
        self.anchor.clone_from(&self.selected);
        if self.marked.len() < 2 {
            self.marked.clear();
        }
        cx.notify();
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        let rows = self.list(self.current_part(cx)).into_iter();
        let paths = rows.filter_map(|ix| self.rows.get(ix));
        self.marked = paths.map(|row| row.path.clone()).collect();
        cx.notify();
    }

    /// Shows the changes of a row and leaves the others selected.
    fn lead(&mut self, part: Option<Part>, ix: usize, cx: &mut Context<Self>) {
        let (marked, anchor) = (std::mem::take(&mut self.marked), self.anchor.take());
        self.select_only(part, ix, cx);
        (self.marked, self.anchor) = (marked, anchor);
    }

    /// Shift and an arrow key: the selection grows or shrinks by a row.
    fn extend_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let part = self.current_part(cx);
        let list = self.list(part);
        let now = self.selected_ix();
        let at = list.iter().position(|ix| Some(*ix) == now);
        let next = at.and_then(|at| list.get(at.checked_add_signed(delta)?));
        if let Some(ix) = next {
            let ix = *ix;
            self.select_through(part, ix, cx);
            if let Some(path) = self.selected.clone() {
                self.open_around(part, &path);
            }
            self.scroll_to(part, ix);
        }
    }

    pub fn is_marked(&self, path: &str) -> bool {
        self.selected.as_deref() == Some(path) || self.marked.contains(path)
    }

    /// The selected files of a list, if there are several.
    fn batch(&self, part: Option<Part>, cx: &App) -> Option<Vec<Row>> {
        if self.marked.len() < 2 || part != self.current_part(cx) {
            return None;
        }
        let rows = self.list(part).into_iter();
        let rows = rows.filter_map(|ix| self.rows.get(ix));
        let rows = rows.filter(|row| self.marked.contains(&row.path));
        Some(rows.cloned().collect())
    }

    /// Stages or unstages a file, and with it the others if it is one of several selected.
    fn toggle(&self, part: Option<Part>, path: &str, window: &mut Window, cx: &mut App) {
        let batch = self.batch(part, cx).filter(|_| self.is_marked(path));
        let rows = batch.unwrap_or_else(|| {
            let row = self.rows.iter().find(|row| row.path == path);
            row.cloned().into_iter().collect()
        });
        if let Some(operation) = moving(part, &rows) {
            window.dispatch_action(Box::new(Perform(operation)), cx);
        }
    }

    fn toggle_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.showing == Showing::Working
            && let Some(path) = self.selected.clone()
        {
            self.toggle(self.current_part(cx), &path, window, cx);
        }
    }

    /// Everything in the list that has the selection.
    fn toggle_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.showing != Showing::Working {
            return;
        }
        let part = self.current_part(cx);
        let rows = self.list(part).into_iter();
        let rows: Vec<_> = rows.filter_map(|ix| self.rows.get(ix).cloned()).collect();
        if let Some(operation) = moving(part, &rows) {
            window.dispatch_action(Box::new(Perform(operation)), cx);
        }
    }

    /// Notes the open file, and a message that is not in any commit yet.
    pub fn keep_in(&self, state: &mut ProjectState, cx: &App) {
        let restored = self.restored.as_ref().map(|(_, path)| path);
        state.file = restored.or(self.selected.as_ref()).cloned();
        let closed = self.closed.iter();
        let closed = closed.filter(|(list, _)| *list != List::Commit);
        state.closed_folders = closed.cloned().collect();
        let message = Some(self.message(cx)).filter(|message| !message.is_empty());
        // What Git has written comes from Git again.
        if message.is_none() || message == self.prepared || message == self.amended {
            return;
        }
        state.subject = self.subject.read(cx).value().to_string();
        state.body = self.body.read(cx).value().to_string();
        let refs = self.repository.read(cx).refs();
        let head = refs.and_then(|refs| refs.head.id());
        let amends = self.amending.or(head.filter(|_| self.amend));
        state.amends = amends.map(|id| id.to_string());
    }

    pub fn restore(
        &mut self,
        state: &ProjectState,
        showing: Showing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.restored = state.file.clone().map(|path| (showing, path));
        self.closed.extend(state.closed_folders.iter().cloned());
        self.lay_out();
        self.amending = state.amends.as_ref().and_then(|id| id.parse().ok());
        let (subject, body) = (state.subject.clone(), state.body.clone());
        self.subject
            .update(cx, |input, cx| input.set_value(subject, window, cx));
        self.body
            .update(cx, |input, cx| input.set_value(body, window, cx));
    }

    /// Goes back to the file from the last time, once its list is there.
    fn restore_file(&mut self, cx: &mut Context<Self>) -> bool {
        let is_here = |(list, _): &mut (Showing, String)| *list == self.showing;
        if self.rows.is_empty() {
            return false;
        }
        let Some((_, path)) = self.restored.take_if(is_here) else {
            return false;
        };
        let Some(ix) = self.rows.iter().position(|row| row.path == path) else {
            return false;
        };
        let part = self.rows.get(ix).and_then(|row| {
            let mut parts = [Part::Unstaged, Part::Staged].into_iter();
            parts.find(|part| part.has(row))
        });
        match part.filter(|_| self.is_parted(cx)) {
            Some(part) => self.select_in(part, ix, cx),
            None => self.select_path(&path, cx),
        }
        true
    }

    /// Only the same commit can be amended with the message from the last time.
    fn restore_amend(&mut self, cx: &App) {
        if self.amending.is_some()
            && let Some(refs) = self.repository.read(cx).refs()
        {
            self.amend |= self.amending.take() == refs.head.id();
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
            // One press is enough, however long it takes.
            Some(_) if self.inspecting.is_some() => {}
            Some(operation) => self.inspect(operation, push, cx),
            None => self.subject.update(cx, |input, cx| input.focus(window, cx)),
        }
    }

    /// Looks for accidents in a commit, and makes it when there are none.
    pub fn inspect(&mut self, operation: Operation, push: bool, cx: &mut Context<Self>) {
        let settings = session::settings(cx);
        let (inspects, rules) = (settings.inspects, settings.rules);
        let repository = self.repository.read(cx);
        if self.inspecting.is_some() {
            return;
        }
        let only: Option<HashSet<String>> = match &operation {
            Operation::Split { portions } => {
                let shares = portions.iter().flat_map(|portion| &portion.shares);
                Some(shares.map(|share| share.path.clone()).collect())
            }
            _ => None,
        };
        let (all, amend) = match operation {
            Operation::Commit { all, amend, .. } => (all, amend),
            Operation::Split { .. } => (true, false),
            _ => (false, false),
        };
        let expected = authors::expected(
            repository.identity(),
            repository.remotes(),
            repository.path(),
            cx,
        );
        // An amended commit keeps its author.
        let expected = expected.filter(|_| !amend);
        let now = repository.identity().email.clone();
        if !inspects && expected.is_none() {
            return self.send(operation, push, cx);
        }
        let look = move |repo: &Repo| {
            if inspects {
                let mut found = repo.inspect(all, rules)?;
                if let Some(only) = &only {
                    found.retain(|one| only.contains(&one.path));
                }
                Ok(found)
            } else {
                Ok(Vec::new())
            }
        };
        let found = repository.read(look, cx);
        self.inspecting = Some(cx.spawn(async move |this, cx| {
            let found = found.await.unwrap_or_else(|error| {
                // No reason to keep anybody from committing.
                tracing::warn!(%error, "could not look through the commit");
                Vec::new()
            });
            let _ = this.update(cx, |this, cx| {
                this.inspecting = None;
                if found.is_empty() && expected.is_none() {
                    this.send(operation, push, cx);
                } else {
                    cx.emit(FilesEvent::Doubt(Doubts {
                        operation,
                        push,
                        found,
                        expected,
                        now: now.unwrap_or_default(),
                    }));
                }
            });
        }));
    }

    /// Commits under another name from now on, beginning with this commit.
    pub fn send_as(
        &mut self,
        author: &Person,
        operation: Operation,
        push: bool,
        cx: &mut Context<Self>,
    ) {
        self.after_author = Some((operation, push));
        cx.emit(FilesEvent::Commit(author.set()));
    }

    pub fn send(&mut self, operation: Operation, push: bool, cx: &mut Context<Self>) {
        self.push_after = push;
        cx.emit(FilesEvent::Commit(operation));
    }

    fn set_amend(&mut self, amend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = amend;
        cx.notify();
        if !amend {
            // Its message belongs to the last commit and not to a new one.
            if self.amended.take() == Some(self.message(cx)) {
                self.write_message("", window, cx);
            }
            return;
        }
        let head = self
            .repository
            .read(cx)
            .refs()
            .and_then(|refs| refs.head.id());
        if let (true, Some(head)) = (self.message(cx).is_empty(), head) {
            let read = self
                .repository
                .read(cx)
                .read(move |repo| repo.details(head), cx);
            cx.spawn_in(window, async move |this, cx| {
                let details = read.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    // Something may have been typed, or the box cleared, in the meantime.
                    if let (Ok(details), true, true) =
                        (details, this.amend, this.message(cx).is_empty())
                    {
                        let message = format!("{}\n\n{}", details.subject, details.body);
                        this.write_message(&message, window, cx);
                        this.amended = Some(this.message(cx));
                    }
                });
            })
            .detach();
        }
    }

    fn render_rows(
        &self,
        part: Option<Part>,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let batch: Option<Rc<[Row]>> = self.batch(part, cx).map(Into::into);
        let several: Option<Rc<[String]>> = batch
            .as_ref()
            .map(|rows| movable(rows).flat_map(Row::paths).collect());
        let lines = self.lines(part).clone();
        let selected_part = self.selected_part();
        let is_working = self.showing == Showing::Working;
        let is_paused = self.repository.read(cx).progress().is_some();
        let at = match &self.showing {
            Showing::Commit(id) => Some(*id),
            _ => None,
        };
        let colors = cx.theme();
        range
            .filter_map(|line| {
                let (ix, depth) = match lines.get(line)? {
                    Line::File { ix, depth } => (*ix, *depth),
                    Line::Folder(folder) => {
                        return Some(self.render_folder(part, line, folder, cx));
                    }
                };
                let row = self.rows.get(ix)?;
                let light = self.light(part, line, &row.path);
                let viewed = part.map(|part| part.view(row));
                let row = viewed.as_ref().unwrap_or(row);
                let is_selected =
                    self.is_marked(&row.path) && (part.is_none() || part == selected_part);
                let (name, folder) = row.name();
                // The folder stands above the file already. Where it came from does not.
                let about = match &row.from {
                    Some(from) if self.in_folders => format!("from {from}"),
                    _ if self.in_folders => String::new(),
                    _ => folder.to_owned(),
                };
                let (letter, color) = letter(row.change, cx);
                let path = row.path.clone();
                let batch = batch.clone().filter(|_| is_selected);
                let several = several.clone().filter(|_| is_selected);
                let element = h_flex()
                    .id(SharedString::from(match part {
                        Some(part) => format!("{} {}", part.name(), row.path),
                        None => row.path.clone(),
                    }))
                    .test_support()
                    .w_full()
                    .h(theme::file_row_height())
                    .pl_2p5()
                    .pr_3()
                    .gap_2()
                    .text_sm()
                    .border_l_2()
                    .border_color(colors.transparent)
                    .map(|element| selected(element, is_selected, cx))
                    .on_click(cx.listener({
                        let path = path.clone();
                        move |this, event: &ClickEvent, window, cx| {
                            this.focus.focus(window, cx);
                            let keys = event.modifiers();
                            if keys.shift {
                                this.select_through(part, ix, cx);
                            } else if keys.secondary(cx) {
                                this.select_also(part, ix, cx);
                            } else if part.is_some() && event.click_count() == 2 {
                                this.toggle(part, &path, window, cx);
                            } else {
                                this.select_only(part, ix, cx);
                            }
                        }
                    }))
                    // The menu is about what is selected, so the row under it is.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, window, cx| {
                            this.focus.focus(window, cx);
                            if !is_selected {
                                this.select_only(part, ix, cx);
                            }
                        }),
                    )
                    .when(
                        is_working && !is_paused && !row.is_conflicted(),
                        |element| {
                            let dragged = DraggedFiles {
                                label: match &batch {
                                    Some(rows) => files(movable(rows).count()).into(),
                                    None => SharedString::from(name.to_owned()),
                                },
                                paths: several.unwrap_or_else(|| row.paths().into()),
                            };
                            element
                                .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                        },
                    )
                    .when(
                        is_working && part.is_none() && !row.is_conflicted(),
                        |element| {
                            element.child(
                                Checkbox::new(SharedString::from(format!("stage {}", row.path)))
                                    .checked(row.staged == Staged::Yes)
                                    .indeterminate(row.staged == Staged::Partly)
                                    .on_click(cx.listener({
                                        let path = path.clone();
                                        move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.toggle(None, &path, window, cx);
                                        }
                                    })),
                            )
                        },
                    )
                    .when(self.in_folders, |element| {
                        // As far in as the names of the folders beside it.
                        element.child(
                            h_flex()
                                .flex_none()
                                .h_full()
                                .children(guides(depth, cx))
                                .child(div().w(theme::TREE_INDENT)),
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
                                    .child(about),
                            ),
                    )
                    .when(is_working, |element| {
                        element.children(self.render_overlaps(part, &row.path, cx))
                    })
                    .children(self.render_remarks(&row.path, cx))
                    .children(row.counts.map(|counts| render_counts(counts, cx)))
                    .when_some(part.filter(|_| !row.is_conflicted()), |element, part| {
                        let (icon, name) = match part {
                            Part::Unstaged => (IconName::Plus, "Stage"),
                            Part::Staged => (IconName::Minus, "Unstage"),
                        };
                        element.child(
                            Button::new(SharedString::from(format!("{name} {}", row.path)))
                                .ghost()
                                .xsmall()
                                .icon(icon)
                                .tooltip(match &batch {
                                    Some(rows) => {
                                        format!("{name} {}", files(movable(rows).count()))
                                    }
                                    None => name.to_owned(),
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    // The next file slides under the mouse. A second click is for
                                    // that one, not a double click on the row.
                                    cx.stop_propagation();
                                    this.toggle(Some(part), &path, window, cx);
                                })),
                        )
                    });
                let element = element
                    .relative()
                    .left(theme::ENTRY * (light - 1.))
                    .opacity(light);
                Some(match batch {
                    Some(rows) => {
                        batch_menu(element, part, rows, is_working, is_paused).into_any_element()
                    }
                    None => {
                        let overlaps = self.repository.read(cx).overlaps(&row.path);
                        let theirs = overlaps.first().filter(|_| is_working);
                        let theirs = theirs.map(|one| (one.touch.id, one.touch.author.clone()));
                        let mut modules = self.repository.read(cx).modules().iter();
                        let module = modules.find(|module| module.path == row.path);
                        let module = module.map(|module| module.folder.clone());
                        file_menu(element, row, is_working, is_paused, at, theirs, module)
                            .into_any_element()
                    }
                })
            })
            .collect()
    }

    /// The mark of a file that somebody else has changed as well.
    fn render_overlaps(
        &self,
        part: Option<Part>,
        path: &str,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let overlaps = self.repository.read(cx).overlaps(path);
        let first = overlaps.first()?;
        let is_same_lines = first.is_same_lines;
        let color = if is_same_lines {
            cx.theme().warning
        } else {
            cx.theme().muted_foreground
        };
        let (id, hint) = (first.touch.id, SharedString::from(told(overlaps)));
        let list = part.map_or("", Part::name);
        Some(
            h_flex()
                .id(SharedString::from(format!("others {list}{path}")))
                .test_support()
                .flex_none()
                .gap_0p5()
                .cursor_pointer()
                .text_size(theme::SMALL_TEXT)
                .text_color(color)
                .child(Icon::new(IconName::Users).xsmall())
                .when(overlaps.len() > 1, |mark| {
                    mark.child(overlaps.len().to_string())
                })
                .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(FilesEvent::Reveal(id));
                })),
        )
    }

    fn render_list(&self, is_clean: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // What is said about a request takes no more than the files can spare.
        let least = match self.showing {
            Showing::Request { .. } | Showing::Branch(_) => self.rows.len().min(LEAST),
            _ => 0,
        };
        #[expect(clippy::cast_precision_loss, reason = "at most LEAST")]
        let least = theme::file_row_height() * least as f32;
        div()
            .relative()
            .flex_1()
            .min_h(least)
            .child(
                uniform_list(
                    "files",
                    self.lines(None).len(),
                    cx.processor(|this, range, _, cx| this.render_rows(None, range, cx)),
                )
                .track_scroll(&self.scroll)
                .size_full()
                .py_1(),
            )
            .vertical_scrollbar(&self.scroll)
            .when(is_clean, |list| {
                list.child(
                    v_flex()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(gpui_kit::component::Icon::new(IconName::Check))
                        .child("Everything is committed"),
                )
            })
    }

    fn render_part(
        &self,
        part: Part,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let listed = self.listed(part);
        let count = listed.len();
        let rows = listed.iter().filter_map(|ix| self.rows.get(*ix));
        let all: Vec<_> = rows.cloned().collect();
        let (title, id, name, nothing) = match part {
            Part::Unstaged => ("Unstaged", "stage", "Stage", "No unstaged changes"),
            Part::Staged => (
                "Staged",
                "unstage",
                "Unstage",
                "Staged files go into the commit",
            ),
        };
        let nothing = if self.repository.read(cx).awaits_status().is_some() {
            "Looking for changes…"
        } else {
            nothing
        };
        // The button is for the selected files. With Shift, or without a selection here, for all.
        let chosen = if self.current_part(cx) == Some(part) && !controls::has_shift(window) {
            self.batch(Some(part), cx)
                .or_else(|| Some(vec![self.rows.get(self.selected_ix()?)?.clone()]))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let count_chosen = movable(&chosen).count();
        let label = match count_chosen {
            0 => format!("{name} all"),
            1 => name.to_owned(),
            count => format!("{name} {}", files(count)),
        };
        let one = moving(Some(part), &chosen);
        let every = moving(Some(part), &all);
        let muted = cx.theme().muted_foreground;
        let scroll = &self.part_scrolls[part as usize];
        v_flex()
            .size_full()
            .child(
                header(cx)
                    .child(div().flex_none().font_semibold().child(title))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(muted)
                            .child(count.to_string()),
                    )
                    .when(part == Part::Unstaged, |header| {
                        header.child(self.render_switch())
                    })
                    .child(
                        controls::text(id, every.is_some(), cx)
                            .label(label)
                            .when(count_chosen > 0, |button| {
                                button.tooltip(format!("Hold Shift to {} all", name.to_lowercase()))
                            })
                            .on_click(move |event, window, cx| {
                                let is_all = event.modifiers().shift;
                                let one = one.clone().filter(|_| !is_all);
                                if let Some(operation) = one.or_else(|| every.clone()) {
                                    window.dispatch_action(Box::new(Perform(operation)), cx);
                                }
                            }),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            part.name(),
                            self.lines(Some(part)).len(),
                            cx.processor(move |this, range, _, cx| {
                                this.render_rows(Some(part), range, cx)
                            }),
                        )
                        .track_scroll(scroll)
                        .size_full()
                        .py_1(),
                    )
                    .vertical_scrollbar(scroll)
                    .when(count == 0, |list| {
                        list.child(
                            v_flex()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .items_center()
                                .justify_center()
                                .text_sm()
                                .text_color(muted)
                                .child(nothing),
                        )
                    }),
            )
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
        } else if self.repository.read(cx).awaits_status().is_some() {
            "Looking for changes…".into()
        } else if count == 0 {
            "Nothing to commit".into()
        } else {
            format!("{staged} of {count} in commit").into()
        };
        header(cx)
            .when(
                count > 0 && conflicts == 0 && !self.is_parted(cx),
                |header| {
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
                },
            )
            .child(div().flex_none().font_semibold().child(title))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if conflicts > 0 {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(note),
            )
            .when(!self.is_parted(cx), |header| {
                header.child(self.render_switch())
            })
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
        let total = total(&*self.rows);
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
                    news,
                    is_only_new,
                    ..
                },
                _,
            ) => self.render_request(request, *checks, *words, cx).children(
                news.as_ref()
                    .map(|news| self.render_news(news, &request.into, *is_only_new, cx)),
            ),
            (Showing::Branch(added), _) => self.render_branch(added, cx),
            (_, Some(details)) => {
                let id = details.id;
                let hash = id.to_string();
                // The others hold parts of the stash and have no row.
                let stashes = self.repository.read(cx).stashes();
                let stash = stashes.iter().find(|stash| stash.id == id);
                let parents = if stash.is_some() { 1 } else { usize::MAX };
                let subject = stash.map_or(&*details.subject, |stash| stash.title());
                // The text comes in after its title.
                let (title, text) = (self.entrance.part(0), self.entrance.part(TEXT_AFTER));
                v_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .relative()
                            .text_lg()
                            .font_medium()
                            .child(subject.to_owned())
                            .opacity(title)
                            .left(theme::ENTRY * (1. - title)),
                    )
                    .when(!details.body.is_empty(), |about| {
                        about.child(
                            div()
                                .id("body")
                                .opacity(text)
                                .max_h_24()
                                .overflow_y_scroll()
                                .text_sm()
                                .text_color(colors.muted_foreground)
                                .child(details.body.clone()),
                        )
                    })
                    .child(
                        h_flex()
                            .opacity(text)
                            .flex_wrap()
                            .gap_x_3()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(
                                div()
                                    .id("author")
                                    .cursor_pointer()
                                    .hover(|author| author.text_color(theme::author()))
                                    .on_click({
                                        let author = SharedString::from(details.author.clone());
                                        move |_, window, cx| {
                                            let light = crate::actions::Highlight(author.clone());
                                            window.dispatch_action(Box::new(light), cx);
                                        }
                                    })
                                    .tooltip({
                                        let email = SharedString::from(details.email.clone());
                                        move |window, cx| {
                                            let hint = format!("{email}. Click to highlight");
                                            gpui_kit::component::tooltip::Tooltip::new(hint)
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
                    )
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
                    .child(div().font_semibold().child(match self.awaited {
                        Some(_) => "Files".to_owned(),
                        None => files(self.rows.len()),
                    }))
                    .child(render_counts(total, cx))
                    .child(div().flex_1())
                    .child(self.render_switch()),
            )
    }

    /// The message and the buttons. Below the code they have its width.
    pub fn render_composer(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let is_wide = self.is_composer_apart;
        let repository = self.repository.read(cx);
        let is_busy = repository.busy().is_some();
        let progress = repository.progress();
        let (staged, conflicts) = (self.staged_count(), self.conflict_count());
        // Without a message the button leads to its field: a grey one would not say what is missing.
        let is_ready = !is_busy
            && conflicts == 0
            && (!self.rows.is_empty() || self.amend || progress.is_some());
        let can_push = progress.is_none() && !repository.remotes().is_empty();
        let pushes = can_push && controls::has_shift(window);
        let label: SharedString = match (progress, conflicts) {
            (_, 1..) => format!("Conflicts left: {conflicts}").into(),
            (Some(Progress::Merge), _) => "Commit merge".into(),
            _ if pushes && self.amend => "Amend and push".into(),
            _ if pushes => "Commit and push".into(),
            _ if self.amend => "Amend commit".into(),
            _ if self.rows.is_empty() => "Commit".into(),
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
                        .map(|button| {
                            if is_wide {
                                button.min_w(theme::COMMIT_WIDTH)
                            } else {
                                button.flex_1()
                            }
                        })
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
                        .map(|button| {
                            if is_wide {
                                button.min_w(theme::COMMIT_WIDTH)
                            } else {
                                button.flex_1()
                            }
                        })
                        .label(label)
                        .disabled(!is_ready)
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            this.commit(can_push && event.modifiers().shift, window, cx);
                        })),
                )
                .map(|buttons| match progress {
                    Some(progress) => {
                        buttons.child(perform("abort", "Abort", Operation::Abort(progress)))
                    }
                    None => buttons.child(
                        controls::action("commit and push")
                            .label("and push")
                            .disabled(!is_ready || !can_push)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.commit(true, window, cx);
                            })),
                    ),
                }),
        };
        // Until it is known who that is, nobody is missing.
        let author = repository.opening().is_none().then(|| {
            authors::chip(
                repository.identity(),
                repository.remotes(),
                repository.path(),
                is_busy,
                cx,
            )
        });
        let branch = repository.refs().and_then(|refs| refs.head.branch());
        let help = wording::menu(&self.fields(), &self.offers, cx);
        let split = controls::tool("split changes")
            .h(theme::FILTER_HEIGHT)
            .px_1p5()
            .icon(IconName::Split)
            .tooltip_with_action("Make several commits out of this", &SplitChanges, None)
            .disabled(is_busy || progress.is_some() || self.rows.is_empty() || self.amend)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(SplitChanges), cx));
        let extras = h_flex().flex_none().gap_1().child(help).child(split);
        let needs_message = progress.is_none_or(|progress| progress == Progress::Merge);
        let amend = progress.is_none().then(|| {
            Checkbox::new("amend")
                .label("Amend last commit")
                .checked(self.amend)
                .on_click(cx.listener(|this, checked: &bool, window, cx| {
                    this.set_amend(*checked, window, cx);
                }))
        });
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
                            .font_medium()
                            .suffix(wording::suffix("composer", &self.fields(), branch, cx)),
                    )
                    .child(Textarea::new(&self.body).h(theme::DESCRIPTION_HEIGHT))
            })
            .map(|composer| {
                if is_wide {
                    composer.child(
                        h_flex()
                            .gap_2()
                            .child(h_flex().flex_1().gap_2().children(amend).child(extras))
                            .children(author)
                            .child(buttons.gap_2()),
                    )
                } else {
                    composer
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_between()
                                .children(amend.map(|amend| div().flex_none().child(amend)))
                                .child(extras)
                                .child(div().min_w_0().overflow_hidden().children(author)),
                        )
                        .child(buttons.gap_2())
                }
            })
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

/// A conflict is not settled in passing: only its own page and menu do that.
fn movable(rows: &[Row]) -> impl Iterator<Item = &Row> {
    rows.iter().filter(|row| !row.is_conflicted())
}

/// Stages the files, or unstages them if they are staged. `None` if there is nothing to do.
fn moving(part: Option<Part>, rows: &[Row]) -> Option<Operation> {
    let paths: Vec<_> = movable(rows).flat_map(Row::paths).collect();
    let is_staged = match part {
        Some(part) => part == Part::Staged,
        None => movable(rows).all(|row| row.staged == Staged::Yes),
    };
    (!paths.is_empty()).then_some(if is_staged {
        Operation::Unstage { paths }
    } else {
        Operation::Stage { paths }
    })
}

pub fn files(count: usize) -> String {
    format!("{count} {}", if count == 1 { "file" } else { "files" })
}

pub fn total<'a>(rows: impl IntoIterator<Item = &'a Row>) -> Counts {
    let counts = rows.into_iter().filter_map(|row| row.counts);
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

pub fn letter(change: Change, cx: &App) -> (&'static str, gpui_kit::Hsla) {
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

/// Who else is at work on a file, a line for each of them.
fn told(overlaps: &[Overlap]) -> String {
    let mut text = String::from(if overlaps.iter().any(|one| one.is_same_lines) {
        "Somebody else has changed the same lines. Bringing both together will conflict."
    } else {
        "Somebody else has changed other lines of this file."
    });
    for Overlap {
        branch,
        touch,
        is_same_lines,
        ..
    } in overlaps.iter().take(TOLD)
    {
        let lines = if *is_same_lines { ", same lines" } else { "" };
        let (author, summary) = (&touch.author, &touch.summary);
        let ago = time::ago(touch.time);
        text.push_str(&format!("\n{author} on {branch}, {ago}{lines}: {summary}"));
    }
    if let Some(more) = overlaps.len().checked_sub(TOLD).filter(|more| *more > 0) {
        text.push_str(&format!("\nand {more} more"));
    }
    text
}

/// What can be done with several files at once.
fn batch_menu(
    element: impl ParentElement + gpui_kit::Styled + InteractiveElement + IntoElement + 'static,
    part: Option<Part>,
    rows: Rc<[Row]>,
    is_working: bool,
    is_paused: bool,
) -> impl IntoElement {
    element.context_menu(move |menu, _, _| batch_items(menu, part, &rows, is_working, is_paused))
}

fn batch_items(
    menu: PopupMenu,
    part: Option<Part>,
    rows: &[Row],
    is_working: bool,
    is_paused: bool,
) -> PopupMenu {
    let count = movable(rows).count();
    let many = if count == 1 { "File" } else { "Files" };
    let menu = match moving(part, rows).filter(|_| is_working) {
        Some(operation) => {
            let is_staged = matches!(operation, Operation::Unstage { .. });
            let label = match (part.is_some(), is_staged) {
                (true, false) => format!("Stage {count} {many}"),
                (true, true) => format!("Unstage {count} {many}"),
                (false, false) => format!("Include {count} {many} in Commit"),
                (false, true) => format!("Exclude {count} {many} from Commit"),
            };
            menu.menu(label, Box::new(Perform(operation)))
        }
        None => menu,
    };
    let menu = if is_working {
        // Files in conflict, too: discarding them settles the conflict.
        let paths = rows.iter().flat_map(Row::paths).collect();
        menu.menu_with_enable(
            format!(
                "Discard Changes in {}…",
                if rows.len() == 1 {
                    "1 File".to_owned()
                } else {
                    format!("{} Files", rows.len())
                }
            ),
            Box::new(Perform(Operation::Discard { paths })),
            !is_paused,
        )
        .menu_with_enable(
            format!("Add {count} {many} to an Earlier Commit…"),
            Box::new(Ask(Question::AddTo {
                paths: Some(movable(rows).flat_map(Row::paths).collect()),
            })),
            !is_paused && count > 0,
        )
        .separator()
    } else {
        menu
    };
    let paths: Vec<_> = rows.iter().map(|row| row.path.as_str()).collect();
    menu.menu(
        format!("Copy {} Paths", paths.len()),
        Box::new(crate::actions::Copy::new(paths.join("\n"))),
    )
}

/// What stands behind the last dot. `.env` has nothing there.
fn kind_of(path: &str) -> Option<&str> {
    let (_, name) = path.rsplit_once('/').unwrap_or(("", path));
    let (stem, kind) = name.rsplit_once('.')?;
    (!stem.is_empty() && !kind.is_empty()).then_some(kind)
}

/// What can be written into `.gitignore` for a new file, with a label for each.
fn patterns(path: &str) -> Vec<(String, String)> {
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut all = vec![(format!("Only {name}"), rgit_core::pattern_for(path))];
    if let Some(kind) = kind_of(path) {
        let pattern = rgit_core::pattern_for(kind);
        let pattern = pattern.trim_start_matches('/');
        all.push((format!("All *.{kind} Files"), format!("*.{pattern}")));
    }
    let mut folder = folders;
    while !folder.is_empty() {
        let whole = format!("{folder}/");
        all.push((format!("Folder {whole}"), rgit_core::pattern_for(&whole)));
        folder = folder.rsplit_once('/').map_or("", |(outer, _)| outer);
    }
    all
}

fn file_menu(
    element: impl ParentElement + gpui_kit::Styled + InteractiveElement + IntoElement + 'static,
    row: &Row,
    is_working: bool,
    is_paused: bool,
    at: Option<ObjectId>,
    theirs: Option<(ObjectId, String)>,
    module: Option<std::path::PathBuf>,
) -> impl IntoElement {
    let row = row.clone();
    element.context_menu(move |menu, window, cx| {
        let is_parted = session::settings(cx).separate_changes;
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
        let menu = match &module {
            Some(folder) => menu
                .menu("Open Submodule", Box::new(OpenPath(folder.clone())))
                .menu_with_enable(
                    "Go Back to the Recorded Commit",
                    Box::new(Perform(Operation::UpdateModules {
                        paths: paths.clone(),
                    })),
                    is_working,
                )
                .separator(),
            None => menu,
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
                .menu_with_enable(
                    "Discard Changes…",
                    Box::new(Perform(Operation::Discard {
                        paths: paths.clone(),
                    })),
                    // In a merge the way back is to abort it.
                    !is_paused,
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
                    if is_parted {
                        "Unstage"
                    } else {
                        "Exclude from Commit"
                    },
                    Box::new(Perform(Operation::Unstage {
                        paths: paths.clone(),
                    })),
                )
            } else {
                menu.menu(
                    if is_parted {
                        "Stage"
                    } else {
                        "Include in Commit"
                    },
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
            .menu_with_enable(
                "Add to an Earlier Commit…",
                Box::new(Ask(Question::AddTo {
                    paths: Some(paths.clone()),
                })),
                !is_paused,
            )
            .menu("Earlier Versions…", Box::new(SnapshotsOf(path.clone())))
            .separator()
        } else {
            menu
        };
        let menu = match &theirs {
            Some((id, author)) => menu.menu(
                format!("Show the Commit of {author}"),
                Box::new(RevealCommit(*id)),
            ),
            None => menu,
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
        let menu = match at.filter(|_| row.change != Change::Deleted) {
            Some(commit) => menu.menu(
                "Show in Files",
                Box::new(Browse {
                    commit: Some(commit),
                    path: path.clone(),
                }),
            ),
            None => menu,
        };
        let menu = if is_working && row.change == Change::Untracked {
            let patterns = patterns(&path);
            menu.submenu("Ignore", window, cx, move |menu, _, _| {
                patterns.iter().fold(menu, |menu, (label, pattern)| {
                    let patterns = vec![pattern.clone()];
                    menu.menu(
                        label.clone(),
                        Box::new(Perform(Operation::Ignore { patterns })),
                    )
                })
            })
            .submenu("Keep in Git LFS", window, cx, {
                let path = path.clone();
                move |menu, _, _| {
                    let track = |pattern: String, is_file| {
                        Box::new(Perform(Operation::TrackLarge { pattern, is_file }))
                    };
                    let kind = kind_of(&path).map(|kind| format!("*.{kind}"));
                    let menu = match kind {
                        Some(kind) => menu.menu(format!("All {kind} Files"), track(kind, false)),
                        None => menu,
                    };
                    menu.menu("Only This File", track(path.clone(), true))
                }
            })
            .separator()
        } else {
            menu
        };
        let open = |how| Box::new(OpenFile::new(&path, how));
        let line = None;
        menu.menu(
            "Open in Editor",
            open(crate::actions::OpenHow::Editor { line }),
        )
        .menu("Open", open(crate::actions::OpenHow::Default))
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

impl Render for FilePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.animate(window, cx);
        self.entrance.update(self.showing.comparison(), window, cx);
        match &self.opening {
            Some(opening) if !opening.is_over() => window.request_animation_frame(),
            _ => self.opening = None,
        }
        let is_working = self.showing == Showing::Working;
        let awaits = self.repository.read(cx).awaits_status();
        let awaits = self
            .awaited
            .or(awaits.filter(|_| is_working && self.rows.is_empty()));
        let is_clean = is_working && self.rows.is_empty() && awaits.is_none();
        let is_parted = self.is_parted(cx);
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
            .on_action(cx.listener(|this, _: &UnfoldItem, _, cx| this.fold(true, cx)))
            .on_action(cx.listener(|this, _: &FoldItem, _, cx| this.fold(false, cx)))
            .on_action(cx.listener(|this, _: &ToggleFile, window, cx| {
                this.toggle_selected(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleAllFiles, window, cx| {
                this.toggle_all(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ExtendNext, _, cx| this.extend_selection(1, cx)))
            .on_action(cx.listener(|this, _: &ExtendPrevious, _, cx| this.extend_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectAllFiles, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &Commit, window, cx| this.commit(false, window, cx)))
            .on_action(cx.listener(|this, _: &CommitAndPush, window, cx| {
                this.commit(true, window, cx);
            }))
            .map(|panel| {
                if !is_working {
                    panel.child(self.render_commit_header(cx))
                } else if !is_parted || is_paused {
                    panel.child(self.render_working_header(cx))
                } else {
                    panel
                }
            })
            .map(|panel| {
                if is_parted {
                    panel.child(
                        div().flex_1().min_h_0().child(
                            controls::rows("parts", cx)
                                .child(resizable_panel().child(self.render_part(
                                    Part::Unstaged,
                                    window,
                                    cx,
                                )))
                                .child(controls::panel("parts", cx).child(self.render_part(
                                    Part::Staged,
                                    window,
                                    cx,
                                ))),
                        ),
                    )
                } else {
                    panel.child(match awaits {
                        Some(since) => div()
                            .relative()
                            .flex_1()
                            .child(loading::rows(Shape::Names, since, window, cx))
                            .into_any_element(),
                        None => self
                            .render_list(is_clean && !is_paused, cx)
                            .into_any_element(),
                    })
                }
            })
            .when(
                is_working && !self.is_composer_apart && (!is_clean || is_paused || self.amend),
                |panel| panel.child(self.render_composer(window, cx)),
            )
            .children(self.render_discussion(cx))
    }
}
