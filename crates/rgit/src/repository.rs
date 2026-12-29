//! The state of one open repository, shared by all views that show it.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use async_channel::{Receiver, Sender};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, SharedString, Task};
use rgit_core::{
    Bisect, Commit, Content, Divergence, Error, FileDiff, FileStatus, GitCommand, Head, Identity,
    Index, Journal, Link, Look, Meaning, Module, News, ObjectId, Operation, Outcome, Overlap,
    PAGE_ROWS, Page, Progress, Refs, Repo, Risk, Search, Stack, Stash, Status, Step, Stop, Target,
    Typed, Unsent, Watch,
};

use crate::{
    actions::Scope,
    activity::{self, Activity, Doing, Kind},
    ansi,
    commands::{self, End},
};

/// Pages in flight. A slow window makes the reader wait instead of filling the memory.
const READ_AHEAD: usize = 8;
/// Reading how many files a commit has changed takes time, so only the newest are asked.
const SIZED_COMMITS: usize = 5000;
/// Unchanged lines around each change.
pub const CONTEXT_LINES: u32 = 3;
/// Commits are read before somebody comes to them, when one of the nearest is missing.
const NEAREST: usize = 48;
/// So many are read at once, and so many when somebody waits for the first.
const TOGETHER: usize = 48;
const URGENT: usize = 6;
/// Branches that are tried for conflicts, and how many of them by one Git.
const TRIED_BRANCHES: usize = 200;
const TRIED_TOGETHER: usize = 20;
/// How much of them stays in memory: so many commits, and so many bytes.
const KEPT: (usize, usize) = (600, 64 * 1024 * 1024);
/// Work that is done sooner is not shown as running.
const PATIENCE: std::time::Duration = std::time::Duration::from_millis(250);
/// Opening a repository that takes longer is shown.
const OPENING: std::time::Duration = std::time::Duration::from_millis(120);

type Known = Option<(Arc<Refs>, Scope)>;

/// Everything here is a finished answer. Reading and changing happen in the background, and the
/// previous answer stays visible until the next one is ready.
pub struct Repository {
    path: PathBuf,
    refs: Option<Arc<Refs>>,
    scope: Scope,
    /// What the rows were read for.
    shown: Known,
    labels: HashMap<ObjectId, Vec<Label>>,
    divergence: Option<Divergence>,
    status: Status,
    side: Side,
    history: History,
    /// How many files the newest commits have changed.
    sizes: Arc<HashMap<ObjectId, u16>>,
    /// The names the sizes were read for.
    sized: Option<Arc<Refs>>,
    journal: Journal,
    /// Writes the journal down, one after the other.
    keeping: Option<Task<()>>,
    running: Option<SharedString>,
    /// Files go into the commit right now. What is asked for meanwhile waits in `queue`.
    is_staging: bool,
    queue: VecDeque<Waiting>,
    /// The first in `queue` that the user waits for.
    asked: Option<SharedString>,
    /// How far the running work is.
    watch: Watch,
    activity: Entity<Activity>,
    /// What the last fetch has brought.
    news: News,
    /// Files that were just put into the commit or taken out, until Git has confirmed it.
    pending: HashMap<String, bool>,
    /// The running work takes long enough to be shown.
    is_slow: bool,
    patience: Option<Task<()>>,
    /// The command that runs, or ran last, in the command history.
    logged: Option<u64>,
    /// The assistant that waits for the end of what runs.
    guest: Option<Guest>,
    /// The next one is a fetch nobody has asked for.
    starts_routine: bool,
    fetched: Option<i64>,
    /// When a fetch was begun, also one that failed.
    fetch_tried: Option<i64>,
    /// The running work was not asked for by the user.
    is_routine: bool,
    /// Why the last routine work failed. The same trouble is told once.
    routine_problem: Option<SharedString>,
    failure: Option<SharedString>,
    /// Git refuses to work here until the user trusts the folder. Written as Git wants it.
    distrusted: Option<String>,
    /// The last trouble that was reported. Reading is repeated, the message is not.
    reported: Option<SharedString>,
    /// The reading that goes on now has met trouble.
    is_troubled: bool,
    /// Dropping it closes the channel, and the reader behind it stops within one page.
    reading: Option<Task<()>>,
    working: Option<Task<()>>,
    ahead: Ahead,
    uncommitted: Uncommitted,
    names: Names,
    outlook: Outlook,
    others: Others,
    /// Whether what stands beside the history is known.
    has_side: bool,
    has_status: bool,
    /// When it was read for the first time. `None` while nobody has asked for it.
    began: Option<Instant>,
    /// Everything was read once, or could not be.
    is_open: bool,
    foresight: Foresight,
}

/// Something that was asked for while something else was running.
enum Waiting {
    Change(Operation),
    /// Steps to take back, or to do again.
    Back {
        verb: &'static str,
        steps: Vec<Step>,
        leaves_servers: bool,
        then: fn(&mut Journal),
    },
}

/// What the stacks need next. Git finds that out by trying.
#[derive(Default)]
struct Foresight {
    known: Vec<(Stack, rgit_core::Outlook)>,
    trying: Option<Task<()>>,
}

/// What others are doing to the files that are not committed here.
#[derive(Default)]
struct Others {
    known: HashMap<String, Vec<Overlap>>,
    /// What the answer is for: names, branches and files as they were.
    mark: Option<u64>,
    looking: Option<Task<()>>,
    /// Something has changed meanwhile.
    is_outdated: bool,
}

/// Which branches would clash with the current one.
#[derive(Default)]
struct Outlook {
    /// The commit the branches were tried with.
    head: Option<ObjectId>,
    /// The files, for every tip that was tried.
    known: HashMap<ObjectId, Vec<String>>,
    /// Git is too old for it, for example. Nobody has asked, so nobody is told.
    is_unable: bool,
    trying: Option<Task<()>>,
}

/// What the files of a commit define, for whoever looks for a name.
#[derive(Clone, Default)]
struct Names {
    /// The one that was used last. The next commit has mostly the same files.
    index: Arc<Mutex<Option<Arc<Index>>>>,
    /// Nobody waits for it any more.
    stop: Arc<AtomicBool>,
}

impl Names {
    /// Blocks, as long as another thread reads them, too.
    fn read(&self, repo: &Repo, commit: ObjectId) -> rgit_core::Result<Option<Arc<Index>>> {
        let mut index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
        let found = repo.index(commit, index.as_ref(), &self.stop)?;
        if found.is_some() {
            index.clone_from(&found);
        }
        Ok(found)
    }
}

/// The text of uncommitted files, read before somebody opens them. The files may have changed
/// since: it is shown at once, and then checked.
#[derive(Default)]
struct Uncommitted {
    known: HashMap<String, FileDiff>,
    /// The state it was read for.
    status: Status,
    reading: Option<Task<()>>,
}

/// Commits that were read before they are needed.
#[derive(Default)]
struct Ahead {
    known: HashMap<ObjectId, Arc<Content>>,
    /// The oldest first.
    order: VecDeque<ObjectId>,
    size: usize,
    /// These are read alone.
    apart: HashSet<ObjectId>,
    /// Where the user is now, the nearest first.
    near: Vec<ObjectId>,
    /// The first of them is on the screen.
    is_open: bool,
    /// These are being read now.
    asked: HashSet<ObjectId>,
    urgent: Option<Task<()>>,
    reading: Option<Task<()>>,
}

impl Ahead {
    fn keep(&mut self, content: Arc<Content>) {
        let (id, size) = (content.details.id, content.size());
        if self.known.insert(id, content).is_some() {
            return;
        }
        self.order.push_back(id);
        self.size += size;
        while self.order.len() > KEPT.0 || (self.size > KEPT.1 && self.order.len() > 1) {
            let oldest = self.order.pop_front();
            if let Some(gone) = oldest.and_then(|id| self.known.remove(&id)) {
                self.size -= gone.size();
            }
        }
    }

