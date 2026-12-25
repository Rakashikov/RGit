//! What people say about a pull request, and whether they agree with it.

use std::collections::HashMap;

use serde_json::{Value, json};
use ureq::http::Method;

use crate::{Client, Error, Project, Request, Result, Service, bitbucket::moved};

/// Lists longer than this many pages are cut. Nobody reads a thousand remarks.
const PAGES: usize = 10;
/// Only this tells on GitHub which threads are resolved.
const THREADS: &str = "query($owner: String!, $name: String!, $number: Int!, $after: String) {
  repository(owner: $owner, name: $name) { pullRequest(number: $number) {
    reviewThreads(first: 100, after: $after) {
      pageInfo { hasNextPage endCursor }
      nodes {
        id isResolved viewerCanResolve viewerCanUnresolve
        comments(first: 1) { nodes { databaseId } }
      }
    }
  } }
}";
const RESOLVE: &str =
    "mutation($id: ID!) { resolveReviewThread(input: { threadId: $id }) { thread { id } } }";
const REOPEN: &str =
    "mutation($id: ID!) { unresolveReviewThread(input: { threadId: $id }) { thread { id } } }";

/// Everything that was said, and who has decided what.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Review {
    /// The oldest first.
    pub threads: Vec<Thread>,
    pub approved_by: Vec<String>,
    /// They want changes first.
    pub refused_by: Vec<String>,
}

/// A remark with the answers to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    /// What the service knows it by.
    pub id: String,
    /// `None` when it is about the whole request.
    pub place: Option<Place>,
    pub is_resolved: bool,
    /// What it is resolved by, or opened again. `None` when that cannot be done from here.
    pub key: Option<String>,
    pub can_reply: bool,
    /// Never empty, the oldest first.
    pub remarks: Vec<Remark>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remark {
    pub author: String,
    pub text: String,
    /// In seconds since 1970, or 0 when the service has not said it in a known way.
    pub time: i64,
}

/// A line in the changes of a request. An added line has no old number, and a removed one no new
/// number. With neither of them the line is not there any more.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub path: String,
    /// The name of the file before, if it was another one.
    pub from: Option<String>,
    pub old: Option<u32>,
    pub new: Option<u32>,
}

impl Client {
    /// Everything that was said about a request.
    pub fn review(&self, project: &Project, request: &Request) -> Result<Review> {
        let mut review = match self.service {
            Service::GitLab => self.gitlab_review(project, request)?,
            Service::GitHub => self.github_review(project, request)?,
            Service::Bitbucket => self.bitbucket_review(project, request)?,
            Service::Azure => self.azure_review(project, request)?,
            _ => self.gitea_review(project, request)?,
        };
        review.threads.retain(|thread| !thread.remarks.is_empty());
        review.threads.sort_by_key(|thread| thread.remarks[0].time);
        Ok(review)
    }

    /// Says something about a line, or about the whole request.
    pub fn comment(
        &self,
        project: &Project,
        request: &Request,
        place: Option<&Place>,
        text: &str,
    ) -> Result<()> {
        match self.service {
            Service::Bitbucket => return self.bitbucket_comment(project, request, place, text),
            Service::Azure => return self.azure_comment(project, request, place, text),
            _ => {}
        }
        let path = self.request_path(project, request.number);
        let Some(place) = place else {
            return if self.service == Service::GitLab {
                // A thread and not a note: others can answer it.
                self.post(&format!("{path}/discussions"), &json!({ "body": text }))
            } else {
                let path = self.remarks_path(project, request);
                self.post(&path, &json!({ "body": text }))
            };
        };
        match self.service {
            Service::GitLab => {
                let found = self.get(&path)?;
                let position = Self::gitlab_position(&found, request, place)?;
                let body = json!({ "body": text, "position": position });
                self.post(&format!("{path}/discussions"), &body)
            }
            Service::GitHub => {
                let (side, line) = side(place);
                let body = json!({
                    "body": text, "commit_id": request.head,
                    "path": place.path, "side": side, "line": line,
                });
                self.post(&format!("{path}/comments"), &body)
            }
            _ => self.post(
                &format!("{path}/reviews"),
                &gitea_remark(&request.head, place, text),
            ),
        }
    }

