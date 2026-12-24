//! Bitbucket Cloud. Its lists come in pages under `values`, and people have only display names.

use std::collections::HashMap;

use serde_json::{Value, json};
use ureq::http::Method;

use crate::{
    Checks, Client, Error, Listed, Place, Project, Remark, Request, Result, Review, Thread,
    client::worse,
    review::{line, number, seconds, text},
};

/// Lists longer than this many pages are cut.
const PAGES: usize = 10;
/// Repositories are listed by workspace, with a call for each.
const WORKSPACES: usize = 10;

impl Client {
    pub(crate) fn bitbucket_projects(&self) -> Result<Vec<Listed>> {
        let mut found = Vec::new();
        for workspace in self.workspaces()?.iter().take(WORKSPACES) {
            let path = format!("/repositories/{workspace}?role=member&sort=-updated_on");
            let page = self.get(&format!("{path}&pagelen=100"))?;
            found.extend(values(&page).cloned());
        }
        // Each workspace is sorted, all of them together are not.
        found.sort_by_key(|value| std::cmp::Reverse(text(value, "/updated_on")));
        Ok(found.iter().filter_map(listed).collect())
    }

    pub(crate) fn bitbucket_create_project(&self, name: &str, is_private: bool) -> Result<Listed> {
        let (workspace, name) = match name.split_once('/') {
            Some((workspace, name)) => (workspace.to_owned(), name),
            None => match &self.workspaces()?[..] {
                [only] => (only.clone(), name),
                _ => {
                    return Err(Error::Refused {
                        said: "This account has not exactly one workspace. Enter the name as \
                               workspace/name"
                            .into(),
                    });
                }
            },
        };
        let slug = name.to_lowercase().replace(' ', "-");
        let created = self.send(
            Method::POST,
            &format!("/repositories/{workspace}/{slug}"),
            &json!({ "scm": "git", "name": name, "is_private": is_private }),
        )?;
        listed(&created).ok_or_else(|| self.unexpected())
    }

    fn workspaces(&self) -> Result<Vec<String>> {
        let found = self.get("/user/workspaces?pagelen=100")?;
        Ok(values(&found)
            .filter_map(|value| text(value, "/workspace/slug"))
            .collect())
    }

    pub(crate) fn bitbucket_requests(&self, project: &Project) -> Result<Vec<Request>> {
        let path = self.requests_path(project);
        let found = self.get(&format!("{path}?state=OPEN&pagelen=50"))?;
        Ok(values(&found).filter_map(request).collect())
    }

    pub(crate) fn bitbucket_create_request(
        &self,
        project: &Project,
        title: &str,
        description: &str,
        from: &str,
        into: &str,
    ) -> Result<Request> {
        let body = json!({
            "title": title, "description": description,
            "source": { "branch": { "name": from } },
            "destination": { "branch": { "name": into } },
        });
        let created = self.send(Method::POST, &self.requests_path(project), &body)?;
        request(&created).ok_or_else(|| self.unexpected())
    }

    pub(crate) fn bitbucket_merge(&self, project: &Project, request: &Request) -> Result<()> {
        // The merge itself takes no commit, so look right before it.
        let found = self.bitbucket_unmoved(project, request)?;
        let closes = found.get("close_source_branch").and_then(Value::as_bool);
        self.post(
            &format!("{}/merge", self.request_path(project, request.number)),
            &json!({ "close_source_branch": closes.unwrap_or_default() }),
        )
    }

    pub(crate) fn bitbucket_checks(&self, project: &Project, request: &Request) -> Result<Checks> {
        let path = self.request_path(project, request.number);
        let found = self.get(&format!("{path}/statuses?pagelen=100"))?;
        Ok(values(&found)
            .filter_map(|value| text(value, "/state"))
            .map(|state| match &*state {
                "SUCCESSFUL" => Checks::Passed,
                "INPROGRESS" => Checks::Running,
                _ => Checks::Failed,
            })
            .fold(Checks::None, worse))
    }

    /// The request as it is now, unless commits have been pushed since it was looked at.
    fn bitbucket_unmoved(&self, project: &Project, request: &Request) -> Result<Value> {
        let found = self.get(&self.request_path(project, request.number))?;
        // It shortens the names of commits, not always by the same.
        let is_same = text(&found, "/source/commit/hash").is_some_and(|now| {
            !now.is_empty() && (now.starts_with(&request.head) || request.head.starts_with(&now))
        });
        if is_same { Ok(found) } else { Err(moved()) }
    }

