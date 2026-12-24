//! Changes that become a part of an earlier commit.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod common;

use common::Fixture;
use rgit_core::{Error, Journal, ObjectId, Operation, Outcome, Progress, Risk};

fn add_to(f: &Fixture, name: &str, paths: Option<&[&str]>) -> Operation {
    let paths = paths.map(|paths| paths.iter().map(ToString::to_string).collect());
    let commit = f.id(name);
    let history = f.history();
    let commit = history.iter().find(|one| one.id == commit).unwrap();
    Operation::AddTo {
        commit: commit.id,
        base: commit.parents.first().copied(),
        paths,
    }
}

/// Three commits, each with a file of its own.
fn line() -> Fixture {
    let f = Fixture::new();
    for name in ["one", "two", "three"] {
        f.commit(name);
    }
    f
}

fn files_of(f: &Fixture, id: &str) -> String {
    f.git(["show", "--name-only", "--format=%s", id])
}

fn done(f: &Fixture, operation: &Operation) -> Journal {
    let mut journal = Journal::default();
    match f.repo().perform(operation).unwrap() {
        Outcome::Done(Some(step)) => journal.record(*step),
        other => panic!("{other:?}"),
    }
    journal
}

#[test]
fn staged_changes_go_into_an_earlier_commit_and_come_back() {
    let f = line();
    f.write("two.txt", "two, better");
    f.git(["add", "two.txt"]);
    f.write("three.txt", "not yet");
    f.write("новый.txt", "new");
    let before = f.state();
    let mut journal = done(&f, &add_to(&f, "HEAD~1", None));

    assert_eq!(f.git(["show", "HEAD~1:two.txt"]), "two, better");
    assert_eq!(files_of(&f, "HEAD~1"), "two\n\ntwo.txt");
    assert_eq!(f.git(["log", "--format=%s"]), "three\ntwo\none");
    // What was not staged is still there, and not in any commit.
    assert_eq!(f.read("three.txt"), "not yet");
    assert_eq!(f.git(["show", "HEAD:three.txt"]), "three");
    assert_eq!(f.read("новый.txt"), "new");
    let after = f.state();

    let repo = f.repo();
    repo.revert(journal.next_undo().unwrap()).unwrap();
    journal.undone();
    assert_eq!(f.state(), before);
    repo.revert(journal.next_redo().unwrap()).unwrap();
    assert_eq!(f.state(), after);
}

#[test]
fn chosen_files_go_and_the_others_stay() {
    let f = line();
    f.write("one.txt", "changed");
    f.write("new file.txt", "new");
    f.write("two.txt", "other work");
    f.git(["add", "two.txt"]);
    // Also into the very first commit.
    done(
        &f,
        &add_to(&f, "HEAD~2", Some(&["one.txt", "new file.txt"])),
    );
    assert_eq!(files_of(&f, "HEAD~2"), "one\n\nnew file.txt\none.txt");
    assert_eq!(f.git(["show", "HEAD:two.txt"]), "two");
    assert_eq!(f.read("two.txt"), "other work");
}

#[test]
fn the_last_commit_takes_a_deleted_file() {
    let f = line();
    std::fs::remove_file(f.path().join("one.txt")).unwrap();
    done(&f, &add_to(&f, "HEAD", Some(&["one.txt"])));
    assert_eq!(files_of(&f, "HEAD"), "three\n\none.txt\nthree.txt");
    assert_eq!(f.git(["status", "--porcelain"]), "");
}

#[test]
fn other_commits_marked_as_a_fixup_stay_where_they_are() {
    let f = line();
    f.git(["commit", "--allow-empty", "-m", "fixup! one"]);
    f.write("two.txt", "better");
    f.git(["add", "."]);
    done(&f, &add_to(&f, "HEAD~2", None));
    assert_eq!(f.git(["log", "--format=%s"]), "fixup! one\nthree\ntwo\none");
}

