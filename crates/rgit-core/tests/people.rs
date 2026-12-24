//! Who commits, and what is only on this computer.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod common;

use common::Fixture;
use rgit_core::{Operation, Outcome};

fn done(f: &Fixture, operation: &Operation) -> Box<rgit_core::Step> {
    match f.repo().perform(operation).unwrap() {
        Outcome::Done(Some(step)) => step,
        other => panic!("nothing has changed: {other:?}"),
    }
}

#[test]
fn the_author_of_a_repository_changes_and_comes_back() {
    let f = Fixture::new();
    f.commit("one");
    let before = f.repo().identity();
    assert_eq!(before.name.as_deref(), Some("Ада"));
    assert!(before.has_own_name && before.has_own_email);

    let work = Operation::SetAuthor {
        name: "Ada at Work".into(),
        email: "ada@work.example".into(),
    };
    let step = done(&f, &work);
    let now = f.repo().identity();
    assert_eq!(now.email.as_deref(), Some("ada@work.example"));
    f.commit("two");
    assert_eq!(
        f.git(["log", "-1", "--format=%an %ae"]),
        "Ada at Work ada@work.example"
    );
    f.git(["reset", "--hard", "HEAD~1"]);
    f.repo().revert(&step).unwrap();
    assert_eq!(f.repo().identity(), before);

    let step = done(
        &f,
        &Operation::UnsetAuthor {
            name: true,
            email: true,
        },
    );
    assert!(!f.repo().identity().is_own());
    f.repo().revert(&step).unwrap();
    assert_eq!(f.repo().identity(), before);
}

#[test]
fn a_name_is_never_an_option() {
    let f = Fixture::new();
    let bad = Operation::SetAuthor {
        name: "--global".into(),
        email: "a@b".into(),
    };
    assert!(f.repo().perform(&bad).is_err());
}

#[test]
fn commits_that_nobody_else_has() {
    let server = tempfile::tempdir().unwrap();
    let f = Fixture::new();
    f.commit("one");
    assert_eq!(f.repo().unsent().unwrap(), [], "there is no server");

    let url = server.path().to_string_lossy().into_owned();
    f.git(["init", "--bare", &url]);
    f.git(["remote", "add", "origin", &url]);
    f.git(["push", "-u", "origin", "main"]);
    assert_eq!(f.repo().unsent().unwrap(), []);

    f.commit("two");
    f.git(["switch", "-c", "topic"]);
    f.commit("three");
    f.git(["push", "-u", "origin", "topic:other"]);
    f.commit("four");
    let unsent = f.repo().unsent().unwrap();
    // The server has `two` through the other branch.
    let found: Vec<_> = unsent.iter().map(|one| (&*one.branch, one.count)).collect();
    assert_eq!(found, [("topic", 1)]);
    assert!(!unsent[0].is_gone && unsent[0].since > 0);

    f.git(["push", "origin", "--delete", "other"]);
    let unsent = f.repo().unsent().unwrap();
    let found: Vec<_> = unsent
        .iter()
        .map(|one| (&*one.branch, one.count, one.is_gone))
        .collect();
    assert_eq!(found, [("topic", 3, true)], "each commit counts once");
}
