//! Branches, stashes and tags, in sections and folders that can be collapsed.

use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex,
        input::{Input, InputEvent, InputState},
        menu::ContextMenuExt,
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use rgit_core::{Divergence, ObjectId, Operation, Sent, Worktree, WorktreeFrom};
use rgit_hosting::{Checks, Service};

use crate::{
    actions::{
        Ask, Browse, Compare, Copy, GoToChanges, NewBranchHere, OnRequest, OpenPage, OpenPath,
        OpenStack, Page, Perform, Question, RequestStep, RevealCommit, RevealFolder, Scope,
        SearchIn, ShowClashes, ShowOnly,
    },
    clashes, controls,
    files::{header, selected},
    hosting::Requests,
    loading::{self, Shape},
    motion,
    repository::Repository,
    runs::{self, watch::Watch},
    session, stacks,
    state::ProjectState,
    theme, worktrees,
};

/// Files with conflicts that a hint names.
const LISTED: usize = 8;
const TURN: Duration = Duration::from_millis(200);

/// A heading that was clicked: its arrow turns, and the rows below it are on their way.
struct Turning {
    key: SharedString,
    since: Instant,
    added: usize,
    removed: usize,
}

pub struct Sidebar {
    repository: Entity<Repository>,
    requests: Entity<Requests>,
    watch: Entity<Watch>,
    collapsed: HashSet<SharedString>,
    turning: Option<Turning>,
    filter: Entity<InputState>,
    items: Vec<Item>,
    /// The page with the uncommitted changes is on the screen.
    is_on_changes: bool,
    /// The branch that is chosen on the page of its stack, while that is on the screen.
    on_stack: Option<SharedString>,
    scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 4],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarEvent {
    /// Show this commit in the history.
    Reveal(ObjectId),
    /// Show what is in this stash. It has no row when only one branch is shown.
    ShowStash(ObjectId),
    /// Leave the page with the changes.
    ShowCommits,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Section {
    Stacks,
    Branches,
    Worktrees,
    Modules,
    Requests,
    Remotes,
    Stashes,
    Tags,
}

impl Section {
    const ALL: [Self; 8] = [
        Self::Stacks,
        Self::Branches,
        Self::Worktrees,
        Self::Modules,
        Self::Requests,
        Self::Remotes,
        Self::Stashes,
        Self::Tags,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Stacks => "Stacks",
            Self::Branches => "Branches",
            Self::Worktrees => "Worktrees",
            Self::Modules => "Submodules",
            Self::Requests => "Pull requests",
            Self::Remotes => "Remote only",
            Self::Stashes => "Stashes",
            Self::Tags => "Tags",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Stacks => IconName::Layers,
            Self::Branches => IconName::GitBranch,
            Self::Worktrees => IconName::FolderGit2,
            Self::Modules => IconName::Package,
            Self::Requests => IconName::GitPullRequest,
            Self::Remotes => IconName::Cloud,
            Self::Stashes => IconName::Archive,
            Self::Tags => IconName::Tag,
        }
    }
}

/// One line of the list. Everything shares it, so it stays a single virtual list.
#[derive(Clone, Debug, PartialEq)]
enum Item {
    /// A section, or a folder in it.
    Group {
        /// `Branches`, or `Branches/feature`.
        key: SharedString,
        title: SharedString,
        count: usize,
        is_folder: bool,
        is_collapsed: bool,
        /// The current branch is in there, and cannot be seen.
        hides_current: bool,
    },
    Name(Name),
}

#[derive(Clone, Debug, PartialEq)]
struct Name {
    section: Section,
    name: SharedString,
    /// Without the folder.
    label: SharedString,
    id: ObjectId,
    is_current: bool,
    is_nested: bool,
    /// Its place in the list of stashes.
    stash: Option<usize>,
    /// Its number, and how its checks went.
    request: Option<(u64, Checks)>,
    /// Something has come to it since the user has looked at it.
    has_news: bool,
    upstream: Upstream,
    /// The files a merge into the current branch would stop at.
    clashes: usize,
    /// The folder this is, or the other one that has the branch.
    folder: Option<Folder>,
    stacked: Option<InStack>,
}

/// A line of the list of stacks.
#[derive(Clone, Debug, PartialEq)]
enum InStack {
    /// The stack itself, with so many branches.
    Whole(usize),
    Floor {
        /// It stands on an old version.
        is_off: bool,
        request: Option<u64>,
        /// The server does not have it as it is here.
        is_unsent: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct Folder {
    path: PathBuf,
    /// The branch in there, or the commit of a submodule.
    about: SharedString,
    /// For a submodule: whether its files are there.
    is_main: bool,
    /// For a submodule: whether it should be updated.
    is_missing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Upstream {
    /// Nothing to say about it.
    Same,
    None,
    Apart(Divergence),
}

/// A branch on its way to another one.
#[derive(Clone)]
struct Dragged {
    name: SharedString,
    is_current: bool,
}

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
            .child(self.name.clone())
    }
}

impl Sidebar {
    pub fn new(
        repository: Entity<Repository>,
        requests: Entity<Requests>,
        watch: Entity<Watch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find a branch"));
        let subscriptions = [
            cx.observe(&repository, |this, _, cx| this.rebuild(cx)),
            cx.observe(&requests, |this, _, cx| this.rebuild(cx)),
            cx.observe(&watch, |_, _, cx| cx.notify()),
            cx.subscribe(&filter, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.rebuild(cx);
                }
            }),
        ];
        let mut this = Self {
            repository,
            requests,
            watch,
            collapsed: HashSet::new(),
            turning: None,
            filter,
            items: Vec::new(),
            is_on_changes: false,
            on_stack: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.rebuild(cx);
        this
    }