    /// What is missing among the nearest `within`, but no more than `most`.
    fn wanted(&self, within: usize, most: usize) -> Vec<ObjectId> {
        let near = self.near.iter().take(within);
        near.filter(|id| self.is_missing(id) && !self.asked.contains(*id))
            .take(most)
            .copied()
            .collect()
    }

    fn is_missing(&self, id: &ObjectId) -> bool {
        !self.known.contains_key(id) && !self.apart.contains(id)
    }
}

/// What stands beside the history: small lists that are always read together.
#[derive(Clone, Debug, Default, PartialEq)]
struct Side {
    remotes: Vec<(String, String)>,
    identity: Identity,
    progress: Option<Progress>,
    bisect: Option<Bisect>,
    modules: Vec<Module>,
    /// Ahead and behind for every branch with an upstream.
    divergence: HashMap<String, Divergence>,
    stacks: Vec<Stack>,
    /// Branches that stand on each other, but were never said to be a stack.
    offered: Vec<Link>,
    /// Where everything goes in the end.
    main: Option<String>,
    /// The commit a rebase has stopped at.
    stopped_at: Option<ObjectId>,
}

/// Things that happen once, as opposed to state that can be read at any time.
#[derive(Clone, Debug, PartialEq)]
pub enum RepositoryEvent {
    /// Everything was read for the first time, as far as it can be read.
    Opened,
    /// Rows have moved: the names in the repository have changed.
    HistoryReplaced,
    /// The working tree was looked at. Files can differ even when the list of them does not.
    StatusRead,
    /// More commits or uncommitted files are in memory.
    ContentRead,
    /// The change was made. `undoable` is false when nothing is different now.
    Performed {
        operation: Box<Operation>,
        undoable: bool,
        /// Nobody has asked for it.
        is_routine: bool,
    },
    /// These worktrees went with a step that was taken back.
    FoldersGone(Vec<PathBuf>),
    /// Git waits for the user, usually with conflicts.
    Paused {
        title: SharedString,
        said: SharedString,
    },
    Failed {
        title: SharedString,
        said: SharedString,
    },
    /// The user has ended it.
    Stopped(SharedString),
    /// This runs, so something else was not begun.
    Refused(SharedString),
}

impl EventEmitter<RepositoryEvent> for Repository {}

struct Guest {
    who: SharedString,
    end: Sender<Result<String, String>>,
}

/// How commands from the terminal are called in the command history.
pub const TYPED: &str = "Terminal";

/// What a typed command prints, and in the end how it went.
pub enum Said {
    Text(Vec<u8>),
    End(Ending),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Ending {
    /// What Git has returned. `None` when it was stopped or did not start.
    pub code: Option<i32>,
    pub was_stopped: bool,
    /// It would have printed more.
    pub was_cut: bool,
}

/// A name shown next to a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    pub name: SharedString,
    pub kind: LabelKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelKind {
    Current,
    Branch,
    Remote,
    Tag,
    Stash,
}

/// The rows read so far.
#[derive(Default)]
pub struct History {
    pages: Vec<Arc<Page>>,
    len: usize,
    is_complete: bool,
    /// The old rows are still shown, and the next page starts anew.
    is_outdated: bool,
}

impl History {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn is_complete(&self) -> bool {
        self.is_complete
    }

    pub fn pages(&self) -> &[Arc<Page>] {
        &self.pages
    }

    /// The page with row `ix`, and the place of the row in it.
    pub fn locate(&self, ix: usize) -> Option<(&Arc<Page>, usize)> {
        let page = self.pages.get(ix / PAGE_ROWS)?;
        (ix % PAGE_ROWS < page.commits.len()).then_some((page, ix % PAGE_ROWS))
    }

    pub fn commit(&self, ix: usize) -> Option<&Commit> {
        let (page, ix) = self.locate(ix)?;
        page.commits.get(ix)
    }

    pub fn row_of(&self, id: ObjectId) -> Option<usize> {
        self.pages
            .iter()
            .flat_map(|page| &page.commits)
            .position(|commit| commit.id == id)
    }

    /// The first commit whose name begins like this. Compares bytes: there can be very many.
    pub fn find_id(&self, name: &str) -> Option<ObjectId> {
        let digit = |ix: usize| {
            let digit = char::from(*name.as_bytes().get(ix)?).to_digit(16)?;
            u8::try_from(digit).ok()
        };
        let pairs = (0..name.len() / 2).map(|ix| Some(digit(ix * 2)? << 4 | digit(ix * 2 + 1)?));
        let bytes = pairs.collect::<Option<Vec<_>>>()?;
        let last = (name.len() % 2 == 1).then(|| digit(name.len() - 1));
        let commits = self.pages.iter().flat_map(|page| &page.commits);
        let mut ids = commits.map(|commit| commit.id);
        ids.find(|id| {
            let id = id.as_bytes();
            let fits = |last| id.get(bytes.len()).map(|byte| byte >> 4) == last;
            id.starts_with(&bytes) && last.is_none_or(fits)
        })
    }

    /// Lanes of the widest page so far.
    pub fn width(&self) -> u16 {
        self.pages
            .iter()
            .map(|page| page.graph.width())
            .max()
            .unwrap_or(0)
    }

    fn push(&mut self, page: Page) {
        if self.is_outdated {
            *self = Self::default();
        }
        self.len += page.commits.len();
        self.pages.push(Arc::new(page));
    }

    fn finish(&mut self) {
        if self.is_outdated {
            *self = Self::default();
        }
        self.is_complete = true;
    }
}

enum Update {
    Refs(Arc<Refs>, Option<Divergence>, Scope),
    Status(Status),
    Side(Box<Side>),
    Page(Page),
    HistoryComplete,
    Failed(Error),
}

impl Repository {
    pub fn new(path: PathBuf, scope: Scope, cx: &mut Context<Self>) -> Self {
        let mut this = Self::asleep(path, scope, cx);
        this.refresh(cx);
        this
    }

    /// Reads nothing before [`Repository::refresh`]: another one is on the screen and comes first.
    pub fn asleep(path: PathBuf, scope: Scope, cx: &mut Context<Self>) -> Self {
        let this = Self {
            path,
            refs: None,
            scope,
            shown: None,
            labels: HashMap::new(),
            divergence: None,
            status: Status::default(),
            side: Side::default(),
            fetched: None,
            fetch_tried: None,
            is_routine: false,
            routine_problem: None,
            history: History::default(),
            sizes: Arc::default(),
            sized: None,
            journal: Journal::default(),
            keeping: None,
            running: None,
            is_staging: false,
            queue: VecDeque::new(),
            asked: None,
            watch: Watch::default(),
            activity: cx.new(|_| Activity::default()),
            news: News::default(),
            pending: HashMap::new(),
            is_slow: false,
            patience: None,
            logged: None,
            guest: None,
            starts_routine: false,
            failure: None,
            distrusted: None,
            reported: None,
            is_troubled: false,
            reading: None,
            working: None,
            ahead: Ahead::default(),
            uncommitted: Uncommitted::default(),
            names: Names::default(),
            outlook: Outlook::default(),
            has_side: false,
            has_status: false,
            began: None,
            is_open: false,
            foresight: Foresight::default(),
            others: Others::default(),
        };
        cx.on_release(|this, cx| {
            this.names.stop.store(true, Ordering::Relaxed);
            if let Some(logged) = this.logged {
                commands::abandon(logged, cx);
            }
            if let Some(keeping) = this.keeping.take() {
                keeping.detach();
            }
        })
        .detach();
        this
    }

    pub fn is_asleep(&self) -> bool {
        self.began.is_none()
    }

    /// Since when it is read for the first time. `None` as soon as everything is there.
    pub fn opening(&self) -> Option<Instant> {
        self.began.filter(|_| !self.is_open)
    }

    /// Like [`Repository::opening`], until the names and where they point are known.
    pub fn awaits_history(&self) -> Option<Instant> {
        self.opening()
            .filter(|_| self.history.is_empty() && !self.history.is_complete)
    }