/// The file was changed again by a later commit, at the same place.
fn clashing() -> (Fixture, Operation) {
    let f = Fixture::new();
    for text in ["first", "second", "third"] {
        f.write("file.txt", text);
        f.git(["add", "."]);
        f.git(["commit", "-m", text]);
    }
    f.write("file.txt", "changed");
    f.git(["add", "."]);
    f.write("beside.txt", "beside");
    let operation = add_to(&f, "HEAD~1", None);
    (f, operation)
}

#[test]
fn an_abort_brings_the_staged_changes_back() {
    let (f, operation) = clashing();
    let before = f.state();
    let paused = f.repo().perform(&operation).unwrap();
    assert!(matches!(paused, Outcome::Paused { .. }), "{paused:?}");
    f.repo()
        .perform(&Operation::Abort(Progress::Rebase))
        .unwrap();
    assert_eq!(f.state(), before);
}

#[test]
fn conflicts_can_be_undone_as_a_whole() {
    let (f, operation) = clashing();
    let before = f.state();
    let Outcome::Paused {
        step: Some(step), ..
    } = f.repo().perform(&operation).unwrap()
    else {
        panic!("it has to stop");
    };
    f.repo().revert(&step).unwrap();
    assert_eq!(f.state(), before);
    assert_eq!(f.repo().progress(), None);
}

#[test]
fn a_refused_commit_leaves_everything_as_it_was() {
    let f = line();
    f.write("one.txt", "changed");
    f.write("two.txt", "changed");
    f.git(["add", "two.txt"]);
    f.write(".git/hooks/pre-commit", "#!/bin/sh\nexit 1\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(f.path().join(".git/hooks/pre-commit"), mode).unwrap();
    }
    let before = f.state();
    for operation in [
        add_to(&f, "HEAD~1", None),
        add_to(&f, "HEAD~1", Some(&["one.txt"])),
    ] {
        f.repo().perform(&operation).unwrap_err();
        assert_eq!(f.state(), before);
    }
}

#[test]
fn merges_and_unfinished_work_are_refused() {
    let f = line();
    f.git(["switch", "-c", "side", "HEAD~1"]);
    f.commit("side");
    f.git(["switch", "main"]);
    f.git(["merge", "--no-edit", "side"]);
    f.write("one.txt", "changed");
    f.git(["add", "."]);
    let before = f.state();
    for name in ["HEAD", "HEAD~1"] {
        let refused = f.repo().perform(&add_to(&f, name, None)).unwrap_err();
        assert!(matches!(refused, Error::HasMerges), "{refused:?}");
    }
    assert_eq!(f.state(), before);

    let (f, operation) = clashing();
    f.repo().perform(&operation).unwrap();
    let refused = f.repo().perform(&operation).unwrap_err();
    assert!(matches!(refused, Error::Unfinished), "{refused:?}");
}

#[test]
fn commits_that_others_have_are_a_risk() {
    let f = line();
    let shared: ObjectId = f.id("HEAD~1");
    f.git([
        "update-ref",
        "refs/remotes/origin/main",
        &shared.to_string(),
    ]);
    let risks = |name: &str| f.repo().risks(&add_to(&f, name, None)).unwrap();
    assert_eq!(risks("HEAD"), []);
    assert_eq!(risks("HEAD~1"), [Risk::RewritesShared { count: 1 }]);
    assert_eq!(risks("HEAD~2"), [Risk::RewritesShared { count: 2 }]);
}

#[test]
fn files_that_are_staged_as_deleted_or_renamed_can_be_chosen() {
    let f = line();
    f.git(["rm", "--quiet", "one.txt"]);
    done(&f, &add_to(&f, "HEAD~1", Some(&["one.txt"])));
    assert_eq!(files_of(&f, "HEAD~1"), "two\n\none.txt\ntwo.txt");
    f.git(["mv", "three.txt", "drei.txt"]);
    done(&f, &add_to(&f, "HEAD", Some(&["three.txt", "drei.txt"])));
    assert_eq!(files_of(&f, "HEAD"), "three\n\ndrei.txt");
    assert_eq!(f.git(["status", "--porcelain"]), "");
}