    /// Where a line is, for GitLab. `found` is what it says about the request now.
    pub(crate) fn gitlab_position(
        found: &Value,
        request: &Request,
        place: &Place,
    ) -> Result<Value> {
        let id = |name: &str| found.pointer(&format!("/diff_refs/{name}"));
        if id("head_sha").and_then(Value::as_str) != Some(&*request.head) {
            return Err(moved());
        }
        let mut position = json!({
            "position_type": "text",
            "base_sha": id("base_sha"),
            "start_sha": id("start_sha"),
            "head_sha": id("head_sha"),
            "old_path": place.from.as_ref().unwrap_or(&place.path),
            "new_path": place.path,
        });
        // An unchanged line needs both numbers, any other one only its own.
        for (key, line) in [("old_line", place.old), ("new_line", place.new)] {
            if let Some(line) = line {
                position[key] = line.into();
            }
        }
        Ok(position)
    }

    /// Answers in a thread.
    pub fn reply(
        &self,
        project: &Project,
        request: &Request,
        thread: &Thread,
        text: &str,
    ) -> Result<()> {
        let path = self.request_path(project, request.number);
        let body = json!({ "body": text });
        match (self.service, &thread.place) {
            (Service::Bitbucket, _) => self.bitbucket_reply(project, request, thread, text),
            (Service::Azure, _) => self.azure_reply(project, request, thread, text),
            (Service::GitLab, _) => {
                self.post(&format!("{path}/discussions/{}/notes", thread.id), &body)
            }
            (Service::GitHub, Some(_)) => {
                self.post(&format!("{path}/comments/{}/replies", thread.id), &body)
            }
            // Remarks on the same line are one thread there. Only new versions know more than that.
            (Service::Gitea | Service::Forgejo, Some(place)) => self.post(
                &format!("{path}/reviews"),
                &gitea_remark(&request.head, place, text),
            ),
            _ => self.comment(project, request, None, text),
        }
    }

    /// Agrees with the request as it was looked at, not with what was pushed after that.
    pub fn approve(&self, project: &Project, request: &Request) -> Result<()> {
        let path = self.request_path(project, request.number);
        let head = &request.head;
        match self.service {
            Service::Bitbucket => self.bitbucket_decide(project, request, "approve"),
            Service::Azure => self.azure_vote(project, request, 10),
            Service::GitLab => self.post(&format!("{path}/approve"), &json!({ "sha": head })),
            Service::GitHub => self.post(
                &format!("{path}/reviews"),
                &json!({ "commit_id": head, "event": "APPROVE" }),
            ),
            _ => self.post(
                &format!("{path}/reviews"),
                &json!({ "commit_id": head, "event": "APPROVED" }),
            ),
        }
    }

    /// Whether one can ask for changes there. GitLab only knows approvals.
    pub fn can_refuse(service: Service) -> bool {
        service != Service::GitLab
    }

    /// Asks for changes before the request is merged.
    pub fn refuse(&self, project: &Project, request: &Request, text: &str) -> Result<()> {
        match self.service {
            // Both take the decision and the words apart.
            Service::Bitbucket => {
                self.bitbucket_decide(project, request, "request-changes")?;
                return self.bitbucket_comment(project, request, None, text);
            }
            Service::Azure => {
                self.azure_vote(project, request, -5)?;
                return self.azure_comment(project, request, None, text);
            }
            _ => {}
        }
        let path = self.request_path(project, request.number);
        self.post(
            &format!("{path}/reviews"),
            &json!({ "commit_id": request.head, "event": "REQUEST_CHANGES", "body": text }),
        )
    }

    /// Resolves a thread, or opens it again.
    pub fn settle(
        &self,
        project: &Project,
        request: &Request,
        thread: &Thread,
        is_resolved: bool,
    ) -> Result<()> {
        let Some(key) = &thread.key else {
            return Err(Error::Refused {
                said: "This thread cannot be resolved from here".into(),
            });
        };
        match self.service {
            Service::Bitbucket => self.bitbucket_settle(project, request, key, is_resolved),
            Service::Azure => self.azure_settle(project, request, key, is_resolved),
            Service::GitLab => {
                let path = self.request_path(project, request.number);
                let path = format!("{path}/discussions/{key}");
                self.send(Method::PUT, &path, &json!({ "resolved": is_resolved }))?;
                Ok(())
            }
            _ => {
                let query = if is_resolved { RESOLVE } else { REOPEN };
                self.query(query, &json!({ "id": key }))?;
                Ok(())
            }
        }
    }

