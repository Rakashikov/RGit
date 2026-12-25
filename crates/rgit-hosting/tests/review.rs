//! What is said about pull requests, against a small server on this computer.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use common::setup;
use rgit_hosting::{Decision, Draft, Error, Place, Remark, Request, Service, Thread};
use serde_json::{Value, json};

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

fn place(old: Option<u32>, new: Option<u32>) -> Place {
    Place {
        path: "a.txt".into(),
        from: None,
        old,
        new,
    }
}

fn texts(thread: &Thread) -> Vec<(&str, &str)> {
    let remarks = thread.remarks.iter();
    remarks
        .map(|Remark { author, text, .. }| (&**author, &**text))
        .collect()
}

#[test]
fn github_tells_threads_remarks_and_decisions() {
    let user = |name: &str| json!({ "login": name });
    let (client, project, _) = setup(
        Service::GitHub,
        vec![
            (
                "GET /repos/ada/engine/pulls/7/comments?",
                json!([
                    { "id": 1, "path": "a.txt", "line": 4, "side": "RIGHT", "body": "Why?",
                      "user": user("bob"), "created_at": "2024-03-01T10:00:00Z" },
                    { "id": 2, "in_reply_to_id": 1, "path": "a.txt", "line": 4, "side": "RIGHT",
                      "body": "Because", "user": user("ada"), "created_at": "2024-03-01T11:00:00Z" },
                    { "id": 3, "path": "a.txt", "line": null, "side": "LEFT", "body": "Gone",
                      "user": null, "created_at": "2024-03-01T12:00:00Z" },
                ]),
            ),
            (
                "POST /graphql",
                json!({ "data": { "repository": { "pullRequest": { "reviewThreads": {
                    "pageInfo": { "hasNextPage": false, "endCursor": null },
                    "nodes": [
                        { "id": "T1", "isResolved": true, "viewerCanResolve": false,
                          "viewerCanUnresolve": true,
                          "comments": { "nodes": [{ "databaseId": 1 }] } },
                        { "id": "T3", "isResolved": false, "viewerCanResolve": false,
                          "viewerCanUnresolve": false,
                          "comments": { "nodes": [{ "databaseId": 3 }] } },
                    ],
                } } } } }),
            ),
            (
                "GET /repos/ada/engine/issues/7/comments?",
                json!([{ "id": 9, "body": "Nice", "user": user("eve"),
                         "created_at": "2024-03-01T09:00:00Z" }]),
            ),
            (
                "GET /repos/ada/engine/pulls/7/reviews?",
                json!([
                    { "id": 20, "state": "CHANGES_REQUESTED", "body": "Not yet",
                      "user": user("bob"), "submitted_at": "2024-03-01T10:00:01Z" },
                    { "id": 21, "state": "APPROVED", "body": "", "user": user("bob") },
                    { "id": 22, "state": "COMMENTED", "body": "", "user": user("bob") },
                    { "id": 23, "state": "CHANGES_REQUESTED", "body": "", "user": user("eve") },
                    { "id": 24, "state": "APPROVED", "body": "", "user": user("zoe") },
                    { "id": 24, "state": "DISMISSED", "body": "", "user": user("zoe") },
                ]),
            ),
        ],
    );
    let review = client.review(&project, &request()).unwrap();
    let told: Vec<_> = review.threads.iter().map(texts).collect();
    assert_eq!(
        told,
        [
            vec![("eve", "Nice")],
            vec![("bob", "Why?"), ("ada", "Because")],
            vec![("bob", "Not yet")],
            vec![("ghost", "Gone")],
        ]
    );
    assert_eq!(review.threads[1].place, Some(place(None, Some(4))));
    let settled = |ix: usize| {
        (
            review.threads[ix].is_resolved,
            review.threads[ix].key.as_deref(),
        )
    };
    assert_eq!(settled(1), (true, Some("T1")));
    // Not everybody may resolve it.
    assert_eq!(settled(3), (false, None));
    // Its line has changed since.
    assert_eq!(review.threads[3].place, Some(place(None, None)));
    assert_eq!(review.approved_by, ["bob"]);
    assert_eq!(review.refused_by, ["eve"]);
}

