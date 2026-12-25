use std::{
    io::Read,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use ureq::{
    Agent, Body,
    http::{Method, Request as HttpRequest, Response, StatusCode},
    tls::{RootCerts, TlsConfig, TlsProvider},
};

use crate::{Merged, Project, Service, project::encode};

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
    /// Like [`Self::Refused`], because the account or its token lacks a right.
    #[error("{said}")]
    Forbidden { said: String },
    /// It was asked too often, and wants to be left alone for so many seconds.
    #[error("{host} was asked too often. It answers again in {}", minutes(*wait))]
    TooOften { host: String, wait: u64 },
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
    pub(crate) service: Service,
    host: String,
    base: String,
    /// What says who we are, as it is sent.
    sign_in: String,
    agent: Agent,
}

impl Client {
    /// `None` when RGit does not speak the language of this server. `organisation` is only for
    /// Azure. The token for Bitbucket is `email:token`.
    pub fn new(
        service: Service,
        host: &str,
        organisation: Option<&str>,
        token: &str,
    ) -> Option<Self> {
        if !service.has_api(host) {
            return None;
        }
        let base = match service {
            Service::GitHub if host == "github.com" => "https://api.github.com".to_owned(),
            Service::GitHub => format!("https://{host}/api/v3"),
            Service::GitLab => format!("https://{host}/api/v4"),
            Service::Gitea | Service::Forgejo => format!("https://{host}/api/v1"),
            Service::Bitbucket => "https://api.bitbucket.org/2.0".to_owned(),
            Service::Azure => format!("https://{host}/{}", encode(organisation?, false)),
        };
        Some(Self::at(service, host, base, token))
    }

    /// With another address than the usual one, like that of a test server.
    pub fn at(service: Service, host: &str, base: String, token: &str) -> Self {
        Self {
            service,
            host: host.to_owned(),
            base,
            sign_in: sign_in(service, token),
            agent: agent(Duration::from_secs(30)),
        }
    }

