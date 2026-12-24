//! Bitbucket and Azure DevOps, and finding out what runs on a server.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use common::{serve, setup};
use rgit_hosting::{Checks, Error, Place, Request, Service, detect_at};
use serde_json::{Value, json};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn request(page: &str) -> Request {
    Request {
        number: 7,
        title: "Faster".into(),
        author: "Ada L".into(),
        from: "fast".into(),
        into: "main".into(),
        head: HEAD.into(),
        page: page.into(),
        is_draft: false,
    }
}

fn place(old: Option<u32>, new: Option<u32>) -> Place {
    Place {
        path: "src/a.txt".into(),
        from: None,
        old,
        new,
    }
}

/// Bitbucket shortens the names of commits.
fn bitbucket_request() -> Value {
    json!({
        "id": 7, "title": "Faster", "author": { "display_name": "Ada L" },
        "source": { "branch": { "name": "fast" }, "commit": { "hash": &HEAD[..12] } },
        "destination": { "branch": { "name": "main" } },
        "links": { "html": { "href": "https://test/7" } },
        "close_source_branch": true,
        "participants": [
            { "user": { "display_name": "Bo" }, "approved": true, "state": "approved" },
            { "user": { "display_name": "Cy" }, "approved": false, "state": "changes_requested" },
            { "user": { "display_name": "Di" }, "approved": false, "state": null },
        ],
    })
}

fn azure_request() -> Value {
    json!({
        "pullRequestId": 7, "title": "Faster", "createdBy": { "displayName": "Ada L" },
        "sourceRefName": "refs/heads/fast", "targetRefName": "refs/heads/main",
        "lastMergeSourceCommit": { "commitId": HEAD },
        "reviewers": [
            { "displayName": "Bo", "vote": 10 },
            { "displayName": "Cy", "vote": -5 },
            { "displayName": "Di", "vote": 0 },
            { "displayName": "Team", "vote": 10, "isContainer": true },
        ],
    })
}

#[test]
fn bitbucket_lists_repositories_of_all_workspaces() {
    let repository = |name: &str, updated: &str| {
        json!({
            "full_name": name, "is_private": name == "one/a", "updated_on": updated,
            "links": { "clone": [
                { "name": "ssh", "href": "git@x" },
                { "name": "https", "href": format!("https://test/{name}.git") },
            ] },
        })
    };
    let (client, _, _) = setup(
        Service::Bitbucket,
        vec![
            (
                "GET /user/workspaces",
                json!({ "values": [
                { "workspace": { "slug": "one" } }, { "workspace": { "slug": "two" } },
            ] }),
            ),
            ("GET /user", json!({ "display_name": "Ada L" })),
            (
                "GET /repositories/one?",
                json!({ "values": [repository("one/a", "2026-01-01")] }),
            ),
            (
                "GET /repositories/two?",
                json!({ "values": [repository("two/b", "2026-02-01")] }),
            ),
        ],
    );
    assert_eq!(client.account().unwrap(), "Ada L");
    let listed = client.projects().unwrap();
    let listed: Vec<_> = listed
        .iter()
        .map(|one| (&*one.path, &*one.url, one.is_private))
        .collect();
    assert_eq!(
        listed,
        [
            ("two/b", "https://test/two/b.git", false),
            ("one/a", "https://test/one/a.git", true),
        ]
    );
    // With two workspaces it has to be said which one.
    let refused = client.create_project("engine", true);
    assert!(matches!(refused, Err(Error::Refused { .. })));
}

#[test]
fn bitbucket_requests_are_read_checked_and_merged() {
    let (client, project, asked) = setup(
        Service::Bitbucket,
        vec![
            (
                "GET /repositories/ada/engine/pullrequests?",
                json!({ "values": [bitbucket_request()] }),
            ),
            (
                "GET /repositories/ada/engine/pullrequests/7/statuses",
                json!({ "values": [
                { "state": "SUCCESSFUL" }, { "state": "INPROGRESS" },
            ] }),
            ),
            (
                "GET /repositories/ada/engine/pullrequests/7",
                bitbucket_request(),
            ),
            ("POST ", json!({})),
        ],
    );
    let found = client.requests(&project).unwrap();
    let mut expected = request("https://test/7");
    expected.head.truncate(12);
    assert_eq!(found, [expected]);
    assert_eq!(client.checks(&project, &found[0]).unwrap(), Checks::Running);

    client.merge_request(&project, &request("")).unwrap();
    let last = asked.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.0, "POST /repositories/ada/engine/pullrequests/7/merge");
    assert_eq!(last.1, json!({ "close_source_branch": true }));

    // Somebody has pushed: nothing is merged and nothing approved.
    let mut old = request("");
    old.head = "f".repeat(40);
    asked.lock().unwrap().clear();
    assert!(client.merge_request(&project, &old).is_err());
    assert!(client.approve(&project, &old).is_err());
    let asked = asked.lock().unwrap();
    assert!(
        asked.iter().all(|(first, _)| first.starts_with("GET")),
        "{asked:?}"
    );
}

