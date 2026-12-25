//! Accounts on GitHub, GitLab and the other services, and the pull requests of a repository.
//!
//! Nothing here runs until the user has connected an account. Tokens come from Git's credential
//! helper for every call and are never in a file of RGit.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription, Task,
};
use rgit_hosting::{Checks, Client, Error, Listed, Project, Request, Service};

use crate::{
    repository::Repository,
    session::{self, Account},
    state::{Looked, Version},
    time,
};

/// So many pull requests of a repository are remembered.
const LOOKS: usize = 200;

/// Pull requests are read again when they are older than this, in seconds.
const FRESH: i64 = 120;

/// The service behind the first remote, `origin` before all others.
pub fn project_of(repository: &Repository, cx: &App) -> Option<Project> {
    let accounts = &session::session(cx).accounts;
    // The name of a server does not have to say what runs there. An account does.
    let known = |host: &str| {
        let mut accounts = accounts.iter();
        accounts
            .find(|account| account.host.eq_ignore_ascii_case(host))
            .map(|account| account.service)
    };
    let remotes = repository.remotes();
    let origin = remotes.iter().find(|(name, _)| name == "origin");
    origin
        .into_iter()
        .chain(remotes)
        .find_map(|(_, url)| Project::of_known_remote(url, known))
}

/// Where the open repository lives, when no account is connected for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    /// `None` when the address does not tell.
    pub service: Option<Service>,
    pub host: String,
    pub organisation: Option<String>,
}

/// `None` also when RGit could not talk to it anyway.
pub fn home_of(repository: &Repository, cx: &App) -> Option<Home> {
    let home = match project_of(repository, cx) {
        Some(project) => Home {
            service: Some(project.service),
            organisation: project.organisation().map(str::to_owned),
            host: project.host.to_ascii_lowercase(),
        },
        None => {
            let remotes = repository.remotes().iter();
            let mut hosts = remotes.filter_map(|(_, url)| rgit_hosting::host_of(url));
            Home {
                service: None,
                // Without a dot it is a name that only SSH on this computer understands.
                host: hosts.find(|host| host.contains('.'))?.to_ascii_lowercase(),
                organisation: None,
            }
        }
    };
    let accounts = &session::session(cx).accounts;
    let is_connected = accounts.iter().any(|account| {
        let same = |one: &Option<String>, other: &Option<String>| {
            one.as_ref().map(|name| name.to_lowercase())
                == other.as_ref().map(|name| name.to_lowercase())
        };
        account.host.eq_ignore_ascii_case(&home.host)
            && same(&account.organisation, &home.organisation)
    });
    let speaks = home
        .service
        .is_none_or(|service| service.has_api(&home.host));
    (speaks && !is_connected).then_some(home)
}

/// What somebody has filled in to connect an account.
pub struct SignIn {
    pub service: Service,
    pub host: String,
    pub organisation: Option<String>,
    /// `None` takes the sign-in of Git. For Bitbucket it is `email:token`.
    pub token: Option<String>,
}

fn client(account: &Account) -> Result<Client, SharedString> {
    let host = &account.host;
    let token = if account.has_token {
        rgit_core::token(host)
    } else {
        rgit_core::credential(host, account.organisation.as_deref(), false)
    };
    let token = token.map_err(|error| error.to_string())?;
    let token = token.ok_or_else(|| format!("Sign in to {host} again: connect the account"))?;
    Client::new(
        account.service,
        host,
        account.organisation.as_deref(),
        &token,
    )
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

/// Why a call did not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub text: SharedString,
    /// The service wants to be left alone for so many seconds.
    pub wait: Option<u64>,
}

impl From<SharedString> for Problem {
    fn from(text: SharedString) -> Self {
        Self { text, wait: None }
    }
}

/// A sign-in that is good for a while. Asking Git for it starts programs, which is too much for
/// somebody who looks every few seconds. It is only in memory, and never longer than this.
const SIGNED_IN: Duration = Duration::from_secs(600);

#[derive(Clone, Default)]
pub struct Connection(Arc<Mutex<Option<(Account, Client, Instant)>>>);

