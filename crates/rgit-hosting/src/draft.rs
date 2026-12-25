//! A review that was written at leisure, sent in one go. Nobody gets a letter for every remark.

use serde_json::{Value, json};
use ureq::http::Method;

use crate::{Client, Error, Place, Project, Request, Result, Service, review::side};

/// What the review comes to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Decision {
    #[default]
    Comment,
    Approve,
    /// Changes are needed first.
    Refuse,
}

/// Remarks on lines, a last word about all of it, and the verdict.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub remarks: Vec<(Place, String)>,
    pub text: String,
    pub verdict: Decision,
}

/// How far a review has come. Some services take it only in parts.
#[derive(Debug)]
pub struct Sent {
    /// So many remarks have arrived, counted from the first one.
    pub remarks: usize,
    /// The last word has arrived, too.
    pub has_text: bool,
    pub trouble: Option<Error>,
}

impl Sent {
    fn of(result: Result<()>, draft: &Draft) -> Self {
        let is_there = result.is_ok();
        Self {
            remarks: if is_there { draft.remarks.len() } else { 0 },
            has_text: is_there,
            trouble: result.err(),
        }
    }
}

impl Client {
    /// Sends a whole review. Where the service can do that, all of it arrives or nothing.
    pub fn submit(&self, project: &Project, request: &Request, draft: &Draft) -> Sent {
        match self.service {
            Service::GitHub | Service::Gitea | Service::Forgejo => {
                let path = self.request_path(project, request.number);
                let body = self.whole_review(request, draft);
                Sent::of(self.post(&format!("{path}/reviews"), &body), draft)
            }
            Service::GitLab => self.gitlab_submit(project, request, draft),
            _ => self.submit_in_parts(project, request, draft),
        }
    }

    fn whole_review(&self, request: &Request, draft: &Draft) -> Value {
        let is_github = self.service == Service::GitHub;
        let remarks = draft.remarks.iter().map(|(place, text)| {
            let (side, line) = side(place);
            if is_github {
                json!({ "path": place.path, "body": text, "side": side, "line": line })
            } else {
                let key = if place.new.is_some() {
                    "new_position"
                } else {
                    "old_position"
                };
                json!({ "path": place.path, "body": text, key: line })
            }
        });
        let event = match draft.verdict {
            Decision::Comment => "COMMENT",
            Decision::Approve if is_github => "APPROVE",
            Decision::Approve => "APPROVED",
            Decision::Refuse => "REQUEST_CHANGES",
        };
        let mut body = json!({
            "commit_id": request.head,
            "event": event,
            "comments": remarks.collect::<Vec<_>>(),
        });
        if !draft.text.is_empty() {
            body["body"] = draft.text.clone().into();
        }
        body
    }

    /// GitLab keeps a draft of its own. It gets all of it before anybody can see a part.
    fn gitlab_submit(&self, project: &Project, request: &Request, draft: &Draft) -> Sent {
        let notes = format!("{}/draft_notes", self.request_path(project, request.number));
        if !draft.remarks.is_empty() || !draft.text.is_empty() {
            let (mut written, mut published) = (Vec::new(), 0);
            let result = self.gitlab_draft(
                project,
                request,
                draft,
                &notes,
                &mut written,
                &mut published,
            );
            if let Err(error) = result {
                // Half a review must not wait there for somebody to publish it.
                for id in &written {
                    let _ = self.send(Method::DELETE, &format!("{notes}/{id}"), &Value::Null);
                }
                return Sent {
                    remarks: published.min(draft.remarks.len()),
                    has_text: false,
                    trouble: Some(error),
                };
            }
        }
        let mut sent = Sent::of(Ok(()), draft);
        if draft.verdict == Decision::Approve {
            sent.trouble = self.approve(project, request).err();
        }
        sent
    }

    fn gitlab_draft(
        &self,
        project: &Project,
        request: &Request,
        draft: &Draft,
        notes: &str,
        written: &mut Vec<u64>,
        published: &mut usize,
    ) -> Result<()> {
        // What the user has begun in the browser is not ours to publish.
        let others = self.get(notes)?;
        let is_alone = others.as_array().is_some_and(Vec::is_empty);
        let refs = if draft.remarks.is_empty() {
            Value::Null
        } else {
            self.get(&self.request_path(project, request.number))?
        };
        let mut bodies = Vec::new();
        for (place, text) in &draft.remarks {
            let position = Self::gitlab_position(&refs, request, place)?;
            bodies.push(json!({ "note": text, "position": position }));
        }
        if !draft.text.is_empty() {
            bodies.push(json!({ "note": draft.text }));
        }
        for body in bodies {
            let note = self.send(Method::POST, notes, &body)?;
            let id = note.get("id").and_then(Value::as_u64);
            written.push(id.ok_or_else(|| self.unexpected())?);
        }
        if is_alone {
            return self.post(&format!("{notes}/bulk_publish"), &json!({}));
        }
        while let Some(id) = written.first().copied() {
            self.send(Method::PUT, &format!("{notes}/{id}/publish"), &json!({}))?;
            written.remove(0);
            *published += 1;
        }
        Ok(())
    }

