//! Runs, jobs and logs, against small servers on this computer.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::TcpListener,
    sync::{Arc, Mutex},
};

use rgit_hosting::{Client, Error, Project, RunState, Runs, Service};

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

fn project(service: Service) -> Project {
    Project {
        service,
        host: "test".into(),
        path: "ada/engine".into(),
    }
}

fn firsts(asked: &Asked) -> Vec<String> {
    let asked = asked.lock().unwrap();
    asked.iter().map(|(first, _)| first.clone()).collect()
}

const RUN: &str = r#"{"id":11,"run_number":4,"display_title":"Count twice","name":"Tests",
    "head_branch":"main","head_sha":"abc","actor":{"login":"ada"},"status":"completed",
    "conclusion":"failure","run_started_at":"2026-01-02T00:00:00Z",
    "updated_at":"2026-01-02T00:01:30Z","html_url":"https://test/11"}"#;
const JOBS: &str = r#"{"jobs":[
    {"id":21,"name":"windows","status":"completed","conclusion":"failure",
     "started_at":"2026-01-02T00:00:10Z","completed_at":"2026-01-02T00:01:20Z",
     "html_url":"https://test/21","steps":[
        {"number":1,"name":"Check out","status":"completed","conclusion":"success"},
        {"number":2,"name":"Test","status":"completed","conclusion":"failure"}]},
    {"id":22,"name":"release","status":"waiting","conclusion":null,"steps":[]},
    {"id":23,"name":"linux","status":"in_progress","conclusion":null,"steps":[]},
    {"id":24,"name":"docs","status":"queued","conclusion":null}]}"#;

#[test]
fn github_runs_with_their_jobs() {
    let service = Service::GitHub;
    let (base, asked) = serve(vec![
        ok("/runs/11/jobs", JOBS),
        ok("/runs/11", RUN),
        ok("/actions/runs?", &format!(r#"{{"workflow_runs":[{RUN}]}}"#)),
    ]);
    let client = client(service, base);
    let runs = client.runs(&project(service), &Runs::All).unwrap();
    let run = &runs[0];
    assert_eq!((run.id, run.number, &*run.title), (11, 4, "Count twice"));
    assert_eq!((run.state, &*run.author), (RunState::Failed, "ada"));
    assert_eq!(run.ended.unwrap() - run.began, 90);

    let (again, jobs) = client.run(&project(service), 11).unwrap();
    assert_eq!(&again, run);
    let states: Vec<_> = jobs.iter().map(|job| job.state).collect();
    assert_eq!(
        states,
        [
            RunState::Failed,
            RunState::Manual,
            RunState::Running,
            RunState::Waiting
        ]
    );
    assert_eq!(jobs[0].steps[1].state, RunState::Failed);

    let _ = client.runs(&project(service), &Runs::Failed).unwrap();
    let mine = Runs::Branch("fix/a b".into());
    let _ = client.runs(&project(service), &mine).unwrap();
    let request = Runs::Request(7, "abc".into());
    let _ = client.runs(&project(service), &request).unwrap();
    let asked = firsts(&asked);
    assert!(asked[5].ends_with("&head_sha=abc"), "{}", asked[5]);
    assert!(asked[0].starts_with("GET /repos/ada/engine/actions/runs?per_page=50"));
    assert!(asked[3].ends_with("&status=failure"), "{}", asked[3]);
    assert!(asked[4].ends_with("&branch=fix%2Fa%20b"), "{}", asked[4]);
}

#[test]
fn a_log_on_another_server_does_not_get_the_token() {
    let service = Service::GitHub;
    let (store, stored) = serve(vec![ok("/blob", "it broke\n")]);
    let moved = format!("302 Found\r\nLocation: {store}/blob?sig=1");
    let (base, asked) = serve(vec![
        ("/jobs/21/logs", moved, String::new()),
        ("/jobs/22/logs", "410 Gone".into(), "{}".into()),
        ok("/runs/11/jobs", JOBS),
        ok("/runs/11", RUN),
    ]);
    let client = client(service, base);
    let (_, jobs) = client.run(&project(service), 11).unwrap();
    let log = client.log(&jobs[0]).unwrap().unwrap();
    assert_eq!(
        (log.text.as_slice(), log.is_cut),
        (&b"it broke\n"[..], false)
    );
    let sign_in = |asked: &Asked| asked.lock().unwrap().last().unwrap().1.clone();
    assert_eq!(sign_in(&asked).as_deref(), Some("Bearer secret"));
    assert_eq!(sign_in(&stored), None, "the token stays with its service");
    assert_eq!(client.log(&jobs[1]).unwrap(), None);
}

const PIPELINE: &str = r#"{"id":31,"iid":3,"status":"failed","ref":"refs/merge-requests/7/head",
    "sha":"abc","name":null,"web_url":"https://test/31","created_at":"2026-01-02T00:00:00.123Z",
    "updated_at":"2026-01-02T00:02:00.000+00:00"}"#;

#[test]
fn gitlab_pipelines_with_stages_and_children() {
    let service = Service::GitLab;
    // The newest first, as GitLab lists them.
    let own = r#"[{"id":43,"name":"deploy","stage":"deploy","status":"manual"},
        {"id":42,"name":"lint","stage":"test","status":"failed","allow_failure":true,
         "started_at":"2026-01-02T00:00:00Z","finished_at":"2026-01-02T00:00:09Z"},
        {"id":41,"name":"unit","stage":"test","status":"success"}]"#;
    // The first one runs in another project, the second one may not be seen.
    let bridges = r#"[{"id":45,"name":"private","stage":"deploy","status":"failed",
         "downstream_pipeline":{"id":33,"project_id":10}},
        {"id":44,"name":"docs","stage":"deploy","status":"success",
         "downstream_pipeline":{"id":32,"project_id":9}}]"#;
    let (base, asked) = serve(vec![
        ok("/pipelines/31/jobs", own),
        // An older server.
        (
            "/pipelines/31/trigger_jobs",
            "404 Not Found".into(),
            "{}".into(),
        ),
        ok("/pipelines/31/bridges", bridges),
        ok(
            "/projects/9/pipelines/32/jobs",
            r#"[{"id":51,"name":"build","stage":"site","status":"failed"}]"#,
        ),
        (
            "/projects/9/jobs/51/trace",
            "200 OK".into(),
            "\u{1b}[31mno\u{1b}[0m\n".into(),
        ),
        ("/jobs/43/play", "201 Created".into(), "{}".into()),
        ("/pipelines/31/retry", "201 Created".into(), "{}".into()),
        ("/pipelines/31/cancel", "200 OK".into(), "{}".into()),
        ok("/pipelines/31", PIPELINE),
        ok(
            "/merge_requests/7/pipelines",
            r#"[{"id":31,"sha":"abc","ref":"fast","status":"success"}]"#,
        ),
        ok("/pipelines?", &format!("[{PIPELINE}]")),
    ]);
    let client = client(service, base);
    let runs = client.runs(&project(service), &Runs::All).unwrap();
    assert_eq!((&*runs[0].branch, runs[0].state), ("!7", RunState::Failed));

    let request = Runs::Request(7, "abc".into());
    let runs = client.runs(&project(service), &request).unwrap();
    assert_eq!(runs[0].state, RunState::Passed);

    let (_, jobs) = client.run(&project(service), 31).unwrap();
    let seen: Vec<_> = jobs
        .iter()
        .map(|job| (&*job.stage, &*job.name, job.state))
        .collect();
    assert_eq!(
        seen,
        [
            ("test", "unit", RunState::Passed),
            ("test", "lint", RunState::Failed),
            ("deploy", "deploy", RunState::Manual),
            ("docs: site", "build", RunState::Failed),
            ("deploy", "private", RunState::Failed),
        ]
    );
    assert!(jobs[1].may_fail && !jobs[0].may_fail);

    let log = client.log(&jobs[3]).unwrap().unwrap();
    assert!(log.text.starts_with(b"\x1b[31mno"));
    assert_eq!(client.log(&jobs[0]).unwrap(), None);

    client.start_job(&jobs[2]).unwrap();
    client.run_again(&project(service), 31, true).unwrap();
    client.cancel_run(&project(service), 31).unwrap();
    let asked = firsts(&asked);
    let last: Vec<_> = asked[asked.len() - 3..]
        .iter()
        .map(|line| &**line)
        .collect();
    assert_eq!(
        last,
        [
            "POST /projects/ada%2Fengine/jobs/43/play",
            "POST /projects/ada%2Fengine/pipelines/31/retry",
            "POST /projects/ada%2Fengine/pipelines/31/cancel",
        ]
    );
}