    pub fn collapsed(&self) -> impl Iterator<Item = String> {
        self.collapsed.iter().map(ToString::to_string)
    }

    pub fn restore(&mut self, state: &ProjectState, cx: &mut Context<Self>) {
        let collapsed = state.collapsed.iter();
        self.collapsed = collapsed.map(SharedString::from).collect();
        self.rebuild(cx);
    }

    pub fn set_on_changes(&mut self, is_on_changes: bool) {
        self.is_on_changes = is_on_changes;
    }

    pub fn set_on_stack(&mut self, branch: Option<SharedString>) {
        self.on_stack = branch;
    }

    /// The two pages: what is not committed yet, and everything that is.
    fn render_pages(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let repository = self.repository.read(cx);
        let changes = repository.status().files.len();
        // Before they are read, the page can be opened already.
        let has_commits = !repository.history().is_empty() || repository.awaits_history().is_some();
        let page = |id: &'static str, label: &'static str, icon, is_shown, is_enabled: bool| {
            h_flex()
                .id(id)
                .test_support()
                .w_full()
                .h(theme::sidebar_row_height())
                .pl_2p5()
                .pr_3()
                .gap_2()
                .text_sm()
                .border_l_2()
                .border_color(colors.transparent)
                .when(!is_enabled, |row| row.text_color(colors.muted_foreground))
                .map(|row| selected(row, is_shown, cx))
                .child(Icon::new(icon).small().text_color(colors.muted_foreground))
                .child(div().flex_1().min_w_0().truncate().child(label))
        };
        v_flex()
            .flex_none()
            .py_1()
            .border_b_1()
            .border_color(colors.border)
            .child(
                page(
                    "local changes",
                    "Local changes",
                    IconName::CircleDashed,
                    self.is_on_changes,
                    true,
                )
                .when(changes > 0, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.link)
                            .child(changes.to_string()),
                    )
                })
                .on_click(|_, window, cx| window.dispatch_action(Box::new(GoToChanges), cx)),
            )
            .child(
                page(
                    "all commits",
                    "All commits",
                    IconName::Waypoints,
                    !self.is_on_changes && self.on_stack.is_none(),
                    has_commits,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::ShowCommits))),
            )
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let repository = self.repository.read(cx);
        let mut items = Vec::new();
        for section in Section::ALL {
            let mut names = match section {
                Section::Requests => self.request_names(cx),
                Section::Stacks => self.stack_names(&filter, cx),
                section => names(section, repository),
            };
            if section == Section::Branches {
                names.retain(|name| stacks::place(repository.stacks(), &name.name).is_none());
            }
            if section != Section::Stacks {
                names.retain(|name| name.name.to_lowercase().contains(&filter));
            }
            if names.is_empty() {
                continue;
            }
            // What was searched for must be visible, whatever is collapsed.
            let is_collapsed = |key: &str| filter.is_empty() && self.collapsed.contains(key);
            let key = SharedString::from(section.title());
            let is_closed = is_collapsed(&key);
            items.push(Item::Group {
                title: match self.requests.read(cx).project() {
                    Some(project)
                        if section == Section::Requests && project.service == Service::GitLab =>
                    {
                        "Merge requests".into()
                    }
                    _ => key.clone(),
                },
                count: if section == Section::Stacks {
                    let whole = |name: &&Name| matches!(name.stacked, Some(InStack::Whole(_)));
                    names.iter().filter(whole).count()
                } else {
                    names.len()
                },
                is_folder: false,
                is_collapsed: is_closed,
                hides_current: is_closed && names.iter().any(|name| name.is_current),
                key,
            });
            if is_closed {
                continue;
            }
            if matches!(
                section,
                Section::Stacks
                    | Section::Stashes
                    | Section::Requests
                    | Section::Worktrees
                    | Section::Modules
            ) {
                items.extend(names.into_iter().map(Item::Name));
                continue;
            }
            let mut folders: BTreeMap<SharedString, Vec<Name>> = BTreeMap::new();
            let mut loose = Vec::new();
            for mut name in names {
                match name.name.split_once('/') {
                    Some((folder, label)) if !label.is_empty() => {
                        name.label = SharedString::from(label.to_owned());
                        name.is_nested = true;
                        folders
                            .entry(SharedString::from(folder.to_owned()))
                            .or_default()
                            .push(name);
                    }
                    _ => loose.push(name),
                }
            }
            items.extend(loose.into_iter().map(Item::Name));
            for (folder, names) in folders {
                let key = SharedString::from(format!("{}/{folder}", section.title()));
                let is_closed = is_collapsed(&key);
                items.push(Item::Group {
                    title: folder,
                    count: names.len(),
                    is_folder: true,
                    is_collapsed: is_closed,
                    hides_current: is_closed && names.iter().any(|name| name.is_current),
                    key,
                });
                if !is_closed {
                    items.extend(names.into_iter().map(Item::Name));
                }
            }
        }
        if self.items != items {
            self.items = items;
            cx.notify();
        }
    }

    fn request_names(&self, cx: &App) -> Vec<Name> {
        let requests = self.requests.read(cx);
        let current = self.repository.read(cx).refs();
        let current = current.and_then(|refs| refs.head.branch());
        requests
            .list()
            .iter()
            .filter_map(|request| {
                let title = SharedString::from(request.title.clone());
                Some(Name {
                    section: Section::Requests,
                    name: title.clone(),
                    label: title,
                    id: request.head.parse().ok()?,
                    is_current: current == Some(&request.from),
                    is_nested: false,
                    stash: None,
                    request: Some((request.number, requests.checks(request))),
                    has_news: requests.has_news(request),
                    upstream: Upstream::Same,
                    // It goes into a branch of its own, not into the current one.
                    clashes: 0,
                    folder: None,
                    stacked: None,
                })
            })
            .collect()
    }

    /// Every stack with its branches, the highest first. It stays whole when one of them was
    /// searched for.
    fn stack_names(&self, filter: &str, cx: &App) -> Vec<Name> {
        let repository = self.repository.read(cx);
        let requests = self.requests.read(cx);
        let mut branches = names(Section::Branches, repository);
        let mut found = Vec::new();
        for stack in repository.stacks() {
            let mut floors = stack.floors.iter();
            if !floors.any(|floor| floor.branch.to_lowercase().contains(filter)) {
                continue;
            }
            let title = stacks::name(stack);
            let Some(bottom) = stack.floors.first() else {
                continue;
            };
            found.push(Name {
                section: Section::Stacks,
                name: bottom.branch.clone().into(),
                label: title,
                id: bottom.id,
                is_current: false,
                is_nested: false,
                stash: None,
                request: None,
                has_news: false,
                upstream: Upstream::Same,
                clashes: 0,
                folder: None,
                stacked: Some(InStack::Whole(stack.floors.len())),
            });
            let first_off = stack.first_off();
            for (ix, floor) in stack.floors.iter().enumerate().rev() {
                let is_it = |name: &Name| name.name == floor.branch.as_str();
                let Some(at) = branches.iter().position(is_it) else {
                    continue;
                };
                let request = requests.of_branch(&floor.branch);
                found.push(Name {
                    section: Section::Stacks,
                    upstream: Upstream::Same,
                    stacked: Some(InStack::Floor {
                        is_off: first_off.is_some_and(|off| ix >= off),
                        request: request.map(|request| request.number),
                        is_unsent: floor.sent != Sent::All && !repository.remotes().is_empty(),
                    }),
                    ..branches.swap_remove(at)
                });
            }
        }
        found
    }

    fn toggle(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key.clone());
        }
        let before = self.items.len();
        self.rebuild(cx);
        let now = self.items.len();
        self.turning = motion::is_on(cx).then(|| Turning {
            key: key.clone(),
            since: Instant::now(),
            added: now.saturating_sub(before),
            removed: before.saturating_sub(now),
        });
    }

    fn collapse_all(&mut self, collapse: bool, cx: &mut Context<Self>) {
        self.collapsed.clear();
        if collapse {
            self.collapsed
                .extend(Section::ALL.map(|section| SharedString::from(section.title())));
        }
        self.rebuild(cx);
    }

    fn render_items(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let repository = self.repository.read(cx);
        let refs = repository.refs();
        let current = refs
            .and_then(|refs| refs.head.branch())
            .map(SharedString::new);
        let head = refs.and_then(|refs| refs.head.id());
        let remote = repository.remotes().first().map(|(name, _)| name.clone());
        let is_paused = repository.progress().is_some();
        let service = self
            .requests
            .read(cx)
            .project()
            .map(|project| project.service);
        // Rows below a heading that was clicked glide to their new place, and the new ones appear
        // where they made room.
        let moving = self.turning.as_ref().and_then(|turning| {
            let is_it =
                |item: &Item| matches!(item, Item::Group { key, .. } if *key == turning.key);
            let from = self.items.iter().position(is_it)? + 1;
            let part = motion::settle(motion::part(turning.since.elapsed(), TURN));
            Some((from, turning, part))
        });
        let first = range.start;
        self.items
            .get(range)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(ix, item)| {
                let place = match moving {
                    Some((from, turning, part)) if first + ix >= from => {
                        if first + ix < from + turning.added {
                            (part * part, Pixels::ZERO)
                        } else {
                            let rows = crate::conflict::as_f32(turning.removed)
                                - crate::conflict::as_f32(turning.added);
                            (1., theme::sidebar_row_height() * rows * (1. - part))
                        }
                    }
                    _ => (1., Pixels::ZERO),
                };
                (place, item)
            })
            .map(|(place, item)| {
                (
                    place,
                    match item {
                        Item::Group { .. } => self.render_group(item, cx),
                        Item::Name(name) => {
                            let row = self.render_name(name, cx);
                            let context = MenuContext {
                                name: name.clone(),
                                current: current.clone(),
                                head,
                                remote: remote.clone(),
                                is_paused,
                                service,
                            };
                            row.context_menu(move |menu, _, _| match context.name.section {
                                Section::Stacks | Section::Branches => context.branch(menu),
                                Section::Worktrees => context.worktree(menu),
                                Section::Modules => context.module(menu),
                                Section::Requests => context.request(menu),
                                Section::Remotes => context.remote(menu),
                                Section::Stashes => stash_menu(
                                    menu,
                                    context.name.id,
                                    context.name.stash.unwrap_or_default(),
                                ),
                                Section::Tags => context.tag(menu),
                            })
                            .into_any_element()
                        }
                    },
                )
            })
            .map(|((light, down), row)| {
                div()
                    .w_full()
                    .relative()
                    .top(down)
                    .opacity(light)
                    .child(row)
                    .into_any_element()
            })
            .collect()
    }

    fn render_group(&self, item: &Item, cx: &Context<Self>) -> AnyElement {
        let Item::Group {
            key,
            title,
            count,
            is_folder,
            is_collapsed,
            hides_current,
        } = item
        else {
            return div().into_any_element();
        };
        let colors = cx.theme();
        let turned = match &self.turning {
            Some(turning) if turning.key == *key => motion::part(turning.since.elapsed(), TURN),
            _ => 1.,
        };
        // A quarter to the left of "down" is "right".
        let turn = if *is_collapsed { turned } else { 1. - turned };
        let toggled = key.clone();
        let view = cx.entity();
        h_flex()
            .id(key.clone())
            .test_support()
            .w_full()
            .h(theme::sidebar_row_height())
            .px_2()
            .gap_1p5()
            .text_color(if *hides_current {
                colors.link
            } else {
                colors.muted_foreground
            })
            .map(|row| {
                if *is_folder {
                    row.pl_3().text_sm()
                } else {
                    row.text_size(theme::SMALL_TEXT).font_semibold()
                }
            })
            .hover(|row| row.bg(colors.list_hover))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggled, cx)))
            .child(
                Icon::new(IconName::ChevronDown)
                    .xsmall()
                    .rotate(gpui_kit::percentage(1. - turn / 4.)),
            )
            .child(div().flex_1().min_w_0().truncate().child(title.clone()))
            .when(*is_collapsed, |row| {
                row.child(div().text_size(theme::SMALL_TEXT).child(count.to_string()))
            })
            .context_menu(move |menu, _, _| {
                let item = |label: &'static str, collapse| {
                    let view = view.clone();
                    gpui_kit::component::menu::PopupMenuItem::new(label).on_click(
                        move |_, _, cx| {
                            view.update(cx, |this, cx| this.collapse_all(collapse, cx));
                        },
                    )
                };
                menu.item(item("Collapse All Sections", true))
                    .item(item("Expand All Sections", false))
            })
            .into_any_element()
    }

    /// The mark of a branch that cannot be merged without a decision.
    fn render_clashes(&self, name: &Name, cx: &Context<Self>) -> impl IntoElement + use<> {
        let repository = self.repository.read(cx);
        let refs = repository.refs();
        let current = refs.and_then(|refs| refs.head.branch()).unwrap_or("HEAD");
        let count = name.clashes;
        let mut hint = format!(
            "Merging into {current} would conflict in {}:",
            clashes::files(count)
        );
        for path in repository.clashes(name.id).iter().take(LISTED) {
            hint.push('\n');
            hint.push_str(path);
        }
        if let Some(more) = count.checked_sub(LISTED).filter(|more| *more > 0) {
            hint.push_str(&format!("\nand {more} more"));
        }
        let show = ShowClashes {
            id: name.id,
            name: name.name.clone(),
        };
        let color = cx.theme().warning;
        h_flex()
            .id(SharedString::from(format!("clashes {}", name.name)))
            .test_support()
            .flex_none()
            .gap_0p5()
            .cursor_pointer()
            .text_size(theme::SMALL_TEXT)
            .text_color(color)
            .child(Icon::new(IconName::TriangleAlert).xsmall())
            .child(count.to_string())
            .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                window.dispatch_action(Box::new(show.clone()), cx);
            })
    }

    fn render_name(
        &self,
        name: &Name,
        cx: &Context<Self>,
    ) -> impl ContextMenuExt + IntoElement + use<> {
        let colors = cx.theme();
        let section = name.section;
        let (is_current, id, request) = (name.is_current, name.id, name.request);
        let clicked = name.name.clone();
        let onto = name.name.clone();
        let folder = name.folder.clone();
        let there = folder.as_ref();
        let there = there.filter(|folder| section != Section::Modules || folder.is_main);
        let there = there.map(|folder| folder.path.clone());
        let dragged = Dragged {
            name: name.name.clone(),
            is_current,
        };
        let note = |text: String| {
            div()
                .flex_none()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.link)
                .child(text)
        };
        let quiet = |text: String| note(text).text_color(colors.muted_foreground);
        let is_whole = matches!(name.stacked, Some(InStack::Whole(_)));
        let is_branch = section == Section::Branches || (name.stacked.is_some() && !is_whole);
        let is_shown =
            !is_whole && section == Section::Stacks && self.on_stack == Some(onto.clone());
        h_flex()
            .id(SharedString::from(format!(
                "{}:{}{}",
                section.title(),
                name.name,
                match (name.stash, name.request) {
                    (Some(ix), _) => ix.to_string(),
                    (_, Some((number, _))) => number.to_string(),
                    _ if matches!(name.stacked, Some(InStack::Whole(_))) => " stack".to_owned(),
                    // Two folders may have the same name, but never the same branch.
                    _ => match &name.folder {
                        Some(folder) if section == Section::Worktrees => {
                            format!(" {}", folder.about)
                        }
                        _ => String::new(),
                    },
                }
            )))
            .test_support()
            .w_full()
            .h(theme::sidebar_row_height())
            .pl_3()
            .when(name.is_nested, gpui_kit::Styled::pl_6)
            .pr_3()
            .gap_2()
            .text_sm()
            .hover(|row| row.bg(colors.list_hover))
            .when(is_current || is_whole, |row| row.font_semibold())
            .when(is_shown, |row| row.bg(colors.list_active))
            .on_click(cx.listener(move |_, event: &ClickEvent, window, cx| {
                if let (2, Some(path), false) = (event.click_count(), &there, is_current) {
                    window.dispatch_action(Box::new(OpenPath(path.clone())), cx);
                } else if event.click_count() == 2 {
                    let operation = match section {
                        Section::Stacks if is_whole => return,
                        Section::Stacks | Section::Branches if !is_current => Operation::Switch {
                            branch: clicked.to_string(),
                        },
                        Section::Remotes => Operation::Track {
                            remote_branch: clicked.to_string(),
                        },
                        _ => return,
                    };
                    window.dispatch_action(Box::new(Perform(operation)), cx);
                } else if let Some((number, _)) = request {
                    let show = OnRequest(number, RequestStep::Show);
                    window.dispatch_action(Box::new(show), cx);
                } else if section == Section::Stacks {
                    window.dispatch_action(Box::new(OpenStack(clicked.clone())), cx);
                } else if section == Section::Modules {
                    // Its commit is in another repository.
                } else if section == Section::Stashes {
                    cx.emit(SidebarEvent::ShowStash(id));
                } else {
                    cx.emit(SidebarEvent::Reveal(id));
                }
            }))
            .when(is_branch, |row| {
                row.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    // One of the two has to be the current branch: Git changes only that one.
                    .can_drop(move |dragged, _, _| {
                        dragged
                            .downcast_ref::<Dragged>()
                            .is_some_and(|dragged| dragged.is_current != is_current)
                    })
                    .drag_over::<Dragged>({
                        let color = colors.list_active;
                        move |row, _, _, _| row.bg(color)
                    })
                    .on_drop(move |dragged: &Dragged, window, cx| {
                        let operation = if dragged.is_current {
                            Operation::Rebase {
                                onto: onto.to_string(),
                            }
                        } else {
                            Operation::Merge {
                                branch: dragged.name.to_string(),
                            }
                        };
                        window.dispatch_action(Box::new(Ask(Question::Confirm(operation))), cx);
                    })
            })
            .child(match name.stacked {
                Some(InStack::Floor { is_off, .. }) => {
                    rung(is_off, is_current, cx).into_any_element()
                }
                _ => Icon::new(section.icon())
                    .small()
                    .text_color(match request {
                        Some((_, Checks::Passed)) => colors.success,
                        Some((_, Checks::Failed)) => colors.danger,
                        Some((_, Checks::Running)) => colors.link,
                        _ if is_current => colors.link,
                        _ => colors.muted_foreground,
                    })
                    .into_any_element(),
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(name.label.clone()),
            )
            .map(|row| match name.stacked {
                Some(InStack::Whole(count)) => row.child(quiet(count.to_string())),
                Some(InStack::Floor {
                    request, is_unsent, ..
                }) => row
                    .children(request.map(|number| quiet(format!("#{number}"))))
                    .when(is_unsent, |row| row.child(note("↑".into()))),
                None => row,
            })
            .when_some(request.filter(|_| name.has_news), |row, (number, _)| {
                row.child(
                    div()
                        .id(SharedString::from(format!("news {number}")))
                        .test_support()
                        .flex_none()
                        .p_1()
                        .child(
                            div()
                                .size(theme::STACK_DOT * 1.5)
                                .rounded_full()
                                .bg(colors.link),
                        )
                        .tooltip(|window, cx| {
                            Tooltip::new("New since you looked at it").build(window, cx)
                        }),
                )
            })
            .when_some(request, |row, (number, _)| {
                row.child(
                    div()
                        .flex_none()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(format!("#{number}")),
                )
            })
            .when_some(folder, |row, folder| {
                if !matches!(section, Section::Worktrees | Section::Modules) {
                    // Where the branch is, and why one cannot simply switch to it.
                    let hint = format!("Open in {}", folder.path.display());
                    return row.child(
                        div()
                            .id(SharedString::from(format!("elsewhere {}", name.name)))
                            .test_support()
                            .flex_none()
                            .text_color(colors.muted_foreground)
                            .child(Icon::new(IconName::FolderGit2).xsmall())
                            .tooltip(move |window, cx| {
                                Tooltip::new(hint.clone()).build(window, cx)
                            }),
                    );
                }
                row.child(
                    div()
                        .max_w_1_2()
                        .truncate()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(if folder.is_missing && section == Section::Modules {
                            colors.warning
                        } else if folder.is_missing {
                            colors.danger
                        } else {
                            colors.muted_foreground
                        })
                        .child(folder.about),
                )
            })
            .map(|row| match name.upstream {
                Upstream::Same => row,
                Upstream::None => row.child(note("not on remote".into())),
                Upstream::Apart(Divergence { ahead, behind }) => row
                    .when(ahead > 0, |row| row.child(note(format!("↑{ahead}"))))
                    .when(behind > 0, |row| row.child(note(format!("↓{behind}")))),
            })
            .when(name.clashes > 0, |row| {
                row.child(self.render_clashes(name, cx))
            })
            .map(|row| {
                let watch = self.watch.read(cx);
                if is_branch && watch.state(name.id).is_some() {
                    row.child(runs::mark(
                        name.id,
                        watch,
                        &format!("branch {}", name.name),
                        cx,
                    ))
                } else {
                    row
                }
            })
    }
}

