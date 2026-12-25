//! Pull requests that stand on each other. GitHub knows such a stack as a thing of its own; for the
//! others it is only the branch each request goes into.

use std::{
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use ureq::http::Method;

use crate::{Client, Error, Project, Request, Result, Service, project::encode, review::number};

/// How long GitHub may think about a merge, and how often it is asked.
const PATIENCE: Duration = Duration::from_secs(90);
const PAUSE: Duration = Duration::from_millis(900);

/// A branch of the stack, and the request there is for it or should be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stacked {
    pub branch: String,
    /// The branch it goes into: the one below it.
    pub into: String,
    /// The number of its request and the branch that goes into now.
    pub request: Option<(u64, String)>,
    /// Creates a request with this title when there is none.
    pub title: Option<String>,
}

/// What became of a merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Merged {
    Done,
    /// It waits for its turn on the service.
    Queued,
}

/// A stack as GitHub has it: its number and the open requests, from the bottom.
type Known = (u64, Vec<u64>);

impl Client {
    /// Lets a request go into another branch.
    pub fn change_base(&self, project: &Project, request: u64, into: &str) -> Result<()> {
        let path = self.request_path(project, request);
        match self.service {
            Service::Azure => return self.azure_change_base(project, request, into),
            Service::GitLab => {
                self.send(Method::PUT, &path, &json!({ "target_branch": into }))?;
            }
            Service::Bitbucket => {
                // It wants to hear the title every time.
                let title = self.get(&path)?;
                let title = title.get("title").cloned().unwrap_or_default();
                let branch = json!({ "branch": { "name": into } });
                let body = json!({ "title": title, "destination": branch });
                self.send(Method::PUT, &path, &body)?;
            }
            _ => {
                self.send(Method::PATCH, &path, &json!({ "base": into }))?;
            }
        }
        Ok(())
    }

    /// Before the branches are sent in another order. A service takes a request as merged when all
    /// its commits are in the branch it goes into, and that would be so for a moment.
    pub fn make_way(&self, project: &Project, trunk: &str, floors: &[Stacked]) -> Result<()> {
        let place = |name: &str| floors.iter().position(|floor| floor.branch == name);
        let in_danger = floors.iter().enumerate().filter_map(|(ix, floor)| {
            let (number, into) = floor.request.as_ref()?;
            (place(into)? > ix).then_some(*number)
        });
        let in_danger: Vec<_> = in_danger.collect();
        if in_danger.is_empty() {
            return Ok(());
        }
        // GitHub keeps the order of its stacks.
        if let Some((stack, _)) = self.known_stack(project, in_danger[0]) {
            self.unstack(project, stack)?;
        }
        for request in in_danger {
            self.change_base(project, request, trunk)?;
        }
        Ok(())
    }

    /// After the branches were sent: creates the missing requests, lets each one go into the branch
    /// below it, and tells GitHub that they belong together. Returns the numbers of the new ones.
    pub fn stack_requests(&self, project: &Project, floors: &[Stacked]) -> Result<Vec<u64>> {
        let (mut numbers, mut created) = (Vec::new(), Vec::new());
        let mut is_whole = true;
        for floor in floors {
            let request = match (&floor.request, &floor.title) {
                (Some((number, into)), _) => {
                    if *into != floor.into {
                        self.change_base(project, *number, &floor.into)?;
                    }
                    *number
                }
                (None, Some(title)) => {
                    let request =
                        self.create_request(project, title, "", &floor.branch, &floor.into)?;
                    created.push(request.number);
                    request.number
                }
                // What stands above it hangs in the air for GitHub.
                (None, None) => {
                    is_whole = false;
                    continue;
                }
            };
            if is_whole {
                numbers.push(request);
            }
        }
        self.tie(project, &numbers)?;
        Ok(created)
    }