    /// The name of the account the token belongs to.
    pub fn account(&self) -> Result<String> {
        if self.service == Service::Azure {
            return Ok(self.azure_account()?.1);
        }
        let user = self.get("/user")?;
        let name = if self.service == Service::Bitbucket {
            user.get("display_name")
        } else {
            user.get("login").or_else(|| user.get("username"))
        };
        name.and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| self.unexpected())
    }

    /// The repositories of the account, the ones used last first.
    pub fn projects(&self) -> Result<Vec<Listed>> {
        match self.service {
            Service::Bitbucket => return self.bitbucket_projects(),
            Service::Azure => return self.azure_projects(),
            _ => {}
        }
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
        match self.service {
            Service::Bitbucket => return self.bitbucket_create_project(name, is_private),
            Service::Azure => return self.azure_create_project(name),
            _ => {}
        }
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
        match self.service {
            Service::Bitbucket => return self.bitbucket_requests(project),
            Service::Azure => return self.azure_requests(project),
            _ => {}
        }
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
        match self.service {
            Service::Bitbucket => {
                return self.bitbucket_create_request(project, title, text, from, into);
            }
            Service::Azure => {
                return self.azure_create_request(project, title, text, from, into);
            }
            _ => {}
        }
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
    pub fn merge_request(&self, project: &Project, request: &Request) -> Result<Merged> {
        match self.service {
            Service::Bitbucket => {
                return self
                    .bitbucket_merge(project, request)
                    .map(|()| Merged::Done);
            }
            Service::Azure => return self.azure_merge(project, request).map(|()| Merged::Done),
            _ => {}
        }
        if let Some(merged) = self.merge_stacked(project, request)? {
            return Ok(merged);
        }
        let path = format!("{}/merge", self.request_path(project, request.number));
        let head = &request.head;
        match self.service {
            Service::Gitea | Service::Forgejo => {
                let body = json!({ "Do": "merge", "head_commit_id": head });
                self.send(Method::POST, &path, &body)?
            }
            _ => self.send(Method::PUT, &path, &json!({ "sha": head }))?,
        };
        Ok(Merged::Done)
    }

    /// Closes it without merging.
    pub fn close_request(&self, project: &Project, number: u64) -> Result<()> {
        let path = self.request_path(project, number);
        match self.service {
            Service::Bitbucket => return self.post(&format!("{path}/decline"), &json!({})),
            Service::Azure => return self.azure_close(project, number),
            _ => {}
        }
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
            Service::Bitbucket => self.bitbucket_checks(project, request),
            Service::Azure => self.azure_checks(project, request),
            Service::GitLab => {
                let path = self.request_path(project, request.number);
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
                // New versions call a commit without any checks pending.
                if found.get("total_count").and_then(Value::as_u64) == Some(0) {
                    return Ok(Checks::None);
                }
                let status = found.get("state").and_then(Value::as_str);
                Ok(status.map_or(Checks::None, state))
            }
        }
    }

    pub(crate) fn requests_path(&self, project: &Project) -> String {
        match self.service {
            Service::GitLab => {
                format!("/projects/{}/merge_requests", encode(&project.path, false))
            }
            Service::Bitbucket => format!("/repositories/{}/pullrequests", project.path),
            _ => format!("/repos/{}/pulls", project.path),
        }
    }

    pub(crate) fn request_path(&self, project: &Project, number: u64) -> String {
        format!("{}/{number}", self.requests_path(project))
    }

    pub(crate) fn request(&self, value: &Value) -> Option<Request> {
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

    pub(crate) fn get(&self, path: &str) -> Result<Value> {
        self.call(Method::GET, &format!("{}{path}", self.base), None)
    }

    /// Asks GitHub in its second language. Some things it only tells there.
    pub(crate) fn query(&self, query: &str, variables: &Value) -> Result<Value> {
        let answer = self.ask_graph(query, variables)?;
        // A refusal is a success here, too.
        match answer.pointer("/errors/0/message").and_then(Value::as_str) {
            Some(said) => Err(Error::Refused { said: said.into() }),
            None => Ok(answer),
        }
    }

    /// Like [`Self::query`], and takes what there is. An organisation that wants another sign-in
    /// must not hide everything else.
    pub(crate) fn query_partly(&self, query: &str, variables: &Value) -> Result<Value> {
        let answer = self.ask_graph(query, variables)?;
        let has_data = answer.get("data").is_some_and(|data| !data.is_null());
        match answer.pointer("/errors/0/message").and_then(Value::as_str) {
            Some(said) if !has_data => Err(Error::Refused { said: said.into() }),
            _ => Ok(answer),
        }
    }

    fn ask_graph(&self, query: &str, variables: &Value) -> Result<Value> {
        // On a server of its own it stands beside the versions of the other one.
        let base = self.base.strip_suffix("/v3").unwrap_or(&self.base);
        let body = json!({ "query": query, "variables": variables });
        self.call(Method::POST, &format!("{base}/graphql"), Some(&body))
    }

    pub(crate) fn host(&self) -> &str {
        &self.host
    }

    pub(crate) fn send(&self, method: Method, path: &str, body: &Value) -> Result<Value> {
        self.call(method, &format!("{}{path}", self.base), Some(body))
    }

    pub(crate) fn post(&self, path: &str, body: &Value) -> Result<()> {
        self.send(Method::POST, path, body)?;
        Ok(())
    }

    /// Reads what is no JSON. `None` when there is no such thing.
    ///
    /// The service may send us on to another server. Our sign-in does not go along: `ureq` leaves
    /// it out, and a test watches that.
    pub(crate) fn download(&self, path: &str) -> Result<Option<impl Read + use<>>> {
        let unreachable = |source: ureq::Error| self.unreachable(source);
        let request = HttpRequest::builder()
            .uri(format!("{}{path}", self.base))
            .header("Authorization", &self.sign_in)
            .header("Accept", "*/*")
            .body(String::new())
            .map_err(|error| unreachable(error.into()))?;
        let request = self
            .agent
            .configure_request(request)
            .timeout_global(Some(Duration::from_secs(120)))
            .build();
        let mut response = self.agent.run(request).map_err(unreachable)?;
        if response.status().is_success() {
            return Ok(Some(response.into_body().into_reader()));
        }
        // GitHub calls a log it has deleted gone.
        if matches!(response.status().as_u16(), 404 | 410) {
            return Ok(None);
        }
        let (status, wait) = (response.status(), patience(&response));
        let text = response.body_mut().read_to_string().unwrap_or_default();
        Err(self.refusal(status, wait, serde_json::from_str(&text).ok().as_ref()))
    }

    pub(crate) fn delete(&self, path: &str) -> Result<()> {
        self.call(Method::DELETE, &format!("{}{path}", self.base), None)?;
        Ok(())
    }

    fn call(&self, method: Method, address: &str, body: Option<&Value>) -> Result<Value> {
        let unreachable = |source: ureq::Error| self.unreachable(source);
        let mut request = HttpRequest::builder().method(method).uri(address);
        // GitHub has these only since this version, and says otherwise that there are none.
        if self.service == Service::GitHub
            && (address.contains("/stacks") || address.contains("/merge-async"))
        {
            request = request.header("X-GitHub-Api-Version", "2026-03-10");
        }
        let request = request
            .header("Authorization", &self.sign_in)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .body(body.map(Value::to_string).unwrap_or_default())
            .map_err(|error| unreachable(error.into()))?;
        let mut response = self.agent.run(request).map_err(unreachable)?;
        let (status, wait) = (response.status(), patience(&response));
        let text = response.body_mut().read_to_string().map_err(unreachable)?;
        // Azure shows its page to sign in instead, and calls that a success.
        let is_page = self.service == Service::Azure && text.trim_start().starts_with('<');
        if status.as_u16() == 401 || (status.is_success() && is_page) {
            return Err(self.not_signed_in());
        }
        let answer: Option<Value> = serde_json::from_str(&text).ok();
        if status.is_success() {
            return answer
                .or_else(|| text.trim().is_empty().then_some(Value::Null))
                .ok_or_else(|| self.unexpected());
        }
        Err(self.refusal(status, wait, answer.as_ref()))
    }

    fn refusal(&self, status: StatusCode, wait: Option<u64>, answer: Option<&Value>) -> Error {
        let said = || {
            let said = answer.and_then(complaint);
            said.unwrap_or_else(|| format!("{} answered: {status}", self.host))
        };
        match (status.as_u16(), wait) {
            (401, _) => self.not_signed_in(),
            (403 | 429, Some(wait)) => self.too_often(wait),
            (429, None) => self.too_often(60),
            (403, None) => Error::Forbidden { said: said() },
            _ => Error::Refused { said: said() },
        }
    }

    fn too_often(&self, wait: u64) -> Error {
        Error::TooOften {
            host: self.host.clone(),
            wait,
        }
    }

    fn unreachable(&self, source: ureq::Error) -> Error {
        Error::Unreachable {
            host: self.host.clone(),
            source: Box::new(source),
        }
    }

    pub(crate) fn not_signed_in(&self) -> Error {
        Error::NotSignedIn {
            host: self.host.clone(),
        }
    }

    pub(crate) fn unexpected(&self) -> Error {
        Error::Unexpected {
            host: self.host.clone(),
        }
    }
}