/// A branch on the line of its stack. One that stands on an old version sticks out here, too.
fn rung(is_off: bool, is_current: bool, cx: &App) -> impl IntoElement + use<> {
    let colors = cx.theme();
    let color = if is_off { colors.warning } else { colors.link };
    h_flex()
        .relative()
        .flex_none()
        .w_4()
        .h_full()
        .justify_center()
        .child(
            div()
                .absolute()
                .top_0()
                .h_full()
                .w(theme::HAIRLINE)
                .bg(colors.input),
        )
        .child(
            div()
                .relative()
                .when(is_off, |dot| dot.left(theme::STACK_DOT))
                .size(theme::STACK_DOT * 2.)
                .rounded_full()
                .border_1()
                .border_color(color)
                .bg(if is_current { color } else { colors.background }),
        )
}

fn names(section: Section, repository: &Repository) -> Vec<Name> {
    let Some(refs) = repository.refs() else {
        return Vec::new();
    };
    let new = |name: &str, id| Name {
        section,
        name: SharedString::from(name.to_owned()),
        label: SharedString::from(name.to_owned()),
        id,
        is_current: false,
        is_nested: false,
        stash: None,
        request: None,
        has_news: false,
        upstream: Upstream::Same,
        clashes: repository.clashes(id).len(),
        folder: None,
        stacked: None,
    };
    let folder = |one: &Worktree| Folder {
        path: one.path.clone(),
        about: worktrees::about(one),
        is_main: one.is_main,
        is_missing: one.is_missing,
    };
    match section {
        Section::Branches => {
            let has_remotes = !repository.remotes().is_empty();
            let branches = refs.branches.iter().map(|branch| Name {
                is_current: refs.head.branch() == Some(&branch.name),
                upstream: match repository.divergence_of(&branch.name) {
                    Some(divergence) if divergence != Divergence::default() => {
                        Upstream::Apart(divergence)
                    }
                    Some(_) => Upstream::Same,
                    None if has_remotes => Upstream::None,
                    None => Upstream::Same,
                },
                folder: refs.elsewhere(&branch.name).map(folder),
                ..new(&branch.name, branch.id)
            });
            branches.collect()
        }
        Section::Worktrees => refs
            .worktrees
            .iter()
            .filter_map(|one| {
                Some(Name {
                    is_current: one.is_current,
                    folder: Some(folder(one)),
                    clashes: 0,
                    ..new(&one.name(), one.head.id()?)
                })
            })
            .collect(),
        Section::Modules => repository
            .modules()
            .iter()
            .map(|module| Name {
                folder: Some(Folder {
                    path: module.folder.clone(),
                    about: match module.there {
                        None => "not loaded".into(),
                        Some(_) if module.is_moved() => "other commit".into(),
                        Some(there) => there.to_hex_with_len(7).to_string().into(),
                    },
                    is_main: module.is_loaded(),
                    is_missing: !module.is_loaded() || module.is_moved(),
                }),
                clashes: 0,
                ..new(&module.path, module.wanted)
            })
            .collect(),
        // They come from the service and not from the repository.
        Section::Requests | Section::Stacks => Vec::new(),
        Section::Remotes => {
            let is_followed = |name: &str| {
                let mut upstreams = refs.branches.iter().filter_map(|b| b.upstream.as_ref());
                upstreams.any(|upstream| upstream.name == name)
            };
            refs.remotes
                .iter()
                .filter(|branch| !is_followed(&branch.name))
                .map(|branch| new(&branch.name, branch.id))
                .collect()
        }
        Section::Stashes => repository
            .stashes()
            .iter()
            .map(|stash| Name {
                label: stash.title().to_owned().into(),
                stash: Some(stash.index),
                ..new(&stash.message, stash.id)
            })
            .collect(),
        // Newest versions first: they are what people look for.
        Section::Tags => refs
            .tags
            .iter()
            .rev()
            .map(|tag| new(&tag.name, tag.id))
            .collect(),
    }
}

