//! Against a small server on this computer. No real service and no real account is touched.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::TcpListener,
    thread::JoinHandle,
};

use rgit_hosting::{Checks, Client, Error, Project, Request, Service};

/// Answers one call and returns what was asked: the first line, the token and the body.
fn serve(status: &str, body: &'static str) -> (String, JoinHandle<(String, String, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let status = status.to_owned();
    let asked = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let (mut first, mut token, mut length) = (String::new(), String::new(), 0);
        reader.read_line(&mut first).unwrap();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let Some((name, value)) = line.trim().split_once(": ") else {
                break;
            };
            match name.to_ascii_lowercase().as_str() {
                "authorization" => token = value.to_owned(),
                "content-length" => length = value.parse().unwrap(),
                _ => {}
            }
        }
        let mut sent = vec![0; length];
        reader.read_exact(&mut sent).unwrap();
        write!(
            reader.get_mut(),
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let first = first.trim().trim_end_matches(" HTTP/1.1").to_owned();
        (first, token, String::from_utf8(sent).unwrap())
    });
    (base, asked)
}

fn client(service: Service, base: String) -> Client {
    Client::at(service, "test", base, "secret")
}

fn project(service: Service) -> Project {
    Project {
        service,
        host: "test".into(),
        path: "ada/engine".into(),
    }
}

fn request() -> Request {
    Request {
        number: 7,
        title: "Faster".into(),
        author: "ada".into(),
        from: "fast".into(),
        into: "main".into(),
        head: "abc".into(),
        page: "https://test/7".into(),
        is_draft: false,
    }
}

const GITHUB: &str = r#"[{"number":7,"title":"Faster","draft":false,"user":{"login":"ada"},
    "head":{"ref":"fast","sha":"abc"},"base":{"ref":"main"},"html_url":"https://test/7"}]"#;
const GITLAB: &str = r#"[{"iid":7,"title":"Faster","draft":false,"author":{"username":"ada"},
    "source_branch":"fast","target_branch":"main","sha":"abc","web_url":"https://test/7"}]"#;

#[test]
fn requests_of_all_services_look_the_same() {
    for (service, body, path) in [
        (Service::GitHub, GITHUB, "/repos/ada/engine/pulls?"),
        (Service::Gitea, GITHUB, "/repos/ada/engine/pulls?"),
        (
            Service::GitLab,
            GITLAB,
            "/projects/ada%2Fengine/merge_requests?",
        ),
    ] {
        let (base, asked) = serve("200 OK", body);
        let found = client(service, base).requests(&project(service)).unwrap();
        assert_eq!(found, [request()]);
        let (first, token, _) = asked.join().unwrap();
        assert!(first.starts_with(&format!("GET {path}")), "{first}");
        assert_eq!(token, "Bearer secret");
    }
}

#[test]
fn a_merge_names_the_commit_that_was_looked_at() {
    for (service, expected, key) in [
        (
            Service::GitHub,
            "PUT /repos/ada/engine/pulls/7/merge",
            "sha",
        ),
        (
            Service::Gitea,
            "POST /repos/ada/engine/pulls/7/merge",
            "head_commit_id",
        ),
    ] {
        let (base, asked) = serve("200 OK", "");
        client(service, base)
            .merge_request(&project(service), &request())
            .unwrap();
        let (first, _, body) = asked.join().unwrap();
        assert_eq!(first, expected);
        assert!(body.contains(&format!(r#""{key}":"abc""#)), "{body}");
    }
}

#[test]
fn one_failed_check_is_a_failure_and_one_running_is_not_a_success() {
    for (body, expected) in [
        (r#"{"check_runs":[]}"#, Checks::None),
        (
            r#"{"check_runs":[{"conclusion":"success"},{"conclusion":null}]}"#,
            Checks::Running,
        ),
        (
            r#"{"check_runs":[{"conclusion":"failure"},{"conclusion":"success"}]}"#,
            Checks::Failed,
        ),
    ] {
        let (base, _asked) = serve("200 OK", body);
        let checks = client(Service::GitHub, base).checks(&project(Service::GitHub), &request());
        assert_eq!(checks.unwrap(), expected);
    }
}

#[test]
fn nothing_runs_where_there_are_no_checks() {
    for (body, expected) in [
        (
            r#"{"state":"pending","total_count":0,"statuses":null}"#,
            Checks::None,
        ),
        (r#"{"state":"pending","total_count":1}"#, Checks::Running),
        (r#"{"state":"success","total_count":2}"#, Checks::Passed),
        (r#"{"state":"warning","total_count":2}"#, Checks::Failed),
        (r#"{"state":""}"#, Checks::None),
    ] {
        let (base, _asked) = serve("200 OK", body);
        let checks = client(Service::Gitea, base).checks(&project(Service::Gitea), &request());
        assert_eq!(checks.unwrap(), expected, "{body}");
    }
}

#[test]
fn a_refusal_says_why() {
    let body =
        r#"{"message":"Validation Failed","errors":[{"message":"No commits between them"}]}"#;
    let (base, _asked) = serve("422 Unprocessable Entity", body);
    let error = client(Service::GitHub, base)
        .create_request(&project(Service::GitHub), "Faster", "", "fast", "main")
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Validation Failed: No commits between them"
    );

    let (base, _asked) = serve("401 Unauthorized", "{}");
    let error = client(Service::GitHub, base).account().unwrap_err();
    assert!(matches!(error, Error::NotSignedIn { .. }));
    // An error may be shown and logged, a token never.
    assert!(!format!("{error:?} {error}").contains("secret"));
}
