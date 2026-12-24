//! All files of a commit: their tree, what is in a folder, and any file as it was then.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ops::Range,
    path::Path,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, HighlightStyle, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement, Pixels, Render, ScrollStrategy, SharedString, StatefulInteractiveElement,
    Styled, StyledText, Subscription, Task, TestSupportExt as _, UniformListScrollHandle, Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
        WindowExt as _, h_flex,
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
        notification::Notification,
        resizable::resizable_panel,
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use rgit_core::{
    Change, Comparison, Details, FileVersion, Node, NodeKind, ObjectId, Operation, Tree,
};

use crate::{
    actions::{
        Copy, Dismiss, FoldItem, GoBack, GoForward, NewerCommit, OlderCommit, OpenSelected,
        Perform, SearchText, SelectNext, SelectPrevious, ToggleTimeline, UnfoldItem,
    },
    controls,
    diff::{DiffEvent, DiffView, FileView, Target},
    files::{self, header, selected},
    motion,
    repository::Repository,
    session,
    state::ProjectState,
    theme, time,
};

mod timeline;

use timeline::{Shift, Timeline};

/// Its keys work here, also in the code of a file. Those for staging do not.
pub const KEYS: &str = "Explorer";

/// Nobody reads more search results.
const MAX_FOUND: usize = 500;
/// Whoever only passes a folder does not need to know who has changed what in it.
const PATIENCE: Duration = Duration::from_millis(150);
/// The rows of an opened folder come in one after another.
const ROW_DELAY: Duration = Duration::from_millis(12);
const ROW_ENTRY: Duration = Duration::from_millis(200);
const ENTERING: usize = 24;

