//! Requests that stand on each other, against a small server on this computer.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use common::{Asked, setup};
use rgit_hosting::{Merged, Request, Service, Stacked};
use serde_json::{Value, json};

fn stacked(branch: &str, into: &str, request: Option<(u64, &str)>) -> Stacked {
    Stacked {
        branch: branch.into(),
        into: into.into(),
        request: request.map(|(number, into)| (number, into.to_owned())),
        title: request.is_none().then(|| format!("About {branch}")),
    }
}

fn known(numbers: &[u64]) -> Value {
    let requests = numbers
        .iter()
        .map(|number| json!({ "number": number, "state": "open" }));
    json!([{ "number": 5, "open": true, "pull_requests": requests.collect::<Vec<_>>() }])
}

fn created() -> Value {
    json!({
        "number": 43, "title": "About c", "html_url": "https://test/43",
        "user": { "login": "ada" }, "head": { "ref": "c", "sha": "1" }, "base": { "ref": "b" },
    })
}

/// What was asked, without the questions that change nothing.
fn changes(asked: &Asked) -> Vec<(String, Value)> {
    let asked = asked.lock().unwrap();
    let asked = asked.iter().filter(|(line, _)| !line.starts_with("GET"));
    asked.cloned().collect()
}

#[test]
fn github_learns_that_requests_belong_together() {
    let floors = [
        stacked("a", "main", Some((41, "main"))),
        stacked("b", "a", Some((42, "main"))),
        stacked("c", "b", None),
    ];
    let stacks = "GET /repos/ada/engine/stacks?pull_request=41";
    for (there, last) in [
        (
            json!([]),
            ("POST /repos/ada/engine/stacks", json!([41, 42, 43])),
        ),
        (
            known(&[41, 42]),
            ("POST /repos/ada/engine/stacks/5/add", json!([43])),
        ),
        (
            known(&[42, 41]),
            ("POST /repos/ada/engine/stacks", json!([41, 42, 43])),
        ),
    ] {
        let (client, project, asked) = setup(
            Service::GitHub,
            vec![
                (stacks, there.clone()),
                ("PATCH /repos/ada/engine/pulls/42", json!({})),
                ("POST /repos/ada/engine/pulls", created()),
                ("POST /repos/ada/engine/stacks", json!({})),
            ],
        );
        assert_eq!(client.stack_requests(&project, &floors).unwrap(), [43]);
        let asked = changes(&asked);
        assert_eq!(asked[0].1, json!({ "base": "a" }));
        assert_eq!(asked[1].1["base"], "b");
        let (line, body) = asked.last().unwrap();
        assert_eq!((&**line, &body["pull_requests"]), (last.0, &last.1));
        let is_undone = asked.iter().any(|(line, _)| line.ends_with("/5/unstack"));
        assert_eq!(is_undone, there == known(&[42, 41]));
    }
}

#[test]
fn a_server_without_stacks_gets_a_chain() {
    let floors = [
        stacked("a", "main", Some((41, "main"))),
        stacked("b", "a", Some((42, "main"))),
    ];
    let (client, project, asked) = setup(
        Service::GitHub,
        vec![("PATCH /repos/ada/engine/pulls/42", json!({}))],
    );
    assert!(client.stack_requests(&project, &floors).unwrap().is_empty());
    assert_eq!(changes(&asked).len(), 1);
}

#[test]
fn every_service_changes_the_branch_in_its_own_way() {
    for (service, line, body) in [
        (
            Service::GitLab,
            "PUT /projects/ada%2Fengine/merge_requests/42",
            json!({ "target_branch": "a" }),
        ),
        (
            Service::Gitea,
            "PATCH /repos/ada/engine/pulls/42",
            json!({ "base": "a" }),
        ),
        (
            Service::Bitbucket,
            "PUT /repositories/ada/engine/pullrequests/42",
            json!({ "title": "Old", "destination": { "branch": { "name": "a" } } }),
        ),
        (
            Service::Azure,
            "PATCH /My%20Area/_apis/git/repositories/engine/pullrequests/42",
            json!({ "targetRefName": "refs/heads/a" }),
        ),
    ] {
        let title = "GET /repositories/ada/engine/pullrequests/42";
        let (client, project, asked) = setup(
            service,
            vec![(line, json!({})), (title, json!({ "title": "Old" }))],
        );
        client.change_base(&project, 42, "a").unwrap();
        assert_eq!(changes(&asked)[0].1, body);
    }
}