    /// Like [`Repository::opening`], until the state of the files is known.
    pub fn awaits_status(&self) -> Option<Instant> {
        self.opening().filter(|_| !self.has_status)
    }

    fn begin_opening(&mut self, cx: &mut Context<Self>) {
        self.began = Some(Instant::now());
        let doing = Doing {
            kind: Kind::Open,
            words: format!("Opening {}", self.name()).into(),
            watch: Watch::default(),
            asks_server: false,
            waits: false,
            is_shown: false,
        };
        self.activity
            .update(cx, |activity, cx| activity.begin(doing, cx));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(OPENING).await;
            let _ = this.update(cx, |this, cx| {
                if this.opening().is_some() {
                    this.activity.update(cx, |activity, cx| {
                        if activity.is_opening() {
                            activity.show(cx);
                        }
                    });
                }
            });
        })
        .detach();
    }

    fn opened(&mut self, cx: &mut Context<Self>) {
        if !self.is_open {
            self.is_open = true;
            self.activity.update(cx, Activity::opened);
            cx.emit(RepositoryEvent::Opened);
        }
    }

    /// The user wants this as soon as the repository is there.
    pub fn promise(&self, kind: Kind, words: SharedString, cx: &mut Context<Self>) {
        let doing = Doing {
            kind,
            words,
            watch: Watch::default(),
            asks_server: false,
            waits: true,
            is_shown: true,
        };
        self.activity
            .update(cx, |activity, cx| activity.begin(doing, cx));
    }

    /// Whether this is the repository in `folder`. One folder can be written in several ways: with
    /// a short name, through a link, in other letters. Git knows it by one of them.
    pub fn is_in(&self, folder: &Path) -> bool {
        let refs = self.refs();
        let worktrees = refs.map(|refs| &refs.worktrees[..]).unwrap_or_default();
        self.path == folder
            || worktrees
                .iter()
                .any(|one| one.is_current && one.path == folder)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `None` until the repository was read for the first time.
    pub fn refs(&self) -> Option<&Refs> {
        self.refs.as_deref()
    }

    pub fn labels(&self, id: ObjectId) -> &[Label] {
        self.labels.get(&id).map_or(&[], Vec::as_slice)
    }

    /// How many files a commit has changed. 0 while it is unknown, and for very old commits.
    pub fn size_of(&self, id: ObjectId) -> u16 {
        self.sizes.get(&id).copied().unwrap_or_default()
    }

    fn read_sizes(&mut self, cx: &mut Context<Self>) {
        if self.sized == self.refs {
            return;
        }
        self.sized.clone_from(&self.refs);
        let read = self.read(|repo| repo.sizes(SIZED_COMMITS), cx);
        cx.spawn(async move |this, cx| {
            // Without sizes all commits look the same, which is no reason to disturb anybody.
            if let Ok(sizes) = read.await {
                let _ = this.update(cx, |this, cx| {
                    this.sizes = Arc::new(sizes);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The files in which a merge of this commit into the current branch would stop. Empty also
    /// while that is not known.
    pub fn clashes(&self, id: ObjectId) -> &[String] {
        let head = self.refs.as_ref().and_then(|refs| refs.head.id());
        // Those for the branch before say nothing about this one.
        let known = (self.outlook.head == head).then(|| self.outlook.known.get(&id));
        known.flatten().map_or(&[], Vec::as_slice)
    }

    /// Tries to merge the branches, a few at a time. Those of the user come first.
    fn try_merges(&mut self, cx: &mut Context<Self>) {
        let Some(refs) = &self.refs else { return };
        let head = refs.head.id();
        let outlook = &mut self.outlook;
        if outlook.head != head {
            *outlook = Outlook {
                head,
                ..Outlook::default()
            };
        }
        let Some(head) = head.filter(|_| !outlook.is_unable && outlook.trying.is_none()) else {
            return;
        };
        let branches = refs.branches.iter().map(|branch| branch.id);
        let remotes = refs.remotes.iter().map(|branch| branch.id);
        let mut seen = HashSet::new();
        let tips = branches.chain(remotes).filter(|id| seen.insert(*id));
        let tips: Vec<_> = tips.take(TRIED_BRANCHES).collect();
        outlook.known.retain(|id, _| tips.contains(id));
        let next = tips
            .into_iter()
            .filter(|id| !outlook.known.contains_key(id));
        let next: Vec<_> = next.take(TRIED_TOGETHER).collect();
        if next.is_empty() {
            return;
        }
        let tried = next.clone();
        let read = self.read(move |repo| repo.forecast(head, &next), cx);
        self.outlook.trying = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                this.outlook.trying = None;
                match read {
                    Ok(forecast) => {
                        // Those without an answer have no commit in common with this one.
                        let none = tried.into_iter().map(|id| (id, Vec::new()));
                        this.outlook.known.extend(none);
                        this.outlook.known.extend(forecast);
                        cx.notify();
                    }
                    Err(error) => {
                        tracing::warn!(%error, "could not look for conflicts");
                        this.outlook.is_unable = true;
                    }
                }
                this.try_merges(cx);
            });
        }));
    }

    /// Whether the lists beside the history were read once.
    pub fn has_side(&self) -> bool {
        self.has_side
    }

    /// Branches that stand on each other.
    pub fn stacks(&self) -> &[Stack] {
        &self.side.stacks
    }

    /// Branches below the current one that could be a stack with it. Empty when there are none.
    pub fn offered_stack(&self) -> &[Link] {
        &self.side.offered
    }

    /// The branch everything goes into in the end.
    pub fn main_branch(&self) -> Option<&str> {
        self.side.main.as_deref()
    }

    pub fn stopped_at(&self) -> Option<ObjectId> {
        self.side.stopped_at
    }

    /// What the stack needs next. `None` while nobody knows.
    pub fn outlook_of(&self, stack: &Stack) -> Option<&rgit_core::Outlook> {
        let mut known = self.foresight.known.iter();
        known.find(|(of, _)| of == stack).map(|(_, seen)| seen)
    }

    /// Tries what the stacks need, one after the other.
    fn look_ahead(&mut self, cx: &mut Context<Self>) {
        let stacks = &self.side.stacks;
        let foresight = &mut self.foresight;
        if self.side.progress.is_some() || foresight.trying.is_some() {
            return;
        }
        foresight.known.retain(|(of, _)| stacks.contains(of));
        let is_known = |stack: &&Stack| foresight.known.iter().any(|(of, _)| of == *stack);
        let Some(next) = stacks.iter().find(|stack| !is_known(stack)).cloned() else {
            return;
        };
        let tried = next.clone();
        let read = self.read(move |repo| repo.outlook(&repo.refs()?, &next), cx);
        self.foresight.trying = Some(cx.spawn(async move |this, cx| {
            let seen = read.await.unwrap_or_else(|error| {
                // Git may be too old for it. The stack can be used all the same.
                tracing::warn!(%error, "could not look ahead");
                rgit_core::Outlook::default()
            });
            let _ = this.update(cx, |this, cx| {
                this.foresight.trying = None;
                this.foresight.known.push((tried, seen));
                cx.notify();
                this.look_ahead(cx);
            });
        }));
    }

    /// Who else has changed this file, on a branch that is not here yet.
    pub fn overlaps(&self, path: &str) -> &[Overlap] {
        self.others.known.get(path).map_or(&[], Vec::as_slice)
    }

    /// Looks for the changed files on the branches of others. Costs next to nothing while neither
    /// have changed.
    fn look_at_others(&mut self, cx: &mut Context<Self>) {
        let Some(refs) = self.refs.clone() else {
            return;
        };
        if self.others.looking.is_some() {
            self.others.is_outdated = true;
            return;
        }
        let paths: Vec<_> = self.status.files.iter().map(FileStatus::name).collect();
        let before = self.others.mark;
        let read = self.read(
            move |repo| {
                let mark = repo.overlap_mark(&refs, &paths);
                if before == Some(mark) {
                    return Ok(None);
                }
                // Nobody has asked, so nobody is told when it goes wrong.
                let found = repo.overlaps(&refs, &paths).unwrap_or_else(|error| {
                    tracing::warn!(%error, "could not look at other branches");
                    Vec::new()
                });
                Ok(Some((mark, found)))
            },
            cx,
        );
        self.others.looking = Some(cx.spawn(async move |this, cx| {
            let found = read.await;
            let _ = this.update(cx, |this, cx| {
                this.others.looking = None;
                if let Ok(Some((mark, found))) = found {
                    this.others.mark = Some(mark);
                    let mut known: HashMap<_, Vec<_>> = HashMap::new();
                    for overlap in found {
                        known.entry(overlap.path.clone()).or_default().push(overlap);
                    }
                    if this.others.known != known {
                        this.others.known = known;
                        cx.notify();
                    }
                }
                if std::mem::take(&mut this.others.is_outdated) {
                    this.look_at_others(cx);
                }
            });
        }));
    }

    /// The files of a commit that would be made now. `None` when it is what is staged.
    pub fn next_files(&self) -> Option<Vec<String>> {
        let files = &self.status.files;
        if files.iter().any(|file| file.staged.is_some()) {
            return None;
        }
        Some(files.iter().flat_map(FileStatus::paths).collect())
    }

    /// Whether there are changes that could go into an earlier commit.
    pub fn can_add(&self) -> bool {
        let files = &self.status.files;
        self.progress().is_none()
            && !files.is_empty()
            && !files.iter().any(FileStatus::is_conflicted)
    }

    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    pub fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.refresh(cx);
        }
    }

    /// How far the current branch is from its upstream.
    pub fn divergence(&self) -> Option<Divergence> {
        self.divergence
    }

    pub fn divergence_of(&self, branch: &str) -> Option<Divergence> {
        self.side.divergence.get(branch).copied()
    }

    pub fn stashes(&self) -> &[Stash] {
        self.refs().map_or(&[], |refs| &refs.stashes)
    }

    /// Names and addresses of the servers.
    pub fn remotes(&self) -> &[(String, String)] {
        &self.side.remotes
    }

    /// Who commits here.
    pub fn identity(&self) -> &Identity {
        &self.side.identity
    }

    /// What Git has begun and not finished.
    pub fn progress(&self) -> Option<Progress> {
        self.side.progress
    }

    pub fn modules(&self) -> &[Module] {
        &self.side.modules
    }

    /// The search for a broken commit, while it goes on.
    pub fn bisect(&self) -> Option<&Bisect> {
        self.side.bisect.as_ref()
    }

    pub fn unfinished_title(&self) -> Option<&str> {
        self.journal.unfinished()
    }

    /// When it was last fetched from here, in seconds since the Unix epoch.
    pub fn fetched(&self) -> Option<i64> {
        self.fetched
    }

    /// When a fetch was tried the last time, with or without success.
    pub fn fetch_tried(&self) -> Option<i64> {
        self.fetch_tried
    }

    /// Whether the last work was done without being asked for.
    pub fn is_routine(&self) -> bool {
        self.is_routine
    }

    /// The name of the folder.
    pub fn name(&self) -> SharedString {
        folder_name(&self.path)
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    /// What is running, once it is worth showing. Most work is done before anybody could read it,
    /// and buttons that go grey and come back at once look like a flicker. What talks to a server
    /// is shown at once, and what nobody has asked for keeps nobody from working.
    pub fn busy(&self) -> Option<&SharedString> {
        let running = self.running.as_ref();
        let shown = running.filter(|_| self.is_slow && !self.is_routine);
        self.asked.as_ref().or(shown)
    }

    pub fn activity(&self) -> &Entity<Activity> {
        &self.activity
    }

    /// What the last fetch has brought.
    pub fn news(&self) -> &News {
        &self.news
    }

    /// Ends what runs. How it went comes as an event.
    pub fn stop(&self, cx: &App) {
        let watch = self.watch.clone();
        cx.background_spawn(async move { watch.stop() }).detach();
    }

    /// Whether something new can wait until its turn. Otherwise the user is told why nothing
    /// happens.
    fn can_wait(&self, title: &str, cx: &mut Context<Self>) -> bool {
        if (self.is_staging || self.is_routine) && self.asked.is_none() {
            return true;
        }
        let running = self.asked.as_ref().or(self.running.as_ref());
        // A second click on the same button is no question.
        if let Some(running) = running.filter(|running| running.as_ref() != title) {
            cx.emit(RepositoryEvent::Refused(running.clone()));
        }
        false
    }

    /// The title of the operation that runs now.
    pub fn running(&self) -> Option<&SharedString> {
        self.running.as_ref()
    }

    /// Reads something that is not kept here. Drop the task when nobody waits for it any more.
    pub fn read<T: Send + 'static>(
        &self,
        job: impl FnOnce(&Repo) -> rgit_core::Result<T> + Send + 'static,
        cx: &App,
    ) -> Task<rgit_core::Result<T>> {
        let path = self.path.clone();
        cx.background_spawn(async move { job(&Repo::discover(path)?) })
    }

    /// What a name in the code stands for.
    pub fn meaning(&self, look: Look, cx: &App) -> Task<rgit_core::Result<Option<Meaning>>> {
        let names = self.names.clone();
        self.read(
            move |repo| {
                let Some(commit) = repo.destination(&look) else {
                    return Ok(None);
                };
                match names.read(repo, commit)? {
                    Some(index) => repo.meaning(&look, &index),
                    None => Ok(None),
                }
            },
            cx,
        )
    }

    /// All places that use what a name stands for.
    pub fn usages(&self, meaning: Meaning, cx: &App) -> Task<rgit_core::Result<Vec<Target>>> {
        let names = self.names.clone();
        self.read(
            move |repo| match names.read(repo, meaning.commit)? {
                Some(index) => repo.usages(&meaning, &index),
                None => Ok(Vec::new()),
            },
            cx,
        )
    }

    /// The definitions of a commit whose name fits.
    pub fn search_names(
        &self,
        commit: ObjectId,
        text: String,
        limit: usize,
        cx: &App,
    ) -> Task<rgit_core::Result<Search>> {
        let names = self.names.clone();
        self.read(
            move |repo| {
                let index = names.read(repo, commit)?;
                Ok(index
                    .map(|index| index.search(&text, limit))
                    .unwrap_or_default())
            },
            cx,
        )
    }

    /// Reads the names of a commit before somebody asks for one.
    pub fn prepare_names(&self, commit: ObjectId, cx: &App) {
        let names = self.names.clone();
        let read = self.read(move |repo| names.read(repo, commit), cx);
        cx.background_spawn(async move {
            if let Err(error) = read.await {
                tracing::warn!(%error, "could not read the names in the code");
            }
        })
        .detach();
    }

    /// A commit that has been read already.
    pub fn content(&self, id: ObjectId) -> Option<&Arc<Content>> {
        self.ahead.known.get(&id)
    }

    pub fn keep_content(&mut self, content: Content) {
        self.ahead.keep(Arc::new(content));
    }

    /// Whether the commit is being read, or is next.
    pub fn is_content_coming(&self, id: ObjectId) -> bool {
        let ahead = &self.ahead;
        let is_busy = ahead.urgent.is_some() || ahead.reading.is_some();
        ahead.asked.contains(&id) || (is_busy && ahead.is_missing(&id) && ahead.near.contains(&id))
    }

    /// Reads the commits around the user, the nearest first. Starting Git takes longer than
    /// reading, so it starts once for many of them.
    /// `is_open` says that the first one is on the screen.
    pub fn read_ahead(&mut self, near: Vec<ObjectId>, is_open: bool, cx: &mut Context<Self>) {
        self.ahead.near = near;
        self.ahead.is_open = is_open;
        if is_open && self.ahead.urgent.is_none() {
            // Somebody looks at this one already: it does not wait for all the others.
            let first = self.ahead.wanted(1, 1);
            if !first.is_empty() {
                let few = self.ahead.wanted(NEAREST, URGENT);
                self.ahead.urgent = Some(self.read_contents(few, true, cx));
            }
        }
        if self.ahead.reading.is_none() && !self.ahead.wanted(NEAREST, 1).is_empty() {
            let many = self.ahead.wanted(usize::MAX, TOGETHER);
            self.ahead.reading = Some(self.read_contents(many, false, cx));
        }
    }

    fn read_contents(
        &mut self,
        ids: Vec<ObjectId>,
        is_urgent: bool,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        self.ahead.asked.extend(&ids);
        let asked = ids.clone();
        let read = self.read(move |repo| repo.contents(&ids, CONTEXT_LINES), cx);
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                for id in &asked {
                    this.ahead.asked.remove(id);
                }
                if is_urgent {
                    this.ahead.urgent = None;
                } else {
                    this.ahead.reading = None;
                }
                match read {
                    Ok(contents) => {
                        this.ahead.apart.extend(contents.apart);
                        for content in contents.read {
                            this.keep_content(content);
                        }
                    }
                    // One of them cannot be read. Alone it says why.
                    Err(_) => this.ahead.apart.extend(asked),
                }
                // The user has gone on meanwhile.
                let near = std::mem::take(&mut this.ahead.near);
                this.read_ahead(near, this.ahead.is_open, cx);
                cx.emit(RepositoryEvent::ContentRead);
            });
        })
    }

    /// How the uncommitted file looked the last time.
    pub fn uncommitted(&self, path: &str) -> Option<&FileDiff> {
        self.uncommitted.known.get(path)
    }

    /// The text of all uncommitted files is on its way.
    pub fn is_uncommitted_coming(&self) -> bool {
        self.uncommitted.reading.is_some()
    }

    pub fn keep_uncommitted(&mut self, path: String, diff: FileDiff) {
        self.uncommitted.known.insert(path, diff);
    }

    fn read_uncommitted(&mut self, cx: &mut Context<Self>) {
        if self.uncommitted.reading.is_some() || self.uncommitted.status == self.status {
            return;
        }
        self.uncommitted.status = self.status.clone();
        if self.status.is_clean() {
            self.uncommitted.known.clear();
            return;
        }
        let read = self.read(|repo| repo.working_diffs(CONTEXT_LINES), cx);
        self.uncommitted.reading = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                this.uncommitted.reading = None;
                // Whoever opens a file sees what is wrong.
                this.uncommitted.known = read.unwrap_or_default().into_iter().collect();
                // Something may have changed meanwhile.
                this.read_uncommitted(cx);
                cx.emit(RepositoryEvent::ContentRead);
            });
        }));
    }

    /// Why the repository could not be opened.
    pub fn failure(&self) -> Option<&SharedString> {
        self.failure.as_ref()
    }

    /// The folder that has to be trusted first, see [`Repository::trust`].
    pub fn distrusted(&self) -> Option<&str> {
        self.distrusted.as_deref()
    }

    /// What `trust` will run, for people who want to know.
    pub fn trust_command(&self) -> Option<String> {
        self.distrusted()
            .map(|path| Repo::trust_command(path).to_string())
    }

    /// Tells Git that this folder is safe. Only after the user has said so.
    pub fn trust(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.distrusted.clone() else {
            return;
        };
        let command = Repo::trust_command(&path).to_string();
        let logged = commands::begin(&self.path, "Trust the folder", &command, cx);
        let trusting = cx.background_spawn(async move { Repo::trust(&path) });
        cx.spawn(async move |this, cx| {
            let result = trusting.await;
            cx.update(|cx| commands::ended(logged, &result, cx));
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.refresh(cx),
                Err(error) => cx.emit(RepositoryEvent::Failed {
                    title: "Could not trust the folder".into(),
                    said: error.to_string().into(),
                }),
            });
        })
        .detach();
    }

    pub fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    /// Reads what is on disk now. An unfinished reading is dropped.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.is_asleep() {
            self.begin_opening(cx);
        }
        // The same names mean the same graph, but only when all of it was read.
        let known = self.shown.clone().filter(|_| self.history.is_complete);
        let scope = self.scope.clone();
        let (sender, receiver) = async_channel::bounded(READ_AHEAD);
        for part in [read_status, read_side, read_history] {
            let (path, known, sender) = (self.path.clone(), known.clone(), sender.clone());
            let scope = scope.clone();
            cx.background_spawn(async move {
                if let Err(error) = part(&path, &scope, known, &sender) {
                    // The receiver is gone when nobody waits for the answer.
                    let _ = sender.send_blocking(Update::Failed(error));
                }
            })
            .detach();
        }
        self.is_troubled = false;
        self.reading = Some(cx.spawn(async move |this, cx| {
            while let Some(updates) = next_batch(&receiver).await {
                if this.update(cx, |this, cx| this.apply(updates, cx)).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                if !this.is_troubled {
                    this.reported = None;
                }
                this.opened(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn apply(&mut self, updates: Vec<Update>, cx: &mut Context<Self>) {
        for update in updates {
            match update {
                Update::Refs(refs, divergence, scope) => {
                    self.failure = None;
                    if self.refs.is_none() {
                        self.read_journal(cx);
                    }
                    self.divergence = divergence;
                    if self.refs.as_ref() != Some(&refs) {
                        self.labels = labels(&refs);
                        self.refs = Some(refs.clone());
                    }
                    let shown = Some((refs, scope));
                    if !self.history.is_complete || self.shown != shown {
                        self.history.is_outdated = true;
                    } else {
                        self.try_merges(cx);
                    }
                    self.shown = shown;
                    self.look_at_others(cx);
                }
                Update::Status(status) => {
                    self.status = status;
                    self.has_status = true;
                    if self.running.is_none() {
                        self.pending.clear();
                    }
                    self.distrusted = None;
                    self.read_uncommitted(cx);
                    self.look_at_others(cx);
                    cx.emit(RepositoryEvent::StatusRead);
                }
                Update::Side(side) => {
                    self.side = *side;
                    self.has_side = true;
                    self.look_ahead(cx);
                }
                Update::Page(page) => {
                    let is_first = self.history.is_outdated || self.history.is_empty();
                    self.history.push(page);
                    if is_first {
                        cx.emit(RepositoryEvent::HistoryReplaced);
                    }
                }
                Update::HistoryComplete => {
                    self.history.finish();
                    self.read_sizes(cx);
                    // The graph is there. This can take a while.
                    self.try_merges(cx);
                }
                Update::Failed(Error::NotTrusted { path }) => self.distrusted = Some(path),
                Update::Failed(error) if self.refs.is_none() => {
                    self.failure = Some(error.to_string().into());
                }
                Update::Failed(error) => {
                    self.is_troubled = true;
                    let said = SharedString::from(error.to_string());
                    if self.reported.as_ref() != Some(&said) {
                        self.reported = Some(said.clone());
                        cx.emit(RepositoryEvent::Failed {
                            title: "Could not read the repository".into(),
                            said,
                        });
                    }
                }
            }
        }
        if self.refs.is_some() && self.has_status && self.has_side {
            self.opened(cx);
        }
        cx.notify();
    }

    /// What `operation` would destroy. Ask before [`Repository::perform`].
    pub fn risks(&self, operation: Operation, cx: &App) -> Task<rgit_core::Result<Vec<Risk>>> {
        self.read(move |repo| repo.risks(&operation), cx)
    }

    /// Whether the file is on its way into the commit, or out of it.
    pub fn pending(&self, path: &str) -> Option<bool> {
        self.pending.get(path).copied()
    }

    pub fn is_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Runs `operation` in the background. It waits for files that are being staged, so quick
    /// clicks are not lost, and is ignored while anything else runs.
    pub fn perform(&mut self, operation: Operation, cx: &mut Context<Self>) {
        let title = operation.title();
        let is_about_files = matches!(
            operation,
            Operation::Stage { .. } | Operation::Unstage { .. } | Operation::StageLines(_)
        );
        if self.running.is_some()
            && !(is_about_files && (self.is_routine || self.is_staging))
            && !self.can_wait(&title, cx)
        {
            return;
        }
        let whole_files = match &operation {
            Operation::Stage { paths } => Some((paths, true)),
            Operation::Unstage { paths } => Some((paths, false)),
            _ => None,
        };
        if let Some((paths, is_staged)) = whole_files {
            let paths = paths.iter().cloned();
            self.pending.extend(paths.map(|path| (path, is_staged)));
        }
        if self.running.is_some() {
            if operation == Operation::Fetch && self.is_routine {
                return self.take_over_fetch(cx);
            }
            if !is_about_files {
                self.asked = Some(title.into());
                self.tell(&operation, true, cx);
            }
            self.queue.push_back(Waiting::Change(operation));
            return cx.notify();
        }
        if operation == Operation::Fetch {
            self.fetch_tried = Some(crate::time::now());
        }
        let is_staging = whole_files.is_some() || matches!(operation, Operation::StageLines(_));
        let logged = match &operation {
            // Which of them it was is what one looks for.
            Operation::Commit { message, .. } => {
                let subject = message.lines().next().unwrap_or_default();
                format!("{}: {subject}", operation.title())
            }
            _ => operation.title(),
        };
        if self.starts_routine {
            // Every few minutes one that nobody has asked for would bury the others.
            self.logged = None;
        } else {
            self.log(&logged, &operation.describe(), cx);
        }
        let running = operation.clone();
        let watch = Watch::default();
        let watched = watch.clone();
        let asks_server = operation.asks_server();
        let told = operation.clone();
        self.work(
            operation.title().into(),
            watch,
            move |repo| repo.perform_watched(&running, &watched),
            |this, title, outcome, cx| match outcome {
                Outcome::Done(step) => {
                    if operation == Operation::Fetch {
                        this.news = this.watch.news();
                        this.fetched = Some(crate::time::now());
                    }
                    let undoable = step.is_some();
                    if let Some(step) = step {
                        this.record([*step], cx);
                    } else if operation != Operation::Fetch {
                        this.tell_guest(Ok("nothing is different now"));
                    }
                    cx.emit(RepositoryEvent::Performed {
                        operation: Box::new(operation),
                        undoable,
                        is_routine: this.is_routine,
                    });
                }
                Outcome::Failed { error, step } => {
                    this.end_activity(activity::End::Failed, cx);
                    this.record([*step], cx);
                    let said = error.to_string();
                    this.tell_guest(Err(&format!("It was only done in part. {said}")));
                    if let Some(logged) = this.logged {
                        commands::finish(logged, End::Failed, &said, cx);
                    }
                    this.forget_waiting();
                    cx.emit(RepositoryEvent::Failed {
                        title: format!("{title} was only done in part").into(),
                        said: said.into(),
                    });
                }
                Outcome::Paused { said, step } => {
                    this.end_activity(activity::End::Quiet, cx);
                    this.record(step.map(|step| *step), cx);
                    this.tell_guest(Err(&format!(
                        "Git has stopped in the middle, usually because of conflicts. The user \
                         has to settle them in RGit, or can abort there. {said}"
                    )));
                    if let Some(logged) = this.logged {
                        commands::finish(logged, End::Paused, &said, cx);
                    }
                    cx.emit(RepositoryEvent::Paused {
                        title,
                        said: said.into(),
                    });
                }
            },
            cx,
        );
        self.is_staging = is_staging;
        if !self.is_routine {
            self.is_slow = asks_server;
            self.tell(&told, false, cx);
        }
    }

    /// Makes a change that an assistant has asked for, and tells it the end. `None` when something
    /// else runs: a wish from outside never waits in the line of the user.
    pub fn perform_for(
        &mut self,
        who: SharedString,
        operation: Operation,
        cx: &mut Context<Self>,
    ) -> Option<Receiver<Result<String, String>>> {
        let end = self.let_in(who)?;
        self.perform(operation, cx);
        Some(end)
    }

    /// Takes back the last step for an assistant, also on servers. Ask before.
    pub fn undo_for(
        &mut self,
        who: SharedString,
        cx: &mut Context<Self>,
    ) -> Option<Receiver<Result<String, String>>> {
        self.journal.next_undo()?;
        let end = self.let_in(who)?;
        self.undo(1, false, cx);
        Some(end)
    }

    fn let_in(&mut self, who: SharedString) -> Option<Receiver<Result<String, String>>> {
        if self.running.is_some() || !self.queue.is_empty() {
            return None;
        }
        let (end, receiver) = async_channel::bounded(1);
        self.guest = Some(Guest { who, end });
        Some(receiver)
    }

    /// Only the first word counts: the more precise one comes first.
    fn tell_guest(&mut self, end: Result<&str, &str>) {
        if let Some(guest) = self.guest.take() {
            let end = end.map(str::to_owned).map_err(str::to_owned);
            let _ = guest.end.try_send(end);
        }
    }

    /// Lets the user see what was begun.
    fn tell(&self, operation: &Operation, waits: bool, cx: &mut Context<Self>) {
        let doing = Doing {
            kind: Kind::of(operation),
            words: activity::words(operation),
            watch: if waits {
                Watch::default()
            } else {
                self.watch.clone()
            },
            asks_server: operation.asks_server(),
            waits,
            is_shown: waits || operation.asks_server(),
        };
        self.activity
            .update(cx, |activity, cx| activity.begin(doing, cx));
    }

    fn end_activity(&self, end: activity::End, cx: &mut Context<Self>) {
        self.activity
            .update(cx, |activity, cx| activity.end(end, cx));
    }

    fn forget_waiting(&mut self) {
        self.queue.clear();
        self.pending.clear();
        self.asked = None;
    }

    /// The user wants to have what is already on its way.
    fn take_over_fetch(&mut self, cx: &mut Context<Self>) {
        self.is_routine = false;
        self.is_slow = true;
        let fetch = Operation::Fetch;
        self.log(&fetch.title(), &fetch.describe(), cx);
        self.tell(&fetch, false, cx);
        cx.notify();
    }

    /// A fetch nobody has asked for. It speaks only when something is wrong, and says it once.
    pub fn fetch_routinely(&mut self, cx: &mut Context<Self>) {
        if self.running.is_none() {
            self.starts_routine = true;
            self.perform(Operation::Fetch, cx);
            self.starts_routine = false;
        }
    }

    /// What was done here before RGit was closed.
    fn read_journal(&mut self, cx: &mut Context<Self>) {
        let read = self.read(|repo| Ok(repo.journal()), cx);
        cx.spawn(async move |this, cx| {
            if let Ok(journal) = read.await {
                let _ = this.update(cx, |this, cx| {
                    // Something was done meanwhile: what is saved does not lead here any more.
                    if this.journal.next_undo().is_none() && this.running.is_none() {
                        this.journal = journal;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn record(&mut self, steps: impl IntoIterator<Item = Step>, cx: &mut Context<Self>) {
        for step in steps {
            self.journal.record(step);
        }
        self.keep_journal(cx);
    }

    fn keep_journal(&mut self, cx: &mut Context<Self>) {
        let (path, journal) = (self.path.clone(), self.journal.clone());
        let before = self.keeping.take();
        self.keeping = Some(cx.background_spawn(async move {
            if let Some(before) = before {
                before.await;
            }
            // Where nothing can be written, undo works until the tab is closed.
            let _ = Repo::discover(path).and_then(|repo| repo.keep_journal(&journal));
        }));
    }

    /// What taking back so many steps would change on servers. Ask before [`Repository::undo`].
    pub fn undo_on_server(&self, count: usize) -> Vec<String> {
        let steps = self.journal.undoable().take(count);
        steps.flat_map(Step::on_server).collect()
    }

    pub fn redo_on_server(&self, count: usize) -> Vec<String> {
        let steps = self.journal.redoable().take(count);
        steps.flat_map(Step::on_server).collect()
    }

    /// Takes back the newest `count` steps. With `leaves_servers` what was pushed stays there, and
    /// only the other steps are taken back.
    pub fn undo(&mut self, count: usize, leaves_servers: bool, cx: &mut Context<Self>) {
        let steps = self.journal.undoable().take(count).cloned().collect();
        self.revert("Undo", steps, leaves_servers, Journal::undone, cx);
    }

    pub fn redo(&mut self, count: usize, cx: &mut Context<Self>) {
        let steps = self.journal.redoable().take(count).cloned().collect();
        self.revert("Redo", steps, false, Journal::redone, cx);
    }

    fn revert(
        &mut self,
        verb: &'static str,
        steps: Vec<Step>,
        leaves_servers: bool,
        then: fn(&mut Journal),
        cx: &mut Context<Self>,
    ) {
        let Some(first) = steps.first() else {
            return;
        };
        let title = match steps.len() {
            1 => format!("{verb}: {}", first.title()),
            count => format!("{verb}: {count} steps"),
        };
        if self.running.is_some() {
            // Behind files on their way into the commit the last step is not known yet.
            if !self.is_staging && self.can_wait(&title, cx) {
                self.asked = Some(title.into());
                self.queue.push_back(Waiting::Back {
                    verb,
                    steps,
                    leaves_servers,
                    then,
                });
                cx.notify();
            }
            return;
        }
        let stays = move |step: &Step| leaves_servers && !step.on_server().is_empty();
        if steps.iter().all(stays) {
            for _ in &steps {
                self.journal.forget_next();
            }
            self.keep_journal(cx);
            return cx.notify();
        }
        self.log(&title, "", cx);
        let path = self.path.clone();
        let all = steps.clone();
        self.work(
            title.into(),
            Watch::default(),
            move |repo| {
                let mut repo = Some(repo);
                for (done, step) in steps.iter().enumerate() {
                    if stays(step) {
                        continue;
                    }
                    // Each step has changed what the last reading knows.
                    let result = repo
                        .take()
                        .map_or_else(|| Repo::discover(&path), Ok)
                        .and_then(|repo| repo.revert(step));
                    match result {
                        Ok(()) => {}
                        Err(error) if done == 0 => return Err(error),
                        // Those before it are taken back, and stay so.
                        Err(error) => return Ok((done, Some(error))),
                    }
                }
                Ok((steps.len(), None))
            },
            move |this, title, (done, error), cx| {
                let gone = all.iter().take(done).filter(|step| !stays(step));
                let gone: Vec<_> = gone.flat_map(Step::leaves).collect();
                if !gone.is_empty() {
                    cx.emit(RepositoryEvent::FoldersGone(gone));
                }
                for step in all.iter().take(done) {
                    if stays(step) {
                        this.journal.forget_next();
                    } else {
                        then(&mut this.journal);
                    }
                }
                this.keep_journal(cx);
                if let (Some(error), Some(failed)) = (error, all.get(done)) {
                    let said = format!("{}: {error}", failed.title());
                    this.tell_guest(Err(&said));
                    if let Some(logged) = this.logged {
                        commands::finish(logged, End::Failed, &said, cx);
                    }
                    cx.emit(RepositoryEvent::Failed {
                        title: format!("{title} stopped after {done}").into(),
                        said: said.into(),
                    });
                }
            },
            cx,
        );
    }

    /// Runs what the user has typed. Nothing happens while something else runs.
    pub fn type_in(
        &mut self,
        typed: Typed,
        columns: usize,
        stop: Stop,
        say: Sender<Said>,
        cx: &mut Context<Self>,
    ) {
        if self.running.is_some() {
            return;
        }
        let command = typed.to_string();
        self.log(TYPED, &command, cx);
        let title: String = command.chars().take(40).collect();
        let was_paused = self.side.progress.is_some();
        self.work(
            title.into(),
            Watch::default(),
            move |repo| {
                // Nobody listens when the tab was closed. The command still comes to its end.
                let answer = repo.type_in(&typed, columns, &stop, &mut |text| {
                    let _ = say.send_blocking(Said::Text(text.to_vec()));
                });
                let _ = say.send_blocking(Said::End(Ending {
                    code: answer.code,
                    was_stopped: answer.was_stopped,
                    was_cut: answer.was_cut,
                }));
                Ok(answer)
            },
            move |this, title, answer, cx| {
                let said = ansi::plain(&answer.said);
                let is_paused = answer.is_paused && !was_paused;
                let end = if is_paused {
                    Some(End::Paused)
                } else {
                    (!answer.is_success()).then_some(End::Failed)
                };
                if let Some((logged, end)) = this.logged.zip(end) {
                    let said = if answer.was_stopped {
                        "Stopped."
                    } else {
                        &said
                    };
                    commands::finish(logged, end, said, cx);
                }
                this.record(answer.steps, cx);
                if is_paused {
                    cx.emit(RepositoryEvent::Paused {
                        title,
                        said: said.into(),
                    });
                }
            },
            cx,
        );
    }

    fn log(&mut self, title: &str, command: &str, cx: &mut App) {
        let title = match &self.guest {
            Some(guest) => format!("{title} (asked by {})", guest.who),
            None => title.to_owned(),
        };
        self.logged = Some(commands::begin(&self.path, &title, command, cx));
    }

    /// The one place where the repository is changed, so two changes never overlap.
    fn work<T: Send + 'static>(
        &mut self,
        title: SharedString,
        watch: Watch,
        change: impl FnOnce(Repo) -> rgit_core::Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, SharedString, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.running.is_some() {
            return;
        }
        self.running = Some(title.clone());
        self.is_routine = self.starts_routine;
        self.is_slow = false;
        self.watch = watch;
        if !self.is_routine {
            let doing = Doing {
                kind: Kind::Other,
                words: title.clone(),
                watch: self.watch.clone(),
                asks_server: false,
                waits: false,
                is_shown: false,
            };
            self.activity
                .update(cx, |activity, cx| activity.begin(doing, cx));
        }
        self.patience = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PATIENCE).await;
            let _ = this.update(cx, |this, cx| {
                this.is_slow = this.running.is_some();
                if this.is_slow && !this.is_routine {
                    this.activity.update(cx, Activity::show);
                }
                cx.notify();
            });
        }));
        let path = self.path.clone();
        let change = cx.background_spawn(async move { change(Repo::discover(path)?) });
        self.working = Some(cx.spawn(async move |this, cx| {
            let result = change.await;
            let _ = this.update(cx, |this, cx| {
                this.running = None;
                this.is_slow = false;
                this.patience = None;
                this.is_staging = false;
                let is_done = result.is_ok();
                let problem = result.as_ref().err().map(|error| match error {
                    rgit_core::Error::Stopped => "The user has stopped it.".to_owned(),
                    error => error.to_string(),
                });
                let end = match &result {
                    Ok(_) => activity::End::Done,
                    Err(rgit_core::Error::Stopped) => activity::End::Quiet,
                    Err(_) => activity::End::Failed,
                };
                if let Some(logged) = this.logged {
                    commands::ended(logged, &result, cx);
                }
                match result {
                    Ok(result) => {
                        if this.is_routine {
                            this.routine_problem = None;
                        }
                        then(this, title, result, cx);
                    }
                    Err(rgit_core::Error::Stopped) => {
                        cx.emit(RepositoryEvent::Stopped(title));
                    }
                    Err(error) => {
                        let said = SharedString::from(error.to_string());
                        let is_known =
                            this.is_routine && this.routine_problem.as_ref() == Some(&said);
                        if this.is_routine {
                            this.routine_problem = Some(said.clone());
                        }
                        if !is_known {
                            cx.emit(RepositoryEvent::Failed {
                                title: format!("{title} failed").into(),
                                said,
                            });
                        }
                    }
                }
                this.tell_guest(problem.as_deref().map_or(Ok("done"), Err));
                // What nobody has asked for may fail without taking anything else along.
                if !this.is_routine {
                    if !is_done {
                        this.forget_waiting();
                    }
                    if this.asked.is_none() {
                        this.end_activity(end, cx);
                    }
                }
                let next = this.queue.pop_front();
                if !matches!(
                    next,
                    Some(Waiting::Change(
                        Operation::Stage { .. }
                            | Operation::Unstage { .. }
                            | Operation::StageLines(_)
                    ))
                ) {
                    this.asked = None;
                }
                match next {
                    Some(Waiting::Change(next)) => this.perform(next, cx),
                    Some(Waiting::Back {
                        verb,
                        steps,
                        leaves_servers,
                        then,
                    }) => this.revert(verb, steps, leaves_servers, then, cx),
                    // Also after a failure: Git may have done a part of the work.
                    None => this.refresh(cx),
                }
            });
        }));
        cx.notify();
    }
}

/// Everything that has arrived, so a burst of pages costs one frame and not one frame each.
async fn next_batch(receiver: &Receiver<Update>) -> Option<Vec<Update>> {
    let mut updates = vec![receiver.recv().await.ok()?];
    while let Ok(update) = receiver.try_recv() {
        updates.push(update);
    }
    Some(updates)
}

fn read_status(path: &Path, _: &Scope, _: Known, sender: &Sender<Update>) -> rgit_core::Result<()> {
    let Ok(repo) = Repo::discover(path) else {
        return Ok(()); // `read_history` reports it.
    };
    let _ = sender.send_blocking(Update::Status(repo.status()?));
    Ok(())
}

fn read_side(path: &Path, _: &Scope, _: Known, sender: &Sender<Update>) -> rgit_core::Result<()> {
    let Ok(repo) = Repo::discover(path) else {
        return Ok(());
    };
    let mut divergence = HashMap::new();
    let refs = repo.refs()?;
    for branch in &refs.branches {
        if let Some(distance) = repo.divergence(branch)? {
            divergence.insert(branch.name.clone(), distance);
        }
    }
    let main = repo.main_branch(&refs);
    let offered = match (refs.head.branch(), &main) {
        (Some(head), Some(main)) => repo.chain(&refs, head, main),
        _ => Ok(Vec::new()),
    };
    let _ = sender.send_blocking(Update::Side(Box::new(Side {
        remotes: repo.remotes()?,
        identity: repo.identity(),
        progress: repo.progress(),
        // The rest is worth showing without them.
        bisect: repo.bisect().unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read the search for a broken commit");
            None
        }),
        modules: repo.modules().unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read the submodules");
            Vec::new()
        }),
        divergence,
        stacks: repo.stacks(&refs).unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read the stacks");
            Vec::new()
        }),
        offered: offered.unwrap_or_default(),
        main,
        stopped_at: repo.stopped_at(),
    })));
    Ok(())
}