#[test]
fn github_takes_remarks_answers_and_approvals() {
    let (client, project, asked) = setup(Service::GitHub, vec![("POST ", json!({}))]);
    let request = request();
    let on = |place: Place| client.comment(&project, &request, Some(&place), "Hm");
    on(place(Some(2), Some(3))).unwrap();
    on(place(Some(2), None)).unwrap();
    client.comment(&project, &request, None, "Nice").unwrap();
    let thread = Thread {
        id: "5".into(),
        place: Some(place(None, Some(1))),
        is_resolved: false,
        key: Some("T5".into()),
        can_reply: true,
        remarks: Vec::new(),
    };
    client.reply(&project, &request, &thread, "Yes").unwrap();
    client.approve(&project, &request).unwrap();
    client.refuse(&project, &request, "Not yet").unwrap();
    client.settle(&project, &request, &thread, true).unwrap();
    client.settle(&project, &request, &thread, false).unwrap();
    // The last two are in another language.
    let settled = asked.lock().unwrap().split_off(6);
    for ((line, body), word) in settled.iter().zip([" resolveReview", " unresolveReview"]) {
        assert_eq!(line, "POST /graphql");
        assert_eq!(body["variables"], json!({ "id": "T5" }));
        assert!(body["query"].as_str().unwrap().contains(word));
    }
    assert_eq!(settled.len(), 2);
    let pulls = "POST /repos/ada/engine/pulls/7";
    let remark = |side: &str, line: u32| json!({ "body": "Hm", "commit_id": "abc", "path": "a.txt", "side": side, "line": line });
    assert_eq!(
        *asked.lock().unwrap(),
        [
            (format!("{pulls}/comments"), remark("RIGHT", 3)),
            (format!("{pulls}/comments"), remark("LEFT", 2)),
            (
                "POST /repos/ada/engine/issues/7/comments".into(),
                json!({ "body": "Nice" })
            ),
            (
                format!("{pulls}/comments/5/replies"),
                json!({ "body": "Yes" })
            ),
            (
                format!("{pulls}/reviews"),
                json!({ "commit_id": "abc", "event": "APPROVE" })
            ),
            (
                format!("{pulls}/reviews"),
                json!({ "commit_id": "abc", "event": "REQUEST_CHANGES", "body": "Not yet" })
            ),
        ]
    );
}

#[test]
fn gitlab_tells_threads_and_leaves_its_own_notes_out() {
    let note = |text: &str, more: Value| {
        let mut note = json!({
            "id": 1, "body": text, "author": { "username": "bob" },
            "created_at": "2024-03-01T10:00:00.123Z", "system": false,
        });
        let more = more.as_object().unwrap().clone();
        note.as_object_mut().unwrap().extend(more);
        note
    };
    let position = |head: &str| {
        json!({ "head_sha": head, "old_path": "b.txt", "new_path": "a.txt",
                "old_line": 3, "new_line": 4 })
    };
    let (client, project, _) = setup(
        Service::GitLab,
        vec![
            (
                "GET /projects/ada%2Fengine/merge_requests/7/discussions?",
                json!([
                    { "id": "aa", "notes": [
                        note("Why?", json!({ "position": position("abc"),
                                             "resolvable": true, "resolved": true })),
                        note("Because", json!({ "position": position("abc"),
                                                "resolvable": true, "resolved": true })),
                    ] },
                    { "id": "bb", "notes": [note("added 1 commit", json!({ "system": true }))] },
                    { "id": "cc", "notes": [note("Old", json!({ "position": position("000"),
                                                 "resolvable": true, "resolved": false }))] },
                    { "id": "dd", "notes": [note("Nice", json!({}))] },
                ]),
            ),
            (
                "GET /projects/ada%2Fengine/merge_requests/7/approvals",
                json!({ "approved_by": [{ "user": { "username": "eve" } }] }),
            ),
        ],
    );
    let review = client.review(&project, &request()).unwrap();
    let ids: Vec<_> = review.threads.iter().map(|thread| &*thread.id).collect();
    assert_eq!(ids, ["aa", "cc", "dd"]);
    let of = |old, new| {
        let from = Some("b.txt".to_owned());
        Some(Place {
            from,
            ..place(old, new)
        })
    };
    assert_eq!(review.threads[0].place, of(Some(3), Some(4)));
    assert_eq!(review.threads[0].remarks.len(), 2);
    assert!(review.threads[0].is_resolved && !review.threads[1].is_resolved);
    assert_eq!(review.threads[1].place, of(None, None));
    assert_eq!(review.threads[2].place, None);
    assert!(!review.threads[2].is_resolved);
    assert_eq!(review.approved_by, ["eve"]);
}

