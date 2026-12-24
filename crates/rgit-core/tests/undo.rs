//! Whatever can be done can be taken back, completely.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod common;

use std::path::Path;

use common::Fixture;
use rgit_core::{
    Choice, Error, GitCommand, Journal, Operation, Outcome, Progress, ResetMode, Side, Stop, Typed,
};

/// Everything there is: names, stashes, settings, the index with its conflicts, a merge in
/// progress, and every file with its content.
fn whole(f: &Fixture) -> String {
    let mut all = vec![
        std::fs::read_to_string(f.path().join(".git/HEAD")).unwrap(),
        f.git([
            "for-each-ref",
            "--format=%(refname) %(objectname) %(symref)",
        ]),
        f.git(["stash", "list", "--format=%H %gs %gd", "--date=unix"]),
        f.git(["config", "--local", "--list"]),
        f.git(["ls-files", "--stage"]),
        f.git(["status", "--porcelain=v2", "--untracked-files=all"]),
        format!("{:?}", f.repo().progress()),
    ];
    files(f.path(), &mut all);
    all.join("\n")
}

fn files(dir: &Path, all: &mut Vec<String>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if !path.ends_with(".git") {
                files(&path, all);
            }
        } else {
            let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
            all.push(format!("{}: {text}", path.display()));
        }
    }
}

fn perform(f: &Fixture, journal: &mut Journal, operation: &Operation) {
    match f.repo().perform(operation).unwrap() {
        Outcome::Done(Some(step))
        | Outcome::Paused {
            step: Some(step), ..
        } => journal.record(*step),
        other => panic!("{operation:?}: {other:?}"),
    }
}

fn undo(f: &Fixture, journal: &mut Journal) {
    let step = journal.next_undo().unwrap();
    f.repo()
        .revert(step)
        .unwrap_or_else(|error| panic!("undo of {}: {error}", step.title()));
    journal.undone();
}

fn redo(f: &Fixture, journal: &mut Journal) {
    let step = journal.next_redo().unwrap();
    f.repo()
        .revert(step)
        .unwrap_or_else(|error| panic!("redo of {}: {error}", step.title()));
    journal.redone();
}

/// Does all of it, and then goes back and forth twice. Every state has to be the same each time.
fn there_and_back(f: &Fixture, operations: &[Operation]) {
    let mut journal = Journal::default();
    let mut states = vec![whole(f)];
    for operation in operations {
        perform(f, &mut journal, operation);
        states.push(whole(f));
    }
    for _ in 0..2 {
        for state in states.iter().rev().skip(1) {
            let title = journal.next_undo().unwrap().title().to_owned();
            undo(f, &mut journal);
            assert_eq!(&whole(f), state, "undo of {title}");
        }
        for state in states.iter().skip(1) {
            let title = journal.next_redo().unwrap().title().to_owned();
            redo(f, &mut journal);
            assert_eq!(&whole(f), state, "redo of {title}");
        }
    }
}

/// A file that is staged and edited again, a deleted one, and a new one in a folder.
fn at_work() -> Fixture {
    let f = Fixture::new();
    f.commit("one");
    f.commit("two");
    f.commit("three");
    f.write("one.txt", "staged");
    f.git(["add", "."]);
    f.write("one.txt", "staged, and more");
    std::fs::remove_file(f.path().join("two.txt")).unwrap();
    std::fs::create_dir(f.path().join("папка")).unwrap();
    f.write("папка/new file", "never committed");
    f
}

/// `main` and `side` disagree about `file`, and there is a new file beside it.
fn in_two_minds() -> Fixture {
    let f = Fixture::new();
    f.write("file", "1\n2\n3\n");
    f.commit("base");
    f.git(["switch", "-c", "side"]);
    f.write("file", "1\ntheirs\n3\n");
    f.commit("side");
    f.git(["switch", "main"]);
    f.write("file", "1\nours\n3\n");
    f.commit("main");
    f.write("beside", "in work");
    f
}