    pub(crate) fn bitbucket_review(&self, project: &Project, request: &Request) -> Result<Review> {
        let path = self.request_path(project, request.number);
        let mut review = Review::default();
        let mut threads: HashMap<u64, usize> = HashMap::new();
        for page in 1..=PAGES {
            let found = self.get(&format!("{path}/comments?pagelen=100&page={page}"))?;
            for value in values(&found) {
                let Some(id) = number(value, "/id") else {
                    continue;
                };
                let parent = number(value, "/parent/id");
                if let Some(ix) = parent.and_then(|parent| threads.get(&parent)).copied() {
                    threads.insert(id, ix);
                    review.threads[ix].remarks.extend(remark(value));
                    continue;
                }
                threads.insert(id, review.threads.len());
                let is_gone = is(value, "/inline/outdated");
                let place = text(value, "/inline/path").map(|path| Place {
                    path,
                    from: None,
                    old: line(value, "/inline/from").filter(|_| !is_gone),
                    new: line(value, "/inline/to").filter(|_| !is_gone),
                });
                review.threads.push(Thread {
                    id: id.to_string(),
                    key: place.as_ref().map(|_| id.to_string()),
                    place,
                    is_resolved: value
                        .get("resolution")
                        .is_some_and(|resolution| !resolution.is_null()),
                    can_reply: true,
                    // A deleted one stays for the answers to it.
                    remarks: remark(value).into_iter().collect(),
                });
            }
            if found.get("next").is_none_or(Value::is_null) {
                break;
            }
        }
        let found = self.get(&path)?;
        let people = found.get("participants").and_then(Value::as_array);
        for person in people.into_iter().flatten() {
            let Some(name) = text(person, "/user/display_name") else {
                continue;
            };
            match text(person, "/state").as_deref() {
                Some("changes_requested") => review.refused_by.push(name),
                Some("approved") => review.approved_by.push(name),
                _ if is(person, "/approved") => review.approved_by.push(name),
                _ => {}
            }
        }
        Ok(review)
    }

    pub(crate) fn bitbucket_comment(
        &self,
        project: &Project,
        request: &Request,
        place: Option<&Place>,
        said: &str,
    ) -> Result<()> {
        let mut body = json!({ "content": { "raw": said } });
        if let Some(place) = place {
            self.bitbucket_unmoved(project, request)?;
            body["inline"] = match place.new {
                Some(line) => json!({ "path": place.path, "to": line }),
                None => json!({ "path": place.path, "from": place.old }),
            };
        }
        let path = self.request_path(project, request.number);
        self.post(&format!("{path}/comments"), &body)
    }

    pub(crate) fn bitbucket_reply(
        &self,
        project: &Project,
        request: &Request,
        thread: &Thread,
        said: &str,
    ) -> Result<()> {
        let parent: u64 = thread.id.parse().map_err(|_| self.unexpected())?;
        let path = self.request_path(project, request.number);
        self.post(
            &format!("{path}/comments"),
            &json!({ "content": { "raw": said }, "parent": { "id": parent } }),
        )
    }

    /// `verb` is `approve` or `request-changes`.
    pub(crate) fn bitbucket_decide(
        &self,
        project: &Project,
        request: &Request,
        verb: &str,
    ) -> Result<()> {
        self.bitbucket_unmoved(project, request)?;
        let path = self.request_path(project, request.number);
        self.post(&format!("{path}/{verb}"), &json!({}))
    }

    pub(crate) fn bitbucket_settle(
        &self,
        project: &Project,
        request: &Request,
        key: &str,
        is_resolved: bool,
    ) -> Result<()> {
        let path = self.request_path(project, request.number);
        let path = format!("{path}/comments/{key}/resolve");
        if is_resolved {
            self.post(&path, &json!({}))
        } else {
            self.delete(&path)
        }
    }
}

pub(crate) fn moved() -> Error {
    Error::Refused {
        said: "New commits have been pushed since. Open the request again".into(),
    }
}

fn values(page: &Value) -> impl Iterator<Item = &Value> {
    let values = page.get("values").and_then(Value::as_array);
    values.into_iter().flatten()
}

fn is(value: &Value, path: &str) -> bool {
    value.pointer(path).and_then(Value::as_bool) == Some(true)
}

fn request(value: &Value) -> Option<Request> {
    Some(Request {
        number: number(value, "/id")?,
        title: text(value, "/title")?,
        author: text(value, "/author/display_name").unwrap_or_default(),
        from: text(value, "/source/branch/name")?,
        into: text(value, "/destination/branch/name")?,
        // Not there when the branch is gone.
        head: text(value, "/source/commit/hash").unwrap_or_default(),
        page: text(value, "/links/html/href")?,
        is_draft: is(value, "/draft"),
    })
}

fn listed(value: &Value) -> Option<Listed> {
    let ways = value.pointer("/links/clone")?.as_array()?;
    let mut ways = ways
        .iter()
        .filter(|way| text(way, "/name").as_deref() == Some("https"));
    Some(Listed {
        path: text(value, "/full_name")?,
        url: text(ways.next()?, "/href")?,
        is_private: value.get("is_private").and_then(Value::as_bool) != Some(false),
    })
}

fn remark(value: &Value) -> Option<Remark> {
    if is(value, "/deleted") {
        return None;
    }
    let said = text(value, "/content/raw").filter(|said| !said.trim().is_empty())?;
    let time = text(value, "/created_on").and_then(|time| seconds(&time));
    Some(Remark {
        author: text(value, "/user/display_name").unwrap_or_else(|| "Former user".into()),
        text: said.trim().replace("\r\n", "\n"),
        time: time.unwrap_or_default(),
    })
}
