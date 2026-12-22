//! Runs operations on real repositories and takes them back.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod common;

use common::Fixture;
use rgit_core::{Error, GitCommand, Journal, Operation, Outcome, ResetMode, Risk};

fn perform(f: &Fixture, journal: &mut Journal, operation: &Operation) {
    match f.repo().perform(operation).unwrap() {
        Outcome::Done(Some(step)) => journal.record(*step),
        other => panic!("{operation:?}: {other:?}"),
    }
}

/// main: base, main     side: base, side
fn forked() -> Fixture {
    let f = Fixture::new();
    f.commit("base");
    f.git(["switch", "-c", "side"]);
    f.commit("side");
    f.git(["switch", "main"]);
    f.commit("main");
    f
}

#[test]
fn every_local_operation_can_be_undone_and_redone() {
    let f = forked();
    let (base, main, side) = (f.id("main~1"), f.id("main"), f.id("side"));
    let operations = [
        Operation::Switch {
            branch: "side".into(),
        },
        Operation::CreateBranch {
            name: "here".into(),
            at: main,
            switch: false,
        },
        Operation::CreateBranch {
            name: "there".into(),
            at: base,
            switch: true,
        },
        Operation::RenameBranch {
            from: "there".into(),
            to: "renamed".into(),
        },
        Operation::CreateTag {
            name: "v1".into(),
            at: base,
            message: Some("first".into()),
        },
        Operation::DeleteTag { name: "v1".into() },
        Operation::DeleteBranch {
            name: "side".into(),
        },
        Operation::CherryPick {
            commit: side,
            is_merge: false,
        },
        Operation::Revert {
            commit: base,
            is_merge: false,
        },
        Operation::Rebase {
            onto: "main".into(),
        },
        Operation::Checkout { commit: base },
        Operation::Switch {
            branch: "main".into(),
        },
        Operation::Merge {
            branch: "here".into(),
        },
        Operation::Reset {
            to: base,
            mode: ResetMode::Hard,
        },
        Operation::Merge {
            branch: "here".into(),
        },
    ];
    let mut journal = Journal::default();
    let mut states = vec![f.state()];
    for operation in &operations {
        // Merging what is already there moves nothing, so there is nothing to undo.
        if matches!(
            f.repo().perform(operation).map(|outcome| match outcome {
                Outcome::Done(Some(step)) => {
                    journal.record(*step);
                    true
                }
                Outcome::Done(None) => false,
                Outcome::Paused { said, .. } => panic!("{said}"),
            }),
            Ok(true)
        ) {
            states.push(f.state());
        }
    }
    assert_eq!(
        states.len(),
        operations.len(),
        "one merge is expected to do nothing"
    );

    for round in 0..2 {
        for state in states.iter().rev().skip(1) {
            let title = journal.next_undo().unwrap().title().to_owned();
            f.repo().revert(journal.next_undo().unwrap()).unwrap();
            journal.undone();
            assert_eq!(&f.state(), state, "round {round}, undo of {title}");
        }
        assert!(journal.next_undo().is_none());
        for state in states.iter().skip(1) {
            let title = journal.next_redo().unwrap().title().to_owned();
            f.repo().revert(journal.next_redo().unwrap()).unwrap();
            journal.redone();
            assert_eq!(&f.state(), state, "round {round}, redo of {title}");
        }
        assert!(journal.next_redo().is_none());
    }
}

#[test]
fn undoing_a_commit_brings_its_changes_back_staged() {
    let f = forked();
    f.write("work.txt", "work");
    f.git(["add", "work.txt"]);
    let before = f.state();
    let mut journal = Journal::default();
    let message = "Работа\n\nс 'кавычками' и \"ещё\"";
    perform(
        &f,
        &mut journal,
        &Operation::Commit {
            message: message.into(),
            amend: false,
            all: false,
        },
    );
    assert_eq!(f.git(["log", "-1", "--format=%B"]), message);

    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    assert_eq!(f.state(), before);
}

#[test]
fn undoing_a_merge_leaves_uncommitted_work_alone() {
    let f = forked();
    let mut journal = Journal::default();
    perform(
        &f,
        &mut journal,
        &Operation::Merge {
            branch: "side".into(),
        },
    );
    f.write("main.txt", "not committed yet");
    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    assert_eq!(f.read("main.txt"), "not committed yet");
    assert!(!f.path().join("side.txt").exists());
}

#[test]
fn undo_refuses_when_the_repository_has_moved_on() {
    let f = forked();
    let mut journal = Journal::default();
    perform(
        &f,
        &mut journal,
        &Operation::DeleteBranch {
            name: "side".into(),
        },
    );
    f.commit("made in a terminal");
    let before = f.state();
    let error = f.repo().revert(journal.next_undo().unwrap()).unwrap_err();
    assert!(matches!(error, Error::Outdated));
    assert_eq!(f.state(), before);
}