pub struct Explorer {
    repository: Entity<Repository>,
    viewer: Entity<DiffView>,
    filter: Entity<InputState>,
    /// The commit that is wanted, and the one that is on the screen.
    commit: Option<ObjectId>,
    details: Option<Details>,
    tree: Arc<Tree>,
    /// The chosen file or folder. Empty for the root.
    path: String,
    is_folder: bool,
    unfolded: BTreeSet<String>,
    /// The rows of the tree, or what the filter has found.
    rows: Rc<Vec<usize>>,
    is_filtered: bool,
    /// What the commit has changed, and the folders with something changed inside.
    changes: HashMap<String, Change>,
    changed_folders: HashSet<String>,
    changes_of: Option<ObjectId>,
    listing: Listing,
    /// A folder that was just opened: its rows are on their way.
    opened: Option<(String, Instant)>,
    entrance: motion::Entrance<String>,
    timeline: Timeline,
    /// Another commit has come: its rows are on their way.
    shift: Option<Shift>,
    problem: Option<SharedString>,
    /// Behind another page it does not read.
    is_open: bool,
    /// Whether there is a place to go back to, and one to go forward.
    ways: (bool, bool),
    focus: FocusHandle,
    tree_scroll: UniformListScrollHandle,
    list_scroll: UniformListScrollHandle,
    list_width: Rc<std::cell::Cell<Pixels>>,
    reading: Option<Task<()>>,
    searching: Option<Task<()>>,
    describing: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

/// What is in the chosen folder.
#[derive(Default)]
struct Listing {
    folder: String,
    rows: Vec<usize>,
    sizes: HashMap<ObjectId, u64>,
    last: HashMap<String, FileVersion>,
}

pub enum ExplorerEvent {
    /// Go to this commit. The page stays and shows its files.
    Reveal(ObjectId),
    /// To the commit above or below in the graph.
    Step {
        is_newer: bool,
    },
    /// To a line of a file in a commit, from this line.
    Go {
        commit: ObjectId,
        path: String,
        line: u32,
        from: u32,
    },
    Close,
}

impl EventEmitter<ExplorerEvent> for Explorer {}

impl Explorer {
    pub fn new(
        repository: Entity<Repository>,
        state: &ProjectState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find a file"));
        let viewer = cx.new(|cx| DiffView::browsing(repository.clone(), cx));
        let subscriptions = [
            cx.subscribe(&filter, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search(true, cx);
                }
            }),
            cx.subscribe_in(&viewer, window, |this, _, event, window, cx| match event {
                DiffEvent::Reveal(id) => cx.emit(ExplorerEvent::Reveal(*id)),
                DiffEvent::Version(id, path) => {
                    this.viewer
                        .update(cx, |viewer, cx| viewer.show_view(FileView::Content, cx));
                    this.path.clone_from(path);
                    cx.emit(ExplorerEvent::Reveal(*id));
                    // It may have been this commit already, and only the name another one.
                    this.open(&path.clone(), cx);
                }
                DiffEvent::OpenFolder(path) => this.open(path, cx),
                DiffEvent::Save => this.save(this.path.clone(), window, cx),
                DiffEvent::Go {
                    commit,
                    path,
                    line,
                    from,
                } => cx.emit(ExplorerEvent::Go {
                    commit: *commit,
                    path: path.clone(),
                    line: *line,
                    from: *from,
                }),
                DiffEvent::MakeRoom => {}
            }),
        ];
        Self {
            repository,
            viewer,
            filter,
            commit: None,
            details: None,
            tree: Arc::default(),
            path: state.browsed.clone().unwrap_or_default(),
            is_folder: true,
            unfolded: state.unfolded.clone(),
            rows: Rc::default(),
            is_filtered: false,
            changes: HashMap::new(),
            changed_folders: HashSet::new(),
            changes_of: None,
            listing: Listing::default(),
            opened: None,
            entrance: motion::Entrance::default(),
            timeline: Timeline::default(),
            shift: None,
            problem: None,
            is_open: false,
            ways: (false, false),
            focus: cx.focus_handle(),
            tree_scroll: UniformListScrollHandle::new(),
            list_scroll: UniformListScrollHandle::new(),
            list_width: Rc::default(),
            reading: None,
            searching: None,
            describing: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn keep_in(&self, state: &mut ProjectState) {
        state.browsed = (!self.path.is_empty()).then(|| self.path.clone());
        state.unfolded.clone_from(&self.unfolded);
    }

    pub fn viewer(&self) -> &Entity<DiffView> {
        &self.viewer
    }

    /// The commit whose files are on the screen.
    pub fn commit(&self) -> Option<ObjectId> {
        self.details.as_ref().map(|details| details.id)
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// The paths in the tree, or those that were found.
    pub fn rows(&self) -> Vec<&str> {
        let nodes = self.rows.iter().filter_map(|ix| self.tree.nodes.get(*ix));
        nodes.map(|node| &*node.path).collect()
    }

    /// The names in the chosen folder.
    pub fn listed(&self) -> Vec<&str> {
        let rows = self.listing.rows.iter();
        let nodes = rows.filter_map(|ix| self.tree.nodes.get(*ix));
        nodes.map(Node::name).collect()
    }

    pub fn change_of(&self, path: &str) -> Option<Change> {
        self.changes.get(path).copied()
    }

    pub fn filter(&self) -> &Entity<InputState> {
        &self.filter
    }

    pub fn set_open(&mut self, is_open: bool, cx: &mut Context<Self>) {
        self.is_open = is_open;
        if is_open {
            self.read(cx);
        } else {
            self.timeline.stop();
        }
        cx.notify();
    }

    /// Shows the files of another commit. The chosen file stays the same.
    pub fn show(&mut self, commit: Option<ObjectId>, cx: &mut Context<Self>) {
        if self.commit != commit {
            // Somebody has gone elsewhere. The journey ends here.
            self.timeline.stop();
            self.commit = commit;
            self.reading = None;
            self.problem = None;
            cx.notify();
            self.read(cx);
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.commit.filter(|_| self.is_open) else {
            return;
        };
        if self.commit() == Some(id) || self.reading.is_some() {
            return;
        }
        let known = self.tree.id;
        let read = self.repository.read(cx).read(
            move |repo| Ok((repo.details(id)?, repo.tree(id, known)?)),
            cx,
        );
        // The files from before stay until then: two commits have almost the same ones.
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match result {
                    Ok((details, tree)) => this.arrived(details, tree, cx),
                    Err(error) => {
                        this.problem = Some(error.to_string().into());
                        cx.notify();
                    }
                }
                // On a journey the next stop may have been reached meanwhile.
                if this.problem.is_none() && this.commit() != this.commit {
                    this.read(cx);
                }
            });
        }));
    }

    fn arrived(&mut self, details: Details, tree: Option<Tree>, cx: &mut Context<Self>) {
        let is_first = self.details.is_none();
        if is_first {
            // Later ones are read when a name is asked for: only their new files are new then.
            self.repository.read(cx).prepare_names(details.id, cx);
        }
        self.problem = None;
        self.details = Some(details);
        self.changes_of = None;
        self.changes.clear();
        self.changed_folders.clear();
        let moves = !is_first && !self.is_filtered && motion::is_on(cx);
        if let Some(tree) = tree {
            self.shift = moves.then(|| self.begin_shift());
            self.tree = Arc::new(tree);
            // Positions in the old tree mean nothing in this one.
            self.rows = Rc::default();
            self.listing.rows.clear();
            if self.is_filtered || self.searching.is_some() {
                self.search(false, cx);
            }
        }
        if is_first {
            self.unfold_to(&self.path.clone());
        }
        self.lay_out();
        self.content_read(cx);
        self.show_path(cx);
        if is_first {
            self.scroll_to_path();
        }
    }

    /// What the commit has changed may be known now.
    pub fn content_read(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.commit().filter(|id| self.changes_of != Some(*id)) else {
            return;
        };
        let Some(content) = self.repository.read(cx).content(id).cloned() else {
            return;
        };
        self.changes_of = Some(id);
        for change in &content.changes {
            let mut folder = &*change.path;
            while let Some((parent, _)) = folder.rsplit_once('/') {
                if !self.changed_folders.insert(parent.to_owned()) {
                    break;
                }
                folder = parent;
            }
            self.changes.insert(change.path.clone(), change.change);
        }
        self.viewer.update(cx, DiffView::find_added);
        cx.notify();
    }

    fn lay_out(&mut self) {
        if !self.is_filtered {
            let rows = self.tree.visible(|path| self.unfolded.contains(path));
            self.rows = Rc::new(rows);
        }
    }

    fn unfold_to(&mut self, path: &str) {
        for (at, _) in path.match_indices('/') {
            self.unfolded.insert(path[..at].to_owned());
        }
    }

    pub fn set_ways(&mut self, ways: (bool, bool), cx: &mut Context<Self>) {
        if self.ways != ways {
            self.ways = ways;
            cx.notify();
        }
    }

    /// Goes to a file or a folder. An empty path is the root.
    pub fn open(&mut self, path: &str, cx: &mut Context<Self>) {
        path.clone_into(&mut self.path);
        self.unfold_to(path);
        self.lay_out();
        self.scroll_to_path();
        self.show_path(cx);
    }

    fn show_path(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.commit() else {
            return;
        };
        // One that is not in this commit is still what it was.
        if self.path.is_empty() {
            self.is_folder = true;
        } else if let Some(node) = self.node(&self.path) {
            self.is_folder = node.kind == NodeKind::Folder;
        } else if self.listing.folder != self.path {
            self.is_folder = false;
        }
        if self.is_folder {
            self.list(id, cx);
        }
        let target = (!self.is_folder).then(|| Target {
            comparison: Comparison::Commit(id),
            path: self.path.clone(),
            from: None,
            is_conflicted: false,
            is_new: false,
        });
        self.viewer.update(cx, |viewer, cx| viewer.show(target, cx));
        cx.notify();
    }

    fn node(&self, path: &str) -> Option<&Node> {
        self.tree.nodes.get(self.tree.find(path)?)
    }

    /// Names are there at once. Sizes and the last changes follow.
    fn list(&mut self, id: ObjectId, cx: &mut Context<Self>) {
        if self.listing.folder != self.path {
            self.listing = Listing {
                folder: self.path.clone(),
                ..Listing::default()
            };
            self.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        self.listing.rows = self.tree.children(&self.path);
        let nodes = self.listing.rows.iter();
        let nodes = nodes.filter_map(|ix| self.tree.nodes.get(*ix));
        let files: Vec<_> = nodes
            .filter(|node| node.kind == NodeKind::File)
            .map(|node| node.id)
            .collect();
        let folder = self.path.clone();
        let repository = self.repository.clone();
        self.describing = Some(cx.spawn(async move |this, cx| {
            let sizes = repository.read_with(cx, |repository, cx| {
                repository.read(move |repo| Ok(repo.file_sizes(&files)), cx)
            });
            let sizes = sizes.await.unwrap_or_default();
            let is_alive = this.update(cx, |this, cx| {
                this.listing.sizes = sizes;
                cx.notify();
            });
            cx.background_executor().timer(PATIENCE).await;
            if is_alive.is_err() {
                return;
            }
            let last = repository.read_with(cx, |repository, cx| {
                repository.read(move |repo| repo.last_changes(id, &folder), cx)
            });
            match last.await {
                Ok(last) => {
                    let _ = this.update(cx, |this, cx| {
                        this.listing.last = last;
                        cx.notify();
                    });
                }
                Err(error) => tracing::warn!(%error, "could not read the last changes"),
            }
        }));
    }

    fn search(&mut self, starts_over: bool, cx: &mut Context<Self>) {
        let text = self.filter.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.searching = None;
            if std::mem::take(&mut self.is_filtered) {
                self.unfold_to(&self.path.clone());
                self.lay_out();
                self.scroll_to_path();
            }
            cx.notify();
            return;
        }
        let tree = self.tree.clone();
        let found = cx.background_spawn(async move { tree.search(&text, MAX_FOUND) });
        self.searching = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.searching = None;
                this.is_filtered = true;
                this.rows = Rc::new(found);
                if starts_over {
                    this.tree_scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
                cx.notify();
            });
        }));
    }

    fn position(&self) -> Option<usize> {
        let ix = self.tree.find(&self.path)?;
        self.rows.iter().position(|row| *row == ix)
    }

    fn scroll_to_path(&self) {
        if let Some(at) = self.position() {
            self.tree_scroll.scroll_to_item(at, ScrollStrategy::Center);
        }
    }

    fn move_selection(&mut self, is_down: bool, cx: &mut Context<Self>) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let at = match self.position() {
            Some(at) if is_down => (at + 1).min(last),
            Some(at) => at.saturating_sub(1),
            None => 0,
        };
        let node = self.rows.get(at).and_then(|ix| self.tree.nodes.get(*ix));
        if let Some(path) = node.map(|node| node.path.to_string()) {
            self.path = path;
            self.tree_scroll.scroll_to_item(at, ScrollStrategy::Nearest);
            self.show_path(cx);
        }
    }

    fn set_unfolded(&mut self, path: &str, is_unfolded: bool, cx: &mut Context<Self>) {
        if is_unfolded {
            self.unfolded.insert(path.to_owned());
            self.opened = motion::is_on(cx).then(|| (path.to_owned(), Instant::now()));
        } else {
            self.unfolded.remove(path);
        }
        self.lay_out();
        cx.notify();
    }

    /// Opens the folder, or goes into it.
    fn unfold(&mut self, cx: &mut Context<Self>) {
        if !self.is_folder || self.path.is_empty() || self.is_filtered {
            return;
        }
        if self.unfolded.contains(&self.path) {
            self.move_selection(true, cx);
        } else {
            self.set_unfolded(&self.path.clone(), true, cx);
        }
    }

    /// Closes the folder, or goes to the one around it.
    fn fold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return self.focus.focus(window, cx);
        }
        if self.is_filtered {
            return;
        }
        if self.is_folder && self.unfolded.contains(&self.path) {
            return self.set_unfolded(&self.path.clone(), false, cx);
        }
        if let Some((folder, _)) = self.path.clone().rsplit_once('/') {
            self.open(folder, cx);
        }
    }

    fn fold_all(&mut self, cx: &mut Context<Self>) {
        self.unfolded.clear();
        self.lay_out();
        cx.notify();
    }

    /// Enter: into the folder, or from the list into the code.
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Something was typed: the best result is what is meant.
        let is_among = self.position().is_some();
        if self.is_filtered && !is_among {
            self.move_selection(true, cx);
            return self.focus.focus(window, cx);
        }
        if !self.is_folder {
            return self.viewer.focus_handle(cx).focus(window, cx);
        }
        if self.is_filtered {
            return self.leave_filter(window, cx);
        }
        let is_unfolded = self.unfolded.contains(&self.path);
        self.set_unfolded(&self.path.clone(), !is_unfolded, cx);
    }

    /// Goes to a file that somebody has jumped to. The tree shows where it is.
    pub fn jump(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let is_filtered = self.is_filtered && self.searching.is_none();
        let is_found = is_filtered && self.rows().contains(&path);
        if !is_found && !self.filter.read(cx).value().is_empty() {
            self.filter
                .update(cx, |filter, cx| filter.set_value("", window, cx));
            self.is_filtered = false;
            // One that is still looking would bring the filter back.
            self.searching = None;
        }
        self.open(path, cx);
    }

    fn leave_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter
            .update(cx, |filter, cx| filter.set_value("", window, cx));
        self.search(true, cx);
        self.focus.focus(window, cx);
    }

    /// Escape: first the filter goes, then the page.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_text = !self.filter.read(cx).value().is_empty();
        if has_text {
            self.leave_filter(window, cx);
        } else if self.focus.is_focused(window) {
            cx.emit(ExplorerEvent::Close);
        } else {
            self.focus.focus(window, cx);
        }
    }

    fn save(&self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.commit() else {
            return;
        };
        let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
        let place = self.repository.read(cx).path().to_owned();
        let asked = cx.prompt_for_new_path(&place, Some(&name));
        let repository = self.repository.clone();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(to))) = asked.await else {
                return;
            };
            let shown = to.display().to_string();
            let saved = repository.read_with(cx, |repository, cx| {
                repository.read(move |repo| repo.save_file(&path, id, &to), cx)
            });
            let saved = saved.await;
            let _ = cx.update(|window, cx| {
                let note = match saved {
                    Ok(()) => Notification::success(shown).title(format!("Saved {name}")),
                    Err(error) => Notification::error(error.to_string())
                        .title(format!("Could not save {name}"))
                        .autohide(false),
                };
                window.push_notification(note, cx);
            });
        })
        .detach();
    }

    fn click(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let is_folder = self
            .node(path)
            .is_some_and(|node| node.kind == NodeKind::Folder);
        let was_chosen = self.path == path;
        path.clone_into(&mut self.path);
        if is_folder && !self.is_filtered {
            let is_unfolded = self.unfolded.contains(path);
            // The first click on an open folder shows what is in it. It must not close it.
            if !is_unfolded || was_chosen {
                self.set_unfolded(path, !is_unfolded, cx);
            }
        }
        self.show_path(cx);
    }

    /// How far row `ix` of the tree has come in, when its folder was just opened.
    fn entry(&self, ix: usize, path: &str) -> f32 {
        let Some((folder, since)) = &self.opened else {
            return 1.;
        };
        let is_inside = path
            .strip_prefix(&**folder)
            .is_some_and(|rest| rest.starts_with('/'));
        if !is_inside {
            return 1.;
        }
        let first = self.tree.find(folder);
        let first = first.and_then(|first| self.rows.iter().position(|row| *row == first));
        let late = ix.saturating_sub(first.unwrap_or(ix)).min(ENTERING);
        #[expect(clippy::cast_possible_truncation, reason = "at most ENTERING")]
        let passed = since.elapsed().saturating_sub(ROW_DELAY * late as u32);
        motion::settle(motion::part(passed, ROW_ENTRY))
    }

    /// Leads to the files of any branch or tag.
    fn render_places(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let places: Vec<(SharedString, IconName, ObjectId)> = match self.repository.read(cx).refs()
        {
            Some(refs) => {
                let branches = refs.branches.iter();
                let branches = branches.map(|at| (&at.name, IconName::GitBranch, at.id));
                let tags = refs.tags.iter().map(|at| (&at.name, IconName::Tag, at.id));
                let all = branches.chain(tags);
                all.map(|(name, icon, id)| (name.into(), icon, id))
                    .collect()
            }
            None => Vec::new(),
        };
        let here = places.iter().find(|(_, _, id)| Some(*id) == self.commit);
        let (label, icon) = here.map_or_else(
            || ("Go to".into(), IconName::GitCommitHorizontal),
            |(name, icon, _)| (name.clone(), *icon),
        );
        let (view, commit) = (cx.entity(), self.commit);
        controls::action("place")
            .h(theme::FILTER_HEIGHT)
            .px_2()
            .max_w(theme::SIDEBAR_WIDTH)
            .icon(icon)
            .label(label)
            .disabled(places.is_empty())
            .dropdown_caret(true)
            .tooltip("The files of a branch or tag")
            .dropdown_menu(move |menu, _, _| {
                let mut last = None;
                let mut menu = menu.scrollable(true);
                for (name, icon, id) in &places {
                    if last.is_some_and(|last| last != *icon) {
                        menu = menu.separator();
                    }
                    last = Some(*icon);
                    let (view, id) = (view.clone(), *id);
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(Some(id) == commit)
                            .on_click(move |_, _, cx| {
                                view.update(cx, |_, cx| cx.emit(ExplorerEvent::Reveal(id)));
                            }),
                    );
                }
                menu
            })
    }

    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let dim = || {
            div()
                .flex_none()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
        };
        let about = self.details.as_ref().map(|details| {
            let hash = details.id.to_hex_with_len(7).to_string();
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_3()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_semibold()
                        .child(details.subject.clone()),
                )
                .child(dim().child(details.author.clone()))
                .child(dim().child(time::moment(details.time, details.offset)))
                .child(
                    dim()
                        .font_family(colors.mono_font_family.clone())
                        .child(hash),
                )
        });
        let step = |id: &'static str, icon, is_newer| {
            controls::icon(id)
                .icon(icon)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ExplorerEvent::Step { is_newer })))
        };
        header(cx)
            .child(
                h_flex()
                    .flex_none()
                    .child(
                        controls::icon("go back")
                            .icon(IconName::ArrowLeft)
                            .disabled(!self.ways.0)
                            .tooltip_with_action("Back", &GoBack, Some(KEYS))
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(GoBack), cx)),
                    )
                    .child(
                        controls::icon("go forward")
                            .icon(IconName::ArrowRight)
                            .disabled(!self.ways.1)
                            .tooltip_with_action("Forward", &GoForward, Some(KEYS))
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(GoForward), cx);
                            }),
                    ),
            )
            .child(self.render_places(cx))
            .children(about)
            .when(self.details.is_none(), |header| {
                header.child(div().flex_1())
            })
            .child(
                controls::icon("time machine")
                    .icon(IconName::ClockFading)
                    .selected(session::settings(cx).shows_timeline)
                    .tooltip("Go through time: the graph below the files")
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(ToggleTimeline), cx);
                    }),
            )
            .child(
                controls::icon("search files")
                    .icon(IconName::Search)
                    .tooltip_with_action("Search in all files", &SearchText, Some(KEYS))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(SearchText), cx)),
            )
            .child(
                step("newer commit", IconName::ArrowUp, true).tooltip_with_action(
                    "The files one commit later",
                    &NewerCommit,
                    Some(KEYS),
                ),
            )
            .child(
                step("older commit", IconName::ArrowDown, false).tooltip_with_action(
                    "The files one commit earlier",
                    &OlderCommit,
                    Some(KEYS),
                ),
            )
    }

    fn render_tree(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_empty = self.is_filtered && self.rows.is_empty();
        v_flex()
            .size_full()
            .child(
                header(cx)
                    .px_2p5()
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
                    .child(
                        controls::icon("close all folders")
                            .icon(IconName::ChevronsDownUp)
                            .tooltip("Close all folders")
                            .on_click(cx.listener(|this, _, _, cx| this.fold_all(cx))),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "tree",
                            self.rows.len(),
                            cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
                        )
                        .track_scroll(&self.tree_scroll)
                        .size_full()
                        .py_1(),
                    )
                    .vertical_scrollbar(&self.tree_scroll)
                    .when(is_empty, |list| {
                        list.child(message("No file has all these words in its path", cx))
                    }),
            )
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme();
        let words = self.filter.read(cx).value().to_lowercase();
        let word = words.split_whitespace().last().filter(|_| self.is_filtered);
        range
            .filter_map(|ix| {
                let node = self.tree.nodes.get(*self.rows.get(ix)?)?;
                let is_folder = node.kind == NodeKind::Folder;
                let is_unfolded =
                    is_folder && !self.is_filtered && self.unfolded.contains(&*node.path);
                let moving = self.moving(ix, &node.path, node.id, cx);
                let light = self.entry(ix, &node.path);
                let depth = if self.is_filtered { 0 } else { node.depth };
                let guides = (0..depth).map(|_| {
                    div().flex_none().w(theme::TREE_INDENT).h_full().child(
                        div()
                            .h_full()
                            .ml(theme::TREE_GUIDE)
                            .border_l_1()
                            .border_color(colors.border),
                    )
                });
                let chevron = is_folder.then(|| {
                    let icon = if is_unfolded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    };
                    Icon::new(icon).xsmall().text_color(colors.muted_foreground)
                });
                let row = h_flex()
                    .id(SharedString::from(format!("tree {}", node.path)))
                    .test_support()
                    .relative()
                    .left(theme::ENTRY * (light - 1.))
                    .opacity(light)
                    .when_some(moving, |row, moving| {
                        row.top(theme::file_row_height() * moving.offset)
                            .opacity(moving.presence)
                            .children(moving.light.map(|light| {
                                div().absolute().top_0().left_0().size_full().bg(light)
                            }))
                    })
                    .w_full()
                    .h(theme::file_row_height())
                    .pl_1p5()
                    .pr_3()
                    .text_sm()
                    .border_l_2()
                    .border_color(colors.transparent)
                    .map(|row| selected(row, *node.path == *self.path, cx))
                    .on_click(cx.listener({
                        let path = node.path.clone();
                        move |this, _: &ClickEvent, window, cx| this.click(&path, window, cx)
                    }))
                    .children(guides)
                    .when(!self.is_filtered, |row| {
                        row.child(
                            h_flex()
                                .flex_none()
                                .w(theme::TREE_INDENT)
                                .justify_center()
                                .children(chevron),
                        )
                    })
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .child(icon_of(node, is_unfolded, cx))
                            .child(div().flex_shrink(1.).min_w_0().truncate().child(marked(
                                node.name(),
                                word,
                                colors.link,
                            )))
                            .when(self.is_filtered, |row| {
                                row.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(theme::SMALL_TEXT)
                                        .text_color(colors.muted_foreground)
                                        .child(node.folder().to_owned()),
                                )
                            }),
                    )
                    .child(self.render_change(node, cx));
                Some(self.with_menu(row, node, true, cx))
            })
            .collect()
    }

    /// A letter for a changed file, a dot for a folder with one.
    fn render_change(&self, node: &Node, cx: &App) -> impl IntoElement + use<> {
        let letter = self.changes.get(&*node.path).map(|change| {
            let (letter, color) = files::letter(*change, cx);
            div()
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(theme::SMALL_TEXT)
                .text_color(color)
                .child(letter)
        });
        let has_changes = self.changed_folders.contains(&*node.path);
        h_flex()
            .flex_none()
            .w_3()
            .justify_center()
            .children(letter)
            .when(has_changes, |place| {
                place.child(div().size_1p5().rounded_full().bg(cx.theme().link))
            })
    }

    fn with_menu(
        &self,
        row: impl ParentElement + Styled + StatefulInteractiveElement + IntoElement + 'static,
        node: &Node,
        selects: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(commit) = self.commit() else {
            return row.into_any_element();
        };
        let path = node.path.to_string();
        let is_file = matches!(node.kind, NodeKind::File | NodeKind::Link);
        let view = cx.entity().downgrade();
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener({
                let path = path.clone();
                // The menu is about what is selected, so the row under it is. In the list of a
                // folder that would lead into the row, away from under the menu.
                move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    if selects {
                        this.path.clone_from(&path);
                        this.show_path(cx);
                    }
                }
            }),
        )
        .context_menu(move |menu, _, _| {
            let menu = if is_file {
                let (saved, view) = (path.clone(), view.clone());
                menu.item(PopupMenuItem::new("Save This Version As…").on_click(
                    move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.save(saved.clone(), window, cx));
                    },
                ))
                .menu(
                    "Restore This Version…",
                    Box::new(Perform(Operation::RestoreFile {
                        path: path.clone(),
                        commit,
                    })),
                )
                .separator()
            } else {
                menu
            };
            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
            menu.menu("Copy Name", Box::new(Copy::new(name)))
                .menu("Copy Path", Box::new(Copy::new(path.clone())))
        })
        .into_any_element()
    }

    fn render_folder(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let root = self.repository.read(cx).name();
        let view = cx.entity();
        let open = move |folder: &str, _: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.open(folder, cx));
        };
        let width = self.list_width.clone();
        let count = self.listing.rows.len();
        let is_lost = !self.path.is_empty() && self.node(&self.path).is_none();
        let word = if count == 1 { "item" } else { "items" };
        v_flex()
            .size_full()
            .min_w_0()
            .child(
                header(cx).child(crumbs(root, &self.path, open, cx)).child(
                    div()
                        .flex_none()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{count} {word}")),
                ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        canvas(move |at, _, _| width.set(at.size.width), |_, (), _, _| ())
                            .absolute()
                            .size_full(),
                    )
                    .child(
                        uniform_list(
                            "folder",
                            count,
                            cx.processor(|this, range, _, cx| this.render_listing(range, cx)),
                        )
                        .track_scroll(&self.list_scroll)
                        .size_full()
                        .py_1(),
                    )
                    .vertical_scrollbar(&self.list_scroll)
                    .when(is_lost, |list| {
                        list.child(message("This folder is not in this commit", cx))
                    }),
            )
    }

    fn render_listing(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme();
        let now = time::now();
        let width = self.list_width.get();
        let is_wide = width == Pixels::ZERO || width >= theme::AUTHOR_FROM;
        range
            .filter_map(|ix| {
                let node = self.tree.nodes.get(*self.listing.rows.get(ix)?)?;
                let last = self.listing.last.get(node.name());
                let size = self.listing.sizes.get(&node.id).map(|size| bytes(*size));
                let dim = || {
                    div()
                        .flex_none()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                };
                let summary = div().flex_1().min_w_0().children(last.map(|last| {
                    let id = last.id;
                    h_flex().child(
                        div()
                            .id(SharedString::from(format!("last change {}", node.path)))
                            .min_w_0()
                            .truncate()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .cursor_pointer()
                            .hover(|text| text.text_color(colors.link))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(ExplorerEvent::Reveal(id));
                            }))
                            .child(last.summary.clone()),
                    )
                }));
                let row = h_flex()
                    .id(SharedString::from(format!("item {}", node.path)))
                    .test_support()
                    .w_full()
                    .h(theme::file_row_height())
                    .px_3()
                    .gap_3()
                    .text_sm()
                    .opacity(self.entrance.part(ix))
                    .hover(|row| row.bg(colors.list_hover))
                    .on_click(cx.listener({
                        let path = node.path.clone();
                        move |this, _: &ClickEvent, window, cx| {
                            this.focus.focus(window, cx);
                            if this.is_folder_at(&path) {
                                this.unfolded.insert(path.to_string());
                            }
                            this.open(&path, cx);
                        }
                    }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(icon_of(node, false, cx))
                            .child(div().min_w_0().truncate().child(node.name().to_owned())),
                    )
                    .child(self.render_change(node, cx))
                    .when(is_wide, |row| row.child(summary))
                    .child(
                        dim()
                            .w(theme::AGE_WIDTH)
                            .text_right()
                            .children(last.map(|last| time::age(last.time, now))),
                    )
                    .child(dim().w(theme::SIZE_WIDTH).text_right().children(size));
                Some(self.with_menu(row, node, false, cx))
            })
            .collect()
    }

    fn is_folder_at(&self, path: &str) -> bool {
        self.node(path)
            .is_some_and(|node| node.kind == NodeKind::Folder)
    }
}