fn settle(f: &Fixture, side: Side) -> Operation {
    Operation::Settle {
        path: "file".into(),
        seen: f.repo().conflicts("file").unwrap().seen,
        choices: vec![Choice::Take(side)],
    }
}

#[test]
fn a_reset_that_throws_everything_away() {
    for mode in [ResetMode::Hard, ResetMode::Mixed, ResetMode::Soft] {
        let f = at_work();
        let to = f.id("HEAD~2");
        there_and_back(&f, &[Operation::Reset { to, mode }]);
    }
}

#[test]
fn work_after_a_reset_is_not_lost_by_its_undo() {
    let f = at_work();
    let mut journal = Journal::default();
    let to = f.id("HEAD~1");
    let mode = ResetMode::Hard;
    perform(&f, &mut journal, &Operation::Reset { to, mode });
    // A file the reset did not touch may change meanwhile.
    f.write("later", "since then");
    undo(&f, &mut journal);
    assert_eq!(f.read("later"), "since then");
    assert_eq!(f.read("папка/new file"), "never committed");
    assert_eq!(f.read("one.txt"), "staged, and more");

    redo(&f, &mut journal);
    f.write("one.txt", "newer work");
    let before = whole(&f);
    let error = f.repo().revert(journal.next_undo().unwrap()).unwrap_err();
    assert!(matches!(error, Error::Outdated));
    assert_eq!(whole(&f), before, "a refused undo changes nothing");
}

#[test]
fn stashes_in_every_way() {
    let f = at_work();
    let message = || "Half done: 'это'".to_owned();
    there_and_back(&f, &[Operation::Stash { message: message() }]);
    let id = f.repo().stashes().unwrap()[0].id;
    let (index, drop) = (0, true);
    there_and_back(&f, &[Operation::ApplyStash { index, id, drop }]);

    // One from the middle comes back into the middle, with its date.
    f.git(["reset", "--hard"]);
    for name in ["a", "b", "c"] {
        f.write(name, name);
        let message = name.to_owned();
        f.repo().perform(&Operation::Stash { message }).unwrap();
    }
    let id = f.repo().stashes().unwrap()[1].id;
    there_and_back(&f, &[Operation::DropStash { index: 1, id }]);

    // And one that was deleted before comes back at the top.
    f.git(["stash", "drop", "-q", "stash@{1}"]);
    let message = "On main: b".to_owned();
    there_and_back(&f, &[Operation::StoreStash { id, message }]);
}

#[test]
fn a_stash_that_leaves_conflicts() {
    let f = in_two_minds();
    f.write("file", "1\nin work\n3\n");
    f.git(["stash"]);
    f.git(["reset", "--hard", "side"]);
    let id = f.repo().stashes().unwrap()[0].id;
    let (index, drop) = (0, true);
    there_and_back(
        &f,
        &[
            Operation::ApplyStash { index, id, drop },
            Operation::Discard {
                paths: vec!["file".into()],
            },
        ],
    );
}

#[test]
fn every_step_within_a_merge() {
    let f = in_two_minds();
    let merge = Operation::Merge {
        branch: "side".into(),
    };
    let reopen = Operation::Reopen {
        path: "file".into(),
    };
    let take = Operation::TakeSide {
        path: "file".into(),
        side: Side::Theirs,
        is_deleted: false,
    };
    let abort = Operation::Abort(Progress::Merge);
    // What the first answer refers to is only known once the conflict is there.
    f.repo().perform(&merge).unwrap();
    let settle = settle(&f, Side::Ours);
    f.repo().perform(&abort).unwrap();
    there_and_back(&f, &[merge, settle, reopen, take, abort]);
}