/// What a context menu has to know. Menus are built when they open.
struct MenuContext {
    name: Name,
    current: Option<SharedString>,
    head: Option<ObjectId>,
    remote: Option<String>,
    is_paused: bool,
    service: Option<Service>,
}

type Menu = gpui_kit::component::menu::PopupMenu;

/// In every menu of a commit, or of something that stands for one.
pub fn browse_menu(menu: Menu, id: ObjectId) -> Menu {
    let browse = Browse {
        commit: Some(id),
        path: String::new(),
    };
    menu.menu("Browse Files", Box::new(browse))
        .menu("Search in These Files…", Box::new(SearchIn(id)))
}

/// What can be done with a stash, here and in the history.
pub fn stash_menu(menu: Menu, id: ObjectId, index: usize) -> Menu {
    let apply = |drop| Box::new(Perform(Operation::ApplyStash { index, id, drop }));
    let menu = menu
        .menu("Pop: Apply and Delete", apply(true))
        .menu("Apply", apply(false));
    browse_menu(menu, id)
        .menu(
            "New Branch from Here…",
            Box::new(Ask(Question::NewBranch { at: id })),
        )
        .separator()
        .menu(
            "Delete…",
            Box::new(Perform(Operation::DropStash { index, id })),
        )
}

impl MenuContext {
    fn merge_and_rebase(&self, menu: Menu) -> Menu {
        let name = self.name.name.to_string();
        let Some(current) = self.current.clone().filter(|_| !self.name.is_current) else {
            return menu;
        };
        let clashes = self.name.clashes;
        let menu = menu.menu_with_enable(
            clashes::told(format!("Merge into {current}"), clashes),
            Box::new(Perform(Operation::Merge {
                branch: name.clone(),
            })),
            !self.is_paused,
        );
        let menu = if clashes > 0 {
            let show = ShowClashes {
                id: self.name.id,
                name: self.name.name.clone(),
            };
            menu.menu(format!("Show Conflicts with {current}…"), Box::new(show))
        } else {
            menu
        };
        menu.menu_with_enable(
            format!("Rebase {current} onto {name}"),
            Box::new(Perform(Operation::Rebase { onto: name })),
            !self.is_paused,
        )
    }