/// What the start page says about a repository that is not open.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub branch: String,
    pub changes: usize,
    pub divergence: Divergence,
}

/// Blocks: for the background only. So do the functions below.
pub fn summary(path: &Path) -> rgit_core::Result<Summary> {
    let repo = Repo::discover(path)?;
    let refs = repo.refs()?;
    let divergence = match refs.current() {
        Some(branch) => repo.divergence(branch)?,
        None => None,
    };
    Ok(Summary {
        branch: refs.head.branch().unwrap_or("Detached HEAD").to_owned(),
        changes: repo.status()?.files.len(),
        divergence: divergence.unwrap_or_default(),
    })
}

/// What of a repository is only on this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Left {
    pub path: PathBuf,
    pub unsent: Vec<Unsent>,
    pub changes: usize,
    pub stashes: usize,
}

impl Left {
    /// Stashes alone are nothing that anybody has forgotten to finish.
    pub fn is_nothing(&self) -> bool {
        self.unsent.is_empty() && self.changes == 0
    }
}

pub fn left(path: &Path) -> rgit_core::Result<Left> {
    let repo = Repo::discover(path)?;
    Ok(Left {
        path: path.to_owned(),
        unsent: repo.unsent()?,
        changes: repo.status()?.files.len(),
        stashes: repo.refs()?.stashes.len(),
    })
}

