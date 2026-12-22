use std::time::Duration;

use serde_json::{Value, json};
use ureq::{
    Agent,
    http::{Method, Request as HttpRequest},
    tls::{RootCerts, TlsConfig, TlsProvider},
};

use crate::{Project, Service, project::encode};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{host} could not be reached: {source}")]
    Unreachable {
        host: String,
        #[source]
        source: Box<ureq::Error>,
    },
    #[error("{host} did not accept the sign-in. Connect the account again")]
    NotSignedIn { host: String },
    /// The service answered and refused. `said` is meant for the user.
    #[error("{said}")]
    Refused { said: String },
    #[error("{host} answered something unexpected")]
    Unexpected { host: String },
}

/// A pull request, or whatever the service calls it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub from: String,
    pub into: String,
    /// The newest commit of it.
    pub head: String,
    pub page: String,
    pub is_draft: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checks {
    /// There are none, or nobody knows.
    None,
    Running,
    Passed,
    Failed,
}

/// A repository of the account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub path: String,
    pub url: String,
    pub is_private: bool,
}

/// Every call blocks until the service has answered.
#[derive(Clone)]
pub struct Client {
    service: Service,
    host: String,
    base: String,
    token: String,
    agent: Agent,
}

impl Client {
    /// `None` when the service has no API this crate speaks.
    pub fn new(service: Service, host: &str, token: String) -> Option<Self> {
        let base = match service {
            Service::GitHub if host == "github.com" => "https://api.github.com".to_owned(),
            Service::GitHub => format!("https://{host}/api/v3"),
            Service::GitLab => format!("https://{host}/api/v4"),
            Service::Gitea => format!("https://{host}/api/v1"),
            Service::Bitbucket | Service::Azure => return None,
        };
        Some(Self::at(service, host, base, token))
    }

    /// With another address than the usual one, like that of a test server.
    pub fn at(service: Service, host: &str, base: String, token: String) -> Self {
        // The certificates of the system: an office may have its own.
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent("RGit")
            .build()
            .new_agent();
        Self {
            service,
            host: host.to_owned(),
            base,
            token,
            agent,
        }
    }