    fn compare(&self, menu: Menu) -> Menu {
        match self.head.filter(|_| !self.name.is_current) {
            Some(head) => {
                let current = self.current.clone().unwrap_or_else(|| "HEAD".into());
                menu.menu(
                    format!("Compare with {current}"),
                    Box::new(Compare {
                        from: (head, current),
                        to: (self.name.id, self.name.name.clone()),
                    }),
                )
            }
            None => menu,
        }
    }

    fn new_here(&self, menu: Menu) -> Menu {
        let at = self.name.id;
        menu.menu(
            "New Branch from Here…",
            Box::new(Ask(Question::NewBranch { at })),
        )
        .menu("New Tag Here…", Box::new(Ask(Question::NewTag { at })))
        .menu(
            "New Worktree Here…",
            Box::new(Ask(Question::NewWorktree {
                branch: None,
                from: WorktreeFrom::New(at),
            })),
        )
    }

    fn worktree(&self, menu: Menu) -> Menu {
        let Some(folder) = &self.name.folder else {
            return menu;
        };
        let path = folder.path.clone();
        let text = path.display().to_string();
        let can_open = !self.name.is_current && !folder.is_missing;
        menu.menu_with_enable("Open", Box::new(OpenPath(path.clone())), can_open)
            .menu_with_enable(
                "Show in Folder",
                Box::new(RevealFolder(path.clone())),
                !folder.is_missing,
            )
            .menu("Copy Path", Box::new(Copy::new(text)))
            .separator()
            .menu_with_enable(
                "Remove…",
                Box::new(Perform(Operation::RemoveWorktree {
                    path: path.to_string_lossy().into_owned(),
                })),
                !self.name.is_current && !folder.is_main,
            )
    }

