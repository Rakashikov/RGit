//! Azure DevOps. Everything there belongs to an organisation, and a repository to a project in it.

use std::collections::HashMap;

use serde_json::{Value, json};
use ureq::http::Method;

use crate::{
    Checks, Client, Error, Listed, Place, Project, Remark, Request, Result, Review, Thread,
    bitbucket::moved,
    client::worse,
    review::{line, number, seconds, text},
};

const VERSION: &str = "api-version=7.1";
/// Who this is when nobody has signed in.
const NOBODY: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";

impl Client {
    /// Id and name of the account.
    pub(crate) fn azure_account(&self) -> Result<(String, String)> {
        let found = self.get("/_apis/connectionData?api-version=7.1-preview.1")?;
        let user = found.get("authenticatedUser");
        let user = user.ok_or_else(|| self.unexpected())?;
        let id = text(user, "/id").ok_or_else(|| self.unexpected())?;
        if id == NOBODY {
            return Err(self.not_signed_in());
        }
        let name = text(user, "/customDisplayName").filter(|name| !name.is_empty());
        let name = name.or_else(|| text(user, "/providerDisplayName"));
        Ok((id, name.ok_or_else(|| self.unexpected())?))
    }

    pub(crate) fn azure_projects(&self) -> Result<Vec<Listed>> {
        let found = self.get(&format!("/_apis/git/repositories?{VERSION}"))?;
        let mut listed: Vec<_> = values(&found)
            .filter(|value| !is(value, "/isDisabled"))
            .filter_map(listed)
            .collect();
        // It does not tell which one was used last.
        listed.sort_by_key(|listed| listed.path.to_lowercase());
        Ok(listed)
    }

    pub(crate) fn azure_create_project(&self, name: &str) -> Result<Listed> {
        let Some((project, name)) = name.split_once('/') else {
            return Err(Error::Refused {
                said: "On Azure DevOps a repository belongs to a project. Enter the name as \
                       project/name"
                    .into(),
            });
        };
        let project = crate::project::encode(project, false);
        let path = format!("/{project}/_apis/git/repositories?{VERSION}");
        let created = self.send(Method::POST, &path, &json!({ "name": name }))?;
        listed(&created).ok_or_else(|| self.unexpected())
    }

    pub(crate) fn azure_requests(&self, project: &Project) -> Result<Vec<Request>> {
        let path = self.azure_path(project, "")?;
        let path = format!("{path}?searchCriteria.status=active&$top=50&{VERSION}");
        let found = self.get(&path)?;
        Ok(values(&found)
            .filter_map(|value| request(project, value))
            .collect())
    }

    pub(crate) fn azure_create_request(
        &self,
        project: &Project,
        title: &str,
        description: &str,
        from: &str,
        into: &str,
    ) -> Result<Request> {
        let body = json!({
            "title": title, "description": description,
            "sourceRefName": format!("refs/heads/{from}"),
            "targetRefName": format!("refs/heads/{into}"),
        });
        let path = format!("{}?{VERSION}", self.azure_path(project, "")?);
        let created = self.send(Method::POST, &path, &body)?;
        request(project, &created).ok_or_else(|| self.unexpected())
    }

    pub(crate) fn azure_merge(&self, project: &Project, request: &Request) -> Result<()> {
        // It completes the request only while this is its newest commit.
        let body = json!({
            "status": "completed",
            "lastMergeSourceCommit": { "commitId": request.head },
        });
        self.azure_change(project, request.number, &body)
    }

    pub(crate) fn azure_close(&self, project: &Project, request: u64) -> Result<()> {
        self.azure_change(project, request, &json!({ "status": "abandoned" }))
    }

    pub(crate) fn azure_change_base(
        &self,
        project: &Project,
        request: u64,
        into: &str,
    ) -> Result<()> {
        let body = json!({ "targetRefName": format!("refs/heads/{into}") });
        self.azure_change(project, request, &body)
    }

    fn azure_change(&self, project: &Project, request: u64, body: &Value) -> Result<()> {
        let path = self.azure_path(project, &format!("/{request}"))?;
        self.send(Method::PATCH, &format!("{path}?{VERSION}"), body)?;
        Ok(())
    }