#[test]
fn bitbucket_tells_threads_and_takes_answers() {
    let said = |id: u64, name: &str, text: &str| {
        json!({
            "id": id, "content": { "raw": text }, "user": { "display_name": name },
            "created_on": format!("2026-03-01T10:00:0{id}+00:00"),
        })
    };
    let mut first = said(1, "Bo", "Why?");
    first["inline"] = json!({ "path": "src/a.txt", "from": null, "to": 4 });
    first["resolution"] = json!({ "type": "x" });
    let mut answer = said(2, "Ada L", "Because");
    answer["parent"] = json!({ "id": 1 });
    let mut deeper = said(3, "Bo", "I see");
    deeper["parent"] = json!({ "id": 2 });
    let mut deleted = said(4, "Bo", "");
    deleted["deleted"] = true.into();
    let (client, project, asked) = setup(
        Service::Bitbucket,
        vec![
            (
                "GET /repositories/ada/engine/pullrequests/7/comments?pagelen=100&page=1",
                json!({ "values": [first, answer], "next": "more" }),
            ),
            (
                "GET /repositories/ada/engine/pullrequests/7/comments?pagelen=100&page=2",
                json!({ "values": [deeper, deleted, said(5, "Cy", "Nice")] }),
            ),
            (
                "GET /repositories/ada/engine/pullrequests/7",
                bitbucket_request(),
            ),
            ("POST ", json!({})),
            ("DELETE ", Value::Null),
        ],
    );
    let request = request("");
    let review = client.review(&project, &request).unwrap();
    assert_eq!(review.approved_by, ["Bo"]);
    assert_eq!(review.refused_by, ["Cy"]);
    assert_eq!(review.threads.len(), 2);
    let thread = &review.threads[0];
    assert_eq!(thread.place, Some(place(None, Some(4))));
    assert!(thread.is_resolved);
    let texts: Vec<_> = thread.remarks.iter().map(|one| &*one.text).collect();
    assert_eq!(texts, ["Why?", "Because", "I see"]);

    asked.lock().unwrap().clear();
    client.reply(&project, &request, thread, "Good").unwrap();
    client.settle(&project, &request, thread, false).unwrap();
    client
        .comment(&project, &request, Some(&place(Some(3), None)), "Old")
        .unwrap();
    client.refuse(&project, &request, "Not yet").unwrap();
    let asked = asked.lock().unwrap();
    let sent: Vec<_> = asked
        .iter()
        .filter(|(first, _)| !first.starts_with("GET"))
        .map(|(first, body)| {
            let (verb, path) = first.split_once(' ').unwrap();
            let path = path.rsplit_once("/pullrequests/7/").unwrap().1;
            (verb, path, body.clone())
        })
        .collect();
    assert_eq!(
        sent,
        [
            (
                "POST",
                "comments",
                json!({ "content": { "raw": "Good" }, "parent": { "id": 1 } })
            ),
            ("DELETE", "comments/1/resolve", Value::Null),
            (
                "POST",
                "comments",
                json!({ "content": { "raw": "Old" }, "inline": { "path": "src/a.txt", "from": 3 } }),
            ),
            ("POST", "request-changes", json!({})),
            (
                "POST",
                "comments",
                json!({ "content": { "raw": "Not yet" } })
            ),
        ]
    );
}

#[test]
fn azure_requests_are_read_checked_and_merged() {
    const REPOSITORY: &str = "/My%20Area/_apis/git/repositories/engine";
    let (client, project, asked) = setup(
        Service::Azure,
        vec![
            (
                "GET /_apis/connectionData",
                json!({ "authenticatedUser": {
                "id": "me", "providerDisplayName": "Ada L",
            } }),
            ),
            (
                "GET /_apis/git/repositories",
                json!({ "value": [
                {
                    "name": "engine", "remoteUrl": "https://test/engine",
                    "project": { "name": "My Area", "visibility": "private" },
                },
                { "name": "old", "remoteUrl": "x", "isDisabled": true, "project": { "name": "a" } },
            ] }),
            ),
            (
                "GET /My%20Area/_apis/build/builds?branchName=refs/pull/7/merge",
                json!({ "value": [
                { "status": "completed", "result": "succeeded" },
            ] }),
            ),
            (
                "GET /My%20Area/_apis/git/repositories/engine/pullrequests/7/statuses",
                json!({ "value": [
                { "id": 1, "state": "failed", "context": { "name": "lint" } },
                { "id": 2, "state": "succeeded", "context": { "name": "lint" } },
            ] }),
            ),
            (
                "GET /My%20Area/_apis/git/repositories/engine/pullrequests?",
                json!({ "value": [azure_request()] }),
            ),
            ("PATCH ", json!({})),
        ],
    );
    assert_eq!(client.account().unwrap(), "Ada L");
    let listed = client.projects().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].path, "My Area/engine");
    let refused = client.create_project("engine", true);
    assert!(matches!(refused, Err(Error::Refused { .. })));

    let found = client.requests(&project).unwrap();
    let page = "https://test/org/My%20Area/_git/engine/pullrequest/7";
    assert_eq!(found, [request(page)]);
    // The failure was told before the success, so it is over.
    assert_eq!(client.checks(&project, &found[0]).unwrap(), Checks::Passed);

    client.merge_request(&project, &found[0]).unwrap();
    client.close_request(&project, 7).unwrap();
    let asked = asked.lock().unwrap();
    let [.., (merge, merged), (_, closed)] = &asked[..] else {
        panic!("{asked:?}");
    };
    assert!(
        merge.starts_with(&format!("PATCH {REPOSITORY}/pullrequests/7?")),
        "{merge}"
    );
    assert_eq!(
        *merged,
        json!({ "status": "completed", "lastMergeSourceCommit": { "commitId": HEAD } })
    );
    assert_eq!(*closed, json!({ "status": "abandoned" }));
}

