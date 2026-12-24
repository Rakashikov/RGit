//! What waits for you, in all projects at once: pull requests on every connected account, and work
//! that has never left this computer. It also tells when something of it has changed.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use gpui_kit::{App, AppContext as _, Context, EventEmitter, SharedString, Subscription, Task};
use rgit_hosting::{Checks, Matter, Project, Role, Run, RunState, Verdict};
use serde::{Deserialize, Serialize};

use crate::{
    hosting::{Connection, Problem},
    repository::{self, Left},
    session::{self, Account},
    state, time,
};

/// Seconds between two questions to the same service.
const FRESH: i64 = 120;
/// So many of the last repositories are looked through for forgotten work.
const REPOSITORIES: usize = 40;
/// So much is told of what somebody has said.
const EXCERPT: usize = 160;

/// What is worth a notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wanted {
    pub is_on: bool,
    pub reviews: bool,
    pub remarks: bool,
    pub verdicts: bool,
    #[serde(deserialize_with = "state::lenient")]
    pub pipelines: Pipelines,
}

impl Default for Wanted {
    fn default() -> Self {
        Self {
            is_on: true,
            reviews: true,
            remarks: true,
            verdicts: true,
            pipelines: Pipelines::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pipelines {
    None,
    Failed,
    #[default]
    All,
}

/// Something in a project that a click leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub project: Project,
    pub goal: Goal,
    /// The same on the web, for a repository that is not on this computer.
    pub page: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Goal {
    Request(u64),
    /// The newest line that was talked about in a request.
    Remark(u64),
    /// The checks of a request at its newest commit.
    Checks(u64, String),
    Run(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct News {
    /// A later one with the same tag takes the place of this one.
    pub tag: String,
    pub title: String,
    pub text: String,
    pub is_bad: bool,
    pub target: Target,
}

pub enum InboxEvent {
    News(Vec<News>),
}

impl EventEmitter<InboxEvent> for Inbox {}

/// One account, and what it has answered.
struct Source {
    account: Account,
    connection: Connection,
    matters: Vec<Matter>,
    is_read: bool,
    read_at: i64,
    waits_until: i64,
    problem: Option<SharedString>,
    reading: Option<Task<()>>,
}

pub struct Inbox {
    sources: Vec<Source>,
    left: Vec<Left>,
    is_left_read: bool,
    looking: Option<Task<()>>,
    /// How the checks of a commit went is told once, although a run and a request both know it.
    told: HashSet<String>,
    _subscription: Subscription,
}

impl Inbox {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe_global::<session::Session>(Self::follow);
        let mut this = Self {
            sources: Vec::new(),
            left: Vec::new(),
            is_left_read: false,
            looking: None,
            told: HashSet::new(),
            _subscription: subscription,
        };
        this.follow(cx);
        this
    }

    /// Accounts come and go.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let accounts = &session::session(cx).accounts;
        let wanted = accounts.iter().filter(|one| one.service.has_mine());
        if wanted
            .clone()
            .eq(self.sources.iter().map(|one| &one.account))
        {
            return;
        }
        let mut old = std::mem::take(&mut self.sources);
        let sources = wanted.map(|account| {
            let known = old.iter().position(|source| source.account == *account);
            known.map_or_else(
                || Source {
                    account: account.clone(),
                    connection: Connection::default(),
                    matters: Vec::new(),
                    is_read: false,
                    read_at: 0,
                    waits_until: 0,
                    problem: None,
                    reading: None,
                },
                |ix| old.swap_remove(ix),
            )
        });
        self.sources = sources.collect();
        cx.notify();
    }

    pub fn has_sources(&self) -> bool {
        !self.sources.is_empty()
    }

    /// Every account has answered, or has said why not.
    pub fn is_read(&self) -> bool {
        let mut sources = self.sources.iter();
        sources.all(|source| source.is_read || source.problem.is_some())
    }

    pub fn is_reading(&self) -> bool {
        self.looking.is_some() || self.sources.iter().any(|source| source.reading.is_some())
    }

    /// When the oldest of the answers came. `None` before all are there.
    pub fn read_at(&self) -> Option<i64> {
        let times = self.sources.iter().map(|source| source.read_at);
        times.min().filter(|time| *time > 0 && self.is_read())
    }

    pub fn problems(&self) -> impl Iterator<Item = (&Account, &SharedString)> {
        let sources = self.sources.iter();
        sources.filter_map(|source| Some((&source.account, source.problem.as_ref()?)))
    }

    /// Newest first.
    pub fn matters(&self) -> Vec<&Matter> {
        let sources = self.sources.iter();
        let mut matters: Vec<_> = sources.flat_map(|source| &source.matters).collect();
        matters.sort_by_key(|matter| std::cmp::Reverse(matter.updated));
        matters
    }

    /// How many of them can only go on with you.
    pub fn waiting(&self) -> usize {
        let matters = self.sources.iter().flat_map(|source| &source.matters);
        matters.filter(|matter| is_waiting(matter)).count()
    }

    /// Work that is only on this computer.
    pub fn left(&self) -> &[Left] {
        &self.left
    }

    pub fn is_left_read(&self) -> bool {
        self.is_left_read
    }

    /// Asks every account whose answer has got old.
    pub fn tick(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.sources.len() {
            self.ask(ix, false, cx);
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.sources.len() {
            self.ask(ix, true, cx);
        }
        self.look_for_work(cx);
    }

    fn ask(&mut self, ix: usize, at_once: bool, cx: &mut Context<Self>) {
        let now = time::now();
        let Some(source) = self.sources.get_mut(ix) else {
            return;
        };
        let is_fresh = now - source.read_at < FRESH && !at_once;
        if source.reading.is_some() || is_fresh || now < source.waits_until {
            return;
        }
        source.read_at = now;
        let (account, known) = (source.account.clone(), source.matters.clone());
        let connection = source.connection.clone();
        let read = connection.call(account.clone(), cx, move |client| client.mine(&known));
        source.reading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| this.arrived(&account, result, cx));
        }));
        cx.notify();
    }