    pub(crate) fn azure_checks(&self, project: &Project, request: &Request) -> Result<Checks> {
        let (area, _) = self.azure_parts(project)?;
        let builds = self.get(&format!(
            "/{area}/_apis/build/builds?branchName=refs/pull/{}/merge&maxBuildsPerDefinition=1\
             &queryOrder=queueTimeDescending&{VERSION}",
            request.number
        ));
        let builds = match builds {
            Ok(builds) => builds,
            // Not every token may see builds.
            Err(Error::Refused { .. } | Error::Forbidden { .. }) => Value::Null,
            Err(error) => return Err(error),
        };
        let built = values(&builds).map(|build| match text(build, "/result").as_deref() {
            Some("succeeded") => Checks::Passed,
            Some("partiallySucceeded" | "failed" | "canceled") => Checks::Failed,
            _ => Checks::Running,
        });
        let path = self.azure_path(project, &format!("/{}/statuses", request.number))?;
        let found = self.get(&format!("{path}?{VERSION}"))?;
        // Each of them is told again when it changes. The newest one counts.
        let mut newest: HashMap<_, (u64, Checks)> = HashMap::new();
        for value in values(&found) {
            let name = (text(value, "/context/genre"), text(value, "/context/name"));
            let id = number(value, "/id").unwrap_or_default();
            let state = match text(value, "/state").as_deref() {
                Some("succeeded") => Checks::Passed,
                Some("failed" | "error") => Checks::Failed,
                Some("pending") => Checks::Running,
                _ => Checks::None,
            };
            if newest.get(&name).is_none_or(|(known, _)| *known <= id) {
                newest.insert(name, (id, state));
            }
        }
        let told = newest.into_values().map(|(_, state)| state);
        Ok(built.chain(told).fold(Checks::None, worse))
    }

    /// The request as it is now, unless commits have been pushed since it was looked at.
    fn azure_unmoved(&self, project: &Project, request: &Request) -> Result<()> {
        let path = self.azure_path(project, &format!("/{}", request.number))?;
        let found = self.get(&format!("{path}?{VERSION}"))?;
        let now = text(&found, "/lastMergeSourceCommit/commitId");
        if now.as_ref() == Some(&request.head) {
            Ok(())
        } else {
            Err(moved())
        }
    }

    pub(crate) fn azure_review(&self, project: &Project, request: &Request) -> Result<Review> {
        let path = self.azure_path(project, &format!("/{}", request.number))?;
        let mut review = Review::default();
        let found = self.get(&format!("{path}/threads?{VERSION}"))?;
        for value in values(&found).filter(|value| !is(value, "/isDeleted")) {
            let Some(id) = number(value, "/id") else {
                continue;
            };
            let place = text(value, "/threadContext/filePath").map(|path| Place {
                path: path.trim_start_matches('/').to_owned(),
                from: None,
                old: line(value, "/threadContext/leftFileStart/line"),
                new: line(value, "/threadContext/rightFileStart/line"),
            });
            let state = text(value, "/status");
            let comments = value.get("comments").and_then(Value::as_array);
            review.threads.push(Thread {
                id: id.to_string(),
                place,
                is_resolved: matches!(
                    state.as_deref(),
                    Some("fixed" | "wontFix" | "closed" | "byDesign")
                ),
                key: state.map(|_| id.to_string()),
                can_reply: true,
                remarks: comments.into_iter().flatten().filter_map(remark).collect(),
            });
        }
        let found = self.get(&format!("{path}?{VERSION}"))?;
        let people = found.get("reviewers").and_then(Value::as_array);
        // A group only repeats what somebody in it has said.
        for person in people.into_iter().flatten() {
            let vote = person.get("vote").and_then(Value::as_i64);
            let (Some(name), Some(vote), false) = (
                text(person, "/displayName"),
                vote,
                is(person, "/isContainer"),
            ) else {
                continue;
            };
            match vote {
                1.. => review.approved_by.push(name),
                0 => {}
                _ => review.refused_by.push(name),
            }
        }
        Ok(review)
    }

    pub(crate) fn azure_comment(
        &self,
        project: &Project,
        request: &Request,
        place: Option<&Place>,
        said: &str,
    ) -> Result<()> {
        let mut body = json!({
            "status": "active",
            "comments": [{ "parentCommentId": 0, "content": said, "commentType": "text" }],
        });
        if let Some(place) = place {
            self.azure_unmoved(project, request)?;
            let (side, line) = match place.new {
                Some(line) => ("right", Some(line)),
                None => ("left", place.old),
            };
            let mut context = json!({ "filePath": format!("/{}", place.path) });
            context[format!("{side}FileStart")] = json!({ "line": line, "offset": 1 });
            context[format!("{side}FileEnd")] = json!({ "line": line, "offset": 2 });
            body["threadContext"] = context;
        }
        let path = self.azure_path(project, &format!("/{}/threads", request.number))?;
        self.post(&format!("{path}?{VERSION}"), &body)
    }

