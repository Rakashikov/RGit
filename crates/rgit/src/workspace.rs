//! The window: its title bar, one tab for every open repository, and the start page.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui_kit::{
    Action, Animation, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, ClickEvent,
    ClipboardItem, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, SystemNotification, Task,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, TitleBar, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        kbd::Kbd,
        menu::{AppMenuBar, ContextMenuExt as _, PopupMenuItem},
        notification::Notification,
        status_bar::StatusBar,
        v_flex,
    },
    div, fill,
    prelude::FluentBuilder as _,
    size,
};

use rgit_mcp::door::Door;

use crate::{
    about,
    actions::{
        self, AddRemote, Ask, Browse, CONTEXT, CheckForUpdates, CloneFrom, CloneRepository,
        CloseTab, Commit, CommitAndPush, ConnectAccount, Copy, CopyFullPath, Dismiss,
        FindInHistory, ForcePush, GoBack, GoForward, GoTo, GoToChanges, GoToHead, GoToTab,
        Highlight, HighlightAuthor, NewBranchHere, NewRepository, NewTagHere, NextChange,
        NextOfAuthor, NextTab, OnRequest, OpenOnline, OpenPage, OpenPath, OpenRepository, OpenUrl,
        Page, Perform, PreviousChange, PreviousOfAuthor, PreviousTab, Pull, Push, PushOptions,
        PushWithTags, Question, Redo, RedoSteps, Refresh, ReopenTab, ReportProblem,
        RestartToUpdate, ShowAbout, ShowBlame, ShowContent, ShowDiff, ShowFiles, ShowGit,
        ShowHistory, ShowLog, ShowMine, ShowOnly, ShowPalette, ShowRuns, ShowRunsOf, ShowSettings,
        ShowShortcuts, ShowStart, ShowSummary, StashAll, ToggleExplorer, ToggleFolders,
        ToggleLayers, ToggleOverview, ToggleSeparateChanges, ToggleSidebar, ToggleSpaces,
        ToggleSplit, ToggleSummary, ToggleTerminal, ToggleTimeline, TrustFolder, Undo, UndoSteps,
    },
    assistants, command_history, commands, connect, controls,
    dialogs::{self, Field, Questions},
    diff::FileView,
    effects::{self, Effects},
    hosting,
    inbox::{self, Inbox, InboxEvent, News, Pipelines, Target},
    intro::Intro,
    logo::logo,
    lost,
    mine::Mine,
    motion, palette,
    project::{Project, open_page},
    rail::Screen,
    reports,
    repository::{self, Repository, RepositoryEvent, folder_name},
    runs::watch::{self, WatchEvent},
    search::Mode,
    session, settings, snapshots,
    start::{Start, commits},
    state::WindowPlace,
    theme, time, update,
};

/// How often is noted how everything looks.
const REMEMBER: std::time::Duration = std::time::Duration::from_secs(2);

/// How often is looked whether a service has to be asked, and when that begins.
const ASK: Duration = Duration::from_secs(30);
const SETTLING: Duration = Duration::from_secs(3);

/// More news than this at once are told in one notification.
const TOLD_APART: usize = 3;

/// So many closed tabs can be opened again.
const CLOSED_TABS: usize = 20;

pub struct Workspace {
    tabs: Vec<Tab>,
    /// `None` is the start page.
    active: Option<usize>,
    closed: Vec<PathBuf>,
    shows_panels: bool,
    start: Entity<Start>,
    inbox: Entity<Inbox>,
    mine: Entity<Mine>,
    /// Without an open tab: the page with what waits, instead of the repositories.
    shows_mine: bool,
    /// Where the notifications of the system lead, by their tags. `None` is the page itself.
    told: HashMap<SharedString, Option<Target>>,
    menu_bar: Entity<AppMenuBar>,
    /// The mark of the open tab, and the page that comes in under it.
    slider: motion::Slider,
    effects: Entity<Effects>,
    intro: Entity<Intro>,
    focus: FocusHandle,
    /// Where the window is, when it is not maximized.
    place: WindowPlace,
    _fetching: Task<()>,
    _asking: Task<()>,
    /// Where assistants come in, while the user lets them.
    pub(crate) door: Option<Door>,
    _assistants: [Task<()>; 2],
    _remembering: Task<()>,
    _subscriptions: Vec<Subscription>,
}

struct Tab {
    path: PathBuf,
    project: Entity<Project>,
    _subscriptions: [Subscription; 3],
}

impl Tab {
    fn is_in(&self, folder: &Path, cx: &App) -> bool {
        self.path == folder || self.project.read(cx).repository().read(cx).is_in(folder)
    }
}

/// A tab on its way to another place.
#[derive(Clone)]
struct DraggedTab(usize, SharedString);

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded(theme::CHIP_RADIUS)
            .border_1()
            .border_color(cx.theme().input)
            .bg(cx.theme().popover)
            .text_sm()
            .child(self.1.clone())
    }
}