    fn module(&self, menu: Menu) -> Menu {
        let Some(folder) = &self.name.folder else {
            return menu;
        };
        let (path, is_loaded) = (folder.path.clone(), folder.is_main);
        let update = |paths| Box::new(Perform(Operation::UpdateModules { paths }));
        let name = self.name.name.to_string();
        menu.menu_with_enable("Open", Box::new(OpenPath(path.clone())), is_loaded)
            .menu_with_enable("Show in Folder", Box::new(RevealFolder(path)), is_loaded)
            .menu("Copy Path", Box::new(Copy::new(name.clone())))
            .separator()
            .menu(
                if is_loaded {
                    "Go to the Recorded Commit"
                } else {
                    "Load"
                },
                update(vec![name]),
            )
            .menu("Update All Submodules", update(Vec::new()))
    }

    fn branch(&self, menu: Menu) -> Menu {
        let name = self.name.name.to_string();
        let menu = match &self.name.folder {
            Some(folder) => menu.menu(
                format!("Open Worktree of {name}"),
                Box::new(OpenPath(folder.path.clone())),
            ),
            None => menu
                .menu_with_enable(
                    format!("Switch to {name}"),
                    Box::new(Perform(Operation::Switch {
                        branch: name.clone(),
                    })),
                    !self.name.is_current,
                )
                .menu_with_enable(
                    "Open in a New Worktree…",
                    Box::new(Ask(Question::NewWorktree {
                        branch: Some(name.clone()),
                        from: WorktreeFrom::Existing,
                    })),
                    !self.name.is_current,
                ),
        };
        let menu = browse_menu(menu, self.name.id).separator();
        let menu = match self.name.stacked {
            Some(_) => menu
                .menu(
                    "Open Its Stack",
                    Box::new(OpenStack(self.name.name.clone())),
                )
                .menu("Show in the Graph", Box::new(RevealCommit(self.name.id))),
            None => menu,
        }
        .menu(
            "New Branch on Top…",
            Box::new(Ask(Question::NewFloor { on: name.clone() })),
        )
        .separator();
        let menu = self.merge_and_rebase(menu).separator();
        let menu = match &self.remote {
            Some(remote) => menu.menu(
                format!("Push to {remote}…"),
                Box::new(Ask(Question::Push {
                    branch: Some(name.clone()),
                })),
            ),
            None => menu,
        };
        let menu = self.new_here(menu).separator();
        let menu = self.online(menu, &name);
        self.compare(menu)
            .menu(
                "Show Only This Branch",
                Box::new(ShowOnly(Scope::Branch(name.clone()))),
            )
            .menu("Show All Branches", Box::new(ShowOnly(Scope::All)))
            .separator()
            .menu("Copy Name", Box::new(Copy::new(name.clone())))
            .menu(
                "Rename…",
                Box::new(Ask(Question::RenameBranch { name: name.clone() })),
            )
            .menu_with_enable(
                "Delete…",
                Box::new(Perform(Operation::DeleteBranch { name })),
                !self.name.is_current && self.name.folder.is_none(),
            )
    }