/// The way to a file or a folder. Every folder on it can be opened.
pub fn crumbs<F: Fn(&str, &mut Window, &mut App) + 'static>(
    root: SharedString,
    path: &str,
    open: F,
    cx: &App,
) -> impl IntoElement + use<F> {
    let colors = cx.theme();
    let open = Rc::new(open);
    let mut parts = vec![(root, String::new())];
    let ends = path.match_indices('/').map(|(at, _)| at);
    let mut begin = 0;
    for end in ends.chain((!path.is_empty()).then_some(path.len())) {
        parts.push((path[begin..end].to_owned().into(), path[..end].to_owned()));
        begin = end + 1;
    }
    let last = parts.len() - 1;
    let parts = parts.into_iter().enumerate().map(|(ix, (name, path))| {
        let open = open.clone();
        let is_last = ix == last;
        h_flex()
            .flex_none()
            .when(ix > 0, |part| {
                part.child(
                    div()
                        .flex_none()
                        .px_1()
                        .text_color(colors.muted_foreground.opacity(0.6))
                        .child("/"),
                )
            })
            .child(
                div()
                    .id(SharedString::from(format!("crumb {path}")))
                    .test_support()
                    .whitespace_nowrap()
                    .when(is_last, |name| {
                        name.font_semibold().text_color(colors.foreground)
                    })
                    .when(!is_last, |name| {
                        name.text_color(colors.muted_foreground)
                            .cursor_pointer()
                            .hover(|name| name.text_color(colors.link))
                            .on_click(move |_, window, cx| open(&path, window, cx))
                    })
                    .child(name),
            )
    });
    // Without enough room the beginning is cut off: the name matters most.
    h_flex()
        .min_w_0()
        .overflow_hidden()
        .justify_end()
        .children(parts)
}