#[test]
fn a_restored_branch_remembers_its_upstream() {
    let server = Fixture::new();
    server.commit("one");
    let f = Fixture::new();
    f.git(["remote", "add", "origin", server.path().to_str().unwrap()]);
    f.git(["fetch", "origin"]);
    f.git(["reset", "--hard", "origin/main"]);
    f.git(["branch", "topic", "--track", "origin/main"]);
    let mut journal = Journal::default();
    perform(
        &f,
        &mut journal,
        &Operation::DeleteBranch {
            name: "topic".into(),
        },
    );
    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    assert_eq!(
        f.git(["rev-parse", "--abbrev-ref", "topic@{upstream}"]),
        "origin/main"
    );
}

#[test]
fn a_conflict_pauses_the_merge_and_is_not_an_error() {
    let f = Fixture::new();
    f.commit("file");
    f.git(["switch", "-c", "side"]);
    f.write("file.txt", "side");
    f.git(["commit", "-am", "side"]);
    f.git(["switch", "main"]);
    f.write("file.txt", "main");
    f.git(["commit", "-am", "main"]);
    let outcome = f
        .repo()
        .perform(&Operation::Merge {
            branch: "side".into(),
        })
        .unwrap();
    let Outcome::Paused { said, .. } = outcome else {
        panic!("{outcome:?}")
    };
    assert!(said.contains("file.txt"), "{said}");
}

#[test]
fn a_push_publishes_the_branch_and_leaves_nothing_to_undo() {
    let server = tempfile::tempdir().unwrap();
    GitCommand::new(["init", "--bare", "-b", "main"])
        .run(server.path())
        .unwrap();
    let f = forked();
    f.git(["remote", "add", "origin", server.path().to_str().unwrap()]);
    let push = Operation::push("origin", "main");
    assert!(matches!(
        f.repo().perform(&push).unwrap(),
        Outcome::Done(None)
    ));
    assert_eq!(f.id("origin/main"), f.id("main"));

    f.git(["commit", "--amend", "-m", "again"]);
    let force = Operation::Push {
        remote: "origin".into(),
        branch: "main".into(),
        to: "main".into(),
        force: true,
        tags: false,
    };
    assert_eq!(
        f.repo().risks(&force).unwrap(),
        [Risk::OverwritesRemote { count: 1 }]
    );

    f.git(["tag", "v1"]);
    let elsewhere = Operation::Push {
        remote: "origin".into(),
        branch: "main".into(),
        to: "review/main".into(),
        force: false,
        tags: true,
    };
    f.repo().perform(&elsewhere).unwrap();
    assert_eq!(f.id("origin/review/main"), f.id("main"));
    let tags = GitCommand::new(["tag"]).run(server.path()).unwrap();
    assert_eq!(String::from_utf8(tags).unwrap().trim(), "v1");
}

#[test]
fn risks_name_exactly_what_would_be_lost() {
    let f = forked();
    let repo = f.repo();
    let delete = Operation::DeleteBranch {
        name: "side".into(),
    };
    assert_eq!(
        repo.risks(&delete).unwrap(),
        [Risk::LosesCommits { count: 1 }]
    );
    f.git(["tag", "keep", "side"]);
    assert!(repo.risks(&delete).unwrap().is_empty());

    f.write("main.txt", "changed");
    f.write("untracked.txt", "stays");
    let reset = |mode| Operation::Reset {
        to: f.id("main~1"),
        mode,
    };
    assert_eq!(
        repo.risks(&reset(ResetMode::Hard)).unwrap(),
        [
            Risk::LosesCommits { count: 1 },
            Risk::LosesChanges { files: 1 }
        ]
    );
    assert_eq!(
        repo.risks(&reset(ResetMode::Soft)).unwrap(),
        [Risk::LosesCommits { count: 1 }]
    );
}

#[test]
fn a_name_from_a_hostile_repository_never_becomes_an_option() {
    let f = forked();
    let merge = Operation::Merge {
        branch: "--upload-pack=evil".into(),
    };
    assert!(matches!(
        f.repo().perform(&merge),
        Err(Error::UnsafeName(_))
    ));
}

#[test]
fn a_refusal_carries_the_words_of_git() {
    let f = forked();
    let error = f
        .repo()
        .perform(&Operation::Switch {
            branch: "missing".into(),
        })
        .unwrap_err();
    let Error::Command { command, said } = error else {
        panic!("{error:?}")
    };
    assert_eq!(command, "git switch --no-guess missing");
    assert!(said.contains("missing"), "{said}");
}