impl Connection {
    /// Like [`call`], for many calls one after another.
    pub fn call<T: Send + 'static>(
        &self,
        account: Account,
        cx: &App,
        job: impl FnOnce(&Client) -> rgit_hosting::Result<T> + Send + 'static,
    ) -> Task<Result<T, Problem>> {
        let kept = self.0.clone();
        cx.background_spawn(async move {
            let known = kept.lock().ok().and_then(|kept| {
                let (of, client, since) = kept.as_ref()?;
                (*of == account && since.elapsed() < SIGNED_IN).then(|| client.clone())
            });
            let client = match known {
                Some(client) => client,
                None => {
                    let client = client(&account)?;
                    if let Ok(mut kept) = kept.lock() {
                        *kept = Some((account, client.clone(), Instant::now()));
                    }
                    client
                }
            };
            job(&client).map_err(|error| {
                if matches!(error, Error::NotSignedIn { .. })
                    && let Ok(mut kept) = kept.lock()
                {
                    *kept = None;
                }
                Problem {
                    text: error.to_string().into(),
                    wait: match error {
                        Error::TooOften { wait, .. } => Some(wait),
                        _ => None,
                    },
                }
            })
        })
    }
}

/// Tries a sign-in and keeps its token. The sign-in of Git may open a window of the credential
/// helper.
pub fn connect(sign_in: SignIn, cx: &App) -> Task<Result<Account, SharedString>> {
    cx.background_spawn(async move {
        let SignIn {
            service,
            host,
            organisation,
            token,
        } = sign_in;
        let within = organisation.as_deref();
        let has_token = token.is_some();
        let secret = match token {
            Some(token) => token,
            None => rgit_core::credential(&host, within, true)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| {
                    format!("Git has no sign-in for {host}. Paste an access token instead.")
                })?,
        };
        let client = Client::new(service, &host, within, &secret)
            .ok_or_else(|| format!("RGit cannot talk to {} yet", service.name()))?;
        let name = client.account().map_err(|error| match error {
            Error::NotSignedIn { .. } | Error::Refused { .. } | Error::Forbidden { .. }
                if has_token && service == Service::Azure =>
            {
                format!(
                    "{host} does not take this token for the organisation {}. Check both, and that \
                     the token is not expired.",
                    within.unwrap_or_default()
                )
            }
            Error::NotSignedIn { .. } if has_token && service == Service::Bitbucket => {
                "Bitbucket does not know this email with this token. Take the email of your \
                 Atlassian account, and a token made with rights."
                    .to_owned()
            }
            Error::NotSignedIn { .. } if has_token => {
                format!("{host} does not know this token. It may be expired, or not fully copied.")
            }
            Error::Refused { said } | Error::Forbidden { said } if has_token => format!(
                "{host} knows this token but refused it: {said}. It may lack the right to use the \
                 API."
            ),
            // Git needs less than RGit: its sign-in often opens repositories and nothing else.
            Error::NotSignedIn { .. } | Error::Refused { .. } | Error::Forbidden { .. } => format!(
                "The sign-in that Git has for {host} does not work for pull requests. Paste an \
                 access token instead."
            ),
            error => error.to_string(),
        })?;
        if has_token {
            let kept = {
                // It keeps no name with a space, and does not need the right one.
                let user = name.split_whitespace().collect::<Vec<_>>().join(".");
                rgit_core::keep_token(&host, &user, &secret)
            };
            if !kept.map_err(|error| error.to_string())? {
                return Err(
                    "Git has no credential helper that keeps the token. Install Git \
                            Credential Manager."
                        .into(),
                );
            }
        }
        Ok(Account {
            service,
            host,
            organisation,
            name,
            has_token,
        })
    })
}

