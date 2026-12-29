//! Why a pipeline has failed, against a small server on this computer.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

use std::{
    io::{BufRead as _, BufReader, Cursor, Write},
    net::TcpListener,
    path::Path,
    sync::{Arc, Mutex},
};

use rgit_core::GitCommand;
use rgit_hosting::Client;
use rgit_mcp::{House, serve};
use serde_json::{Value, json};

#[derive(Clone, Default)]
struct Paper(Arc<Mutex<Vec<u8>>>);

impl Write for Paper {
    fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend(text);
        Ok(text.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Answers with the first entry that the question contains.
fn service(answers: Vec<(&'static str, String)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut line = first.clone();
            while !line.trim().is_empty() {
                line.clear();
                reader.read_line(&mut line).unwrap();
            }
            let answer = answers.iter().find(|(part, _)| first.contains(part));
            let body = answer.map_or("{}", |(_, body)| body.as_str());
            let _ = write!(
                reader.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    base
}

fn git<const N: usize>(at: &Path, args: [&str; N]) {
    GitCommand::new(args).run(at).unwrap();
}

fn ask(house: &Arc<House>, arguments: &Value) -> (bool, String) {
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "pipelines", "arguments": arguments } });
    let paper = Paper::default();
    let input = BufReader::new(Cursor::new(format!("{call}\n")));
    serve(input, paper.clone(), house.clone()).unwrap();
    let answer: Value = serde_json::from_slice(&paper.0.lock().unwrap()).unwrap();
    let result = &answer["result"];
    let text = result["content"][0]["text"].as_str().unwrap().to_owned();
    (result["isError"] == json!(true), text)
}

const RUN: &str = r#"{"id":11,"run_number":4,"display_title":"Count twice","name":"Tests",
    "head_branch":"main","head_sha":"abc","actor":{"login":"ada"},"status":"completed",
    "conclusion":"failure","run_started_at":"2026-01-02T00:00:00Z",
    "updated_at":"2026-01-02T00:01:30Z","html_url":"https://test/11"}"#;
const JOBS: &str = r#"{"jobs":[
    {"id":20,"name":"lint","status":"completed","conclusion":"success","steps":[]},
    {"id":21,"name":"windows","status":"completed","conclusion":"failure","steps":[
        {"number":2,"name":"Test","status":"completed","conclusion":"failure"}]}]}"#;

#[test]
fn a_failed_run_is_explained_without_its_secrets() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), ["init", "-b", "main"]);
    let token = format!("ghp_{}", "a1B2".repeat(9));
    let log =
        format!("compiling\nusing {token}\n\u{1b}[31merror: one is not two\u{1b}[0m\nthe end\n");
    let base = service(vec![
        ("/jobs/21/logs", log),
        ("/runs/11/jobs", JOBS.into()),
        ("/runs/11", RUN.into()),
        ("/actions/runs?", format!(r#"{{"workflow_runs":[{RUN}]}}"#)),
    ]);
    let session = dir.path().join(".git").join("session.json");
    let save = |accounts: Value| {
        let text = json!({
            "accounts": accounts,
            "assistants": { "is_on": true, "projects": [{ "path": dir.path() }] },
        });
        std::fs::write(&session, text.to_string()).unwrap();
    };
    save(json!([]));
    let connect = move |account: &rgit_mcp::Account| {
        Ok(Client::at(
            account.service,
            &account.host,
            base.clone(),
            "secret",
        ))
    };
    let house = Arc::new(House::with(session.clone(), Box::new(connect)));

    let (is_error, said) = ask(&house, &json!({}));
    assert!(is_error && said.contains("no remote"), "{said}");
    let address = "https://github.com/ada/engine.git";
    git(dir.path(), ["remote", "add", "origin", address]);
    let (is_error, said) = ask(&house, &json!({}));
    assert!(is_error && said.contains("No account"), "{said}");

    save(json!([{ "service": "GitHub", "host": "github.com", "name": "ada" }]));
    let (is_error, said) = ask(&house, &json!({ "only_failed": true }));
    assert!(
        !is_error && said.contains("run 11: Failed, Tests on main"),
        "{said}"
    );
    let (is_error, said) = ask(&house, &json!({ "run": 11 }));
    assert!(!is_error, "{said}");
    assert!(said.contains("job 21") && said.contains("failed at the step “Test”"));
    assert!(said.contains("\nerror: one is not two\n") && said.contains("the end"));
    assert!(!said.contains(&token) && !said.contains('\u{1b}'));
    let (is_error, said) = ask(&house, &json!({ "run": 11, "job": 99 }));
    assert!(is_error && said.contains("no such job"), "{said}");
}
