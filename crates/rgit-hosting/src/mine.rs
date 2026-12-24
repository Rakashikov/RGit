//! What waits for the account, in all projects at once: requests to review, and how its own are doing.

use serde_json::{Value, json};

use crate::{
    Checks, Client, Project, Remark, Request, Result, Service,
    review::{number, seconds, text},
};

/// So many requests are looked at closely where that takes a call for each of them.
const CLOSE: usize = 15;
/// GitHub answers all of it at once.
const MINE: &str = "query($own: String!, $asked: String!, $done: String!, $said: String!) {
  own: search(type: ISSUE, first: 50, query: $own) { nodes { ...matter } }
  asked: search(type: ISSUE, first: 50, query: $asked) { nodes { ...matter } }
  done: search(type: ISSUE, first: 30, query: $done) { nodes { ...matter } }
  said: search(type: ISSUE, first: 30, query: $said) { nodes { ...matter } }
}
fragment matter on PullRequest {
  number title url isDraft updatedAt headRefName baseRefName headRefOid
  author { login } repository { nameWithOwner } reviewDecision totalCommentsCount
  commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
  comments(last: 1) { nodes { author { login } bodyText createdAt } }
  reviews(last: 1) { nodes { author { login } bodyText submittedAt } }
}";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// The account has made it.
    Author,
    /// Somebody wants to know what the account thinks of it.
    Reviewer,
    /// It has reviewed or said something already. Somebody may answer.
    Participant,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Verdict {
    /// Nobody has decided, or the service does not tell.
    #[default]
    None,
    Approved,
    /// Somebody wants changes first.
    Refused,
}

/// An open pull request that the account has to do with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Matter {
    pub project: Project,
    pub request: Request,
    pub role: Role,
    pub verdict: Verdict,
    pub checks: Checks,
    /// In seconds since 1970.
    pub updated: i64,
    pub remarks: u64,
    /// What was said last, where that is known.
    pub last: Option<Remark>,
}

impl Service {
    /// Whether [`Client::mine`] can tell anything here.
    pub fn has_mine(self) -> bool {
        !matches!(self, Self::Bitbucket | Self::Azure)
    }
}

impl Client {
    /// `known` is the last answer. What has not changed since is not asked for again.
    pub fn mine(&self, known: &[Matter]) -> Result<Vec<Matter>> {
        match self.service {
            Service::GitHub => self.github_mine(),
            Service::GitLab => self.gitlab_mine(known),
            Service::Gitea | Service::Forgejo => self.gitea_mine(known),
            Service::Bitbucket | Service::Azure => Ok(Vec::new()),
        }
    }

    fn project(&self, path: &str) -> Project {
        Project {
            service: self.service,
            host: self.host().to_owned(),
            path: path.to_owned(),
        }
    }

    fn github_mine(&self) -> Result<Vec<Matter>> {
        let open = "is:pr is:open archived:false sort:updated-desc";
        let found = self.query_partly(
            MINE,
            &json!({
                "own": format!("{open} author:@me"),
                "asked": format!("{open} review-requested:@me"),
                "done": format!("{open} reviewed-by:@me -author:@me"),
                "said": format!("{open} commenter:@me -author:@me"),
            }),
        )?;
        let mut matters: Vec<Matter> = Vec::new();
        for (list, role) in [
            ("own", Role::Author),
            ("asked", Role::Reviewer),
            ("done", Role::Participant),
            ("said", Role::Participant),
        ] {
            let nodes = found.pointer(&format!("/data/{list}/nodes"));
            let nodes = nodes.and_then(Value::as_array).into_iter().flatten();
            for matter in nodes.filter_map(|node| self.github_matter(node, role)) {
                // One request can be in several lists. The first one says most.
                let page = &matter.request.page;
                if matters.iter().all(|known| known.request.page != *page) {
                    matters.push(matter);
                }
            }
        }
        Ok(matters)
    }

    fn github_matter(&self, node: &Value, role: Role) -> Option<Matter> {
        let time = |path: &str| text(node, path).and_then(|time| seconds(&time));
        // A review can come without a word. Then it is a verdict and nothing to read.
        let said = |place: &str, when: &str| {
            Some(Remark {
                author: text(node, &format!("{place}/author/login"))?,
                text: text(node, &format!("{place}/bodyText")).filter(|text| !text.is_empty())?,
                time: time(&format!("{place}/{when}")).unwrap_or_default(),
            })
        };
        let comment = said("/comments/nodes/0", "createdAt");
        let review = said("/reviews/nodes/0", "submittedAt");
        let checks = text(node, "/commits/nodes/0/commit/statusCheckRollup/state");
        Some(Matter {
            project: self.project(&text(node, "/repository/nameWithOwner")?),
            request: Request {
                number: number(node, "/number")?,
                title: text(node, "/title")?,
                author: text(node, "/author/login").unwrap_or_default(),
                from: text(node, "/headRefName")?,
                into: text(node, "/baseRefName")?,
                head: text(node, "/headRefOid")?,
                page: text(node, "/url")?,
                is_draft: node.get("isDraft").and_then(Value::as_bool) == Some(true),
            },
            role,
            verdict: match text(node, "/reviewDecision").as_deref() {
                Some("APPROVED") => Verdict::Approved,
                Some("CHANGES_REQUESTED") => Verdict::Refused,
                _ => Verdict::None,
            },
            checks: match checks.as_deref() {
                None => Checks::None,
                Some("SUCCESS") => Checks::Passed,
                Some("FAILURE" | "ERROR") => Checks::Failed,
                Some(_) => Checks::Running,
            },
            updated: time("/updatedAt").unwrap_or_default(),
            remarks: number(node, "/totalCommentsCount").unwrap_or_default(),
            last: comment
                .into_iter()
                .chain(review)
                .max_by_key(|said| said.time),
        })
    }