/// Forgets an account and the token that was given for it. The sign-in of Git stays.
pub fn disconnect(host: &str, cx: &mut App) {
    let mut had_token = false;
    session::update(cx, |session| {
        session.accounts.retain(|account| {
            let stays = account.host != host;
            had_token |= !stays && account.has_token;
            stays
        });
    });
    if had_token {
        let host = host.to_owned();
        cx.background_spawn(async move {
            if let Err(error) = rgit_core::forget_token(&host) {
                tracing::warn!(%error, "the token could not be removed");
            }
        })
        .detach();
    }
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
    /// Reading is repeated, the same trouble is told once.
    reported: Option<SharedString>,
    reading: Option<Task<()>>,
    looks: Vec<Looked>,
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
            reported: None,
            reading: None,
            looks: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn project(&self) -> Option<&Project> {
        self.project.as_ref()
    }

    pub fn list(&self) -> &[Request] {
        &self.list
    }

    /// The service has answered, or has refused to.
    pub fn is_settled(&self) -> bool {
        self.reading.is_none() && self.read_at > 0
    }

    pub fn find(&self, number: u64) -> Option<&Request> {
        self.list.iter().find(|request| request.number == number)
    }

    /// The open request of a branch.
    pub fn of_branch(&self, branch: &str) -> Option<&Request> {
        self.list.iter().find(|request| request.from == branch)
    }

    pub fn checks(&self, request: &Request) -> Checks {
        let checks = self.checks.get(&request.head);
        checks.copied().unwrap_or(Checks::None)
    }

    pub fn looks(&self) -> &[Looked] {
        &self.looks
    }

    pub fn restore_looks(&mut self, looks: Vec<Looked>) {
        self.looks = looks;
    }

    /// The user has looked at this version of a request.
    pub fn looked_at(&mut self, number: u64, head: &str, cx: &mut Context<Self>) {
        let ix = self.looks.iter().position(|look| look.number == number);
        let known = ix.map(|ix| self.looks.remove(ix));
        let last = Version {
            head: head.to_owned(),
            seen_at: time::now(),
        };
        let before = known.and_then(|known| {
            if known.last.head == head {
                known.before
            } else {
                Some(known.last)
            }
        });
        self.looks.push(Looked {
            number,
            last,
            before,
        });
        let too_many = self.looks.len().saturating_sub(LOOKS);
        self.looks.drain(..too_many);
        cx.notify();
    }

    pub fn look(&self, number: u64) -> Option<&Looked> {
        self.looks.iter().find(|look| look.number == number)
    }

    /// Whether something has come to a request since the user has looked at it.
    pub fn has_news(&self, request: &Request) -> bool {
        // Bitbucket only tells the beginning of its name.
        self.look(request.number)
            .is_some_and(|look| !look.last.head.starts_with(&request.head))
    }

    /// The connected account for this repository.
    pub fn account(&self, cx: &App) -> Option<Account> {
        let project = self.project.as_ref()?;
        let mut accounts = session::session(cx).accounts.iter();
        accounts
            .find(|account| {
                let is_there = account.host.eq_ignore_ascii_case(&project.host);
                let organisation = account.organisation.as_deref();
                is_there
                    && match (organisation, project.organisation()) {
                        (Some(one), Some(other)) => one.eq_ignore_ascii_case(other),
                        _ => true,
                    }
            })
            .cloned()
    }

    pub fn refresh(&mut self, now: bool, cx: &mut Context<Self>) {
        let project = project_of(self.repository.read(cx), cx);
        if self.project != project {
            self.project = project;
            self.list.clear();
            self.read_at = 0;
            self.reported = None;
            self.reading = None;
            cx.notify();
        }
        let Some(account) = self.account(cx) else {
            if !self.list.is_empty() {
                self.list.clear();
                cx.notify();
            }
            self.reading = None;
            self.reported = None;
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
                this.arrived(result, cx);
            });
        }));
    }

    pub fn arrived(
        &mut self,
        result: Result<(Vec<Request>, HashMap<String, Checks>), SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.reading = None;
        match result {
            Ok((list, checks)) => {
                self.list = list;
                self.checks = checks;
                self.reported = None;
            }
            Err(problem) => {
                if self.reported.as_ref() != Some(&problem) {
                    self.reported = Some(problem.clone());
                    cx.emit(RequestsEvent::Failed(problem));
                }
            }
        }
        cx.notify();
    }
}