#[test]
fn a_refusal_says_what_to_do() {
    let service = Service::GitHub;
    let forbidden = r#"{"message":"Resource not accessible by personal access token"}"#;
    let (base, _) = serve(vec![
        ("/rerun", "403 Forbidden".into(), forbidden.into()),
        (
            "/cancel",
            "409 Conflict".into(),
            r#"{"message":"It is over"}"#.into(),
        ),
        (
            "/runs?",
            "403 Forbidden\r\nX-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: 1".into(),
            "{}".into(),
        ),
        (
            "/runs/12",
            "429 Too Many Requests\r\nRetry-After: 150".into(),
            "{}".into(),
        ),
        ("/runs/13", "401 Unauthorized".into(), "{}".into()),
    ]);
    let client = client(service, base);
    let project = project(service);
    let said = client
        .run_again(&project, 11, false)
        .unwrap_err()
        .to_string();
    assert!(said.contains("Actions: Read and write"), "{said}");
    assert_eq!(
        client.cancel_run(&project, 11).unwrap_err().to_string(),
        "It is over"
    );
    let often = client.runs(&project, &Runs::All);
    assert!(matches!(often, Err(Error::TooOften { wait: 1, .. })));
    let often = client.run(&project, 12).unwrap_err();
    assert_eq!(
        often.to_string(),
        "test was asked too often. It answers again in 3 minutes"
    );
    assert!(matches!(
        client.run(&project, 13),
        Err(Error::NotSignedIn { .. })
    ));
}

#[test]
fn other_services_are_not_asked() {
    let client = client(Service::Gitea, "http://127.0.0.1:1".into());
    assert!(client.runs(&project(Service::Gitea), &Runs::All).is_err());
    assert!(!Service::Azure.has_runs());
}
