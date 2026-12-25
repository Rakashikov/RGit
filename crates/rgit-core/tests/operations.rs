//! Runs operations on real repositories and takes them back.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod common;

use common::Fixture;
use rgit_core::{
    Error, GitCommand, Journal, Link, Moving, ObjectId, On, Operation, Outcome, Portion, ResetMode,
    Risk, Share, Suggestion, Verdict, Watch, WorktreeFrom,
};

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
fn every_change_of_names_can_be_undone_and_redone() {
    let f = forked();
    let (base, main, side) = (f.id("main~1"), f.id("main"), f.id("side"));
    let beside = tempfile::tempdir().unwrap();
    there_and_back(
        &f,
        &[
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
            Operation::AddWorktree {
                path: beside.path().join("there").to_string_lossy().into_owned(),
                branch: "elsewhere".into(),
                from: WorktreeFrom::New(base),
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
        ],
    );
}

#[test]
fn every_move_of_the_branch_can_be_undone_and_redone() {
    let f = forked();
    let base = f.id("main~1");
    f.git(["branch", "here", "main"]);
    f.git(["switch", "side"]);
    f.git(["rebase", "main"]);
    there_and_back(
        &f,
        &[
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
            Operation::Reset {
                to: base,
                mode: ResetMode::Mixed,
            },
        ],
    );
}

#[test]
fn every_change_of_a_stack_can_be_undone_and_redone() {
    let f = forked();
    let (base, main, side) = (f.id("main~1"), f.id("main"), f.id("side"));
    let link = |on| Link {
        branch: "side".into(),
        on,
    };
    there_and_back(
        &f,
        &[
            Operation::Switch {
                branch: "side".into(),
            },
            Operation::Link {
                links: vec![link(Some(On {
                    parent: "main".into(),
                    base,
                }))],
            },
            Operation::Restack {
                onto: main,
                floors: vec![Moving {
                    branch: "side".into(),
                    was: side,
                    from: None,
                    commits: vec![side],
                }],
                links: Vec::new(),
            },
            Operation::StackBranch {
                name: "top".into(),
                on: "main".into(),
                at: main,
                links: Vec::new(),
            },
            Operation::Tidy {
                gone: vec!["top".into()],
                switch_to: Some("side".into()),
                links: Vec::new(),
                floors: Vec::new(),
            },
            Operation::Link {
                links: vec![link(None)],
            },
        ],
    );
}

#[test]
fn a_search_for_a_broken_commit_can_be_undone_and_redone() {
    let f = forked();
    f.git(["switch", "main"]);
    for name in ["c1", "c2", "c3", "c4", "c5"] {
        f.write(name, name);
        f.git(["add", "."]);
        f.git(["commit", "-m", name]);
    }
    f.write("notes.log", "mine");
    let (working, broken) = (f.id("main~5"), f.id("main"));
    let middle = f.id("main~2");
    there_and_back(
        &f,
        &[
            Operation::Ignore {
                patterns: vec!["*.log".into()],
            },
            Operation::StartBisect { working, broken },
            Operation::Judge {
                commit: middle,
                verdict: Verdict::Working,
            },
            Operation::EndBisect,
        ],
    );
}

#[test]
fn every_new_way_to_change_files_can_be_undone_and_redone() {
    let f = forked();
    f.git(["switch", "main"]);
    f.write("code.txt", "one\ntwo\nthree\n");
    f.git(["add", "."]);
    f.git(["commit", "-m", "code"]);
    let head = f.id("HEAD");
    f.write("code.txt", "one\ntwo\nTHREE\n");
    f.write("new.txt", "new\n");
    f.git(["add", "."]);
    let whole = |path: &str| Share {
        path: path.into(),
        from: None,
        added: Vec::new(),
        removed: Vec::new(),
        seen: 0,
    };
    let portion = |message: &str, path| Portion {
        message: message.into(),
        shares: vec![whole(path)],
    };
    there_and_back(
        &f,
        &[
            Operation::Suggest(Suggestion {
                path: "code.txt".into(),
                head,
                first: 1,
                last: 1,
                text: Some("ONE".into()),
            }),
            Operation::Stage {
                paths: vec!["code.txt".into()],
            },
            Operation::BringBack {
                paths: vec!["base.txt".into()],
                tree: head_tree_with(&f, "base.txt", "older"),
            },
            Operation::Discard {
                paths: vec!["base.txt".into()],
            },
            Operation::Split {
                portions: vec![portion("first", "new.txt"), portion("second", "code.txt")],
            },
        ],
    );
}

/// A tree in which this file has another content.
fn head_tree_with(f: &Fixture, path: &str, text: &str) -> ObjectId {
    let was = f.read(path);
    f.write(path, text);
    let kept = f.git(["stash", "create"]);
    f.write(path, &was);
    f.git(["add", path]);
    f.id(&format!("{kept}^{{tree}}"))
}

/// `here` is where `main` is, so the first merge finds nothing to do.
fn has_idle(operations: &[Operation]) -> bool {
    let is_merge = |operation: &Operation| matches!(operation, Operation::Merge { .. });
    operations.iter().any(is_merge)
}

/// Does all of it, and then goes back and forth twice.
fn there_and_back(f: &Fixture, operations: &[Operation]) {
    let mut journal = Journal::default();
    let mut states = vec![f.state()];
    for operation in operations {
        // Merging what is already there moves nothing, so there is nothing to undo.
        if matches!(
            f.repo().perform(operation).map(|outcome| match outcome {
                Outcome::Done(Some(step)) => {
                    journal.record(*step);
                    true
                }
                Outcome::Done(None) => false,
                Outcome::Paused { said, .. } => panic!("{said}"),
                Outcome::Failed { error, .. } => panic!("{error}"),
            }),
            Ok(true)
        ) {
            states.push(f.state());
        }
    }
    assert_eq!(
        states.len(),
        operations.len() + usize::from(!has_idle(operations)),
        "only the merge of what is there already does nothing"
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
fn a_push_publishes_the_branch() {
    let server = tempfile::tempdir().unwrap();
    GitCommand::new(["init", "--bare", "-b", "main"])
        .run(server.path())
        .unwrap();
    let f = forked();
    f.git(["remote", "add", "origin", server.path().to_str().unwrap()]);
    let push = Operation::push("origin", "main");
    assert!(matches!(
        f.repo().perform(&push).unwrap(),
        Outcome::Done(Some(_))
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
            Risk::DiscardsChanges { files: 1 }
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

#[test]
fn a_reset_that_keeps_the_changes_is_undone_and_redone() {
    for mode in [ResetMode::Soft, ResetMode::Mixed] {
        let f = Fixture::new();
        f.commit("a");
        let first = f.id("HEAD");
        f.write("a.txt", "changed");
        f.git(["commit", "--all", "-m", "b"]);
        let second = f.id("HEAD");
        f.write("a.txt", "in work");
        let before = f.state();
        let mut journal = Journal::default();
        perform(&f, &mut journal, &Operation::Reset { to: first, mode });
        let after = f.state();
        f.repo().revert(journal.next_undo().unwrap()).unwrap();
        journal.undone();
        assert_eq!(f.id("HEAD"), second);
        assert_eq!(f.state(), before, "{mode:?}");
        f.repo().revert(journal.next_redo().unwrap()).unwrap();
        assert_eq!(f.state(), after, "{mode:?}");
        assert_eq!(f.read("a.txt"), "in work");
    }
}

#[test]
fn a_fetch_with_new_tags_is_no_step_and_spoils_none() {
    let server = Fixture::new();
    server.commit("base");
    let f = Fixture::new();
    f.git(["remote", "add", "origin", server.path().to_str().unwrap()]);
    f.git(["fetch", "origin"]);
    f.git(["reset", "--hard", "origin/main"]);
    f.git(["branch", "--set-upstream-to=origin/main"]);
    let mut journal = Journal::default();
    let here = f.id("HEAD");
    let new_branch = Operation::CreateBranch {
        name: "mine".into(),
        at: here,
        switch: false,
    };
    perform(&f, &mut journal, &new_branch);

    server.commit("next");
    server.git(["tag", "v1"]);
    let fetched = f.repo().perform(&Operation::Fetch).unwrap();
    assert!(matches!(fetched, Outcome::Done(None)), "{fetched:?}");
    assert_eq!(f.git(["tag"]), "v1");
    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    journal.undone();
    assert_eq!(f.git(["branch", "--list", "mine"]), "");

    // Taking a pull back leaves the tags that came with it.
    server.commit("last");
    server.git(["tag", "v2"]);
    perform(&f, &mut journal, &Operation::Pull { rebase: false });
    assert_eq!(f.id("HEAD"), server.id("HEAD"));
    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    assert_eq!(f.id("HEAD"), here);
    assert_eq!(f.git(["tag"]), "v1\nv2");
}

#[test]
fn undo_removes_a_branch_with_its_settings() {
    let server = Fixture::new();
    server.commit("base");
    let f = Fixture::new();
    f.git(["remote", "add", "origin", server.path().to_str().unwrap()]);
    f.git(["fetch", "origin"]);
    f.git(["switch", "-c", "work", "--no-track", "origin/main"]);
    server.git(["branch", "topic"]);
    f.git(["fetch", "origin"]);
    let mut journal = Journal::default();
    let track = Operation::Track {
        remote_branch: "origin/topic".into(),
    };
    perform(&f, &mut journal, &track);
    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    assert!(!f.read(".git/config").contains("topic"));
}

#[test]
fn a_remote_with_two_addresses_is_one_remote() {
    let f = Fixture::new();
    f.git(["remote", "add", "origin", "one"]);
    f.git(["remote", "set-url", "--add", "origin", "two"]);
    let remotes = f.repo().remotes().unwrap();
    assert_eq!(remotes, [("origin".to_owned(), "one".to_owned())]);
}

#[test]
fn a_fetch_tells_how_far_it_is_and_what_has_come() {
    let server = Fixture::new();
    server.commit("base");
    let f = Fixture::new();
    f.git(["remote", "add", "origin", server.path().to_str().unwrap()]);
    let fetch = || {
        let watch = Watch::default();
        f.repo().perform_watched(&Operation::Fetch, &watch).unwrap();
        watch
    };
    let first = fetch();
    assert_eq!(first.news().changed, ["origin/main"]);
    assert!(first.headway().is_some());
    assert!(fetch().news().is_empty());

    server.commit("more");
    server.git(["branch", "topic"]);
    assert_eq!(fetch().news().changed, ["origin/main", "origin/topic"]);
    server.git(["branch", "-D", "topic"]);
    assert_eq!(fetch().news().gone, ["origin/topic"]);
}

#[test]
fn a_push_that_hangs_can_be_stopped() {
    let server = tempfile::tempdir().unwrap();
    GitCommand::new(["init", "--bare", "-b", "main"])
        .run(server.path())
        .unwrap();
    let f = forked();
    f.git(["remote", "add", "origin", server.path().to_str().unwrap()]);
    let started = f.path().join("started");
    f.write(
        ".git/hooks/pre-push",
        "#!/bin/sh\necho > started\nsleep 20\n",
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let hook = f.path().join(".git/hooks/pre-push");
        std::fs::set_permissions(hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let watch = Watch::default();
    let began = std::time::Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !started.exists() && began.elapsed().as_secs() < 30 {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            watch.stop();
        });
        let push = Operation::push("origin", "main");
        let result = f.repo().perform_watched(&push, &watch);
        assert!(matches!(result, Err(Error::Stopped)), "{result:?}");
    });
    assert!(began.elapsed().as_secs() < 15);
    let there = GitCommand::new(["for-each-ref"]).run(server.path());
    assert!(there.unwrap().is_empty());
}