    fn remote(&self, menu: Menu) -> Menu {
        let name = self.name.name.to_string();
        let menu = menu.menu(
            "Check Out as Local Branch",
            Box::new(Perform(Operation::Track {
                remote_branch: name.clone(),
            })),
        );
        let menu = match name.split_once('/') {
            Some((_, branch)) => menu.menu(
                "Open in a New Worktree…",
                Box::new(Ask(Question::NewWorktree {
                    branch: Some(branch.to_owned()),
                    from: WorktreeFrom::Remote(name.clone()),
                })),
            ),
            None => menu,
        };
        let menu = browse_menu(menu, self.name.id).separator();
        let menu = self.merge_and_rebase(menu).separator();
        let menu = self.new_here(menu).separator();
        let menu = match name.split_once('/') {
            Some((_, branch)) => self.online(menu, branch),
            None => menu,
        };
        let menu = self
            .compare(menu)
            .menu(
                "Show Only This Branch",
                Box::new(ShowOnly(Scope::Branch(name.clone()))),
            )
            .separator()
            .menu("Copy Name", Box::new(Copy::new(name.clone())));
        match name.split_once('/') {
            Some((remote, branch)) => menu.menu(
                format!("Delete on {remote}…"),
                Box::new(Perform(Operation::DeleteRemoteBranch {
                    remote: remote.to_owned(),
                    branch: branch.to_owned(),
                })),
            ),
            None => menu,
        }
    }

