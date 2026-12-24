//! The search for a broken commit, and files that Git should not see.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod common;

use common::Fixture;
use rgit_core::{Bisect, Error, Journal, ObjectId, Operation, Outcome, Verdict};

fn perform(f: &Fixture, journal: &mut Journal, operation: &Operation) {
    match f.repo().perform(operation).unwrap() {
        Outcome::Done(Some(step)) => journal.record(*step),
        other => panic!("{operation:?}: {other:?}"),
    }
}

fn undo(f: &Fixture, journal: &mut Journal) {
    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    journal.undone();
}

fn redo(f: &Fixture, journal: &mut Journal) {
    f.repo().revert(journal.next_redo().unwrap()).unwrap();
    journal.redone();
}

fn bisect(f: &Fixture) -> Bisect {
    f.repo().bisect().unwrap().unwrap()
}

/// Eight commits after the first. The third of them has broken it.
fn line() -> (Fixture, Vec<ObjectId>) {
    let f = Fixture::new();
    let ids = (0..9).map(|number| f.commit(&format!("c{number}")));
    let ids = ids.collect();
    (f, ids)
}

#[test]
fn the_broken_commit_is_found_and_every_answer_can_be_undone() {
    let (f, ids) = line();
    f.write("notes.txt", "mine");
    assert_eq!(f.repo().bisect().unwrap(), None);
    let mut journal = Journal::default();
    let start = Operation::StartBisect {
        working: ids[0],
        broken: ids[8],
    };
    let mut states = vec![(f.state(), None)];
    perform(&f, &mut journal, &start);
    assert_eq!(bisect(&f).suspects.len(), 8);
    assert_eq!(bisect(&f).steps(), 3);
    assert_eq!(bisect(&f).verdict(ids[8]), Some(Verdict::Broken));

    let mut asked = 0;
    while bisect(&f).found().is_none() {
        states.push((f.state(), Some(bisect(&f))));
        let commit = f.id("HEAD");
        let verdict = if ids[..3].contains(&commit) {
            Verdict::Working
        } else {
            Verdict::Broken
        };
        perform(&f, &mut journal, &Operation::Judge { commit, verdict });
        asked += 1;
        assert!(asked < 5);
    }
    assert_eq!(bisect(&f).found(), Some(ids[3]));
    states.push((f.state(), Some(bisect(&f))));
    perform(&f, &mut journal, &Operation::EndBisect);
    assert_eq!(f.repo().bisect().unwrap(), None);
    assert_eq!(f.state(), states[0].0);

    for (state, known) in states.iter().rev() {
        undo(&f, &mut journal);
        assert_eq!((&f.state(), &f.repo().bisect().unwrap()), (state, known));
    }
    for (state, known) in &states[1..] {
        redo(&f, &mut journal);
        assert_eq!((&f.state(), &f.repo().bisect().unwrap()), (state, known));
    }
    assert_eq!(f.read("notes.txt"), "mine");
    // Git agrees, and goes on from here.
    f.git(["bisect", "reset"]);
}

#[test]
fn a_search_ends_when_nothing_can_be_tried() {
    let f = Fixture::new();
    let ids: Vec<_> = (0..4)
        .map(|number| f.commit(&format!("c{number}")))
        .collect();
    let mut journal = Journal::default();
    let start = Operation::StartBisect {
        working: ids[0],
        broken: ids[3],
    };
    perform(&f, &mut journal, &start);
    let again = f.repo().perform(&start).unwrap_err();
    assert!(matches!(again, Error::Unfinished), "{again:?}");
    for commit in &ids[1..3] {
        assert!(!bisect(&f).is_stuck());
        let skip = Operation::Judge {
            commit: *commit,
            verdict: Verdict::Unknown,
        };
        perform(&f, &mut journal, &skip);
    }
    assert!(bisect(&f).is_stuck());
    assert_eq!(bisect(&f).found(), None);
}

#[test]
fn a_search_that_cannot_begin_leaves_nothing_behind() {
    let (f, ids) = line();
    // It is not in every commit, so Git would have to overwrite it.
    f.write("c8.txt", "changed");
    let before = f.state();
    let start = Operation::StartBisect {
        working: ids[0],
        broken: ids[8],
    };
    f.repo().perform(&start).unwrap_err();
    assert_eq!(f.state(), before);
    assert_eq!(f.repo().bisect().unwrap(), None);
}