impl Workspace {
    /// Opens these repositories, and shows the last one. None of them is the start page.
    pub fn new(
        paths: impl IntoIterator<Item = PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        controls::init(cx);
        let subscriptions = vec![
            // The user comes back from an editor or a terminal: files and names may have changed.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    motion::touch(cx);
                    this.look_around(cx);
                    if let Some(project) = this.project() {
                        let watch = project.read(cx).watch().clone();
                        watch.update(cx, |watch, cx| watch.tick(watch::SOON, cx));
                    }
                }
            }),
            cx.observe_window_bounds(window, |this, window, cx| {
                if let Some(place) = WindowPlace::of(window, cx) {
                    this.place = place;
                }
            }),
            // The window can go alone, or with the whole program.
            cx.on_release(|this, cx| this.remember(cx)),
            cx.on_app_quit(|this, cx| {
                this.remember(cx);
                this.door = None;
                session::flush(cx);
                async {}
            }),
            cx.observe_keystrokes(|this, _, _, cx| {
                motion::touch(cx);
                this.intro.update(cx, Intro::skip);
            }),
            // The panel with the focus has gone, with a page or a dialog: shortcuts would go nowhere.
            cx.on_focus_lost(window, |this, window, cx| {
                if let Some(project) = this.project().cloned() {
                    project.focus_handle(cx).focus(window, cx);
                }
            }),
        ];
        let fetching = cx.spawn(async move |this, cx| {
            let minute = std::time::Duration::from_secs(60);
            loop {
                cx.background_executor().timer(minute).await;
                if this.update(cx, |this, cx| this.fetch_if_due(cx)).is_err() {
                    return;
                }
            }
        });
        let remembering = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REMEMBER).await;
                if this.update(cx, |this, cx| this.remember(cx)).is_err() {
                    return;
                }
            }
        });
        let asking = cx.spawn_in(window, async move |this, cx| {
            // The window comes first.
            cx.background_executor().timer(SETTLING).await;
            loop {
                if this.update_in(cx, Self::ask_services).is_err() {
                    return;
                }
                cx.background_executor().timer(ASK).await;
            }
        });
        let inbox = cx.new(Inbox::new);
        let mine = cx.new(|cx| Mine::new(inbox.clone(), cx));
        let shows_mine = session::session(cx).shows_mine && session::settings(cx).reopens;
        let (handle, view) = (window.window_handle(), cx.weak_entity());
        cx.on_system_notification_response(move |response, cx| {
            let _ = handle.update(cx, |_, window, cx| {
                window.activate_window();
                if response.tag == assistants::TAG {
                    return;
                }
                let _ = view.update(cx, |this, cx| match this.told.remove(&response.tag) {
                    Some(Some(target)) => this.go_to(target, window, cx),
                    _ => this.show_mine(window, cx),
                });
            });
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            tabs: Vec::new(),
            active: None,
            closed: session::session(cx).closed.clone(),
            shows_panels: false,
            start: cx.new(|cx| Start::new(window, cx)),
            mine,
            shows_mine: false,
            told: HashMap::new(),
            slider: motion::Slider::default(),
            effects: Effects::install(cx),
            intro: cx.new(|_| Intro::new()),
            menu_bar: AppMenuBar::new(cx),
            focus,
            place: window.window_bounds().into(),
            _fetching: fetching,
            _asking: asking,
            door: None,
            _assistants: assistants::listen(window, cx),
            _remembering: remembering,
            _subscriptions: subscriptions,
            inbox,
        };
        this._subscriptions.extend([
            cx.observe(&this.inbox, |_, _, cx| cx.notify()),
            cx.subscribe_in(&this.inbox, window, |this, _, event, window, cx| {
                let InboxEvent::News(news) = event;
                this.tell(news, window, cx);
            }),
        ]);
        // The last one is shown. The others wait until it is there, and come one by one.
        let mut paths = paths.into_iter().peekable();
        while let Some(path) = paths.next() {
            if paths.peek().is_some() {
                this.open_behind(path, window, cx);
            } else {
                this.open(path, window, cx);
            }
        }
        if this.tabs.is_empty() {
            this.start.update(cx, |start, cx| start.opened(cx));
        }
        if shows_mine {
            this.show_mine(window, cx);
        }
        if let Some((version, page)) = update::news(cx) {
            window.defer(cx, move |window, cx| {
                let note = Notification::success(format!("RGit is now {version}"));
                let note = note.action(move |_, _, _| {
                    let page = page.clone();
                    Button::new("what is new")
                        .link()
                        .label("What is new")
                        .on_click(move |_, _, cx| cx.open_url(&page))
                });
                window.push_notification(note, cx);
            });
        }
        this
    }

    /// The window has just opened, and may show it.
    pub fn introduce(&self, cx: &mut Context<Self>) {
        self.intro.update(cx, Intro::begin);
    }

    pub fn intro(&self) -> &Entity<Intro> {
        &self.intro
    }

    /// The repository on the screen.
    pub fn project(&self) -> Option<&Entity<Project>> {
        self.active
            .and_then(|ix| self.tabs.get(ix))
            .map(|tab| &tab.project)
    }

    /// All tabs, from left to right.
    pub fn projects(&self) -> impl Iterator<Item = &Entity<Project>> {
        self.tabs.iter().map(|tab| &tab.project)
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    fn look_around(&mut self, cx: &mut Context<Self>) {
        match self.project().cloned() {
            Some(project) => project.update(cx, |project, cx| project.look_around(cx)),
            None if self.shows_mine => self.inbox.update(cx, Inbox::look_for_work),
            None => self.start.update(cx, |start, cx| start.refresh(cx)),
        }
    }

    /// Asks the services for what waits. A window nobody sees asks only when it may tell.
    fn ask_services(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let news = session::settings(cx).news;
        if !news.is_on && !window.is_visible() {
            return;
        }
        self.inbox.update(cx, Inbox::tick);
        if news.is_on && news.pipelines != Pipelines::None {
            for tab in &self.tabs {
                let watch = tab.project.read(cx).watch().clone();
                watch.update(cx, |watch, cx| watch.tick(watch::LATER, cx));
            }
        }
    }

    pub fn inbox(&self) -> &Entity<Inbox> {
        &self.inbox
    }

    pub fn shows_mine(&self) -> bool {
        self.shows_mine && self.active.is_none()
    }

    fn show_mine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.activate(None, window, cx);
        self.shows_mine = true;
        self.save(cx);
        self.inbox.update(cx, |inbox, cx| {
            inbox.tick(cx);
            inbox.look_for_work(cx);
        });
    }

    /// In the window while somebody looks at it, and otherwise where the system shows such things.
    fn tell(&mut self, news: &[News], window: &mut Window, cx: &mut Context<Self>) {
        let is_seen = window.is_window_active();
        if news.len() > TOLD_APART {
            let text: Vec<_> = news
                .iter()
                .map(|one| &*one.title)
                .take(TOLD_APART)
                .collect();
            let all = News {
                tag: "news".into(),
                title: format!("{} updates in your projects", news.len()),
                text: format!("{} and more", text.join(", ")),
                is_bad: false,
                ..news[0].clone()
            };
            return self.tell_one(&all, None, is_seen, window, cx);
        }
        for one in news {
            self.tell_one(one, Some(one.target.clone()), is_seen, window, cx);
        }
    }

    fn tell_one(
        &mut self,
        news: &News,
        target: Option<Target>,
        is_seen: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !is_seen {
            let tag = SharedString::from(news.tag.clone());
            self.told.insert(tag.clone(), target);
            return cx.show_system_notification(SystemNotification {
                tag,
                title: news.title.clone().into(),
                body: news.text.clone().into(),
                actions: Vec::new(),
            });
        }
        let note = if news.is_bad {
            Notification::warning(news.text.clone())
        } else {
            Notification::info(news.text.clone())
        };
        let go: Box<dyn Action> = match target {
            Some(target) => Box::new(GoTo(target)),
            None => Box::new(ShowMine),
        };
        let note = note.title(news.title.clone()).action(move |_, _, _| {
            let go = go.boxed_clone();
            Button::new("show news")
                .link()
                .label("Show")
                .on_click(move |_, window, cx| window.dispatch_action(go.boxed_clone(), cx))
        });
        window.push_notification(note, cx);
    }

    /// To something in a project: in its tab, in a repository you know, or on the web.
    fn go_to(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.tabs.iter().position(|tab| {
            let requests = tab.project.read(cx).requests().read(cx);
            requests
                .project()
                .is_some_and(|project| inbox::is_same(project, &target.project))
        });
        if let Some(ix) = open {
            self.activate(Some(ix), window, cx);
            return self.lead(target, window, cx);
        }
        let session = session::session(cx);
        let paths: Vec<_> = session.recent.iter().map(|one| one.path.clone()).collect();
        let accounts = session.accounts.clone();
        let project = target.project.clone();
        let found =
            cx.background_spawn(async move { inbox::find_local(&project, &paths, &accounts) });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            let _ = this.update_in(cx, |this, window, cx| match found {
                Some(path) => {
                    this.open(path, window, cx);
                    this.lead(target, window, cx);
                }
                None => open_page(&target.page, cx),
            });
        })
        .detach();
    }

    fn lead(&self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = self.project().cloned() {
            project.update(cx, |project, cx| project.lead_to(target, window, cx));
        }
    }

    fn fetch_if_due(&mut self, cx: &mut Context<Self>) {
        let minutes = i64::from(session::settings(cx).fetch_minutes);
        if minutes == 0 {
            return;
        }
        for tab in &self.tabs {
            let repository = tab.project.read(cx).repository().clone();
            repository.update(cx, |repository, cx| {
                // Also after a failure: without a network every minute would bring another one.
                let is_due = repository
                    .fetch_tried()
                    .is_none_or(|tried| time::now() - tried >= minutes * 60);
                let is_free = repository.running().is_none() && repository.progress().is_none();
                if is_due && is_free && !repository.remotes().is_empty() {
                    repository.fetch_routinely(cx);
                }
            });
        }
    }

    fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        let known = self.tabs.iter().position(|tab| tab.is_in(&path, cx));
        if let Some(ix) = known {
            return self.activate(Some(ix), window, cx);
        }
        self.add(path, false, window, cx);
        self.activate(Some(self.tabs.len() - 1), window, cx);
    }

    /// Opens a tab behind the others, which is read later.
    fn open_behind(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        if !self.tabs.iter().any(|tab| tab.is_in(&path, cx)) {
            self.add(path, true, window, cx);
        }
    }

    /// Reads the next tab that nobody has looked at yet, so that it is there at once.
    fn wake_next(&self, cx: &mut Context<Self>) {
        let mut tabs = self
            .tabs
            .iter()
            .map(|tab| tab.project.read(cx).repository());
        if let Some(next) = tabs.find(|one| one.read(cx).is_asleep()).cloned() {
            next.update(cx, Repository::refresh);
        }
    }

    fn add(&mut self, path: PathBuf, is_asleep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let project = cx.new(|cx| Project::new(path.clone(), is_asleep, window, cx));
        let repository = project.read(cx).repository().clone();
        self.tabs.push(Tab {
            _subscriptions: [
                cx.observe(&project, |_, _, cx| cx.notify()),
                cx.subscribe(&repository, |this, _, event, cx| {
                    if matches!(event, RepositoryEvent::Opened) {
                        this.wake_next(cx);
                    }
                }),
                cx.subscribe(
                    &project.read(cx).watch().clone(),
                    |this, watch, event, cx| {
                        let WatchEvent::Ended(run) = event;
                        let watch = watch.read(cx);
                        let Some((project, account)) = watch.about(cx) else {
                            return;
                        };
                        let state = run.commit.parse().ok().and_then(|id| watch.state(id));
                        this.inbox.update(cx, |inbox, cx| {
                            inbox.ended(&project, &account, run.clone(), state, cx);
                        });
                    },
                ),
            ],
            path,
            project,
        });
    }

    fn activate(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.active = ix.filter(|ix| *ix < self.tabs.len());
        self.shows_mine = false;
        let is_on_start = self.active.is_none();
        self.effects
            .update(cx, |effects, _| effects.set_on_start(is_on_start));
        for (ix, tab) in self.tabs.iter().enumerate() {
            let is_on_screen = self.active == Some(ix);
            tab.project
                .update(cx, |project, cx| project.set_on_screen(is_on_screen, cx));
        }
        match self.active.and_then(|ix| self.tabs.get(ix)) {
            Some(tab) => {
                let project = tab.project.clone();
                self.focus.focus(window, cx);
                self.shows_panels = false;
                window.set_window_title(&format!("{} - RGit", folder_name(&tab.path)));
                let path = tab.path.clone();
                project.update(cx, |project, cx| project.look_around(cx));
                session::update(cx, |session| session.remember(&path, time::now()));
            }
            None => {
                self.focus.focus(window, cx);
                window.set_window_title("RGit");
                self.start.update(cx, |start, cx| {
                    start.opened(cx);
                    start.refresh(cx);
                });
            }
        }
        self.save(cx);
        cx.notify();
    }

    /// Notes how everything looks. Looking around now and then costs less than telling about
    /// every single change, and a crash takes no more than the last moment along.
    fn remember(&self, cx: &mut App) {
        let projects = self.tabs.iter();
        let projects: Vec<_> = projects.map(|tab| tab.project.read(cx).state(cx)).collect();
        let source = self.start.read(cx).source_to_keep();
        session::note(cx, |session| {
            session.window = Some(self.place);
            session.closed.clone_from(&self.closed);
            if let Some(source) = source {
                session.source = source;
            }
            for project in projects {
                session.keep(project);
            }
        });
    }

    /// Remembers the tabs for the next start.
    fn save(&self, cx: &mut Context<Self>) {
        let open: Vec<_> = self.tabs.iter().map(|tab| tab.path.clone()).collect();
        let active = self.active.and_then(|ix| open.get(ix)).cloned();
        session::update(cx, |session| {
            session.open = open;
            session.active = active;
            session.shows_mine = self.shows_mine;
        });
    }

    fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.tabs.get(ix).map(|tab| tab.path.clone()) {
            self.close_tabs(&[path], window, cx);
        }
    }

    /// Nothing is lost: a repository opens again as it was left, with the message begun in it.
    fn close_tabs(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        self.closed.extend_from_slice(paths);
        let too_many = self.closed.len().saturating_sub(CLOSED_TABS);
        self.closed.drain(..too_many);
        self.remove_tabs(paths, window, cx);
    }

    fn remove_tabs(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        self.remember(cx);
        let shown = self.active.and_then(|ix| self.tabs.get(ix));
        let shown = shown.map(|tab| tab.path.clone());
        self.tabs
            .retain(|tab| !paths.iter().any(|path| tab.is_in(path, cx)));
        let active = shown.zip(self.active).and_then(|(path, ix)| {
            let place = self.tabs.iter().position(|tab| tab.path == path);
            // The neighbour takes the place of the one that has gone.
            place.or_else(|| Some(ix.min(self.tabs.len().checked_sub(1)?)))
        });
        self.activate(active, window, cx);
    }

    fn move_tab(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        if from < self.tabs.len() && to < self.tabs.len() {
            let tab = self.tabs.remove(from);
            self.tabs.insert(to, tab);
            self.activate(Some(to), window, cx);
        }
    }

    fn cycle(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len();
        if count == 0 {
            return;
        }
        let next = match self.active {
            Some(ix) if forward => (ix + 1) % count,
            Some(ix) => (ix + count - 1) % count,
            None if forward => 0,
            None => count - 1,
        };
        self.activate(Some(next), window, cx);
    }

    /// Asks for a folder and hands it to `then`.
    fn choose_folder(
        prompt: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = chosen.await
                && let Some(path) = paths.pop()
            {
                let _ = this.update_in(cx, |this, window, cx| then(this, path, window, cx));
            }
        })
        .detach();
    }

    fn clone_repository(&mut self, url: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let into = session::settings(cx).clone_into.clone();
        let into = into.or_else(|| {
            let recent = session::session(cx).recent.first()?;
            recent.path.parent().map(Path::to_owned)
        });
        let into = into.map_or_else(String::new, |path| path.display().to_string());
        let view = cx.entity();
        let questions = Questions {
            fields: vec![
                Field::new("Address", "https://github.com/name/project.git", url),
                Field::new("Into folder", "C:\\Projects", into),
            ],
            ..Questions::default()
        };
        dialogs::ask(
            "Clone repository",
            "Clone",
            questions,
            move |answers, window, cx| {
                let url = answers.required(0, "Enter the address of a repository.")?;
                let into = answers.required(1, "Enter a folder.")?;
                let name = url
                    .trim_end_matches('/')
                    .trim_end_matches(".git")
                    .rsplit(['/', ':', '\\'])
                    .next()
                    .unwrap_or_default();
                if name.is_empty() {
                    return Err("Enter the address of a repository.".into());
                }
                if !Path::new(&into).is_absolute() {
                    return Err("Enter the full path of a folder, like C:\\Projects.".into());
                }
                let (url, into) = (url.clone(), PathBuf::from(into));
                let path = into.join(name);
                view.update(cx, |this, cx| this.start_clone(url, into, path, window, cx));
                Ok(())
            },
            window,
            cx,
        );
    }

    fn connect_account(&mut self, _: &ConnectAccount, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.project().map(|project| project.read(cx));
        let home = project.and_then(|project| hosting::home_of(project.repository().read(cx), cx));
        connect::open(home, window, cx);
    }

    fn start_clone(
        &mut self,
        url: String,
        into: PathBuf,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        struct Cloning;
        session::update(cx, |session| session.settings.clone_into = Some(into));
        window.push_notification(
            Notification::info(format!("Cloning {}…", folder_name(&path)))
                .id::<Cloning>()
                .autohide(false),
            cx,
        );
        let command = repository::clone_command(&url, &path);
        let title = format!("Clone {}", folder_name(&path));
        let logged = commands::begin(&path, &title, &command, cx);
        let cloning = cx.background_spawn({
            let path = path.clone();
            async move { repository::clone_into(&url, &path) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = cloning.await;
            cx.update(|_, cx| commands::ended(logged, &result, cx)).ok();
            let _ = this.update_in(cx, |this, window, cx| {
                window.remove_notification::<Cloning>(cx);
                match result {
                    Ok(()) => this.open(path, window, cx),
                    Err(error) => window.push_notification(
                        Notification::error(error.to_string())
                            .title("Could not clone")
                            .autohide(false),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    fn new_repository(&mut self, _: &NewRepository, window: &mut Window, cx: &mut Context<Self>) {
        Self::choose_folder("Create Here", window, cx, |_, path, window, cx| {
            let title = format!("Create {}", folder_name(&path));
            let logged = commands::begin(&path, &title, "git init", cx);
            let created = cx.background_spawn({
                let path = path.clone();
                async move { repository::create(&path) }
            });
            cx.spawn_in(window, async move |this, cx| {
                let result = created.await;
                cx.update(|_, cx| commands::ended(logged, &result, cx)).ok();
                let _ = this.update_in(cx, |this, window, cx| match result {
                    Ok(()) => this.open(path, window, cx),
                    Err(error) => {
                        window.push_notification(Notification::error(error.to_string()), cx);
                    }
                });
            })
            .detach();
        });
    }

    /// Lets the active repository do something. Without one there is nothing to do.
    fn with_project(
        &self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Project, &mut Context<Project>),
    ) {
        if let Some(project) = self.project() {
            project.clone().update(cx, act);
        }
    }

    fn show_log(&mut self, _: &ShowLog, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let project = self.project();
        let path = project.map(|project| project.read(cx).repository().read(cx).path().to_owned());
        command_history::open(path, window, cx);
    }

    fn show_settings(&mut self, _: &ShowSettings, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_active_dialog(cx) {
            settings::open(window, cx);
        }
    }

    fn show_shortcuts(&mut self, _: &ShowShortcuts, window: &mut Window, cx: &mut Context<Self>) {
        window.open_dialog(cx, |dialog, window, cx| {
            let rows: Vec<_> = actions::shortcuts()
                .into_iter()
                .filter_map(|(label, action, context)| {
                    let binding = Kbd::binding_for_action(&*action, context, window)?;
                    Some(
                        h_flex()
                            .py_1()
                            .text_sm()
                            .child(div().flex_1().child(label))
                            .child(binding),
                    )
                })
                .collect();
            dialog
                .title("Keyboard shortcuts")
                .w(theme::DIALOG_WIDTH)
                .child(
                    v_flex()
                        .id("shortcuts")
                        .max_h(theme::LIST_HEIGHT)
                        .overflow_y_scroll()
                        .text_color(cx.theme().foreground)
                        .children(rows),
                )
        });
    }

    fn report_problem(&mut self, _: &ReportProblem, window: &mut Window, cx: &mut Context<Self>) {
        reports::open(window, cx);
    }

    fn show_about(&mut self, _: &ShowAbout, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_active_dialog(cx) {
            about::open(window, cx);
        }
    }

    fn check_for_updates(
        &mut self,
        _: &CheckForUpdates,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        update::look(cx);
        self.show_about(&ShowAbout, window, cx);
    }

    /// Not in the middle of a change, and not over something that is only on the screen.
    fn restart_to_update(
        &mut self,
        _: &RestartToUpdate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let projects = || self.tabs.iter().map(|tab| tab.project.read(cx));
        let running = projects().find_map(|project| project.repository().read(cx).running());
        if let Some(title) = running {
            let note = Notification::warning(format!("Wait until this is done: {title}"));
            return window.push_notification(note, cx);
        }
        // The next one may start before this one has quite ended.
        self.remember(cx);
        session::flush(cx);
        restart(window, cx);
    }

    /// It stands before the tabs: it belongs to all of them.
    fn render_inbox_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let count = self.inbox.read(cx).waiting();
        let is_open = self.shows_mine();
        let hint = match count {
            0 => "Mine: nothing waits for you".to_owned(),
            1 => "Mine: 1 request waits for you".to_owned(),
            count => format!("Mine: {count} requests wait for you"),
        };
        let colors = cx.theme();
        // It lies over the corner, so the tabs stay where they are when it comes.
        let badge = (count > 0).then(|| {
            h_flex()
                .absolute()
                .top_0()
                .right_0()
                .h(theme::BADGE_HEIGHT)
                .min_w(theme::BADGE_HEIGHT)
                .px_1()
                .justify_center()
                .rounded_full()
                .bg(colors.primary)
                .text_color(colors.primary_foreground)
                .text_size(theme::BADGE_TEXT)
                .font_semibold()
                .child(count.min(99).to_string())
        });
        div().occlude().px_1p5().child(
            div()
                .relative()
                .child(
                    controls::icon("mine")
                        .icon(IconName::Inbox)
                        .when(is_open, |button| button.bg(colors.list_active))
                        .tooltip_with_action(hint, &ShowMine, None)
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowMine), cx)),
                )
                .children(badge),
        )
    }

    fn render_tabs(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let slider = self.slider.clone();
        let (back, edge) = (colors.list_active, colors.list_active_border);
        let tabs = self.tabs.iter().enumerate().map(|(ix, tab)| {
            let repository = tab.project.read(cx).repository().read(cx);
            let name = folder_name(&tab.path);
            let is_active = self.active == Some(ix);
            let is_dirty = !repository.status().is_clean();
            let is_busy = repository.busy().is_some();
            let highlight = colors.list_active;
            let view = cx.entity();
            let path = tab.path.clone();
            h_flex()
                .id(SharedString::from(format!("tab {}", tab.path.display())))
                .test_support()
                // The title bar moves the window. A tab must not.
                .occlude()
                .h_full()
                .relative()
                .group("tab")
                .w(theme::TAB_WIDTH)
                .pl_3()
                .pr_1p5()
                .gap_2()
                .border_r_1()
                .border_color(colors.border)
                .text_sm()
                .map(|row| {
                    if is_active {
                        row.child(slider.target())
                    } else {
                        row.text_color(colors.muted_foreground)
                            .hover(|row| row.bg(colors.list_hover))
                    }
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate(Some(ix), window, cx);
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| this.close(ix, window, cx)),
                )
                .on_drag(DraggedTab(ix, name.clone()), |dragged, _, _, cx| {
                    cx.new(|_| dragged.clone())
                })
                .drag_over::<DraggedTab>(move |row, _, _, _| row.bg(highlight))
                .on_drop(cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                    this.move_tab(dragged.0, ix, window, cx);
                }))
                .child(if is_busy {
                    Icon::new(IconName::RefreshCw)
                        .xsmall()
                        .text_color(colors.link)
                        .with_animation(
                            "busy",
                            Animation::new(Duration::from_millis(700)).repeat(),
                            |icon, part| icon.rotate(gpui_kit::percentage(part)),
                        )
                        .into_any_element()
                } else {
                    Icon::new(if is_dirty {
                        IconName::CircleDashed
                    } else {
                        IconName::GitBranch
                    })
                    .xsmall()
                    .text_color(if is_dirty {
                        colors.link
                    } else {
                        colors.muted_foreground
                    })
                    .into_any_element()
                })
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(
                    controls::icon(SharedString::from(format!("close {ix}")))
                        .size(theme::SEGMENT_HEIGHT)
                        .icon(IconName::X)
                        .tooltip("Close tab")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close(ix, window, cx);
                        })),
                )
                .context_menu(move |menu, _, _| {
                    let (one, others) = (view.clone(), view.clone());
                    let kept = path.clone();
                    menu.item(PopupMenuItem::new("Close").on_click(move |_, window, cx| {
                        one.update(cx, |this, cx| this.close(ix, window, cx));
                    }))
                    .item(
                        PopupMenuItem::new("Close Others").on_click(move |_, window, cx| {
                            others.update(cx, |this, cx| {
                                let paths = this.tabs.iter().map(|tab| tab.path.clone());
                                let paths: Vec<_> = paths.filter(|path| *path != kept).collect();
                                this.close_tabs(&paths, window, cx);
                            });
                        }),
                    )
                    .separator()
                    .menu("Copy Path", Box::new(Copy::new(path.display().to_string())))
                })
        });
        let tabs: Vec<_> = tabs.collect();
        h_flex()
            .h_full()
            .min_w_0()
            .overflow_hidden()
            .border_l_1()
            .border_color(colors.border)
            .relative()
            .child(self.slider.mark(move |bounds, window| {
                window.paint_quad(fill(bounds, back));
                let line = size(bounds.size.width, theme::MARK_WIDTH);
                window.paint_quad(fill(Bounds::new(bounds.origin, line), edge));
            }))
            .children(tabs)
            .child(
                div().occlude().px_1().child(
                    controls::icon("new tab")
                        .icon(IconName::Plus)
                        .tooltip("Open another repository")
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowStart), cx)),
                ),
            )
    }

    fn render_status(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let note = |text: SharedString| {
            div()
                .flex_none()
                .max_w(theme::STATUS_NOTE_WIDTH)
                .truncate()
                .text_size(theme::SMALL_TEXT)
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        let bar = StatusBar::new();
        let Some(project) = self.project() else {
            let count = session::session(cx).recent.len();
            let text = if count == 1 {
                "repository"
            } else {
                "repositories"
            };
            return bar
                .left(note(format!("{count} {text}").into()))
                .when_some(update::button(cx), StatusBar::right);
        };
        let repository = project.read(cx).repository().read(cx);
        // Stashes have rows, but are no commits. One branch alone is shown without them.
        let stashes = match repository.scope() {
            actions::Scope::All => repository.stashes().len(),
            _ => 0,
        };
        let count = repository.history().len().saturating_sub(stashes);
        let state = if let Some(line) = repository.activity().read(cx).line() {
            line.to_string()
        } else if let Some(title) = repository.busy() {
            format!("{title}…")
        } else if repository.is_routine() && repository.running().is_some() {
            "Looking for news on the server…".into()
        } else if !repository.history().is_complete() {
            format!("Reading history, {}", commits(count))
        } else {
            match repository.fetched() {
                Some(fetched) => format!("Fetched {}", time::ago(fetched)),
                None => commits(count),
            }
        };
        let ahead = repository.divergence().unwrap_or_default().ahead;
        let command = commands::last(repository.path(), cx).map(|entry| {
            let is_silent = entry.command.is_empty();
            if is_silent {
                &entry.title
            } else {
                &entry.command
            }
            .clone()
        });
        bar.left(note(state.into()))
            .when(ahead > 0, |bar| {
                let waiting = note(format!("{ahead} to push").into());
                bar.left(waiting.text_color(cx.theme().link))
            })
            .when_some(update::button(cx), StatusBar::right)
            .right(
                Button::new("log")
                    .ghost()
                    .xsmall()
                    .max_w(theme::DIALOG_WIDTH)
                    .font_family(cx.theme().mono_font_family.clone())
                    .label(command.unwrap_or_else(|| "Command history".into()))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowLog), cx)),
            )
            .right(note(repository.path().display().to_string().into()))
            .right(
                Button::new("terminal")
                    .ghost()
                    .xsmall()
                    .icon(IconName::SquareTerminal)
                    .label("Terminal")
                    .when(session::settings(cx).shows_terminal, |button| {
                        controls::lit(button, cx)
                    })
                    .tooltip_with_action("Type Git commands", &ToggleTerminal, None)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleTerminal), cx)),
            )
    }

    /// A page with a question replaces the panels. An action starts at the focus, so it would be
    /// lost in a panel that is not on the screen.
    fn keep_focus_on_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shows_panels = self.project().is_some_and(|project| {
            let repository = project.read(cx).repository().read(cx);
            repository.distrusted().is_none() && repository.failure().is_none()
        });
        if self.shows_panels == shows_panels {
            return;
        }
        self.shows_panels = shows_panels;
        match self.project() {
            Some(project) => project.focus_handle(cx).focus(window, cx),
            None => self.focus.focus(window, cx),
        }
    }

    /// For buttons on a page that stands in for the panels: the action begins here, wherever the
    /// focus is. A panel that is not on the screen may have it, and there the action would be lost.
    fn act<A: Action>(&self, action: A) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<A> {
        let focus = self.focus.clone();
        move |_, window, cx| focus.dispatch_action(&action, window, cx)
    }

    fn render_trust(&self, command: String, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .w(theme::DIALOG_WIDTH)
                    .gap_4()
                    .child(
                        div()
                            .text_xl()
                            .font_semibold()
                            .child("Do you trust this folder?"),
                    )
                    .child(div().text_color(colors.muted_foreground).child(
                        "It belongs to another user, so Git refuses to work in it. A repository \
                         can contain programs that Git starts by itself. Trust the folder only \
                         if you know where it comes from.",
                    ))
                    .child(
                        div()
                            .p_3()
                            .rounded(colors.radius)
                            .bg(colors.muted)
                            .font_family(colors.mono_font_family.clone())
                            .text_size(theme::SMALL_TEXT)
                            .child(command),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                controls::main_action("trust")
                                    .label("Trust this folder")
                                    .on_click(self.act(TrustFolder)),
                            )
                            .child(
                                controls::action("leave")
                                    .label("Close tab")
                                    .on_click(self.act(CloseTab)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_page(&self, cx: &Context<Self>) -> AnyElement {
        let Some(project) = self.project() else {
            if self.shows_mine {
                return self.mine.clone().into_any_element();
            }
            return self.start.clone().into_any_element();
        };
        if let Some(command) = project.read(cx).repository().read(cx).trust_command() {
            return div()
                .size_full()
                .track_focus(&project.focus_handle(cx))
                .child(self.render_trust(command, cx))
                .into_any_element();
        }
        let Some(failure) = project.read(cx).repository().read(cx).failure().cloned() else {
            return project.clone().into_any_element();
        };
        v_flex()
            .size_full()
            .track_focus(&project.focus_handle(cx))
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(failure),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        controls::action("retry")
                            .label("Try again")
                            .on_click(self.act(Refresh)),
                    )
                    .child(
                        controls::action("open")
                            .label("Open repository")
                            .on_click(self.act(OpenRepository)),
                    ),
            )
            .into_any_element()
    }
}