#[test]
fn gitlab_places_a_remark_only_on_what_was_looked_at() {
    let refs = json!({ "diff_refs": { "base_sha": "b", "start_sha": "s", "head_sha": "abc" } });
    let path = "/projects/ada%2Fengine/merge_requests/7";
    let (client, project, asked) = setup(
        Service::GitLab,
        vec![("GET ", refs), ("POST ", json!({})), ("PUT ", json!({}))],
    );
    let on = place(None, Some(3));
    client
        .comment(&project, &request(), Some(&on), "Hm")
        .unwrap();
    client.approve(&project, &request()).unwrap();
    let thread = Thread {
        id: "aa".into(),
        place: None,
        is_resolved: true,
        key: Some("aa".into()),
        can_reply: true,
        remarks: Vec::new(),
    };
    client.settle(&project, &request(), &thread, false).unwrap();
    let said = asked.lock().unwrap().split_off(1);
    assert_eq!(
        said,
        [
            (
                format!("POST {path}/discussions"),
                json!({ "body": "Hm", "position": {
                    "position_type": "text", "base_sha": "b", "start_sha": "s", "head_sha": "abc",
                    "old_path": "a.txt", "new_path": "a.txt", "new_line": 3,
                } })
            ),
            (format!("POST {path}/approve"), json!({ "sha": "abc" })),
            (
                format!("PUT {path}/discussions/aa"),
                json!({ "resolved": false })
            ),
        ]
    );

    let moved = Request {
        head: "old".into(),
        ..request()
    };
    let error = client.comment(&project, &moved, Some(&on), "Hm");
    assert!(matches!(error, Err(Error::Refused { .. })));
    let asked = asked.lock().unwrap();
    assert!(asked[1..].iter().all(|(line, _)| line.starts_with("GET")));
}

#[test]
fn gitea_joins_remarks_on_one_line() {
    let path = "/repos/ada/engine/pulls/7/reviews";
    let remark = |id: u32, text: &str, hour: u32, line: u32| {
        json!({ "id": id, "body": text, "path": "a.txt", "position": line,
                "original_position": 0, "user": { "login": "bob" },
                "created_at": format!("2024-03-01T{hour}:00:00+02:00") })
    };
    let review = |id: u32, state: &str, count: u32| {
        json!({ "id": id, "state": state, "body": "", "comments_count": count,
                "user": { "login": "bob" } })
    };
    let (client, project, asked) = setup(
        Service::Gitea,
        vec![
            (
                "GET /repos/ada/engine/pulls/7/reviews?",
                json!([review(1, "COMMENT", 2), review(2, "APPROVED", 1)]),
            ),
            (
                "GET /repos/ada/engine/pulls/7/reviews/1/comments",
                json!([remark(11, "Why?", 10, 4), remark(12, "Here too", 11, 9)]),
            ),
            (
                "GET /repos/ada/engine/pulls/7/reviews/2/comments",
                json!([remark(13, "Because", 12, 4)]),
            ),
            ("GET /repos/ada/engine/issues/7/comments", json!([])),
            ("POST ", json!({})),
        ],
    );
    let found = client.review(&project, &request()).unwrap();
    let told: Vec<_> = found.threads.iter().map(texts).collect();
    assert_eq!(
        told,
        [
            vec![("bob", "Why?"), ("bob", "Because")],
            vec![("bob", "Here too")]
        ]
    );
    assert_eq!(found.approved_by, ["bob"]);

    asked.lock().unwrap().clear();
    client
        .reply(&project, &request(), &found.threads[0], "Yes")
        .unwrap();
    client.approve(&project, &request()).unwrap();
    assert_eq!(
        *asked.lock().unwrap(),
        [
            (
                format!("POST {path}"),
                json!({ "commit_id": "abc", "event": "COMMENT",
                        "comments": [{ "path": "a.txt", "body": "Yes", "new_position": 4 }] })
            ),
            (
                format!("POST {path}"),
                json!({ "commit_id": "abc", "event": "APPROVED" })
            ),
        ]
    );
}