    /// Adds which threads are resolved.
    fn github_threads(
        &self,
        project: &Project,
        request: &Request,
        threads: &mut [Thread],
    ) -> Result<()> {
        let (owner, name) = project.path.split_once('/').unwrap_or_default();
        let mut after = Value::Null;
        for _ in 0..PAGES {
            let found = self.query(
                THREADS,
                &json!({ "owner": owner, "name": name, "number": request.number, "after": after }),
            )?;
            let Some(found) = found.pointer("/data/repository/pullRequest/reviewThreads") else {
                break;
            };
            let nodes = found.get("nodes").and_then(Value::as_array);
            for node in nodes.into_iter().flatten() {
                let Some(first) = number(node, "/comments/nodes/0/databaseId") else {
                    continue;
                };
                let first = first.to_string();
                let mut known = threads.iter_mut();
                let known = known.find(|one| one.place.is_some() && one.id == first);
                let Some(thread) = known else { continue };
                let is = |what: &str| node.get(what).and_then(Value::as_bool) == Some(true);
                thread.is_resolved = is("isResolved");
                let can_settle = is(if thread.is_resolved {
                    "viewerCanUnresolve"
                } else {
                    "viewerCanResolve"
                });
                thread.key = text(node, "/id").filter(|_| can_settle);
            }
            let has_more = found
                .pointer("/pageInfo/hasNextPage")
                .and_then(Value::as_bool);
            if has_more != Some(true) {
                break;
            }
            after = found
                .pointer("/pageInfo/endCursor")
                .cloned()
                .unwrap_or_default();
        }
        Ok(())
    }