#[test]
fn ignored_files_disappear_and_come_back() {
    for existing in [None, Some("*.log"), Some("*.log\r\nx\r\n")] {
        let f = Fixture::new();
        f.commit("base");
        if let Some(text) = existing {
            f.write(".gitignore", text);
            f.git(["add", "."]);
            f.git(["commit", "-m", "ignore"]);
        }
        f.write("ключ [1].txt", "secret");
        f.write("base.txt", "staged");
        f.git(["add", "base.txt"]);
        let before = f.state();
        let mut journal = Journal::default();
        let pattern = rgit_core::pattern_for("ключ [1].txt");
        let ignore = Operation::Ignore {
            patterns: vec![pattern.clone()],
        };
        perform(&f, &mut journal, &ignore);
        assert!(!f.state().contains("[1]"), "{}", f.state());
        let end = if existing.is_some_and(|text| text.contains('\r')) {
            "\r\n"
        } else {
            "\n"
        };
        assert!(f.read(".gitignore").ends_with(&format!("{pattern}{end}")));
        let after = f.state();
        // It is there already.
        assert!(matches!(
            f.repo().perform(&ignore).unwrap(),
            Outcome::Done(None)
        ));
        undo(&f, &mut journal);
        assert_eq!(f.state(), before);
        assert_eq!(f.path().join(".gitignore").exists(), existing.is_some());
        assert_eq!(f.read("ключ [1].txt"), "secret");
        redo(&f, &mut journal);
        assert_eq!(f.state(), after);
    }
}

#[test]
fn a_discarded_new_file_comes_back_beside_other_changes() {
    let f = Fixture::new();
    f.commit("base");
    f.write("new.txt", "new");
    f.write("other.txt", "other");
    let before = f.state();
    let mut journal = Journal::default();
    let discard = Operation::Discard {
        paths: vec!["new.txt".into()],
    };
    perform(&f, &mut journal, &discard);
    undo(&f, &mut journal);
    assert_eq!(f.state(), before);
    assert_eq!(f.read("new.txt"), "new");
}

#[test]
fn a_file_restored_from_an_old_commit_leaves_the_others_alone() {
    let f = Fixture::new();
    let old = f.commit("old");
    f.git(["rm", "old.txt"]);
    f.git(["commit", "-m", "gone"]);
    f.write("other.txt", "other");
    let before = f.state();
    let mut journal = Journal::default();
    let restore = Operation::RestoreFile {
        path: "old.txt".into(),
        commit: old,
    };
    perform(&f, &mut journal, &restore);
    assert!(f.state().contains("? other.txt"), "{}", f.state());
    undo(&f, &mut journal);
    assert_eq!(f.state(), before);
}

#[test]
fn a_search_with_other_words_goes_on() {
    let (f, ids) = line();
    f.git(["bisect", "start", "--term-old=fast", "--term-new=slow"]);
    f.git(["bisect", "slow", &ids[8].to_string()]);
    f.git(["bisect", "fast", &ids[0].to_string()]);
    let mut journal = Journal::default();
    while bisect(&f).found().is_none() {
        let commit = f.id("HEAD");
        let verdict = if ids[..3].contains(&commit) {
            Verdict::Working
        } else {
            Verdict::Broken
        };
        perform(&f, &mut journal, &Operation::Judge { commit, verdict });
    }
    assert_eq!(bisect(&f).found(), Some(ids[3]));
}

#[test]
fn an_answer_is_kept_when_changes_are_in_the_way() {
    let (f, ids) = line();
    let mut journal = Journal::default();
    let start = Operation::StartBisect {
        working: ids[0],
        broken: ids[8],
    };
    perform(&f, &mut journal, &start);
    let before = (f.state(), bisect(&f));
    let commit = f.id("HEAD");
    // The newest file here is in no older commit.
    f.write("c4.txt", "changed");
    f.write("c3.txt", "changed");
    let judge = Operation::Judge {
        commit,
        verdict: Verdict::Broken,
    };
    match f.repo().perform(&judge).unwrap() {
        Outcome::Failed { step, .. } => journal.record(*step),
        other => panic!("{other:?}"),
    }
    assert_eq!(bisect(&f).broken, Some(commit));
    // With the changes gone the same answer leads on.
    f.git(["checkout", "--", "."]);
    perform(&f, &mut journal, &judge);
    assert_ne!(f.id("HEAD"), commit);
    undo(&f, &mut journal);
    undo(&f, &mut journal);
    assert_eq!(bisect(&f), before.1);
}