#[test]
fn a_finished_merge_is_one_step() {
    let f = in_two_minds();
    let before = whole(&f);
    let mut journal = Journal::default();
    let merge = Operation::Merge {
        branch: "side".into(),
    };
    perform(&f, &mut journal, &merge);
    assert_eq!(journal.unfinished(), Some("Merge side"));
    let answer = settle(&f, Side::Theirs);
    perform(&f, &mut journal, &answer);
    let paths = vec!["beside".into()];
    perform(&f, &mut journal, &Operation::Stage { paths });
    let commit = Operation::Commit {
        message: "Together".into(),
        amend: false,
        all: false,
    };
    perform(&f, &mut journal, &commit);
    let after = whole(&f);
    assert_eq!(journal.undoable().count(), 1);
    assert_eq!(journal.next_undo().unwrap().title(), "Merge side");
    assert_eq!(journal.unfinished(), None);
    undo(&f, &mut journal);
    assert_eq!(whole(&f), before);
    redo(&f, &mut journal);
    assert_eq!(whole(&f), after);
}

#[test]
fn a_rebase_is_aborted_and_taken_up_again() {
    let f = in_two_minds();
    let mut journal = Journal::default();
    let rebase = Operation::Rebase {
        onto: "side".into(),
    };
    perform(&f, &mut journal, &rebase);
    let paused = whole(&f);
    perform(&f, &mut journal, &Operation::Abort(Progress::Rebase));
    undo(&f, &mut journal);
    assert_eq!(whole(&f), paused);
    // It is a real rebase again: it can go on to its end.
    let answer = settle(&f, Side::Theirs);
    perform(&f, &mut journal, &answer);
    perform(&f, &mut journal, &Operation::Continue(Progress::Rebase));
    assert_eq!(f.repo().progress(), None);
    assert_eq!(f.git(["rev-parse", "HEAD~1"]), f.git(["rev-parse", "side"]));
    assert_eq!(journal.undoable().count(), 1);
    undo(&f, &mut journal);
    assert_eq!(f.git(["log", "-1", "--format=%s"]), "main");
}

#[test]
fn the_very_first_commit() {
    let f = Fixture::new();
    f.write("first", "text");
    f.git(["add", "."]);
    let commit = Operation::Commit {
        message: "first".into(),
        amend: false,
        all: false,
    };
    there_and_back(&f, &[commit]);
}

#[test]
fn the_author_of_a_repository() {
    let f = Fixture::new();
    f.commit("one");
    let author = |name: &str, email: &str| Operation::SetAuthor {
        name: name.into(),
        email: email.into(),
    };
    there_and_back(
        &f,
        &[
            author("Ada at Work", "ada@work.example"),
            author("Ada", "ada@home.example"),
            Operation::UnsetAuthor {
                name: true,
                email: true,
            },
        ],
    );
}

fn server() -> tempfile::TempDir {
    let server = tempfile::tempdir().unwrap();
    GitCommand::new(["init", "--bare", "-b", "main"])
        .run(server.path())
        .unwrap();
    GitCommand::new(["config", "receive.denyDeleteCurrent", "ignore"])
        .run(server.path())
        .unwrap();
    server
}

fn on(server: &tempfile::TempDir) -> String {
    let command = GitCommand::new(["for-each-ref", "--format=%(refname) %(objectname)"]);
    String::from_utf8(command.run(server.path()).unwrap()).unwrap()
}

#[test]
fn remotes_with_their_branches() {
    let server = server();
    let f = Fixture::new();
    f.commit("one");
    let url = server.path().to_str().unwrap().to_owned();
    f.git(["push", &url, "main"]);
    let name = || "origin".to_owned();
    there_and_back(&f, &[Operation::AddRemote { name: name(), url }]);
    f.git(["branch", "--set-upstream-to=origin/main"]);
    // A clone has it, and a newer Git also makes it with a fetch.
    f.git(["remote", "set-head", "origin", "main"]);
    let head = f.path().join(".git/refs/remotes/origin/HEAD");
    assert!(head.exists());
    there_and_back(&f, &[Operation::RemoveRemote { name: name() }]);
    assert!(!head.exists(), "it would lead to a branch that is gone");
}