pub fn bytes(size: u64) -> String {
    if size < 1024 {
        return format!("{size} B");
    }
    #[expect(clippy::cast_precision_loss, reason = "shown with one digit")]
    let mut size = size as f64 / 1024.;
    let mut unit = "KB";
    for next in ["MB", "GB"] {
        if size < 1024. {
            break;
        }
        size /= 1024.;
        unit = next;
    }
    if size < 10. {
        format!("{size:.1} {unit}")
    } else {
        format!("{size:.0} {unit}")
    }
}

fn message(text: &'static str, cx: &App) -> impl IntoElement + use<> {
    v_flex()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .items_center()
        .justify_center()
        .px_6()
        .text_sm()
        .text_center()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// The name, with the part that was searched for in the accent.
fn marked(name: &str, word: Option<&str>, color: Hsla) -> StyledText {
    let lower = name.to_lowercase();
    let range = word
        // Some letters are longer in lower case. Then the places do not match.
        .filter(|_| lower.len() == name.len())
        .and_then(|word| Some((lower.find(word)?, word.len())))
        .map(|(at, length)| at..at + length)
        .filter(|range| name.get(range.clone()).is_some());
    let style = HighlightStyle {
        color: Some(color),
        ..HighlightStyle::default()
    };
    StyledText::new(name.to_owned()).with_highlights(range.map(|range| (range, style)))
}

fn icon_of(node: &Node, is_unfolded: bool, cx: &App) -> impl IntoElement + use<> {
    let colors = cx.theme();
    let icon = match node.kind {
        NodeKind::Folder if is_unfolded => IconName::FolderOpen,
        NodeKind::Folder => IconName::Folder,
        NodeKind::Link => IconName::FileSymlink,
        NodeKind::Module => IconName::FolderGit2,
        NodeKind::File => file_icon(node.name()),
    };
    let is_folder = matches!(node.kind, NodeKind::Folder | NodeKind::Module);
    Icon::new(icon)
        .small()
        .flex_none()
        .text_color(if is_folder {
            colors.link
        } else {
            colors.muted_foreground
        })
}

pub fn file_icon(name: &str) -> IconName {
    let name = name.to_ascii_lowercase();
    let extension = Path::new(&name).extension();
    let extension = extension.and_then(|extension| extension.to_str());
    match extension.unwrap_or(&name) {
        "md" | "txt" | "rst" | "adoc" | "pdf" | "doc" | "docx" | "license" | "readme" => {
            IconName::FileText
        }
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" | "tif" | "tiff" => {
            IconName::FileImage
        }
        "json" | "jsonc" | "yaml" | "yml" | "xml" => IconName::FileBraces,
        "toml" | "ini" | "cfg" | "conf" | "env" | "properties" | "editorconfig" | "gitignore"
        | ".gitignore" | ".editorconfig" | ".gitattributes" | ".env" => IconName::FileCog,
        "lock" => IconName::FileLock,
        "sh" | "bash" | "zsh" | "ps1" | "bat" | "cmd" | "justfile" | "makefile" | "dockerfile" => {
            IconName::FileTerminal
        }
        "zip" | "gz" | "tar" | "7z" | "rar" | "xz" | "jar" => IconName::FileArchive,
        "csv" | "tsv" | "xls" | "xlsx" => IconName::FileSpreadsheet,
        "ttf" | "otf" | "woff" | "woff2" => IconName::FileType,
        _ if name.starts_with("license") || name.starts_with("copying") => IconName::FileText,
        _ if crate::syntax::Language::of(&name).is_some() => IconName::FileCode,
        _ => IconName::File,
    }
}