    pub fn arrived(
        &mut self,
        account: &Account,
        result: Result<Vec<Matter>, Problem>,
        cx: &mut Context<Self>,
    ) {
        let mut sources = self.sources.iter_mut();
        let Some(source) = sources.find(|source| source.account == *account) else {
            return;
        };
        source.reading = None;
        source.read_at = time::now();
        cx.notify();
        let matters = match result {
            Ok(matters) => matters,
            Err(problem) => {
                if let Some(wait) = problem.wait {
                    let wait = i64::try_from(wait).unwrap_or(FRESH);
                    source.waits_until = time::now().saturating_add(wait);
                }
                source.problem = Some(problem.text);
                return;
            }
        };
        source.problem = None;
        let old = std::mem::replace(&mut source.matters, matters);
        // What was there before RGit has looked for the first time is no news.
        if std::mem::replace(&mut source.is_read, true) {
            let wanted = session::settings(cx).news;
            let news = news(&old, &source.matters, &account.name, wanted, &mut self.told);
            if !news.is_empty() {
                cx.emit(InboxEvent::News(news));
            }
        }
    }

    /// A run in one of the open repositories has come to its end. `state` is how all the runs of
    /// its commit went.
    pub fn ended(
        &mut self,
        project: &Project,
        account: &Account,
        run: Run,
        state: Option<RunState>,
        cx: &mut Context<Self>,
    ) {
        let wanted = session::settings(cx).news;
        let is_bad = run.state == RunState::Failed;
        let is_wanted = wanted.is_on
            && match wanted.pipelines {
                Pipelines::None => false,
                Pipelines::Failed => is_bad,
                // One of several is not worth a word before the others are through.
                Pipelines::All => is_bad || state == Some(RunState::Passed),
            };
        if !is_wanted {
            return;
        }
        if !run.author.is_empty() {
            return self.tell_run(project, account, &run, cx);
        }
        // The list of GitLab does not say who has started it.
        let (about, id) = (project.clone(), run.id);
        let read = crate::hosting::call(account.clone(), cx, move |client| client.run(&about, id));
        let (project, account) = (project.clone(), account.clone());
        cx.spawn(async move |this, cx| {
            if let Ok((run, _)) = read.await {
                let _ = this.update(cx, |this, cx| this.tell_run(&project, &account, &run, cx));
            }
        })
        .detach();
    }