/// How many seconds the service wants to be left alone, if it does.
fn patience(response: &Response<Body>) -> Option<u64> {
    let number = |name: &str| {
        let value = response.headers().get(name)?.to_str().ok()?;
        value.trim().parse::<u64>().ok()
    };
    if let Some(wait) = number("retry-after") {
        return Some(wait);
    }
    // GitHub tells when it counts from the beginning again.
    if number("x-ratelimit-remaining") != Some(0) {
        return None;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(number("x-ratelimit-reset")?.saturating_sub(now).max(1))
}

fn minutes(wait: u64) -> String {
    match wait.div_ceil(60) {
        0 | 1 => "a minute".into(),
        count => format!("{count} minutes"),
    }
}

fn agent(patience: Duration) -> Agent {
    // The certificates of the system: an office may have its own.
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .timeout_global(Some(patience))
        .user_agent("RGit")
        .build()
        .new_agent()
}

/// Finds out what runs on a server, without signing in.
pub fn detect(host: &str) -> Result<Service> {
    detect_at(host, &format!("https://{host}"))
}

/// Like [`detect`], with another address than the usual one.
pub fn detect_at(host: &str, base: &str) -> Result<Service> {
    // Forgejo also answers as Gitea, so it comes first.
    const SIGNS: [(&str, Service); 4] = [
        ("/api/forgejo/v1/version", Service::Forgejo),
        ("/api/v1/version", Service::Gitea),
        ("/api/v4/version", Service::GitLab),
        ("/api/v3/meta", Service::GitHub),
    ];
    // The big ones are known by their names.
    let named = Service::of_host(host).filter(|service| service.has_api(host));
    if named.is_some_and(|service| service.usual_host() == Some(host)) {
        return named.ok_or_else(|| Error::Unexpected { host: host.into() });
    }
    let agent = agent(Duration::from_secs(10));
    for (path, service) in SIGNS {
        let unreachable = |source: ureq::Error| Error::Unreachable {
            host: host.to_owned(),
            source: Box::new(source),
        };
        let mut answer = agent
            .get(format!("{base}{path}"))
            .call()
            .map_err(unreachable)?;
        // A server that wants a sign-in first says so in its own language, too.
        let knows = matches!(answer.status().as_u16(), 200 | 401 | 403);
        let text = answer.body_mut().read_to_string().map_err(unreachable)?;
        let is_json = serde_json::from_str::<Value>(&text).is_ok_and(|value| value.is_object());
        if knows && is_json {
            return Ok(service);
        }
    }
    named.ok_or_else(|| Error::Refused {
        said: format!("RGit does not recognise what runs on {host}. Go back and choose it."),
    })
}

fn sign_in(service: Service, token: &str) -> String {
    match service {
        // What Git gets from a sign-in in the browser is no token of the service.
        Service::Azure if !token.starts_with("eyJ") => {
            format!("Basic {}", base64(&format!(":{token}")))
        }
        Service::Bitbucket if token.contains(':') => format!("Basic {}", base64(token)),
        _ => format!("Bearer {token}"),
    }
}

fn base64(text: &str) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::new();
    for part in text.as_bytes().chunks(3) {
        let byte = |ix: usize| u32::from(part.get(ix).copied().unwrap_or_default());
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for ix in 0..4 {
            let letter = LETTERS[(bits >> (18 - 6 * ix) & 63) as usize];
            encoded.push(if ix <= part.len() {
                char::from(letter)
            } else {
                '='
            });
        }
    }
    encoded
}