impl Focusable for Explorer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Explorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[expect(clippy::cast_possible_truncation, reason = "a small constant")]
        let length = ROW_ENTRY + ROW_DELAY * ENTERING as u32;
        match &self.opened {
            Some((_, since)) if since.elapsed() < length => window.request_animation_frame(),
            _ => self.opened = None,
        }
        match &self.shift {
            Some(shift) if !shift.is_over() => window.request_animation_frame(),
            _ => self.shift = None,
        }
        self.entrance.update(self.path.clone(), window, cx);
        let timeline = if self.details.is_some() {
            self.render_timeline(window, cx)
        } else {
            None
        };
        let is_unborn = self.commit.is_none() && self.repository.read(cx).history().is_complete();
        let note = match &self.problem {
            Some(problem) => Some(problem.clone()),
            None if is_unborn => Some("There are no commits yet".into()),
            None => None,
        };
        let content = if let Some(note) = note {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(note)
                .into_any_element()
        } else if self.details.is_none() {
            div().flex_1().into_any_element()
        } else {
            let file = if self.is_folder {
                self.render_folder(cx).into_any_element()
            } else {
                self.viewer.clone().into_any_element()
            };
            div()
                .flex_1()
                .min_h_0()
                .child(
                    controls::columns("explorer", cx)
                        .child(
                            resizable_panel()
                                .size(controls::size("explorer", theme::FILES_WIDTH, cx))
                                .size_range(theme::FILES_RANGE)
                                .child(self.render_tree(cx)),
                        )
                        .child(resizable_panel().child(file)),
                )
                .into_any_element()
        };
        v_flex()
            .size_full()
            .key_context(KEYS)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_selection(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| {
                this.move_selection(false, cx);
            }))
            .on_action(cx.listener(|this, _: &UnfoldItem, _, cx| this.unfold(cx)))
            .on_action(cx.listener(|this, _: &FoldItem, window, cx| this.fold(window, cx)))
            .on_action(cx.listener(|this, _: &OpenSelected, window, cx| this.enter(window, cx)))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| this.dismiss(window, cx)))
            .on_action(cx.listener(|_, _: &NewerCommit, _, cx| {
                cx.emit(ExplorerEvent::Step { is_newer: true });
            }))
            .on_action(cx.listener(|_, _: &OlderCommit, _, cx| {
                cx.emit(ExplorerEvent::Step { is_newer: false });
            }))
            .child(self.render_header(cx))
            .child(content)
            .children(timeline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_short() {
        let sizes = [0, 1023, 1024, 15 * 1024, 3 * 1024 * 1024 / 2];
        assert_eq!(
            sizes.map(bytes),
            ["0 B", "1023 B", "1.0 KB", "15 KB", "1.5 MB"]
        );
    }
}