    /// Makes a stack on GitHub of these requests, or lets one grow.
    fn tie(&self, project: &Project, numbers: &[u64]) -> Result<()> {
        if self.service != Service::GitHub || numbers.len() < 2 {
            return Ok(());
        }
        // An older server of a company knows no stacks. Then it stays a chain of requests.
        let Ok(found) = self.stack_with(project, numbers[0]) else {
            return Ok(());
        };
        let path = stacks_path(project);
        if let Some((stack, there)) = found {
            if there == numbers {
                return Ok(());
            }
            if let Some(more) = numbers.strip_prefix(&there[..]) {
                let body = json!({ "pull_requests": more });
                return self.post(&format!("{path}/{stack}/add"), &body);
            }
            self.unstack(project, stack)?;
        }
        self.post(&path, &json!({ "pull_requests": numbers }))
    }

    /// The requests that are merged together with this one: GitHub takes a stack from the bottom.
    pub fn merged_along(&self, project: &Project, request: u64) -> Result<Vec<u64>> {
        if self.service != Service::GitHub {
            return Ok(Vec::new());
        }
        // A server without stacks merges only this one.
        let mut all = match self.stack_with(project, request) {
            Ok(found) => found.map(|(_, all)| all).unwrap_or_default(),
            Err(Error::Refused { .. }) => Vec::new(),
            Err(error) => return Err(error),
        };
        all.truncate(all.iter().position(|one| *one == request).unwrap_or(0));
        Ok(all)
    }

    fn unstack(&self, project: &Project, stack: u64) -> Result<()> {
        let path = format!("{}/{stack}/unstack", stacks_path(project));
        self.post(&path, &json!({}))
    }

    fn known_stack(&self, project: &Project, request: u64) -> Option<Known> {
        self.stack_with(project, request).ok().flatten()
    }

    fn stack_with(&self, project: &Project, request: u64) -> Result<Option<Known>> {
        if self.service != Service::GitHub {
            return Ok(None);
        }
        let path = format!("{}?pull_request={request}", stacks_path(project));
        let found = self.get(&path)?;
        let stacks = found.as_array().ok_or_else(|| self.unexpected())?;
        let is_open = |value: &&Value| value.get("open").and_then(Value::as_bool) != Some(false);
        Ok(stacks.iter().find(is_open).and_then(|stack| {
            let requests = stack.get("pull_requests")?.as_array()?.iter();
            let open = requests.filter(|one| {
                let state = one.get("state").and_then(Value::as_str);
                state.is_none_or(|state| state == "open")
            });
            Some((
                number(stack, "/number")?,
                open.filter_map(|one| number(one, "/number")).collect(),
            ))
        }))
    }

    /// GitHub merges a request of a stack only this way, together with everything below it. `None`
    /// when it is in no stack.
    pub(crate) fn merge_stacked(
        &self,
        project: &Project,
        request: &Request,
    ) -> Result<Option<Merged>> {
        if !matches!(self.known_stack(project, request.number), Some((_, all)) if all.len() > 1) {
            return Ok(None);
        }
        let path = format!("{}/merge-async", self.request_path(project, request.number));
        let mut answer = self.send(Method::PUT, &path, &json!({ "sha": request.head }))?;
        let until = Instant::now() + PATIENCE;
        loop {
            let text = |path: &str| answer.pointer(path).and_then(Value::as_str);
            match text("/status") {
                Some("merged") => return Ok(Some(Merged::Done)),
                Some("enqueued") => return Ok(Some(Merged::Queued)),
                Some("failed") => {
                    let said = text("/details/message").unwrap_or("GitHub could not merge it");
                    return Err(Error::Refused { said: said.into() });
                }
                _ => {}
            }
            let id = text("/details/uuid").or_else(|| text("/uuid"));
            let id = id.ok_or_else(|| self.unexpected())?;
            let id = encode(id, false);
            if Instant::now() > until {
                return Ok(Some(Merged::Queued));
            }
            thread::sleep(PAUSE);
            answer = self.get(&format!("{path}/{id}"))?;
        }
    }
}

fn stacks_path(project: &Project) -> String {
    format!("/repos/{}/stacks", project.path)
}