    fn submit_in_parts(&self, project: &Project, request: &Request, draft: &Draft) -> Sent {
        let mut sent = Sent {
            remarks: 0,
            has_text: false,
            trouble: None,
        };
        for (place, text) in &draft.remarks {
            if let Err(error) = self.comment(project, request, Some(place), text) {
                sent.trouble = Some(error);
                return sent;
            }
            sent.remarks += 1;
        }
        if !draft.text.is_empty() && draft.verdict != Decision::Refuse {
            if let Err(error) = self.comment(project, request, None, &draft.text) {
                sent.trouble = Some(error);
                return sent;
            }
            sent.has_text = true;
        }
        let decided = match draft.verdict {
            Decision::Comment => Ok(()),
            Decision::Approve => self.approve(project, request),
            Decision::Refuse => self.refuse(project, request, &draft.text),
        };
        sent.has_text |= decided.is_ok();
        sent.trouble = decided.err();
        sent
    }

    /// Whether this service shows a proposed change as one, with a button that takes it over.
    pub fn can_suggest(service: Service) -> bool {
        matches!(service, Service::GitHub | Service::GitLab | Service::Azure)
    }
}

/// The lines around a remark that somebody wants to have replaced.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Proposal {
    /// So many lines above and below the one with the remark go, too.
    pub above: u32,
    pub below: u32,
    /// `None` when the lines are to be removed.
    pub text: Option<String>,
}

/// A part of a remark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Passage {
    Text(String),
    Proposal(Proposal),
}

/// The text of a remark with the changes that it proposes, in order.
pub fn passages(text: &str) -> Vec<Passage> {
    let mut parts = Vec::new();
    let mut said: Vec<&str> = Vec::new();
    let mut lines = text.split('\n').map(|line| line.trim_end_matches('\r'));
    while let Some(line) = lines.next() {
        let Some((fence, above, below)) = opening(line) else {
            said.push(line);
            continue;
        };
        let mut inside = Vec::new();
        let mut is_closed = false;
        for line in lines.by_ref() {
            is_closed = line.trim().len() >= fence && line.trim().bytes().all(|byte| byte == b'`');
            if is_closed {
                break;
            }
            inside.push(line);
        }
        if !is_closed {
            // Not one at all. The text is shown as it is.
            said.push(line);
            said.append(&mut inside);
            continue;
        }
        let before = said.join("\n").trim().to_owned();
        said.clear();
        if !before.is_empty() {
            parts.push(Passage::Text(before));
        }
        parts.push(Passage::Proposal(Proposal {
            above,
            below,
            text: (!inside.is_empty()).then(|| inside.join("\n")),
        }));
    }
    let rest = said.join("\n").trim().to_owned();
    if !rest.is_empty() || parts.is_empty() {
        parts.push(Passage::Text(rest));
    }
    parts
}

/// The length of the fence, and how many lines above and below are meant. As in GitLab:
/// ```` ```suggestion:-1+2 ````
fn opening(line: &str) -> Option<(usize, u32, u32)> {
    let line = line.trim();
    let fence = line.bytes().take_while(|byte| *byte == b'`').count();
    let rest = line[fence..].strip_prefix("suggestion")?;
    if fence < 3 {
        return None;
    }
    if rest.is_empty() {
        return Some((fence, 0, 0));
    }
    let (above, below) = rest.strip_prefix(":-")?.split_once('+')?;
    Some((fence, above.parse().ok()?, below.parse().ok()?))
}

/// How a proposal is written into a remark.
pub fn suggestion(service: Service, text: &str) -> String {
    let longest = text
        .split(|letter| letter != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest.max(2) + 1);
    let lines = if service == Service::GitLab {
        ":-0+0"
    } else {
        ""
    };
    format!("{fence}suggestion{lines}\n{text}\n{fence}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proposals_are_found_in_remarks() {
        let of = |above, below, text: Option<&str>| {
            Passage::Proposal(Proposal {
                above,
                below,
                text: text.map(str::to_owned),
            })
        };
        let said = |text: &str| Passage::Text(text.into());
        assert_eq!(passages("Fine"), [said("Fine")]);
        assert_eq!(
            passages("Try\n```suggestion\n  a\n\n  b\n```\nor not"),
            [said("Try"), of(0, 0, Some("  a\n\n  b")), said("or not")]
        );
        assert_eq!(passages("```suggestion:-1+2\r\n```"), [of(1, 2, None)]);
        assert_eq!(passages("```suggestion\n\n```"), [of(0, 0, Some(""))]);
        for text in ["```rust\nx\n```", "```suggestion\nno end", "`suggestion`"] {
            assert_eq!(passages(text), [said(text)]);
        }
        let hard = "a ``` b";
        for service in [Service::GitHub, Service::GitLab] {
            let written = suggestion(service, hard);
            assert_eq!(passages(&written), [of(0, 0, Some(hard))]);
        }
    }
}