#[test]
fn a_long_list_is_read_to_its_end() {
    let many: Vec<_> = (1..=100)
        .map(|id| json!({ "id": id, "body": "Hm", "user": { "login": "bob" } }))
        .collect();
    let (client, project, asked) = setup(
        Service::GitHub,
        vec![
            (
                "GET /repos/ada/engine/issues/7/comments?per_page=100&page=1",
                json!(many),
            ),
            (
                "GET /repos/ada/engine/issues/7/comments?per_page=100&page=2",
                json!(many[..3]),
            ),
            ("GET ", json!([])),
        ],
    );
    let review = client.review(&project, &request()).unwrap();
    assert_eq!(review.threads.len(), 103);
    assert_eq!(asked.lock().unwrap().len(), 4);
}

#[test]
fn a_token_that_may_not_ask_for_threads_still_reads_the_remarks() {
    let remark = json!({ "id": 1, "path": "a.txt", "line": 4, "side": "RIGHT", "body": "Why?",
                         "user": { "login": "bob" }, "created_at": "2024-03-01T10:00:00Z" });
    let (client, project, _) = setup(
        Service::GitHub,
        vec![
            ("GET /repos/ada/engine/pulls/7/comments?", json!([remark])),
            (
                "POST /graphql",
                json!({ "data": null, "errors": [{ "message": "Not for you" }] }),
            ),
            ("GET ", json!([])),
        ],
    );
    let review = client.review(&project, &request()).unwrap();
    assert_eq!(review.threads.len(), 1);
    let error = client.settle(&project, &request(), &review.threads[0], true);
    assert!(matches!(error, Err(Error::Refused { .. })));
}

fn draft(decision: Decision) -> Draft {
    let old = Place {
        path: "b.txt".into(),
        ..place(Some(2), None)
    };
    Draft {
        remarks: vec![(place(None, Some(3)), "One".into()), (old, "Two".into())],
        text: "All in all".into(),
        verdict: decision,
    }
}

#[test]
fn a_draft_arrives_in_one_piece_where_the_service_can_do_that() {
    let path = "POST /repos/ada/engine/pulls/7/reviews";
    let (client, project, asked) = setup(Service::GitHub, vec![("POST ", json!({}))]);
    let sent = client.submit(&project, &request(), &draft(Decision::Refuse));
    assert!(sent.trouble.is_none() && sent.has_text);
    assert_eq!(sent.remarks, 2);
    let (line, body) = asked.lock().unwrap().remove(0);
    assert_eq!(line, path);
    assert_eq!(
        body,
        json!({
            "commit_id": "abc", "event": "REQUEST_CHANGES", "body": "All in all", "comments": [
                { "path": "a.txt", "body": "One", "side": "RIGHT", "line": 3 },
                { "path": "b.txt", "body": "Two", "side": "LEFT", "line": 2 },
            ],
        })
    );

    let (client, project, asked) = setup(Service::Gitea, vec![("POST ", json!({}))]);
    client.submit(&project, &request(), &draft(Decision::Approve));
    let (line, body) = asked.lock().unwrap().remove(0);
    assert_eq!((&*line, &body["event"]), (path, &json!("APPROVED")));
    assert_eq!(body["comments"][1]["old_position"], json!(2));

    let (client, project, _) = setup(Service::GitHub, vec![]);
    let sent = client.submit(&project, &request(), &draft(Decision::Comment));
    assert!(sent.trouble.is_some() && !sent.has_text);
    assert_eq!(sent.remarks, 0);
}