/// Registers actions that only the active repository can answer.
macro_rules! forward {
    ($root:expr, $cx:expr, { $($action:ty => $act:expr),+ $(,)? }) => {
        $root$(.on_action($cx.listener(|this: &mut Workspace, action: &$action, window, cx| {
            this.with_project(cx, |project, cx| {
                #[allow(clippy::redundant_closure_call, reason = "gives the closure its types")]
                let act: fn(&mut Project, &$action, &mut Window, &mut Context<Project>) = $act;
                act(project, action, window, cx);
            });
        })))+
    };
}

fn show_view(project: &mut Project, view: FileView, cx: &mut Context<Project>) {
    let diff = project.viewer(cx).clone();
    diff.update(cx, |diff, cx| diff.show_view(view, cx));
}

fn ask_here(
    project: &mut Project,
    question: fn(rgit_core::ObjectId) -> Question,
    window: &mut Window,
    cx: &mut Context<Project>,
) {
    if let Some(at) = project.here(cx) {
        project.ask(&Ask(question(at)), window, cx);
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.keep_focus_on_screen(window, cx);
        let root = v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus)
            // `--` and `->` stay what was typed.
            .font_features(theme::plain_letters())
            .key_context(CONTEXT)
            .on_mouse_move(|_, _, cx| motion::touch(cx))
            .capture_any_mouse_down(|event, _, cx| effects::click(event.position, cx))
            .children(self.effects.read(cx).aurora(cx))
            .on_action(cx.listener(|_, _: &OpenRepository, window, cx| {
                Self::choose_folder("Open", window, cx, |this, path, window, cx| {
                    this.open(path, window, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &CloneRepository, window, cx| {
                this.clone_repository(SharedString::default(), window, cx);
            }))
            .on_action(cx.listener(|this, CloneFrom(url): &CloneFrom, window, cx| {
                this.clone_repository(url.clone(), window, cx);
            }))
            .on_action(cx.listener(Self::connect_account))
            .on_action(cx.listener(Self::new_repository))
            .on_action(cx.listener(Self::show_log))
            .on_action(cx.listener(Self::show_settings))
            .on_action(cx.listener(Self::show_shortcuts))
            .on_action(cx.listener(Self::show_about))
            .on_action(cx.listener(Self::report_problem))
            .on_action(cx.listener(Self::check_for_updates))
            .on_action(cx.listener(Self::restart_to_update))
            .on_action(cx.listener(|this, OpenPath(path): &OpenPath, window, cx| {
                this.open(path.clone(), window, cx);
            }))
            .on_action(|folder: &actions::RevealFolder, _, cx: &mut App| {
                cx.reveal_path(&folder.0);
            })
            .on_action(
                cx.listener(|this, folder: &actions::CloseFolder, window, cx| {
                    // The folder is gone, so there is nothing to open again.
                    this.closed.retain(|closed| *closed != folder.0);
                    this.remove_tabs(std::slice::from_ref(&folder.0), window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &ShowStart, window, cx| {
                this.activate(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowMine, window, cx| this.show_mine(window, cx)))
            .on_action(cx.listener(|this, GoTo(target): &GoTo, window, cx| {
                this.go_to(target.clone(), window, cx);
            }))
            .on_action(|OpenUrl(page): &OpenUrl, _, cx: &mut App| open_page(page, cx))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if let Some(ix) = this.active {
                    this.close(ix, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ReopenTab, window, cx| {
                if let Some(path) = this.closed.pop() {
                    this.open(path, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle(true, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.cycle(false, window, cx);
            }))
            .on_action(cx.listener(|this, GoToTab(number): &GoToTab, window, cx| {
                let ix = number.saturating_sub(1);
                if ix < this.tabs.len() {
                    this.activate(Some(ix), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowPalette, window, cx| {
                let project = this.project().cloned();
                match project {
                    Some(project) => {
                        project.update(cx, |project, cx| palette::open(Some(project), window, cx));
                    }
                    None => palette::open(None, window, cx),
                }
            }))
            .on_action(cx.listener(|_, _: &ToggleSpaces, _, cx| {
                session::update(cx, |session| {
                    session.settings.hides_spaces = !session.settings.hides_spaces;
                });
            }))
            .on_action(cx.listener(|_, _: &ToggleTimeline, _, cx| {
                session::update(cx, |session| {
                    session.settings.shows_timeline = !session.settings.shows_timeline;
                });
            }))
            .on_action(cx.listener(|_, _: &ToggleSplit, _, cx| {
                session::update(cx, |session| {
                    session.settings.split_diff = !session.settings.split_diff;
                });
            }))
            .on_action(cx.listener(|_, _: &ToggleFolders, _, cx| {
                session::update(cx, |session| {
                    session.settings.files_in_folders = !session.settings.files_in_folders;
                });
            }))
            .on_action(cx.listener(|_, _: &ToggleSeparateChanges, _, cx| {
                session::update(cx, |session| {
                    session.settings.separate_changes = !session.settings.separate_changes;
                });
            }))
            .on_action(|copy: &Copy, _, cx: &mut App| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy.text().to_string()));
            });
        let root = forward!(root, cx, {
            Perform => |project, action, window, cx| project.perform(action, window, cx),
            Ask => |project, action, window, cx| project.ask(action, window, cx),
            actions::SearchNames => |project, _, window, cx| {
                project.search(Mode::Names, None, window, cx);
            },
            actions::SearchFiles => |project, _, window, cx| {
                project.search(Mode::Files, None, window, cx);
            },
            actions::SearchText => |project, _, window, cx| {
                project.search(Mode::Text, None, window, cx);
            },
            actions::SearchIn => |project, at, window, cx| {
                project.search(Mode::Text, Some(at.0), window, cx);
            },
            actions::ShowClashes => |project, action, window, cx| project.show_clashes(action, window, cx),
            actions::RevealCommit => |project, commit, window, cx| project.reveal(commit.0, window, cx),
            actions::Compare => |project, action, window, cx| project.compare(action, window, cx),
            actions::ShowFile => |project, action, window, cx| project.show_file(action, window, cx),
            actions::OpenFile => |project, action, window, cx| project.open_file(action, window, cx),
            actions::FindLost => |project, _, window, cx| {
                lost::open(project.repository().clone(), window, cx);
            },
            actions::ShowSnapshots => |project, _, window, cx| {
                snapshots::open(project.repository().clone(), None, window, cx);
            },
            actions::SnapshotsOf => |project, path, window, cx| {
                snapshots::open(project.repository().clone(), Some(&path.0), window, cx);
            },
            actions::SplitChanges => |project, _, window, cx| project.show_split(window, cx),
            actions::OpenInEditor => |project, _, window, cx| project.open_in_editor(window, cx),
            OnRequest => |project, action, window, cx| project.on_request(action, window, cx),
            actions::Say => |project, action, window, cx| project.say(action, window, cx),
            OpenPage => |project, action, window, cx| project.open_page(action, window, cx),
            OpenOnline => |project, _, window, cx| {
                project.open_page(&OpenPage(Page::Repository), window, cx);
            },
            CopyFullPath => |project, path, _, cx| project.copy_full_path(&path.0, cx),
            ShowOnly => |project, scope, _, cx| {
                let repository = project.repository().clone();
                repository.update(cx, |repository, cx| repository.set_scope(scope.0.clone(), cx));
            },
            Refresh => |project, _, _, cx| {
                let repository = project.repository().clone();
                repository.update(cx, |repository, cx| repository.refresh(cx));
            },
            TrustFolder => |project, _, _, cx| {
                let repository = project.repository().clone();
                repository.update(cx, |repository, cx| repository.trust(cx));
            },
            Highlight => |project, author, _, cx| {
                let history = project.history().clone();
                history.update(cx, |history, cx| history.highlight(&author.0, cx));
            },
            HighlightAuthor => |project, _, _, cx| {
                let history = project.history().clone();
                history.update(cx, |history, cx| history.highlight_selected(cx));
            },
            NextOfAuthor => |project, _, _, cx| {
                let history = project.history().clone();
                history.update(cx, |history, cx| history.step_author(true, cx));
            },
            PreviousOfAuthor => |project, _, _, cx| {
                let history = project.history().clone();
                history.update(cx, |history, cx| history.step_author(false, cx));
            },
            Undo => |project, _, window, cx| project.undo(1, window, cx),
            Redo => |project, _, window, cx| project.redo(1, window, cx),
            UndoSteps => |project, steps, window, cx| project.undo(steps.0, window, cx),
            RedoSteps => |project, steps, window, cx| project.redo(steps.0, window, cx),
            Pull => |project, action, window, cx| project.pull(action, window, cx),
            Push => |project, _, window, cx| project.push(false, window, cx),
            PushWithTags => |project, _, window, cx| project.push_with_tags(window, cx),
            PushOptions => |project, _, window, cx| {
                project.ask(&Ask(Question::Push { branch: None }), window, cx);
            },
            ForcePush => |project, _, window, cx| project.push(true, window, cx),
            Commit => |project, _, window, cx| {
                let files = project.files().clone();
                files.update(cx, |files, cx| files.commit(false, window, cx));
            },
            CommitAndPush => |project, _, window, cx| {
                let files = project.files().clone();
                files.update(cx, |files, cx| files.commit(true, window, cx));
            },
            NewBranchHere => |project, _, window, cx| {
                ask_here(project, |at| Question::NewBranch { at }, window, cx);
            },
            NewTagHere => |project, _, window, cx| {
                ask_here(project, |at| Question::NewTag { at }, window, cx);
            },
            StashAll => |project, _, window, cx| project.ask(&Ask(Question::Stash), window, cx),
            AddRemote => |project, _, window, cx| {
                project.ask(&Ask(Question::AddRemote), window, cx);
            },
            FindInHistory => |project, _, window, cx| {
                project.find(window, cx);
            },
            actions::ShowStack => |project, _, window, cx| project.show_stack(None, window, cx),
            actions::OpenStack => |project, branch, window, cx| {
                project.show_stack(Some(&branch.0), window, cx);
            },
            GoToChanges => |project, _, window, cx| {
                project.close_page(window, cx);
                project.leave_stack(cx);
                let history = project.history().clone();
                history.update(cx, |history, cx| history.go_to_changes(cx));
            },
            GoToHead => |project, _, window, cx| {
                project.close_statistics(window, cx);
                project.leave_stack(cx);
                let refs = project.repository().read(cx).refs();
                if let Some(head) = refs.and_then(|refs| refs.head.id()) {
                    let history = project.history().clone();
                    history.update(cx, |history, cx| history.reveal(head, window, cx));
                }
            },
            NextChange => |project, _, _, cx| {
                let diff = project.viewer(cx).clone();
                diff.update(cx, |diff, cx| diff.go_to_change(true, cx));
            },
            PreviousChange => |project, _, _, cx| {
                let diff = project.viewer(cx).clone();
                diff.update(cx, |diff, cx| diff.go_to_change(false, cx));
            },
            ShowDiff => |project, _, _, cx| show_view(project, FileView::Diff, cx),
            ShowBlame => |project, _, _, cx| show_view(project, FileView::Blame, cx),
            ShowHistory => |project, _, _, cx| show_view(project, FileView::History, cx),
            ToggleOverview => |project, action, window, cx| {
                project.toggle_overview(action, window, cx);
            },
            ShowGit => |project, _, window, cx| project.show_screen(Screen::Git, window, cx),
            ShowFiles => |project, _, window, cx| project.show_screen(Screen::Files, window, cx),
            ShowSummary => |project, _, window, cx| {
                project.show_screen(Screen::Summary, window, cx);
            },
            ShowRuns => |project, _, window, cx| project.show_screen(Screen::Runs, window, cx),
            ShowRunsOf => |project, ShowRunsOf(which), window, cx| {
                project.show_runs(which.clone(), window, cx);
            },
            ToggleSummary => |project, _, window, cx| project.toggle_summary(window, cx),
            ToggleExplorer => |project, _, window, cx| project.toggle_explorer(window, cx),
            Browse => |project, browse, window, cx| project.browse(browse, window, cx),
            GoBack => |project, _, window, cx| project.go_along(true, window, cx),
            GoForward => |project, _, window, cx| project.go_along(false, window, cx),
            ShowContent => |project, _, window, cx| project.show_content(window, cx),
            ToggleSidebar => |project, _, window, cx| project.toggle_sidebar(window, cx),
            ToggleLayers => |project, _, _, cx| project.toggle_layers(cx),
            ToggleTerminal => |project, _, window, cx| project.toggle_terminal(window, cx),
            // Escape leads back to the list, from wherever the focus is.
            Dismiss => |project, _, window, cx| {
                if project.has_overview(cx) {
                    project.toggle_overview(&ToggleOverview, window, cx);
                } else if project.screen() != Screen::Git {
                    project.close_page(window, cx);
                } else {
                    if project.is_wide(cx) {
                        let merge = project.merge().clone();
                        merge.update(cx, |merge, cx| merge.set_wide(false, cx));
                    }
                    project.focus_handle(cx).focus(window, cx);
                }
            },
        });
        root.child(
            TitleBar::new().h(theme::TITLE_BAR_HEIGHT).child(
                h_flex()
                    .h_full()
                    .min_w_0()
                    .flex_1()
                    .child(
                        controls::icon("home")
                            // Its own space would cut off both sides of the sign.
                            .p_0()
                            .child(
                                div()
                                    .flex_none()
                                    .size(theme::LOGO_SIZE)
                                    .relative()
                                    .child(logo(1., cx.theme().background).size_full())
                                    .child(self.intro.read(cx).target()),
                            )
                            .tooltip("Repositories")
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(ShowStart), cx);
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(theme::MENU_BAR_WIDTH)
                            .child(self.menu_bar.clone()),
                    )
                    .child(self.render_inbox_button(cx))
                    .child(self.render_tabs(cx)),
            ),
        )
        .child(
            // Another tab is there at once: its toolbar and panels stand where the last ones did.
            div().flex_1().min_h_0().child(self.render_page(cx)),
        )
        .child(self.render_status(cx))
        .child(self.effects.clone())
        .child(self.intro.clone())
    }
}

fn restart(window: &mut Window, cx: &mut App) {
    if let Some(problem) = update::restart(cx) {
        window.push_notification(Notification::error(problem).autohide(false), cx);
    }
}
