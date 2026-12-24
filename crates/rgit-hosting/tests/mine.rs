//! What waits for an account in all projects, against small servers on this computer.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::TcpListener,
    sync::{Arc, Mutex},
};

use rgit_hosting::{Checks, Client, Role, Service, Verdict};

/// The first lines of what was asked, and with which sign-in.
type Asked = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// Answers with the first entry that the question contains: status with headers, and body.
fn serve(answers: Vec<(&'static str, String, String)>) -> (String, Asked) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked = Asked::default();
    let seen = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let (mut token, mut length) = (None, 0);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let Some((name, value)) = line.trim().split_once(": ") else {
                    break;
                };
                match name.to_ascii_lowercase().as_str() {
                    "authorization" => token = Some(value.to_owned()),
                    "content-length" => length = value.parse().unwrap(),
                    _ => {}
                }
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            let first = first.trim().trim_end_matches(" HTTP/1.1").to_owned();
            let answer = answers.iter().find(|(part, ..)| first.contains(part));
            let (status, body) = answer.map_or(("404 Not Found", "{}"), |(_, status, body)| {
                (status.as_str(), body.as_str())
            });
            seen.lock().unwrap().push((first, token));
            // Whoever has read enough hangs up. That is no failure.
            let _ = write!(
                reader.get_mut(),
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (base, asked)
}

fn ok(part: &'static str, body: &str) -> (&'static str, String, String) {
    (part, "200 OK".into(), body.into())
}

fn client(service: Service, base: String) -> Client {
    Client::at(service, "test", base, "secret")
}

fn firsts(asked: &Asked) -> Vec<String> {
    let asked = asked.lock().unwrap();
    asked.iter().map(|(first, _)| first.clone()).collect()
}

#[test]
fn github_tells_everything_at_once() {
    let answer = r#"{"errors": [{"message": "One organisation wants another sign-in"}], "data": {
      "own": {"nodes": [{
        "number": 7, "title": "Search", "url": "https://test/ada/engine/pull/7", "isDraft": false,
        "updatedAt": "2026-12-01T10:00:00Z", "headRefName": "search", "baseRefName": "main",
        "headRefOid": "abc", "author": {"login": "ada"}, "repository": {"nameWithOwner": "ada/engine"},
        "reviewDecision": "CHANGES_REQUESTED", "totalCommentsCount": 3,
        "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]},
        "comments": {"nodes": [{"author": {"login": "leo"}, "bodyText": "Why?", "createdAt": "2026-12-01T09:00:00Z"}]},
        "reviews": {"nodes": [{"author": {"login": "mira"}, "bodyText": "Not yet", "submittedAt": "2026-12-01T10:00:00Z"}]}
      }, {}]},
      "asked": {"nodes": [{
        "number": 9, "title": "Faster", "url": "https://test/x/y/pull/9", "isDraft": true,
        "updatedAt": "2026-12-01T10:00:00Z", "headRefName": "f", "baseRefName": "main",
        "headRefOid": "def", "author": null, "repository": {"nameWithOwner": "x/y"},
        "reviewDecision": null, "totalCommentsCount": 0, "commits": {"nodes": []},
        "comments": {"nodes": []}, "reviews": {"nodes": []}
      }]},
      "said": {"nodes": [{
        "number": 9, "title": "Faster", "url": "https://test/x/y/pull/9", "headRefName": "f",
        "baseRefName": "main", "headRefOid": "def", "repository": {"nameWithOwner": "x/y"}
      }]}}}"#;
    let (base, asked) = serve(vec![ok("POST /graphql", answer)]);
    let mine = client(Service::GitHub, base).mine(&[]).unwrap();
    assert_eq!(firsts(&asked).len(), 1);
    assert_eq!(mine.len(), 2);
    let own = &mine[0];
    assert_eq!((own.role, own.verdict), (Role::Author, Verdict::Refused));
    assert_eq!((own.checks, own.remarks), (Checks::Failed, 3));
    assert_eq!(own.project.path, "ada/engine");
    assert_eq!(
        own.last.as_ref().unwrap().author,
        "mira",
        "the newest of both"
    );
    assert_eq!(mine[1].role, Role::Reviewer);
    assert!(mine[1].request.is_draft && mine[1].last.is_none());
}