/// Names and addresses of the servers of a repository that is not open.
pub fn remotes(path: &Path) -> rgit_core::Result<Vec<(String, String)>> {
    Repo::discover(path)?.remotes()
}

pub fn create(path: &Path) -> rgit_core::Result<()> {
    Repo::init(path).map(drop)
}

/// What `clone_into` runs, as it would be typed.
pub fn clone_command(url: &str, path: &Path) -> String {
    GitCommand::new(["clone", url, &path.to_string_lossy()]).to_string()
}

pub fn clone_into(url: &str, path: &Path) -> rgit_core::Result<()> {
    Repo::clone_from(url, path).map(drop)
}

/// The last part of the path, which people know a repository by.
pub fn folder_name(path: &Path) -> SharedString {
    std::path::absolute(path)
        .ok()
        .and_then(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_else(|| path.display().to_string())
        .into()
}

fn read_history(
    path: &Path,
    scope: &Scope,
    known: Known,
    sender: &Sender<Update>,
) -> rgit_core::Result<()> {
    let repo = Repo::discover(path)?;
    let refs = Arc::new(repo.refs()?);
    let divergence = match refs.current() {
        Some(branch) => repo.divergence(branch)?,
        None => None,
    };
    let is_known = known == Some((refs.clone(), scope.clone()));
    if sender
        .send_blocking(Update::Refs(refs.clone(), divergence, scope.clone()))
        .is_err()
        || is_known
    {
        return Ok(());
    }
    repo.read_history(&refs, tips(&refs, scope), |page| {
        match sender.send_blocking(Update::Page(page)) {
            Ok(()) => ControlFlow::Continue(()),
            Err(_) => ControlFlow::Break(()),
        }
    })?;
    let _ = sender.send_blocking(Update::HistoryComplete);
    Ok(())
}

/// Where the graph starts. A branch that is gone shows everything instead of nothing.
fn tips(refs: &Refs, scope: &Scope) -> Vec<ObjectId> {
    let branch = match scope {
        Scope::All => None,
        Scope::Current => refs.current(),
        Scope::Branch(name) => {
            if let Some(remote) = refs.remotes.iter().find(|branch| branch.name == *name) {
                return vec![remote.id];
            }
            refs.branch(name)
        }
    };
    match branch {
        Some(branch) => {
            let upstream = branch.upstream.as_ref().and_then(|upstream| upstream.id);
            std::iter::once(branch.id).chain(upstream).collect()
        }
        None => refs.tips(),
    }
}

fn labels(refs: &Refs) -> HashMap<ObjectId, Vec<Label>> {
    let mut labels: HashMap<_, Vec<_>> = HashMap::new();
    let mut add = |id, name: &str, kind| {
        labels.entry(id).or_default().push(Label {
            name: SharedString::from(name.to_owned()),
            kind,
        });
    };
    if let Head::Detached { id } = refs.head {
        add(id, "HEAD", LabelKind::Current);
    }
    // The current branch first: it is the one that must stay visible in a narrow window.
    if let Some(branch) = refs.current() {
        add(branch.id, &branch.name, LabelKind::Current);
    }
    for branch in &refs.branches {
        if refs.head.branch() != Some(&branch.name) {
            add(branch.id, &branch.name, LabelKind::Branch);
        }
    }
    for branch in &refs.remotes {
        add(branch.id, &branch.name, LabelKind::Remote);
    }
    for tag in &refs.tags {
        add(tag.id, &tag.name, LabelKind::Tag);
    }
    for stash in &refs.stashes {
        add(stash.id, "stash", LabelKind::Stash);
    }
    labels
}