    fn gitlab_mine(&self, known: &[Matter]) -> Result<Vec<Matter>> {
        let mut matters: Vec<Matter> = Vec::new();
        let mut me = None;
        for (scope, role) in [
            ("created_by_me", Role::Author),
            ("reviews_for_me", Role::Reviewer),
        ] {
            let found = self.get(&format!(
                "/merge_requests?scope={scope}&state=opened&order_by=updated_at&per_page=50"
            ))?;
            let found = found.as_array().ok_or_else(|| self.unexpected())?;
            for (ix, value) in found.iter().enumerate() {
                let path = text(value, "/references/full");
                // Like `group/project!7`.
                let path = path.as_deref().and_then(|full| full.rsplit_once('!'));
                let (Some((path, _)), Some(request)) = (path, self.request(value)) else {
                    continue;
                };
                let mut matter = Matter {
                    project: self.project(path),
                    request,
                    role,
                    verdict: match text(value, "/detailed_merge_status").as_deref() {
                        Some("requested_changes") => Verdict::Refused,
                        _ => Verdict::None,
                    },
                    checks: Checks::None,
                    updated: text(value, "/updated_at")
                        .and_then(|time| seconds(&time))
                        .unwrap_or_default(),
                    remarks: number(value, "/user_notes_count").unwrap_or_default(),
                    last: None,
                };
                let page = &matter.request.page;
                if matters.iter().any(|known| known.request.page == *page) {
                    continue;
                }
                let is_other = role == Role::Reviewer;
                let before = known.iter().find(|known| known.request.page == *page);
                if let Some(before) = before
                    .filter(|before| is_other && before.updated == matter.updated)
                    .filter(|before| before.role != Role::Author)
                {
                    matters.push(before.clone());
                    continue;
                }
                if ix < CLOSE {
                    let place = self.request_path(&matter.project, matter.request.number);
                    if is_other {
                        if me.is_none() {
                            me = Some(self.account()?);
                        }
                        if self.has_reviewed(&place, me.as_deref().unwrap_or_default()) {
                            matter.role = Role::Participant;
                        }
                    }
                    let checks = self.checks(&matter.project, &matter.request);
                    matter.checks = checks.unwrap_or(Checks::None);
                    matter.last = same(known, &matter).unwrap_or_else(|| self.last_note(&place));
                }
                matters.push(matter);
            }
        }
        Ok(matters)
    }

    /// GitLab lists a request also when its reviewer is done with it. Old versions do not tell.
    fn has_reviewed(&self, place: &str, me: &str) -> bool {
        let Ok(found) = self.get(&format!("{place}/reviewers")) else {
            return false;
        };
        let mut reviewers = found.as_array().into_iter().flatten();
        let mine = reviewers.find(|one| text(one, "/user/username").as_deref() == Some(me));
        let state = mine.and_then(|one| text(one, "/state"));
        matches!(
            state.as_deref(),
            Some("reviewed" | "approved" | "requested_changes")
        )
    }

    fn last_note(&self, place: &str) -> Option<Remark> {
        let path = format!("{place}/notes?order_by=created_at&sort=desc&per_page=20");
        let found = self.get(&path).ok()?;
        let mut notes = found.as_array()?.iter();
        // What GitLab notes by itself is nothing anybody has said.
        let note = notes.find(|note| note.get("system").and_then(Value::as_bool) != Some(true))?;
        Some(Remark {
            author: text(note, "/author/username")?,
            text: text(note, "/body")?,
            time: text(note, "/created_at").and_then(|time| seconds(&time))?,
        })
    }

    fn gitea_mine(&self, known: &[Matter]) -> Result<Vec<Matter>> {
        let mut matters = Vec::new();
        for (which, role) in [
            ("created", Role::Author),
            ("review_requested", Role::Reviewer),
        ] {
            let path = format!("/repos/issues/search?type=pulls&state=open&{which}=true&limit=50");
            let found = self.get(&path)?;
            let found = found.as_array().ok_or_else(|| self.unexpected())?;
            // The list does not say which branches it is about.
            for value in found.iter().take(CLOSE) {
                let (Some(path), Some(number)) = (
                    text(value, "/repository/full_name"),
                    number(value, "/number"),
                ) else {
                    continue;
                };
                let project = self.project(&path);
                let request = self.get(&self.request_path(&project, number))?;
                let Some(request) = self.request(&request) else {
                    continue;
                };
                let mut matter = Matter {
                    checks: self.checks(&project, &request).unwrap_or(Checks::None),
                    project,
                    request,
                    role,
                    verdict: Verdict::None,
                    updated: text(value, "/updated_at")
                        .and_then(|time| seconds(&time))
                        .unwrap_or_default(),
                    remarks: value
                        .get("comments")
                        .and_then(Value::as_u64)
                        .unwrap_or_default(),
                    last: None,
                };
                matter.last = same(known, &matter).unwrap_or_else(|| {
                    let comments = format!("/repos/{path}/issues/{number}/comments");
                    let found = self.get(&comments).ok()?;
                    let last = found.as_array()?.last()?;
                    Some(Remark {
                        author: text(last, "/user/login")?,
                        text: text(last, "/body")?,
                        time: text(last, "/created_at").and_then(|time| seconds(&time))?,
                    })
                });
                matters.push(matter);
            }
        }
        Ok(matters)
    }
}

/// What was said last, when nothing was said since.
fn same(known: &[Matter], matter: &Matter) -> Option<Option<Remark>> {
    if matter.remarks == 0 {
        return Some(None);
    }
    let mut known = known.iter();
    let known = known.find(|known| known.request.page == matter.request.page)?;
    (known.remarks == matter.remarks && known.last.is_some()).then(|| known.last.clone())
}
