//! Accounts on GitHub, GitLab and Gitea, and the pull requests of a repository.
//!
//! Nothing here runs until the user has connected an account. Tokens come from Git's credential
//! helper for every call and are never saved.

use std::collections::HashMap;

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription, Task,
};
use rgit_hosting::{Checks, Client, Listed, Project, Request};

use crate::{
    repository::Repository,
    session::{self, Account},
    time,
};

/// Pull requests are read again when they are older than this, in seconds.
const FRESH: i64 = 120;

/// The service behind the first remote, `origin` before all others.
pub fn project_of(repository: &Repository) -> Option<Project> {
    let remotes = repository.remotes();
    let origin = remotes.iter().find(|(name, _)| name == "origin");
    origin
        .into_iter()
        .chain(remotes)
        .find_map(|(_, url)| Project::of_remote(url))
}

fn client(account: &Account) -> Result<Client, SharedString> {
    let host = &account.host;
    let token = rgit_core::credential(host, false).map_err(|error| error.to_string())?;
    let token = token.ok_or_else(|| format!("Sign in to {host} again: connect the account"))?;
    Client::new(account.service, host, token)
        .ok_or_else(|| format!("RGit cannot talk to {} yet", account.service.name()).into())
}

/// Runs `job` for an account in the background.
pub fn call<T: Send + 'static>(
    account: Account,
    cx: &App,
    job: impl FnOnce(&Client) -> rgit_hosting::Result<T> + Send + 'static,
) -> Task<Result<T, SharedString>> {
    cx.background_spawn(async move {
        let client = client(&account)?;
        job(&client).map_err(|error| error.to_string().into())
    })
}

/// Signs in, maybe through a window of the credential helper, and remembers the account.
pub fn connect(
    service: rgit_hosting::Service,
    host: String,
    cx: &App,
) -> Task<Result<Account, SharedString>> {
    cx.background_spawn(async move {
        let token = rgit_core::credential(&host, true).map_err(|error| error.to_string())?;
        let token = token.ok_or_else(|| {
            format!("Git has no sign-in for {host}. Fetch from it once in a terminal, or install Git Credential Manager")
        })?;
        let client = Client::new(service, &host, token)
            .ok_or_else(|| format!("RGit cannot talk to {} yet", service.name()))?;
        let name = client.account().map_err(|error| error.to_string())?;
        Ok(Account {
            service,
            host,
            name,
        })
    })
}

pub fn projects(account: Account, cx: &App) -> Task<Result<Vec<Listed>, SharedString>> {
    call(account, cx, Client::projects)
}

/// The open pull requests of one repository.
pub struct Requests {
    repository: Entity<Repository>,
    project: Option<Project>,
    list: Vec<Request>,
    checks: HashMap<String, Checks>,
    read_at: i64,
    reading: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

pub enum RequestsEvent {
    Failed(SharedString),
}

impl EventEmitter<RequestsEvent> for Requests {}

impl Requests {
    pub fn new(repository: Entity<Repository>, cx: &mut Context<Self>) -> Self {
        let subscriptions = [
            cx.observe(&repository, |this: &mut Self, _, cx| {
                this.refresh(false, cx)
            }),
            cx.observe_global::<session::Session>(|this, cx| this.refresh(false, cx)),
        ];
        Self {
            repository,
            project: None,
            list: Vec::new(),
            checks: HashMap::new(),
            read_at: 0,
            reading: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn project(&self) -> Option<&Project> {
        self.project.as_ref()
    }

    pub fn list(&self) -> &[Request] {
        &self.list
    }

    pub fn find(&self, number: u64) -> Option<&Request> {
        self.list.iter().find(|request| request.number == number)
    }

    pub fn checks(&self, request: &Request) -> Checks {
        let checks = self.checks.get(&request.head);
        checks.copied().unwrap_or(Checks::None)
    }

    /// The connected account for this repository.
    pub fn account(&self, cx: &App) -> Option<Account> {
        let project = self.project.as_ref()?;
        let mut accounts = session::session(cx).accounts.iter();
        accounts
            .find(|account| account.host == project.host)
            .cloned()
    }

    pub fn refresh(&mut self, now: bool, cx: &mut Context<Self>) {
        let project = project_of(self.repository.read(cx));
        if self.project != project {
            self.project = project;
            self.list.clear();
            self.read_at = 0;
            self.reading = None;
            cx.notify();
        }
        let Some(account) = self.account(cx) else {
            if !self.list.is_empty() {
                self.list.clear();
                cx.notify();
            }
            self.read_at = 0;
            return;
        };
        let is_fresh = time::now() - self.read_at < FRESH;
        let (Some(project), false) = (self.project.clone(), !now && is_fresh) else {
            return;
        };
        if self.reading.is_some() && !now {
            return;
        }
        self.read_at = time::now();
        let read = call(account, cx, move |client| {
            let list = client.requests(&project)?;
            // Checks need a call each, so only the newest ones have them.
            let checks = list.iter().take(12).filter_map(|request| {
                let checks = client.checks(&project, request).ok()?;
                Some((request.head.clone(), checks))
            });
            let checks: HashMap<_, _> = checks.collect();
            Ok((list, checks))
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match result {
                    Ok((list, checks)) => {
                        this.list = list;
                        this.checks = checks;
                    }
                    Err(problem) => cx.emit(RequestsEvent::Failed(problem)),
                }
                cx.notify();
            });
        }));
    }
}