    fn github_review(&self, project: &Project, request: &Request) -> Result<Review> {
        let path = self.request_path(project, request.number);
        let mut review = Review::default();
        let mut threads: HashMap<u64, usize> = HashMap::new();
        for value in self.all(&format!("{path}/comments"), "per_page", 100)? {
            let (Some(id), Some(mut remark)) = (number(&value, "/id"), remark(&value)) else {
                continue;
            };
            // It says beside the text how many lines a proposal replaces, others say it inside.
            let (first, last) = (line(&value, "/start_line"), line(&value, "/line"));
            if let Some(above) = first
                .zip(last)
                .and_then(|(first, last)| last.checked_sub(first))
            {
                // Texts from a browser have the line ends of Windows.
                for end in ["\n", "\r\n"] {
                    let opening = format!("```suggestion:-{above}+0{end}");
                    let plain = format!("```suggestion{end}");
                    remark.text = remark.text.replace(&plain, &opening);
                }
            }
            let first = number(&value, "/in_reply_to_id").unwrap_or(id);
            if let Some(ix) = threads.get(&first) {
                review.threads[*ix].remarks.push(remark);
                continue;
            }
            let line = line(&value, "/line");
            let is_old = text(&value, "/side").as_deref() == Some("LEFT");
            threads.insert(first, review.threads.len());
            review.threads.push(Thread {
                id: first.to_string(),
                place: text(&value, "/path").map(|path| Place {
                    path,
                    from: None,
                    old: line.filter(|_| is_old),
                    new: line.filter(|_| !is_old),
                }),
                is_resolved: false,
                key: None,
                can_reply: true,
                remarks: vec![remark],
            });
        }
        if !review.threads.is_empty() {
            match self.github_threads(project, request, &mut review.threads) {
                // Not every token may ask for it, and the remarks are good without it.
                Ok(()) | Err(Error::Refused { .. } | Error::Forbidden { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        let general = self.all(&self.remarks_path(project, request), "per_page", 100)?;
        review.threads.extend(general.iter().filter_map(said));
        let decisions = self.all(&format!("{path}/reviews"), "per_page", 100)?;
        review.decide(&decisions);
        Ok(review)
    }

    fn gitea_review(&self, project: &Project, request: &Request) -> Result<Review> {
        let path = self.request_path(project, request.number);
        let mut review = Review::default();
        let decisions = self.all(&format!("{path}/reviews"), "limit", 50)?;
        for decision in &decisions {
            let Some(id) = number(decision, "/id") else {
                continue;
            };
            if number(decision, "/comments_count") == Some(0) {
                continue;
            }
            let found = self.get(&format!("{path}/reviews/{id}/comments"))?;
            for value in found.as_array().into_iter().flatten() {
                let (Some(remark), Some(path)) = (remark(value), text(value, "/path")) else {
                    continue;
                };
                let place = Place {
                    path,
                    from: None,
                    old: line(value, "/original_position"),
                    new: line(value, "/position"),
                };
                let is_resolved = value.get("resolver").is_some_and(|by| !by.is_null());
                let place = Some(place);
                match review.threads.iter_mut().find(|one| one.place == place) {
                    Some(thread) => {
                        thread.is_resolved |= is_resolved;
                        thread.remarks.push(remark);
                        thread.remarks.sort_by_key(|remark| remark.time);
                    }
                    None => review.threads.push(Thread {
                        id: number(value, "/id").unwrap_or_default().to_string(),
                        place,
                        is_resolved,
                        key: None,
                        can_reply: true,
                        remarks: vec![remark],
                    }),
                }
            }
        }
        // This list has no pages.
        let general = self.get(&self.remarks_path(project, request))?;
        let general = general.as_array().into_iter().flatten();
        review.threads.extend(general.filter_map(said));
        review.decide(&decisions);
        Ok(review)
    }

    fn gitlab_review(&self, project: &Project, request: &Request) -> Result<Review> {
        let path = self.request_path(project, request.number);
        let mut review = Review::default();
        for value in self.all(&format!("{path}/discussions"), "per_page", 100)? {
            let Some(id) = text(&value, "/id") else {
                continue;
            };
            let notes = value.get("notes").and_then(Value::as_array);
            // What the service itself has written is about pushes and labels.
            let is_said = |note: &&Value| note.get("system").and_then(Value::as_bool) != Some(true);
            let notes: Vec<_> = notes.into_iter().flatten().filter(is_said).collect();
            let place = notes.iter().find_map(|note| {
                let position = note
                    .get("position")
                    .filter(|position| !position.is_null())?;
                let path = text(position, "/new_path").or_else(|| text(position, "/old_path"))?;
                let is_now = text(position, "/head_sha").as_deref() == Some(&*request.head);
                Some(Place {
                    from: text(position, "/old_path").filter(|from| *from != path),
                    old: line(position, "/old_line").filter(|_| is_now),
                    new: line(position, "/new_line").filter(|_| is_now),
                    path,
                })
            });
            let is = |note: &&Value, what: &str| {
                note.get(what).and_then(Value::as_bool).unwrap_or_default()
            };
            let mut open = notes
                .iter()
                .filter(|note| is(note, "resolvable"))
                .peekable();
            let can_settle = open.peek().is_some();
            review.threads.push(Thread {
                key: can_settle.then(|| id.clone()),
                id,
                place,
                is_resolved: can_settle && open.all(|note| is(note, "resolved")),
                can_reply: true,
                remarks: notes.iter().filter_map(|note| remark(note)).collect(),
            });
        }
        // Not everybody may see them, and the remarks are good without them.
        match self.get(&format!("{path}/approvals")) {
            Ok(found) => {
                let people = found.get("approved_by").and_then(Value::as_array);
                let people = people.into_iter().flatten();
                review.approved_by = people
                    .filter_map(|one| text(one, "/user/username"))
                    .collect();
            }
            Err(Error::Refused { .. } | Error::Forbidden { .. }) => {}
            Err(error) => return Err(error),
        }
        Ok(review)
    }

    /// All pages of a list.
    fn all(&self, path: &str, size_key: &str, size: usize) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        for page in 1..=PAGES {
            let found = self.get(&format!("{path}?{size_key}={size}&page={page}"))?;
            let Value::Array(found) = found else {
                return Err(self.unexpected());
            };
            let is_last = found.len() < size;
            all.extend(found);
            if is_last {
                break;
            }
        }
        Ok(all)
    }

    /// Where the remarks about the whole request are, except on GitLab.
    fn remarks_path(&self, project: &Project, request: &Request) -> String {
        format!("/repos/{}/issues/{}/comments", project.path, request.number)
    }
}

impl Review {
    /// Reads who has agreed. The last word of everybody counts.
    fn decide(&mut self, decisions: &[Value]) {
        let mut last: Vec<(String, bool)> = Vec::new();
        for value in decisions {
            let Some(name) = text(value, "/user/login") else {
                continue;
            };
            let is_dismissed = value.get("dismissed").and_then(Value::as_bool) == Some(true);
            let agrees = match text(value, "/state").as_deref() {
                _ if is_dismissed => None,
                Some("APPROVED") => Some(true),
                Some("CHANGES_REQUESTED" | "REQUEST_CHANGES") => Some(false),
                Some("DISMISSED") => None,
                // Only a remark: what was decided before still stands.
                _ => {
                    self.threads.extend(said(value));
                    continue;
                }
            };
            last.retain(|(known, _)| *known != name);
            last.extend(agrees.map(|agrees| (name, agrees)));
            self.threads.extend(said(value));
        }
        for (name, agrees) in last {
            if agrees {
                self.approved_by.push(name);
            } else {
                self.refused_by.push(name);
            }
        }
    }
}

/// A remark about the whole request. Nobody can answer it directly, only say something new.
fn said(value: &Value) -> Option<Thread> {
    Some(Thread {
        id: number(value, "/id")?.to_string(),
        place: None,
        is_resolved: false,
        key: None,
        can_reply: false,
        remarks: vec![remark(value)?],
    })
}

fn remark(value: &Value) -> Option<Remark> {
    let said = text(value, "/body").filter(|text| !text.trim().is_empty())?;
    let author = text(value, "/user/login").or_else(|| text(value, "/author/username"));
    let time = text(value, "/created_at").or_else(|| text(value, "/submitted_at"));
    Some(Remark {
        // The account may be deleted.
        author: author.unwrap_or_else(|| "ghost".into()),
        text: said.trim().replace("\r\n", "\n"),
        time: time.and_then(|time| seconds(&time)).unwrap_or_default(),
    })
}

fn gitea_remark(head: &str, place: &Place, text: &str) -> Value {
    let (_, line) = side(place);
    let key = if place.new.is_some() {
        "new_position"
    } else {
        "old_position"
    };
    json!({
        "commit_id": head, "event": "COMMENT",
        "comments": [{ "path": place.path, "body": text, key: line }],
    })
}

/// An unchanged line is one of the new file.
pub(crate) fn side(place: &Place) -> (&'static str, Option<u32>) {
    match place.new {
        Some(line) => ("RIGHT", Some(line)),
        None => ("LEFT", place.old),
    }
}

pub(crate) fn text(value: &Value, path: &str) -> Option<String> {
    value.pointer(path)?.as_str().map(str::to_owned)
}

pub(crate) fn number(value: &Value, path: &str) -> Option<u64> {
    value.pointer(path)?.as_u64()
}

pub(crate) fn line(value: &Value, path: &str) -> Option<u32> {
    let line = u32::try_from(number(value, path)?).ok()?;
    (line > 0).then_some(line)
}

/// Reads a moment such as `2026-03-01T12:30:05.120+02:00`.
pub fn seconds(moment: &str) -> Option<i64> {
    let part = |range: std::ops::Range<usize>| moment.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (part(0..4)?, part(5..7)?, part(8..10)?);
    let (hour, minute, second) = (part(11..13)?, part(14..16)?, part(17..19)?);
    // The year begins in March, so that the leap day is its last one.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 1;
    let rest = moment.get(19..)?.trim_start_matches(['.', ',']);
    let zone = rest.trim_start_matches(|digit: char| digit.is_ascii_digit());
    let east = match zone.get(..1) {
        Some(sign @ ("+" | "-")) => {
            let digits: String = zone[1..].chars().filter(char::is_ascii_digit).collect();
            let hours = digits.get(0..2)?.parse::<i64>().ok()?;
            let minutes = digits.get(2..4).map_or(Some(0), |text| text.parse().ok())?;
            (hours * 60 + minutes) * if sign == "+" { 60 } else { -60 }
        }
        _ => 0,
    };
    Some((days - 719_468) * 86_400 + hour * 3600 + minute * 60 + second - east)
}

#[cfg(test)]
mod tests {
    use super::seconds;

    #[test]
    fn moments_of_all_services_are_understood() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2000-02-29T00:00:00Z"), Some(951_782_400));
        assert_eq!(seconds("2024-03-01T12:30:05Z"), Some(1_709_296_205));
        assert_eq!(seconds("2024-03-01T12:30:05.123Z"), Some(1_709_296_205));
        assert_eq!(seconds("2024-03-01T14:30:05+02:00"), Some(1_709_296_205));
        assert_eq!(seconds("2024-03-01T07:00:05-05:30"), Some(1_709_296_205));
        assert_eq!(seconds("yesterday"), None);
    }
}