#[test]
fn a_new_order_closes_nothing() {
    // `b` was on `a`, and goes below it now.
    let floors = [
        stacked("b", "main", Some((42, "a"))),
        stacked("a", "b", Some((41, "main"))),
    ];
    let (client, project, asked) = setup(
        Service::GitHub,
        vec![
            ("GET /repos/ada/engine/stacks?", known(&[41, 42])),
            ("POST /repos/ada/engine/stacks/5/unstack", json!({})),
            ("PATCH /repos/ada/engine/pulls/", json!({})),
        ],
    );
    client.make_way(&project, "main", &floors).unwrap();
    let asked = changes(&asked);
    assert_eq!(asked[0].0, "POST /repos/ada/engine/stacks/5/unstack");
    assert_eq!(asked[1].0, "PATCH /repos/ada/engine/pulls/42");
    assert_eq!(asked[1].1, json!({ "base": "main" }));
    assert_eq!(asked.len(), 2);

    // Nothing is in danger when the order stays.
    let same = [
        stacked("a", "main", Some((41, "main"))),
        stacked("b", "a", Some((42, "a"))),
    ];
    let (client, project, asked) = setup(Service::GitHub, Vec::new());
    client.make_way(&project, "main", &same).unwrap();
    assert!(asked.lock().unwrap().is_empty());
}

#[test]
fn a_request_of_a_stack_is_merged_with_those_below() {
    let request = Request {
        number: 42,
        title: "Faster".into(),
        author: "ada".into(),
        from: "b".into(),
        into: "a".into(),
        head: "123".into(),
        page: String::new(),
        is_draft: false,
    };
    let merge = "PUT /repos/ada/engine/pulls/42/merge-async";
    let result = "GET /repos/ada/engine/pulls/42/merge-async/u1";
    let pending = json!({ "status": "pending", "details": { "uuid": "u1" } });
    let stacks = "GET /repos/ada/engine/stacks?pull_request=42";
    let refused = json!({ "status": "failed", "details": { "message": "Checks are missing" } });
    for (answer, expected) in [
        (
            json!({ "status": "merged", "details": {} }),
            Ok(Merged::Done),
        ),
        (
            json!({ "status": "enqueued", "details": {} }),
            Ok(Merged::Queued),
        ),
        (refused, Err("Checks are missing")),
    ] {
        let (client, project, asked) = setup(
            Service::GitHub,
            vec![
                (result, answer),
                (merge, pending.clone()),
                (stacks, known(&[41, 42])),
            ],
        );
        let merged = client.merge_request(&project, &request);
        let merged = merged.map_err(|error| error.to_string());
        assert_eq!(merged, expected.map_err(str::to_owned));
        assert_eq!(
            changes(&asked),
            [(merge.to_owned(), json!({ "sha": "123" }))]
        );
    }
    // One that stands alone goes the usual way.
    let (client, project, asked) = setup(
        Service::GitHub,
        vec![
            (stacks, json!([])),
            ("PUT /repos/ada/engine/pulls/42/merge", json!({})),
        ],
    );
    assert_eq!(
        client.merge_request(&project, &request).unwrap(),
        Merged::Done
    );
    let alone = "PUT /repos/ada/engine/pulls/42/merge";
    assert_eq!(
        changes(&asked),
        [(alone.to_owned(), json!({ "sha": "123" }))]
    );
}