#[test]
fn github_without_an_answer_says_why() {
    let answer = r#"{"errors": [{"message": "Bad query"}], "data": null}"#;
    let (base, _) = serve(vec![ok("POST /graphql", answer)]);
    let error = client(Service::GitHub, base).mine(&[]).unwrap_err();
    assert_eq!(error.to_string(), "Bad query");
}

fn merge_request(number: u64, author: &str, notes: u64) -> String {
    format!(
        r#"{{"iid": {number}, "title": "T{number}", "author": {{"username": "{author}"}},
        "source_branch": "s", "target_branch": "main", "sha": "abc", "web_url": "https://test/{number}",
        "references": {{"full": "group/sub/engine!{number}"}}, "user_notes_count": {notes},
        "updated_at": "2026-12-01T10:00:00.000Z", "detailed_merge_status": "requested_changes",
        "head_pipeline": {{"status": "running"}}}}"#
    )
}

#[test]
fn gitlab_knows_what_was_reviewed_and_asks_no_more_than_needed() {
    let own = merge_request(1, "ada", 2);
    let to_do = merge_request(2, "leo", 0);
    let done = merge_request(3, "leo", 0);
    let state = |state: &str| format!(r#"[{{"user": {{"username": "ada"}}, "state": "{state}"}}]"#);
    let (base, asked) = serve(vec![
        ok("scope=created_by_me", &format!("[{own}]")),
        ok("scope=reviews_for_me", &format!("[{to_do},{done}]")),
        ok("/2/reviewers", &state("unreviewed")),
        ok("/3/reviewers", &state("approved")),
        ok(
            "/1/notes",
            r#"[{"system": true, "author": {"username": "x"}, "body": "changed", "created_at": "2026-12-01T10:00:00Z"},
                {"system": false, "author": {"username": "leo"}, "body": "Hm", "created_at": "2026-12-01T09:00:00Z"}]"#,
        ),
        ok("/merge_requests/1", &own),
        ok("/merge_requests/2", &to_do),
        ok("/user", r#"{"username": "ada"}"#),
    ]);
    let client = client(Service::GitLab, base);
    let mine = client.mine(&[]).unwrap();
    let numbers: Vec<_> = mine
        .iter()
        .map(|one| (one.request.number, one.role))
        .collect();
    assert_eq!(
        numbers,
        [
            (1, Role::Author),
            (2, Role::Reviewer),
            (3, Role::Participant)
        ]
    );
    assert_eq!(mine[0].project.path, "group/sub/engine");
    assert_eq!(
        (mine[0].checks, mine[0].verdict),
        (Checks::Running, Verdict::Refused)
    );
    assert_eq!(mine[0].last.as_ref().unwrap().text, "Hm");

    let notes = |asked| {
        firsts(asked)
            .iter()
            .filter(|one| one.contains("/notes"))
            .count()
    };
    assert_eq!(notes(&asked), 1);
    assert_eq!(client.mine(&mine).unwrap(), mine);
    assert_eq!(notes(&asked), 1, "nothing was said since");
    let asked = firsts(&asked);
    let count = |part: &str| asked.iter().filter(|one| one.contains(part)).count();
    assert_eq!((count("/reviewers"), count("GET /user")), (2, 1));
}

#[test]
fn gitea_needs_a_look_at_each() {
    let listed = r#"[{"number": 4, "repository": {"full_name": "ada/engine"}, "comments": 1,
        "updated_at": "2026-12-01T10:00:00Z"}]"#;
    let full = r#"{"number": 4, "title": "T", "user": {"login": "ada"}, "head": {"ref": "s", "sha": "abc"},
        "base": {"ref": "main"}, "html_url": "https://test/4", "draft": false}"#;
    let (base, _) = serve(vec![
        ok("created=true", listed),
        ok("review_requested=true", "[]"),
        ok("/pulls/4", full),
        ok("/status", r#"{"state": "success", "total_count": 1}"#),
        ok(
            "/comments",
            r#"[{"user": {"login": "leo"}, "body": "Nice", "created_at": "2026-12-01T09:00:00Z"}]"#,
        ),
    ]);
    let mine = client(Service::Gitea, base).mine(&[]).unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].checks, Checks::Passed);
    assert_eq!(mine[0].last.as_ref().unwrap().author, "leo");
}