    fn tell_run(
        &mut self,
        project: &Project,
        account: &Account,
        run: &Run,
        cx: &mut Context<Self>,
    ) {
        let is_bad = run.state == RunState::Failed;
        let is_mine = run.author.eq_ignore_ascii_case(&account.name);
        if !is_mine || !self.told.insert(outcome(&run.commit, is_bad)) {
            return;
        }
        let word = project.service.run();
        let name = if run.title.is_empty() {
            &run.workflow
        } else {
            &run.title
        };
        let how = if is_bad { "failed" } else { "passed" };
        cx.emit(InboxEvent::News(vec![News {
            tag: format!("checks {project} {}", run.branch),
            title: format!("{} {how} on {}", capital(word), run.branch),
            text: format!("{project}: {name}"),
            is_bad,
            target: Target {
                project: project.clone(),
                goal: Goal::Run(run.id),
                page: run.page.clone(),
            },
        }]));
    }

    /// Looks through the repositories you know. Reads only what is on this computer.
    pub fn look_for_work(&mut self, cx: &mut Context<Self>) {
        if self.looking.is_some() {
            return;
        }
        let recent = session::session(cx).recent.iter().take(REPOSITORIES);
        let paths: Vec<PathBuf> = recent.map(|recent| recent.path.clone()).collect();
        let read = cx.background_spawn(async move {
            let left = paths.iter().filter_map(|path| {
                let left = repository::left(path);
                left.inspect_err(|error| tracing::debug!(%error, "not looked through"))
                    .ok()
            });
            left.filter(|left| !left.is_nothing()).collect::<Vec<_>>()
        });
        self.looking = Some(cx.spawn(async move |this, cx| {
            let left = read.await;
            let _ = this.update(cx, |this, cx| {
                this.looking = None;
                this.left = left;
                this.is_left_read = true;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// It stands still until you do something.
pub fn is_waiting(matter: &Matter) -> bool {
    match matter.role {
        Role::Reviewer => !matter.request.is_draft,
        Role::Author => matter.verdict == Verdict::Refused || matter.checks == Checks::Failed,
        Role::Participant => false,
    }
}

/// Where a click on a request leads. What is wrong with it comes first.
pub fn target(matter: &Matter) -> Target {
    let number = matter.request.number;
    let has_failed = matter.role == Role::Author && matter.checks == Checks::Failed;
    Target {
        project: matter.project.clone(),
        goal: if has_failed && matter.project.service.has_runs() {
            Goal::Checks(number, matter.request.head.clone())
        } else if matter.last.is_some() && matter.role != Role::Reviewer {
            Goal::Remark(number)
        } else {
            Goal::Request(number)
        },
        page: matter.request.page.clone(),
    }
}

/// `!7` at GitLab, `#7` everywhere else.
pub fn number(matter: &Matter) -> String {
    let sign = match matter.project.service {
        rgit_hosting::Service::GitLab => '!',
        _ => '#',
    };
    format!("{sign}{}", matter.request.number)
}

fn outcome(commit: &str, is_bad: bool) -> String {
    format!("{commit} {is_bad}")
}

fn capital(word: &str) -> String {
    let mut letters = word.chars();
    let first = letters.next().map(|first| first.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

/// The first line with something in it. Quotes repeat what the reader knows.
pub fn excerpt(text: &str) -> String {
    let mut lines = text.lines().map(str::trim);
    let line = lines.find(|line| !line.is_empty() && !line.starts_with('>'));
    let line = line.unwrap_or_default();
    match line.char_indices().nth(EXCERPT) {
        Some((end, _)) => format!("{}…", line.get(..end).unwrap_or_default().trim_end()),
        None => line.to_owned(),
    }
}

/// What has happened between two answers of one account.
fn news(
    old: &[Matter],
    new: &[Matter],
    me: &str,
    wanted: Wanted,
    told: &mut HashSet<String>,
) -> Vec<News> {
    if !wanted.is_on {
        return Vec::new();
    }
    let old: HashMap<&str, &Matter> = old.iter().map(|one| (&*one.request.page, one)).collect();
    let mut news = Vec::new();
    for matter in new {
        let before = old.get(&*matter.request.page).copied();
        let request = &matter.request;
        let place = format!("{} {}: {}", matter.project, number(matter), request.title);
        let mut tell = |kind: &str, title: String, text: String, is_bad: bool, goal: Goal| {
            news.push(News {
                tag: format!("{kind} {}", request.page),
                title,
                text,
                is_bad,
                target: Target {
                    project: matter.project.clone(),
                    goal,
                    page: request.page.clone(),
                },
            });
        };
        let is_asked = is_waiting(matter) && matter.role == Role::Reviewer;
        let was_asked = before.is_some_and(|old| old.role == Role::Reviewer && is_waiting(old));
        if is_asked && !was_asked && wanted.reviews {
            let who = &request.author;
            let title = format!("{who} asks for your review");
            tell(
                "review",
                title,
                place.clone(),
                false,
                Goal::Request(request.number),
            );
        }
        let Some(before) = before else { continue };
        let is_mine = matter.role == Role::Author;
        let said = matter.last.as_ref().filter(|last| {
            let is_new = before.last.as_ref().is_none_or(|old| old.time < last.time);
            is_new && !last.author.eq_ignore_ascii_case(me)
        });
        let verdict = Some(matter.verdict)
            .filter(|now| is_mine && *now != before.verdict && *now != Verdict::None);
        if let Some(verdict) = verdict.filter(|_| wanted.verdicts) {
            let is_bad = verdict == Verdict::Refused;
            let title = if is_bad { "Changes wanted" } else { "Approved" };
            let goal = if is_bad {
                Goal::Remark(request.number)
            } else {
                Goal::Request(request.number)
            };
            tell("talk", title.to_owned(), place.clone(), is_bad, goal);
        } else if let Some(last) = said.filter(|_| wanted.remarks) {
            let title = format!("{} on {}", last.author, request.title);
            let goal = Goal::Remark(request.number);
            tell("talk", title, excerpt(&last.text), false, goal);
        }
        let is_bad = matter.checks == Checks::Failed;
        let has_ended = is_mine
            && (matter.checks != before.checks || request.head != before.request.head)
            && matches!(matter.checks, Checks::Failed | Checks::Passed);
        let is_wanted = match wanted.pipelines {
            Pipelines::None => false,
            Pipelines::Failed => is_bad,
            Pipelines::All => true,
        };
        if has_ended && is_wanted && told.insert(outcome(&request.head, is_bad)) {
            let title = if is_bad {
                "Checks failed"
            } else {
                "Checks passed"
            };
            let goal = if matter.project.service.has_runs() {
                Goal::Checks(request.number, request.head.clone())
            } else {
                Goal::Request(request.number)
            };
            tell("checks", title.to_owned(), place, is_bad, goal);
        }
    }
    news
}

/// The repository among these that belongs to a project. For the background.
pub fn find_local(project: &Project, paths: &[PathBuf], accounts: &[Account]) -> Option<PathBuf> {
    let known = |host: &str| {
        let mut accounts = accounts.iter();
        let account = accounts.find(|one| one.host.eq_ignore_ascii_case(host));
        account.map(|account| account.service)
    };
    let is_it = |path: &&PathBuf| {
        let remotes = repository::remotes(path).unwrap_or_default();
        remotes.iter().any(|(_, url)| {
            Project::of_known_remote(url, known).is_some_and(|one| is_same(&one, project))
        })
    };
    paths.iter().find(is_it).cloned()
}

/// Names of hosts, owners and repositories mean the same in capitals.
pub fn is_same(one: &Project, other: &Project) -> bool {
    one.host.eq_ignore_ascii_case(&other.host) && one.path.eq_ignore_ascii_case(&other.path)
}

/// How RGit calls itself to the system, for its notifications.
pub fn introduce(cx: &App) {
    cx.set_app_identity("Rakashikov.RGit", "RGit");
}

#[cfg(test)]
mod tests {
    use rgit_hosting::{Remark, Request, Service};

    use super::*;

    fn matter(number: u64, role: Role) -> Matter {
        Matter {
            project: Project {
                service: Service::GitHub,
                host: "github.com".into(),
                path: "ada/engine".into(),
            },
            request: Request {
                number,
                title: "Search".into(),
                author: "leo".into(),
                from: "search".into(),
                into: "main".into(),
                head: "abc".into(),
                page: format!("https://github.com/ada/engine/pull/{number}"),
                is_draft: false,
            },
            role,
            verdict: Verdict::None,
            checks: Checks::Running,
            updated: 0,
            remarks: 0,
            last: None,
        }
    }

    fn said(author: &str, time: i64) -> Option<Remark> {
        Some(Remark {
            author: author.into(),
            text: "> quoted\n\nWhy this way?".into(),
            time,
        })
    }

    fn titles(old: &[Matter], new: &[Matter], wanted: Wanted) -> Vec<String> {
        let news = news(old, new, "Ada", wanted, &mut HashSet::new());
        news.into_iter().map(|one| one.title).collect()
    }

    #[test]
    fn only_what_is_new_is_told() {
        let all = Wanted::default();
        let asked = matter(1, Role::Reviewer);
        let own = matter(2, Role::Author);
        assert_eq!(
            titles(&[], std::slice::from_ref(&asked), all),
            ["leo asks for your review"]
        );
        assert!(
            titles(
                std::slice::from_ref(&asked),
                std::slice::from_ref(&asked),
                all
            )
            .is_empty()
        );

        let mut draft = asked.clone();
        draft.request.is_draft = true;
        assert!(titles(&[], std::slice::from_ref(&draft), all).is_empty());
        assert_eq!(titles(&[draft], &[asked], all).len(), 1, "it is ready now");

        let mut talked = own.clone();
        talked.last = said("leo", 5);
        assert_eq!(
            titles(std::slice::from_ref(&own), &[talked.clone()], all),
            ["leo on Search"]
        );
        let mut answered = talked.clone();
        answered.last = said("ada", 6);
        assert!(titles(&[talked], &[answered], all).is_empty(), "it was me");

        let mut refused = own.clone();
        refused.verdict = Verdict::Refused;
        refused.last = said("leo", 5);
        assert_eq!(
            titles(std::slice::from_ref(&own), &[refused.clone()], all),
            ["Changes wanted"]
        );
        let off = Wanted {
            is_on: false,
            ..all
        };
        assert!(titles(&[own], &[refused], off).is_empty());
    }

    #[test]
    fn the_checks_of_a_commit_are_told_once() {
        let own = matter(2, Role::Author);
        let mut failed = own.clone();
        failed.checks = Checks::Failed;
        let mut told = HashSet::new();
        let old = [own.clone()];
        let new = [failed.clone()];
        let first = news(&old, &new, "ada", Wanted::default(), &mut told);
        assert_eq!(first.len(), 1);
        assert!(first[0].is_bad);
        assert_eq!(first[0].target.goal, Goal::Checks(2, "abc".into()));
        assert!(news(&old, &new, "ada", Wanted::default(), &mut told).is_empty());

        let mut passed = own.clone();
        passed.checks = Checks::Passed;
        let only_failed = Wanted {
            pipelines: Pipelines::Failed,
            ..Wanted::default()
        };
        assert!(titles(std::slice::from_ref(&own), &[passed], only_failed).is_empty());
        assert_eq!(titles(&[own], &[failed], only_failed), ["Checks failed"]);
    }

    #[test]
    fn an_excerpt_is_one_short_line() {
        assert_eq!(excerpt("> old\n\n  Why?\nBecause"), "Why?");
        assert_eq!(excerpt(&"ж".repeat(200)).chars().count(), EXCERPT + 1);
    }
}