#[test]
fn gitlab_gets_a_draft_first_and_publishes_only_that() {
    let refs = json!({ "diff_refs": { "base_sha": "b", "start_sha": "s", "head_sha": "abc" } });
    let notes = "/projects/ada%2Fengine/merge_requests/7/draft_notes";
    let get = "GET /projects/ada%2Fengine/merge_requests/7/draft_notes";
    let lines = |others: Value, post: Value| {
        let answers = vec![
            (get, others),
            ("GET ", refs.clone()),
            ("POST ", post),
            ("PUT ", json!({})),
            ("DELETE ", json!({})),
        ];
        let (client, project, asked) = setup(Service::GitLab, answers);
        let sent = client.submit(&project, &request(), &draft(Decision::Approve));
        let asked: Vec<_> = asked
            .lock()
            .unwrap()
            .iter()
            .skip(2)
            .map(|(line, _)| line.clone())
            .collect();
        (sent, asked)
    };
    let (sent, asked) = lines(json!([]), json!({ "id": 5 }));
    assert!(sent.trouble.is_none());
    assert_eq!(sent.remarks, 2);
    let post = format!("POST {notes}");
    assert_eq!(
        asked,
        [
            post.clone(),
            post.clone(),
            post.clone(),
            format!("POST {notes}/bulk_publish"),
            "POST /projects/ada%2Fengine/merge_requests/7/approve".into(),
        ]
    );
    // What was begun in the browser stays a draft there.
    let (_, asked) = lines(json!([{ "id": 1 }]), json!({ "id": 5 }));
    let publish = format!("PUT {notes}/5/publish");
    assert_eq!(asked[3..6], [publish.clone(), publish.clone(), publish]);
    // Nothing is left behind when it cannot be written.
    let (sent, asked) = lines(json!([]), json!({}));
    assert!(sent.trouble.is_some());
    assert_eq!((sent.remarks, asked.len()), (0, 1));
}

#[test]
fn a_service_without_drafts_gets_one_remark_after_the_other() {
    let now = json!({ "source": { "commit": { "hash": "abc" } } });
    let answers = vec![("GET ", now), ("POST ", json!({}))];
    let (client, project, asked) = setup(Service::Bitbucket, answers);
    let sent = client.submit(&project, &request(), &draft(Decision::Approve));
    assert!(sent.trouble.is_none(), "{:?}", sent.trouble);
    assert_eq!((sent.remarks, sent.has_text), (2, true));
    let asked = asked.lock().unwrap();
    let posts = asked.iter().filter(|(line, _)| line.starts_with("POST"));
    assert_eq!(posts.count(), 4);
}

#[test]
fn a_proposal_over_several_lines_is_read_the_same_everywhere() {
    // Texts from a browser have the line ends of Windows.
    for end in ["\n", "\r\n"] {
        let text = ["```suggestion", "x", "```"].join(end);
        let answers = vec![
            (
                "GET /repos/ada/engine/pulls/7/comments?",
                json!([{ "id": 1, "path": "a.txt", "start_line": 2, "line": 4, "side": "RIGHT",
                         "body": text, "user": { "login": "bob" } }]),
            ),
            ("GET ", json!([])),
        ];
        let (client, project, _) = setup(Service::GitHub, answers);
        let review = client.review(&project, &request()).unwrap();
        assert_eq!(
            review.threads[0].remarks[0].text,
            "```suggestion:-2+0\nx\n```"
        );
    }
}