/// What the service says about its refusal. GitHub hides the useful part in a list.
fn complaint(answer: &Value) -> Option<String> {
    let detail = answer.pointer("/errors/0/message").and_then(Value::as_str);
    // Bitbucket packs it once more.
    if let Some(message) = answer.pointer("/error/message").and_then(Value::as_str) {
        return Some(message.to_owned());
    }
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
        | "action_required" | "startup_failure" | "stale" | "warning" => Checks::Failed,
        "" => Checks::None,
        _ => Checks::Running,
    }
}

pub(crate) fn worse(one: Checks, other: Checks) -> Checks {
    let rank = |checks| match checks {
        Checks::None => 0,
        Checks::Passed => 1,
        Checks::Running => 2,
        Checks::Failed => 3,
    };
    if rank(other) > rank(one) { other } else { one }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_service_is_told_who_we_are_in_its_own_way() {
        for (service, token, expected) in [
            (Service::GitHub, "a:b", "Bearer a:b"),
            (Service::Bitbucket, "a@b.c:de", "Basic YUBiLmM6ZGU="),
            (Service::Bitbucket, "from-git", "Bearer from-git"),
            (Service::Azure, "abc", "Basic OmFiYw=="),
            (Service::Azure, "ab", "Basic OmFi"),
            (Service::Azure, "eyJx", "Bearer eyJx"),
        ] {
            assert_eq!(sign_in(service, token), expected);
        }
    }
}
