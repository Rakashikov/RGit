//! The newest runs of a repository, read again and again while somebody can see them. The graph,
//! the branches and the page with the runs all show this one list.

use std::collections::HashMap;

use gpui_kit::{App, Context, Entity, EventEmitter, SharedString, Subscription, Task};
use rgit_core::ObjectId;
use rgit_hosting::{Project, Run, RunState, Runs, state_of};

use crate::{
    hosting::{Connection, Problem, Requests},
    session::Account,
    time,
};

/// Seconds between two looks, while something runs on the open page, and otherwise.
pub const SOON: i64 = 10;
pub const LATER: i64 = 120;
/// What was just started needs a moment until the service lists it.
const STARTING: i64 = 60;

pub struct Watch {
    requests: Entity<Requests>,
    connection: Connection,
    project: Option<Project>,
    had_account: bool,
    list: Vec<Run>,
    states: HashMap<ObjectId, RunState>,
    is_read: bool,
    read_at: i64,
    /// The service wants to be left alone until then.
    waits_until: i64,
    /// Something was started: look often until then.
    hurries_until: i64,
    problem: Option<SharedString>,
    reading: Option<Task<()>>,
    _subscription: Subscription,
}

pub enum WatchEvent {
    /// It was going the last time, or has begun since then.
    Ended(Run),
}

impl EventEmitter<WatchEvent> for Watch {}

impl Watch {
    /// Those that have come to an end since the last answer. The first one tells nothing new.
    fn ended(&self, list: &[Run]) -> Vec<Run> {
        if !self.is_read {
            return Vec::new();
        }
        let newest = self.list.iter().map(|run| run.id).max().unwrap_or_default();
        let has_ended = |run: &&Run| {
            let before = self.list.iter().find(|known| known.id == run.id);
            let was_going = before.map_or(run.id > newest, |known| known.state.is_going());
            was_going && matches!(run.state, RunState::Passed | RunState::Failed)
        };
        list.iter().filter(has_ended).cloned().collect()
    }

    pub fn new(requests: Entity<Requests>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&requests, |this, _, cx| this.follow(cx));
        Self {
            requests,
            connection: Connection::default(),
            project: None,
            had_account: false,
            list: Vec::new(),
            states: HashMap::new(),
            is_read: false,
            read_at: 0,
            waits_until: 0,
            hurries_until: 0,
            problem: None,
            reading: None,
            _subscription: subscription,
        }
    }

    pub fn list(&self) -> &[Run] {
        &self.list
    }

    /// Whether the service has answered once.
    pub fn is_read(&self) -> bool {
        self.is_read
    }

    pub fn problem(&self) -> Option<&SharedString> {
        self.problem.as_ref()
    }

    pub fn project<'a>(&self, cx: &'a App) -> Option<&'a Project> {
        self.requests.read(cx).project()
    }

    /// Where to ask. `None` without an account, and for services RGit cannot ask about runs.
    pub fn about(&self, cx: &App) -> Option<(Project, Account)> {
        let requests = self.requests.read(cx);
        let project = requests.project()?;
        if !project.service.has_runs() {
            return None;
        }
        Some((project.clone(), requests.account(cx)?))
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// How the checks of a commit went, if there were any lately.
    pub fn state(&self, commit: ObjectId) -> Option<RunState> {
        self.states.get(&commit).copied()
    }

    /// Whether rows keep a place for the marks. It does not depend on what was read, so nothing
    /// moves when it comes.
    pub fn has_marks(&self, cx: &App) -> bool {
        !self.list.is_empty() || self.about(cx).is_some()
    }

    /// Another remote or another account: what is here belongs to the last one.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let about = self.about(cx);
        let project = about.map(|(project, _)| project);
        let has_account = project.is_some();
        if self.had_account != has_account || (has_account && self.project != project) {
            let is_other = self.had_account;
            self.had_account = has_account;
            self.project = project;
            if is_other {
                self.list.clear();
                self.states.clear();
            }
            self.is_read = false;
            self.problem = None;
            self.reading = None;
            (self.read_at, self.waits_until) = (0, 0);
            self.refresh(cx);
            cx.notify();
        }
    }

    /// Called every few seconds, while the window can be seen.
    pub fn tick(&mut self, is_open: bool, cx: &mut Context<Self>) {
        self.follow(cx);
        let now = time::now();
        let is_going = self.list.iter().any(|run| run.state.is_going());
        let often = is_open && (is_going || now < self.hurries_until);
        let age = now - self.read_at;
        if age >= if often { SOON } else { LATER } {
            self.refresh(cx);
        }
    }

    pub fn may_ask(&self) -> bool {
        time::now() >= self.waits_until
    }

    pub fn hurry(&mut self, cx: &mut Context<Self>) {
        self.hurries_until = time::now() + STARTING;
        self.refresh(cx);
    }

    pub fn is_hurried(&self) -> bool {
        time::now() < self.hurries_until
    }

    /// Keeps what a refusal says. What was read before stays on the screen.
    pub fn failed(&mut self, problem: Problem, cx: &mut Context<Self>) {
        if let Some(wait) = problem.wait {
            self.waits_until = time::now().saturating_add(i64::try_from(wait).unwrap_or(LATER));
        }
        self.problem = Some(problem.text);
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some((project, account)) = self.about(cx) else {
            return;
        };
        if self.reading.is_some() || !self.may_ask() {
            return;
        }
        self.read_at = time::now();
        let read = self
            .connection
            .call(account, cx, move |client| client.runs(&project, &Runs::All));
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match result {
                    Ok(list) => this.arrived(list, cx),
                    Err(problem) => this.failed(problem, cx),
                }
            });
        }));
    }

    pub fn arrived(&mut self, list: Vec<Run>, cx: &mut Context<Self>) {
        let ended = self.ended(&list);
        self.problem = None;
        if self.is_read && self.list == list {
            return;
        }
        self.is_read = true;
        let mut of_commit: HashMap<&str, Vec<&Run>> = HashMap::new();
        for run in &list {
            of_commit.entry(&run.commit).or_default().push(run);
        }
        let states = of_commit
            .into_iter()
            .filter_map(|(id, runs)| Some((id.parse().ok()?, state_of(runs)?)));
        self.states = states.collect();
        self.list = list;
        for run in ended {
            cx.emit(WatchEvent::Ended(run));
        }
        cx.notify();
    }
}