    /// The page on the service, and a pull request, for branches the service has or can have.
    fn online(&self, menu: Menu, branch: &str) -> Menu {
        let Some(service) = self.service else {
            return menu;
        };
        menu.menu(
            format!("Create {}…", title_case(service.request())),
            Box::new(Ask(Question::NewRequest {
                branch: branch.to_owned(),
            })),
        )
        .menu(
            format!("Open on {}", service.name()),
            Box::new(OpenPage(Page::Branch(branch.to_owned()))),
        )
        .separator()
    }

    fn request(&self, menu: Menu) -> Menu {
        let Some((number, _)) = self.name.request else {
            return menu;
        };
        let step = |step| Box::new(OnRequest(number, step));
        let menu = menu
            .menu("Show Changes", step(RequestStep::Show))
            .menu("Check Out Branch", step(RequestStep::CheckOut))
            .separator()
            .menu("Merge…", step(RequestStep::Merge))
            .menu("Close…", step(RequestStep::Close));
        match self.service {
            Some(service) => menu.separator().menu(
                format!("Open on {}", service.name()),
                Box::new(OpenPage(Page::Request(number))),
            ),
            None => menu,
        }
    }

    fn tag(&self, menu: Menu) -> Menu {
        let name = self.name.name.to_string();
        let menu = menu.menu(
            "Check Out",
            Box::new(Perform(Operation::Checkout {
                commit: self.name.id,
            })),
        );
        let menu = browse_menu(menu, self.name.id).separator();
        let menu = self.compare(self.new_here(menu)).separator();
        let menu = match &self.remote {
            Some(remote) => menu.menu(
                format!("Push to {remote}"),
                Box::new(Perform(Operation::PushTag {
                    remote: remote.clone(),
                    name: name.clone(),
                })),
            ),
            None => menu,
        };
        menu.menu("Copy Name", Box::new(Copy::new(name.clone())))
            .menu("Delete…", Box::new(Perform(Operation::DeleteTag { name })))
    }
}

/// `Pull Request`, the way menus are written.
fn title_case(words: &str) -> String {
    let words = words.split(' ').map(|word| {
        let mut letters = word.chars();
        let first = letters.next().map(|first| first.to_ascii_uppercase());
        first.into_iter().chain(letters).collect::<String>()
    });
    words.collect::<Vec<_>>().join(" ")
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.turning {
            Some(turning) if turning.since.elapsed() < TURN => window.request_animation_frame(),
            _ => self.turning = None,
        }
        let repository = self.repository.read(cx);
        let awaits = repository.opening().filter(|_| repository.refs().is_none());
        v_flex()
            .id("branches")
            .test_support()
            .size_full()
            .child(
                header(cx)
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.filter)
                                .h(theme::FILTER_HEIGHT)
                                .cleanable(true),
                        ),
                    )
                    .child(
                        controls::icon("new branch")
                            .icon(IconName::Plus)
                            .tooltip("New branch")
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(NewBranchHere), cx);
                            }),
                    ),
            )
            .when(session::settings(cx).separate_changes, |panel| {
                panel.child(self.render_pages(cx))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "sidebar",
                            self.items.len(),
                            cx.processor(|this, range, _, cx| this.render_items(range, cx)),
                        )
                        .track_scroll(&self.scroll)
                        .size_full()
                        .py_1(),
                    )
                    .children(awaits.map(|since| loading::rows(Shape::Names, since, window, cx)))
                    .vertical_scrollbar(&self.scroll),
            )
    }
}