#[test]
fn azure_tells_threads_and_takes_answers() {
    let (client, project, asked) = setup(
        Service::Azure,
        vec![
            (
                "GET /_apis/connectionData",
                json!({ "authenticatedUser": {
                "id": "me", "providerDisplayName": "Ada L",
            } }),
            ),
            (
                "GET /My%20Area/_apis/git/repositories/engine/pullrequests/7/threads",
                json!({ "value": [
                {
                    "id": 3, "status": "fixed",
                    "threadContext": { "filePath": "/src/a.txt", "rightFileStart": { "line": 4 } },
                    "comments": [
                        { "content": "Why?", "author": { "displayName": "Bo" }, "commentType": "text" },
                        { "content": "Because", "author": { "displayName": "Ada L" } },
                    ],
                },
                { "id": 4, "comments": [{ "content": "Bo voted 10", "commentType": "system" }] },
            ] }),
            ),
            (
                "GET /My%20Area/_apis/git/repositories/engine/pullrequests/7",
                azure_request(),
            ),
            ("P", json!({})),
        ],
    );
    let request = request("");
    let review = client.review(&project, &request).unwrap();
    assert_eq!(review.approved_by, ["Bo"]);
    assert_eq!(review.refused_by, ["Cy"]);
    assert_eq!(review.threads.len(), 1);
    let thread = &review.threads[0];
    assert_eq!(thread.place, Some(place(None, Some(4))));
    assert!(thread.is_resolved);
    assert_eq!(thread.remarks.len(), 2);

    asked.lock().unwrap().clear();
    client.reply(&project, &request, thread, "Good").unwrap();
    client.settle(&project, &request, thread, false).unwrap();
    client
        .comment(&project, &request, Some(&place(Some(3), None)), "Old")
        .unwrap();
    client.approve(&project, &request).unwrap();
    let asked = asked.lock().unwrap();
    let sent: Vec<_> = asked
        .iter()
        .filter(|(first, _)| !first.starts_with("GET"))
        .map(|(first, body)| {
            let (verb, path) = first.split_once(' ').unwrap();
            let path = path.rsplit_once("/pullrequests/7/").unwrap().1;
            (
                verb,
                path.trim_end_matches("?api-version=7.1"),
                body.clone(),
            )
        })
        .collect();
    assert_eq!(
        sent,
        [
            (
                "POST",
                "threads/3/comments",
                json!({ "parentCommentId": 1, "content": "Good", "commentType": "text" }),
            ),
            ("PATCH", "threads/3", json!({ "status": "active" })),
            (
                "POST",
                "threads",
                json!({
                    "status": "active",
                    "comments": [{ "parentCommentId": 0, "content": "Old", "commentType": "text" }],
                    "threadContext": {
                        "filePath": "/src/a.txt",
                        "leftFileStart": { "line": 3, "offset": 1 },
                        "leftFileEnd": { "line": 3, "offset": 2 },
                    },
                }),
            ),
            ("PUT", "reviewers/me", json!({ "id": "me", "vote": 10 })),
        ]
    );
}

#[test]
fn a_server_tells_what_runs_on_it() {
    let version = || json!({ "version": "1" });
    for (path, service) in [
        ("GET /api/forgejo/v1/version", Service::Forgejo),
        ("GET /api/v1/version", Service::Gitea),
        ("GET /api/v4/version", Service::GitLab),
        ("GET /api/v3/meta", Service::GitHub),
    ] {
        let (base, _) = serve(vec![(path, version())]);
        assert_eq!(detect_at("git.example.com", &base).unwrap(), service);
    }
    // The big ones are not even asked.
    let (base, asked) = serve(Vec::new());
    let known = detect_at("bitbucket.org", &base).unwrap();
    assert_eq!(known, Service::Bitbucket);
    assert!(asked.lock().unwrap().is_empty());
    let unknown = detect_at("git.example.com", &base);
    assert!(matches!(unknown, Err(Error::Refused { .. })));
    // A Bitbucket of one's own speaks another language.
    assert!(detect_at("bitbucket.example.com", &base).is_err());
}