    pub(crate) fn azure_reply(
        &self,
        project: &Project,
        request: &Request,
        thread: &Thread,
        said: &str,
    ) -> Result<()> {
        let path = format!("/{}/threads/{}/comments", request.number, thread.id);
        let path = self.azure_path(project, &path)?;
        // Comments are counted in their thread, from one.
        let body = json!({ "parentCommentId": 1, "content": said, "commentType": "text" });
        self.post(&format!("{path}?{VERSION}"), &body)
    }

    /// 10 agrees, -5 waits for the author.
    pub(crate) fn azure_vote(&self, project: &Project, request: &Request, vote: i32) -> Result<()> {
        self.azure_unmoved(project, request)?;
        let (me, _) = self.azure_account()?;
        let path = self.azure_path(project, &format!("/{}/reviewers/{me}", request.number))?;
        let body = json!({ "id": me, "vote": vote });
        self.send(Method::PUT, &format!("{path}?{VERSION}"), &body)?;
        Ok(())
    }

    pub(crate) fn azure_settle(
        &self,
        project: &Project,
        request: &Request,
        key: &str,
        is_resolved: bool,
    ) -> Result<()> {
        let path = self.azure_path(project, &format!("/{}/threads/{key}", request.number))?;
        let status = if is_resolved { "fixed" } else { "active" };
        let body = json!({ "status": status });
        self.send(Method::PATCH, &format!("{path}?{VERSION}"), &body)?;
        Ok(())
    }

    /// Below the pull requests of a repository.
    fn azure_path(&self, project: &Project, rest: &str) -> Result<String> {
        let (area, name) = self.azure_parts(project)?;
        Ok(format!(
            "/{area}/_apis/git/repositories/{name}/pullrequests{rest}"
        ))
    }

    /// The project and the name of a repository, encoded as they are in its address.
    fn azure_parts<'a>(&self, project: &'a Project) -> Result<(&'a str, &'a str)> {
        let mut parts = project.path.split('/');
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(_), Some(area), Some("_git"), Some(name)) => Ok((area, name)),
            _ => Err(self.unexpected()),
        }
    }
}

fn values(page: &Value) -> impl Iterator<Item = &Value> {
    let values = page.get("value").and_then(Value::as_array);
    values.into_iter().flatten()
}

fn is(value: &Value, path: &str) -> bool {
    value.pointer(path).and_then(Value::as_bool) == Some(true)
}

fn request(project: &Project, value: &Value) -> Option<Request> {
    let branch = |path: &str| {
        let name = text(value, path)?;
        Some(name.strip_prefix("refs/heads/").unwrap_or(&name).to_owned())
    };
    let number = number(value, "/pullRequestId")?;
    Some(Request {
        number,
        title: text(value, "/title")?,
        author: text(value, "/createdBy/displayName").unwrap_or_default(),
        from: branch("/sourceRefName")?,
        into: branch("/targetRefName")?,
        head: text(value, "/lastMergeSourceCommit/commitId").unwrap_or_default(),
        page: format!("{}/pullrequest/{number}", project.page()),
        is_draft: is(value, "/isDraft"),
    })
}

fn listed(value: &Value) -> Option<Listed> {
    let visibility = text(value, "/project/visibility");
    Some(Listed {
        path: format!(
            "{}/{}",
            text(value, "/project/name")?,
            text(value, "/name")?
        ),
        url: text(value, "/remoteUrl")?,
        is_private: visibility.as_deref() != Some("public"),
    })
}

fn remark(value: &Value) -> Option<Remark> {
    // The service itself writes about votes and pushes.
    if is(value, "/isDeleted") || text(value, "/commentType").as_deref() == Some("system") {
        return None;
    }
    let said = text(value, "/content").filter(|said| !said.trim().is_empty())?;
    let time = text(value, "/publishedDate").and_then(|time| seconds(&time));
    Some(Remark {
        author: text(value, "/author/displayName").unwrap_or_else(|| "Former user".into()),
        text: said.trim().replace("\r\n", "\n"),
        time: time.unwrap_or_default(),
    })
}