#[test]
fn a_push_is_taken_back_on_the_server() {
    let server = server();
    let f = Fixture::new();
    f.commit("one");
    f.git(["remote", "add", "origin", server.path().to_str().unwrap()]);
    let mut journal = Journal::default();
    let mut states = vec![(whole(&f), on(&server))];
    let mut run = |f: &Fixture, operation: &Operation| {
        perform(f, &mut journal, operation);
        states.push((whole(f), on(&server)));
    };
    run(&f, &Operation::push("origin", "main"));
    f.git(["tag", "v1"]);
    run(
        &f,
        &Operation::PushTag {
            remote: "origin".into(),
            name: "v1".into(),
        },
    );
    f.git(["tag", "-d", "v1"]);
    run(
        &f,
        &Operation::DeleteRemoteBranch {
            remote: "origin".into(),
            branch: "main".into(),
        },
    );
    let step = journal.next_undo().unwrap();
    assert_eq!(step.on_server(), ["origin/main is created again."]);
    for (_, there) in states.iter().rev().skip(1) {
        undo(&f, &mut journal);
        assert_eq!(&on(&server), there);
    }
    assert_eq!(whole(&f), states[0].0, "the branch follows nothing again");
    redo(&f, &mut journal);
    assert_eq!(on(&server), states[1].1);

    // Somebody else has pushed in between. Their work must stay.
    let other = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let command = GitCommand::new(args.iter().copied());
        command.run(other.path()).unwrap();
    };
    run(&["clone", server.path().to_str().unwrap(), "."]);
    run(&[
        "-c",
        "user.name=B",
        "-c",
        "user.email=b@example.com",
        "commit",
        "--allow-empty",
        "-m",
        "theirs",
    ]);
    run(&["push"]);
    let there = on(&server);
    assert!(f.repo().revert(journal.next_undo().unwrap()).is_err());
    assert_eq!(on(&server), there);

    // What was pushed is left alone, and the steps before it can be undone.
    journal.forget_next();
    assert!(journal.next_undo().is_none());
}

#[test]
fn a_forced_push_brings_back_what_it_has_replaced() {
    let server = server();
    let f = Fixture::new();
    f.commit("one");
    f.commit("two");
    f.git(["remote", "add", "origin", server.path().to_str().unwrap()]);
    f.git(["push", "origin", "main"]);
    let before = on(&server);
    f.git(["commit", "--amend", "-m", "other"]);
    let push = Operation::Push {
        remote: "origin".into(),
        branch: "main".into(),
        to: "main".into(),
        force: true,
        tags: false,
    };
    let mut journal = Journal::default();
    perform(&f, &mut journal, &push);
    assert_ne!(on(&server), before);
    undo(&f, &mut journal);
    assert_eq!(on(&server), before);
}

/// Types every line into a repository of its own, and takes back what it has done.
fn typed_and_taken_back(lines: &[&str]) {
    for line in lines {
        let f = at_work();
        let before = whole(&f);
        let typed = Typed::parse(line).unwrap();
        let answer = f.repo().type_in(&typed, 80, &Stop::default(), &mut |_| ());
        // Git refuses to leave a file that was edited. Then there is nothing to undo.
        if answer.is_success() {
            assert_ne!(whole(&f), before, "{line}");
            assert_eq!(answer.steps.len(), 1, "{line}");
            f.repo().revert(&answer.steps[0]).unwrap();
        }
        assert_eq!(whole(&f), before, "{line}");
    }
}

#[test]
fn typed_commands_that_destroy() {
    typed_and_taken_back(&[
        "reset --hard HEAD~1",
        "clean -fd",
        "checkout -- one.txt",
        "restore --staged --worktree .",
    ]);
}

#[test]
fn typed_commands_that_put_work_away() {
    typed_and_taken_back(&["rm -f one.txt", "stash", "stash -u", "mv three.txt moved"]);
}

#[test]
fn typed_commands_that_change_little() {
    typed_and_taken_back(&[
        "add .",
        "config user.nick x",
        "tag here",
        "branch -m other",
        "checkout --detach HEAD~1",
    ]);
}