    /// The name of the account the token belongs to.
    pub fn account(&self) -> Result<String> {
        let user = self.get("/user")?;
        let name = user.get("login").or_else(|| user.get("username"));
        name.and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| self.unexpected())
    }

    /// The repositories of the account, the ones used last first.
    pub fn projects(&self) -> Result<Vec<Listed>> {
        let path = match self.service {
            Service::GitLab => {
                "/projects?membership=true&order_by=last_activity_at&simple=true&per_page=100"
            }
            Service::GitHub => "/user/repos?sort=pushed&per_page=100",
            _ => "/user/repos?limit=50",
        };
        let found = self.get(path)?;
        let found = found.as_array().ok_or_else(|| self.unexpected())?;
        Ok(found.iter().filter_map(listed).collect())
    }

    /// Creates an empty repository in the account.
    pub fn create_project(&self, name: &str, is_private: bool) -> Result<Listed> {
        let created = if self.service == Service::GitLab {
            let visibility = if is_private { "private" } else { "public" };
            let body = json!({ "name": name, "path": name, "visibility": visibility });
            self.send(Method::POST, "/projects", &body)?
        } else {
            let body = json!({ "name": name, "private": is_private });
            self.send(Method::POST, "/user/repos", &body)?
        };
        listed(&created).ok_or_else(|| self.unexpected())
    }

    /// The open pull requests, newest first.
    pub fn requests(&self, project: &Project) -> Result<Vec<Request>> {
        let query = match self.service {
            Service::GitLab => "state=opened&per_page=50",
            Service::GitHub => "state=open&per_page=50",
            _ => "state=open&limit=50",
        };
        let path = format!("{}?{query}", self.requests_path(project));
        let found = self.get(&path)?;
        let found = found.as_array().ok_or_else(|| self.unexpected())?;
        Ok(found
            .iter()
            .filter_map(|value| self.request(value))
            .collect())
    }

    pub fn create_request(
        &self,
        project: &Project,
        title: &str,
        text: &str,
        from: &str,
        into: &str,
    ) -> Result<Request> {
        let body = if self.service == Service::GitLab {
            json!({
                "title": title, "description": text,
                "source_branch": from, "target_branch": into,
            })
        } else {
            json!({ "title": title, "body": text, "head": from, "base": into })
        };
        let created = self.send(Method::POST, &self.requests_path(project), &body)?;
        self.request(&created).ok_or_else(|| self.unexpected())
    }

    /// Merges only `head`: what was pushed after the user looked is not merged unseen.
    pub fn merge_request(&self, project: &Project, request: &Request) -> Result<()> {
        let path = format!("{}/{}/merge", self.requests_path(project), request.number);
        let head = &request.head;
        match self.service {
            Service::Gitea => {
                let body = json!({ "Do": "merge", "head_commit_id": head });
                self.send(Method::POST, &path, &body)?
            }
            _ => self.send(Method::PUT, &path, &json!({ "sha": head }))?,
        };
        Ok(())
    }

    /// Closes it without merging.
    pub fn close_request(&self, project: &Project, number: u64) -> Result<()> {
        let path = format!("{}/{number}", self.requests_path(project));
        if self.service == Service::GitLab {
            self.send(Method::PUT, &path, &json!({ "state_event": "close" }))?;
        } else {
            self.send(Method::PATCH, &path, &json!({ "state": "closed" }))?;
        }
        Ok(())
    }

    /// How the automatic checks of its newest commit went.
    pub fn checks(&self, project: &Project, request: &Request) -> Result<Checks> {
        let repo = &project.path;
        match self.service {
            Service::GitLab => {
                let path = format!("{}/{}", self.requests_path(project), request.number);
                let found = self.get(&path)?;
                let status = found.pointer("/head_pipeline/status");
                Ok(status.and_then(Value::as_str).map_or(Checks::None, state))
            }
            Service::GitHub => {
                let path = format!("/repos/{repo}/commits/{}/check-runs", request.head);
                let found = self.get(&path)?;
                let runs = found.get("check_runs").and_then(Value::as_array);
                Ok(runs
                    .into_iter()
                    .flatten()
                    .map(|run| {
                        let done = run.get("conclusion").and_then(Value::as_str);
                        done.map_or(Checks::Running, state)
                    })
                    .fold(Checks::None, worse))
            }
            _ => {
                let path = format!("/repos/{repo}/commits/{}/status", request.head);
                let found = self.get(&path)?;
                let status = found.get("state").and_then(Value::as_str);
                Ok(status.map_or(Checks::None, state))
            }
        }
    }

    fn requests_path(&self, project: &Project) -> String {
        match self.service {
            Service::GitLab => {
                format!("/projects/{}/merge_requests", encode(&project.path, false))
            }
            _ => format!("/repos/{}/pulls", project.path),
        }
    }

    fn request(&self, value: &Value) -> Option<Request> {
        let text = |path: &str| value.pointer(path)?.as_str().map(str::to_owned);
        let is_draft = value.get("draft").and_then(Value::as_bool);
        let is_draft = is_draft.unwrap_or_default();
        let title = text("/title")?;
        if self.service == Service::GitLab {
            Some(Request {
                number: value.get("iid")?.as_u64()?,
                title,
                author: text("/author/username").unwrap_or_default(),
                from: text("/source_branch")?,
                into: text("/target_branch")?,
                head: text("/sha").unwrap_or_default(),
                page: text("/web_url")?,
                is_draft,
            })
        } else {
            Some(Request {
                number: value.get("number")?.as_u64()?,
                title,
                author: text("/user/login").unwrap_or_default(),
                from: text("/head/ref")?,
                into: text("/base/ref")?,
                head: text("/head/sha")?,
                page: text("/html_url")?,
                is_draft,
            })
        }
    }

    fn get(&self, path: &str) -> Result<Value> {
        self.call(Method::GET, path, None)
    }

    fn send(&self, method: Method, path: &str, body: &Value) -> Result<Value> {
        self.call(method, path, Some(body))
    }

    fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value> {
        let unreachable = |source: ureq::Error| Error::Unreachable {
            host: self.host.clone(),
            source: Box::new(source),
        };
        let request = HttpRequest::builder()
            .method(method)
            .uri(format!("{}{path}", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .body(body.map(Value::to_string).unwrap_or_default())
            .map_err(|error| unreachable(error.into()))?;
        let mut response = self.agent.run(request).map_err(unreachable)?;
        let status = response.status();
        let text = response.body_mut().read_to_string().map_err(unreachable)?;
        if status.as_u16() == 401 {
            return Err(Error::NotSignedIn {
                host: self.host.clone(),
            });
        }
        let answer: Option<Value> = serde_json::from_str(&text).ok();
        if status.is_success() {
            return answer
                .or_else(|| text.trim().is_empty().then_some(Value::Null))
                .ok_or_else(|| self.unexpected());
        }
        Err(Error::Refused {
            said: answer
                .as_ref()
                .and_then(complaint)
                .unwrap_or_else(|| format!("{} answered: {status}", self.host)),
        })
    }

    fn unexpected(&self) -> Error {
        Error::Unexpected {
            host: self.host.clone(),
        }
    }
}

/// What the service says about its refusal. GitHub hides the useful part in a list.
fn complaint(answer: &Value) -> Option<String> {
    let detail = answer.pointer("/errors/0/message").and_then(Value::as_str);
    let message = answer.get("message").or_else(|| answer.get("error"))?;
    let message = match message {
        Value::String(text) => text.clone(),
        Value::Array(texts) => texts.first()?.as_str()?.to_owned(),
        other => other.to_string(),
    };
    Some(match detail {
        Some(detail) => format!("{message}: {detail}"),
        None => message,
    })
}

fn listed(value: &Value) -> Option<Listed> {
    let text = |key: &str| value.get(key)?.as_str().map(str::to_owned);
    let is_private = match value.get("private").and_then(Value::as_bool) {
        Some(is_private) => is_private,
        None => text("visibility").is_none_or(|visibility| visibility != "public"),
    };
    Some(Listed {
        path: text("full_name").or_else(|| text("path_with_namespace"))?,
        url: text("clone_url").or_else(|| text("http_url_to_repo"))?,
        is_private,
    })
}

fn state(word: &str) -> Checks {
    match word {
        "success" | "neutral" | "skipped" => Checks::Passed,
        "failure" | "failed" | "error" | "timed_out" | "cancelled" | "canceled"
        | "action_required" | "startup_failure" => Checks::Failed,
        "" => Checks::None,
        _ => Checks::Running,
    }
}

fn worse(one: Checks, other: Checks) -> Checks {
    let rank = |checks| match checks {
        Checks::None => 0,
        Checks::Passed => 1,
        Checks::Running => 2,
        Checks::Failed => 3,
    };
    if rank(other) > rank(one) { other } else { one }
}