#[test]
fn the_journal_is_kept_with_the_repository() {
    let f = at_work();
    let states = whole(&f);
    let mut journal = Journal::default();
    let message = "x".to_owned();
    perform(&f, &mut journal, &Operation::Stash { message });
    let paths = vec!["new".into()];
    f.write("new", "new");
    perform(&f, &mut journal, &Operation::Stage { paths });
    f.repo().keep_journal(&journal).unwrap();

    let mut journal = f.repo().journal();
    let titles = journal.undoable().map(|step| step.title());
    assert_eq!(titles.collect::<Vec<_>>(), ["Include new", "Stash changes"]);
    undo(&f, &mut journal);
    std::fs::remove_file(f.path().join("new")).unwrap();
    undo(&f, &mut journal);
    assert_eq!(whole(&f), states);
    f.repo().keep_journal(&journal).unwrap();
    assert!(f.repo().journal().next_redo().is_some());

    // Something else has moved a branch: these steps lead nowhere any more.
    f.git(["commit", "--allow-empty", "-m", "elsewhere"]);
    assert!(f.repo().journal().next_redo().is_none());
    std::fs::write(f.path().join(".git/rgit/undo.json"), "broken").unwrap();
    assert!(f.repo().journal().next_undo().is_none());
}

#[test]
fn a_worktree_has_an_undo_of_its_own() {
    let f = Fixture::new();
    f.commit("one");
    f.commit("two");
    let dir = tempfile::tempdir().unwrap();
    let place = dir.path().join("tree");
    f.git(["worktree", "add", place.to_str().unwrap(), "-b", "there"]);
    std::fs::write(place.join("one.txt"), "in work").unwrap();
    let repo = rgit_core::Repo::discover(&place).unwrap();
    let here = whole(&f);
    let to = f.id("HEAD~1");
    let mode = ResetMode::Hard;
    let Outcome::Done(Some(step)) = repo.perform(&Operation::Reset { to, mode }).unwrap() else {
        panic!("a step was expected")
    };
    assert!(!place.join("two.txt").exists());
    repo.revert(&step).unwrap();
    assert_eq!(
        std::fs::read_to_string(place.join("one.txt")).unwrap(),
        "in work"
    );
    assert!(place.join("two.txt").exists());
    assert_eq!(whole(&f), here);
}

#[test]
fn an_alias_never_replaces_a_command_of_git() {
    let f = at_work();
    let before = whole(&f);
    f.git(["config", "alias.reset", "log"]);
    let with_alias = whole(&f);
    let typed = Typed::parse("reset --hard HEAD~1").unwrap();
    let answer = f.repo().type_in(&typed, 80, &Stop::default(), &mut |_| ());
    assert!(answer.is_success());
    assert_ne!(whole(&f), before);
    f.repo().revert(&answer.steps[0]).unwrap();
    assert_eq!(whole(&f), with_alias);
}

#[test]
fn a_commit_that_is_refused_leaves_the_staged_files_alone() {
    let f = at_work();
    let hook = f.path().join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let before = whole(&f);
    let commit = Operation::Commit {
        message: "all".into(),
        amend: false,
        all: true,
    };
    assert!(f.repo().perform(&commit).is_err());
    assert_eq!(whole(&f), before);
}

#[test]
fn a_push_without_its_tags_can_still_be_taken_back() {
    let server = server();
    let f = Fixture::new();
    f.commit("one");
    f.git(["tag", "v1"]);
    f.git(["remote", "add", "origin", server.path().to_str().unwrap()]);
    f.git(["push", "origin", "v1"]);
    let before = on(&server);
    f.commit("two");
    // The server knows another commit by this name.
    f.git(["tag", "--force", "v1"]);
    let push = Operation::Push {
        remote: "origin".into(),
        branch: "main".into(),
        to: "main".into(),
        force: false,
        tags: true,
    };
    let Outcome::Failed { step, .. } = f.repo().perform(&push).unwrap() else {
        panic!("the tag cannot be pushed");
    };
    assert_ne!(on(&server), before);
    f.repo().revert(&step).unwrap();
    assert_eq!(on(&server), before);
}
