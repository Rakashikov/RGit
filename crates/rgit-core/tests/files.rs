//! Staging, discarding, conflicts, stashes and rewriting, on real repositories.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod common;

use common::Fixture;
use rgit_core::{
    Choice, Comparison, Error, FileDiff, GitCommand, Journal, LineKind, ObjectId, Operation,
    Outcome, Part, Planned, PlannedAction, Progress, Risk, Side, StageLines, Unfinished,
};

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

fn working(f: &Fixture, path: &str) -> FileDiff {
    f.repo().diff(Comparison::Working, path, None, 3).unwrap()
}

/// `+text` and `-text`, with a star when the next commit contains it.
fn lines(diff: &FileDiff) -> Vec<String> {
    let lines = diff.hunks.iter().flat_map(|hunk| &hunk.lines);
    lines
        .filter(|line| line.kind != LineKind::Context)
        .map(|line| {
            let sign = if line.kind == LineKind::Added {
                '+'
            } else {
                '-'
            };
            let staged = if line.is_staged { "*" } else { "" };
            format!("{sign}{}{staged}", line.text)
        })
        .collect()
}

fn choose(diff: &FileDiff, path: &str, include: bool, texts: &[&str]) -> Operation {
    let chosen = |kind| {
        let lines = diff.hunks.iter().flat_map(|hunk| &hunk.lines);
        lines.filter(move |line| line.kind == kind && texts.contains(&&*line.text))
    };
    Operation::StageLines(StageLines {
        from: None,
        path: path.into(),
        include,
        added: chosen(LineKind::Added)
            .filter_map(|line| line.new)
            .collect(),
        removed: chosen(LineKind::Removed)
            .filter_map(|line| line.old)
            .collect(),
        seen: diff.seen,
    })
}

#[test]
fn single_lines_go_into_the_index_and_out_again() {
    let f = Fixture::new();
    f.write("poem", "one\ntwo\nthree\nfour\nfive\n");
    f.git(["add", "."]);
    f.git(["commit", "-m", "poem"]);
    f.write("poem", "zero\none\n2\nthree\nfour\n5\nsix");
    let mut journal = Journal::default();

    let diff = working(&f, "poem");
    assert_eq!(lines(&diff), ["+zero", "-two", "+2", "-five", "+5", "+six"]);
    perform(
        &f,
        &mut journal,
        &choose(&diff, "poem", true, &["2", "two", "six"]),
    );
    assert_eq!(f.git(["show", ":poem"]), "one\n2\nthree\nfour\nfive\nsix");
    let diff = working(&f, "poem");
    assert_eq!(
        lines(&diff),
        ["+zero", "-two*", "+2*", "-five", "+5", "+six*"]
    );

    perform(
        &f,
        &mut journal,
        &choose(&diff, "poem", false, &["two", "six"]),
    );
    assert_eq!(f.git(["show", ":poem"]), "one\ntwo\n2\nthree\nfour\nfive");

    undo(&f, &mut journal);
    assert_eq!(lines(&working(&f, "poem")), lines(&diff));
    undo(&f, &mut journal);
    assert_eq!(f.git(["diff", "--cached"]), "");
    redo(&f, &mut journal);
    assert_eq!(lines(&working(&f, "poem")), lines(&diff));

    // Everything chosen is the same as the whole file, byte for byte.
    let all = ["zero", "five", "5"];
    perform(&f, &mut journal, &choose(&diff, "poem", true, &all));
    assert_eq!(f.git(["diff"]), "");
}

#[test]
fn lines_of_a_new_file_can_be_staged() {
    let f = Fixture::new();
    f.commit("base");
    f.write("new file.txt", "a\nb\nc\n");
    let before = f.state();
    let mut journal = Journal::default();
    let diff = working(&f, "new file.txt");
    assert_eq!(lines(&diff), ["+a", "+b", "+c"]);
    perform(
        &f,
        &mut journal,
        &choose(&diff, "new file.txt", true, &["b"]),
    );
    assert_eq!(f.git(["show", ":new file.txt"]), "b");
    assert_eq!(lines(&working(&f, "new file.txt")), ["+a", "+b*", "+c"]);
    undo(&f, &mut journal);
    assert_eq!(f.state(), before);
}

#[test]
fn lines_are_not_staged_from_an_outdated_picture() {
    let f = Fixture::new();
    f.commit("base");
    f.write("base.txt", "seen");
    let diff = working(&f, "base.txt");
    f.write("base.txt", "edited\nsince\nthen");
    let outcome = f
        .repo()
        .perform(&choose(&diff, "base.txt", true, &["seen"]));
    assert!(matches!(outcome, Err(Error::Outdated)));
    assert_eq!(f.git(["diff", "--cached"]), "");
}

#[test]
fn whole_files_are_staged_before_and_after_the_first_commit() {
    let f = Fixture::new();
    for round in ["first", "second"] {
        let paths = [format!("{round} *.txt"), format!("{round}.txt")];
        // Windows has no `*` in file names. The second path is enough to see it is not a pattern.
        let paths = paths[1..].to_vec();
        f.write(&paths[0], round);
        f.write("other.txt", round);
        let mut journal = Journal::default();
        let before = f.state();
        perform(
            &f,
            &mut journal,
            &Operation::Stage {
                paths: paths.clone(),
            },
        );
        assert_eq!(f.git(["diff", "--cached", "--name-only"]), paths[0]);
        let staged = f.state();
        perform(&f, &mut journal, &Operation::Unstage { paths });
        assert_eq!(f.state(), before);
        undo(&f, &mut journal);
        assert_eq!(f.state(), staged);
        f.git(["commit", "-m", round]);
    }
}

#[test]
fn discarded_files_come_back_with_undo() {
    let f = Fixture::new();
    f.commit("kept");
    f.commit("gone");
    f.write("kept.txt", "changed");
    f.write("new.txt", "never committed");
    f.write("bystander.txt", "not touched");
    f.git(["rm", "-q", "gone.txt"]);
    f.write("brief.txt", "staged and deleted");
    f.git(["add", "brief.txt"]);
    std::fs::remove_file(f.path().join("brief.txt")).unwrap();
    let before = f.state();
    let mut journal = Journal::default();
    let paths = ["kept.txt", "new.txt", "gone.txt", "brief.txt"]
        .map(String::from)
        .to_vec();
    let discard = Operation::Discard { paths };
    perform(&f, &mut journal, &discard);
    assert_eq!(f.read("kept.txt"), "kept");
    assert_eq!(f.read("gone.txt"), "gone");
    assert!(!f.path().join("new.txt").exists());
    assert_eq!(f.read("bystander.txt"), "not touched");
    let after = f.state();

    undo(&f, &mut journal);
    assert_eq!(f.read("new.txt"), "never committed");
    assert_eq!(f.read("kept.txt"), "changed");
    assert_eq!(f.state(), before);
    redo(&f, &mut journal);
    assert_eq!(f.state(), after);

    // The file was edited again: the undo must not overwrite that.
    f.write("kept.txt", "newer work");
    let error = f.repo().revert(journal.next_undo().unwrap()).unwrap_err();
    assert!(matches!(error, Error::Outdated));
    assert_eq!(f.read("kept.txt"), "newer work");
}

/// `main` and `side` disagree about lines 2 and 8 of `file`.
fn in_conflict() -> (Fixture, Unfinished, String) {
    let f = Fixture::new();
    f.write("file", "1\n2\n3\n4\n5\n6\n7\n");
    f.git(["add", "."]);
    f.git(["commit", "-m", "base"]);
    f.git(["switch", "-c", "side"]);
    f.write("file", "1\ntheirs 2\n3\n4\n5\n6\n7\ntheirs 8\n");
    f.git(["commit", "-am", "side"]);
    f.git(["switch", "main"]);
    f.write("file", "1\nours 2\n3\n4\n5\n6\n7\nours 8\n");
    f.git(["commit", "-am", "main"]);
    let before = f.state();
    let merge = Operation::Merge {
        branch: "side".into(),
    };
    let Outcome::Paused { unfinished, .. } = f.repo().perform(&merge).unwrap() else {
        panic!("a conflict was expected")
    };
    (f, unfinished, before)
}

#[test]
fn conflicts_are_settled_one_by_one_and_the_merge_is_undone_as_one() {
    let (f, unfinished, before) = in_conflict();
    assert_eq!(f.repo().progress(), Some(Progress::Merge));
    assert!(f.repo().status().unwrap().files[0].is_conflicted());
    let found = f.repo().conflicts("file").unwrap();
    assert_eq!((&*found.ours, &*found.theirs), ("HEAD", "side"));
    assert!(found.has_ours && found.has_theirs);
    let conflicts = found
        .parts
        .iter()
        .filter(|part| matches!(part, Part::Conflict { .. }));
    assert_eq!(conflicts.count(), 2);
    let rows = found.rows.iter().map(|row| {
        let side = |line: &Option<rgit_core::Numbered>| {
            let line = line.as_ref().unwrap();
            (line.number.unwrap(), line.text.to_string())
        };
        (side(&row.ours), side(&row.theirs), row.conflict)
    });
    let rows: Vec<_> = rows.collect();
    assert_eq!(rows.len(), 8);
    assert_eq!(
        rows[1],
        ((2, "ours 2".into()), (2, "theirs 2".into()), Some(0))
    );
    assert_eq!(rows[2], ((3, "3".into()), (3, "3".into()), None));
    let settle = Operation::Settle {
        path: "file".into(),
        seen: found.seen,
        choices: vec![Choice::Take(Side::Theirs), Choice::Both],
    };
    let outcome = f.repo().resume(&settle, Some(unfinished.clone())).unwrap();
    assert!(matches!(outcome, Outcome::Done(None)));
    assert_eq!(
        f.read("file"),
        "1\ntheirs 2\n3\n4\n5\n6\n7\nours 8\ntheirs 8\n"
    );

    let commit = Operation::Commit {
        message: "Together".into(),
        amend: false,
        all: false,
    };
    let outcome = f.repo().resume(&commit, Some(unfinished)).unwrap();
    let Outcome::Done(Some(step)) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(step.title(), "Merge side");
    assert_eq!(f.git(["rev-list", "--count", "--merges", "HEAD"]), "1");
    f.repo().revert(&step).unwrap();
    assert_eq!(f.state(), before);
}

#[test]
fn a_whole_side_can_be_taken_and_a_merge_aborted() {
    let (f, _, before) = in_conflict();
    f.repo()
        .perform(&Operation::TakeSide {
            path: "file".into(),
            side: Side::Theirs,
            is_deleted: false,
        })
        .unwrap();
    assert!(f.read("file").contains("theirs 8") && !f.read("file").contains("ours 2"));
    let abort = Operation::Abort(Progress::Merge);
    assert_eq!(f.repo().risks(&abort).unwrap().len(), 1);
    f.repo().perform(&abort).unwrap();
    assert_eq!(f.state(), before);
    assert_eq!(f.repo().progress(), None);
}

#[test]
fn a_rebase_with_conflicts_goes_on_and_is_undone_as_one() {
    let (f, _, _) = in_conflict();
    f.git(["merge", "--abort"]);
    let before = f.state();
    let rebase = Operation::Rebase {
        onto: "side".into(),
    };
    let Outcome::Paused { unfinished, .. } = f.repo().perform(&rebase).unwrap() else {
        panic!("a conflict was expected")
    };
    assert_eq!(f.repo().progress(), Some(Progress::Rebase));
    // Going on too early is refused by Git, and stays a pause.
    let go_on = Operation::Continue(Progress::Rebase);
    let outcome = f.repo().resume(&go_on, Some(unfinished.clone())).unwrap();
    assert!(matches!(outcome, Outcome::Paused { .. }));
    f.write("file", "settled\n");
    f.git(["add", "file"]);
    let outcome = f.repo().resume(&go_on, Some(unfinished)).unwrap();
    let Outcome::Done(Some(step)) = outcome else {
        panic!("{outcome:?}")
    };
    f.repo().revert(&step).unwrap();
    assert_eq!(f.state(), before);
}

#[test]
fn commits_are_rearranged_and_put_back() {
    let f = Fixture::new();
    f.commit("base");
    let first = f.commit("first");
    for name in ["second", "third", "fourth", "fifth"] {
        f.commit(name);
    }
    let before = f.state();
    let line = f.repo().line_from(first).unwrap();
    let names: Vec<_> = line.iter().map(|(_, message)| message.as_str()).collect();
    assert_eq!(names, ["first", "second", "third", "fourth", "fifth"]);
    let step = |ix: usize, action| Planned {
        commit: line[ix].0,
        action,
    };
    let plan = vec![
        step(
            1,
            PlannedAction::Reword("Второй $HOME `x`\n\nwith \"text\"".into()),
        ),
        step(0, PlannedAction::Keep),
        step(2, PlannedAction::Squash),
        step(3, PlannedAction::Fixup),
        step(4, PlannedAction::Drop),
    ];
    let mut journal = Journal::default();
    let base = Some(f.id("HEAD~5"));
    perform(&f, &mut journal, &Operation::Rearrange { base, plan });
    assert_eq!(f.git(["rev-list", "--count", "HEAD"]), "3");
    assert_eq!(f.git(["log", "-1", "--format=%B"]), "first\n\nthird");
    assert_eq!(
        f.git(["log", "-1", "--skip=1", "--format=%B"]),
        "Второй $HOME `x`\n\nwith \"text\""
    );
    assert!(f.path().join("fourth.txt").exists() && !f.path().join("fifth.txt").exists());
    undo(&f, &mut journal);
    assert_eq!(f.state(), before);
}

#[test]
fn a_merge_in_the_middle_cannot_be_rearranged() {
    let f = Fixture::new();
    let base = f.commit("base");
    f.git(["switch", "-c", "side"]);
    f.commit("side");
    f.git(["switch", "main"]);
    f.commit("main");
    f.git(["merge", "side"]);
    assert!(matches!(f.repo().line_from(base), Err(Error::HasMerges)));
}

#[test]
fn a_stash_comes_back_as_it_was() {
    let f = Fixture::new();
    f.commit("base");
    f.write("base.txt", "staged");
    f.git(["add", "."]);
    f.write("new.txt", "new");
    let before = f.state();
    let repo = f.repo();
    let message = "Half done".to_owned();
    repo.perform(&Operation::Stash { message }).unwrap();
    assert!(repo.status().unwrap().is_clean());
    let stash = repo.stashes().unwrap().remove(0);
    assert_eq!(stash.message, "On main: Half done");
    let pop = |id| Operation::ApplyStash {
        index: 0,
        id,
        drop: true,
    };
    let wrong = repo.perform(&pop(f.id("HEAD")));
    assert!(matches!(wrong, Err(Error::Outdated)));
    repo.perform(&pop(stash.id)).unwrap();
    assert_eq!(f.state(), before);
    assert!(repo.stashes().unwrap().is_empty());
}

#[test]
fn a_commit_is_described_with_its_files() {
    let f = Fixture::new();
    f.write("old name.txt", "1\n2\n3\n4\n5\n6\n7\n8\n");
    f.write("дом.txt", "x\n");
    f.git(["add", "."]);
    f.git(["commit", "-m", "start"]);
    f.git(["mv", "old name.txt", "new name.txt"]);
    f.write("new name.txt", "1\n2\n3\n4\n5\n6\n7\neight\n");
    f.write("дом.txt", "x\ny\n");
    f.git(["add", "."]);
    f.git(["commit", "-m", "Rename\n\nBecause."]);
    let (repo, id) = (f.repo(), f.id("HEAD"));
    let details = repo.details(id).unwrap();
    assert_eq!((&*details.subject, &*details.body), ("Rename", "Because."));
    assert_eq!(details.author, "Ада");
    let changes = repo.changes(Comparison::Commit(id)).unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].from.as_deref(), Some("old name.txt"));
    assert_eq!(changes[1].path, "дом.txt");
    assert_eq!(changes[1].counts.unwrap().added, 1);
    let diff = repo
        .diff(
            Comparison::Commit(id),
            "new name.txt",
            Some("old name.txt"),
            3,
        )
        .unwrap();
    assert_eq!(lines(&diff), ["-8", "+eight"]);
    let sketch = repo.sketch(Comparison::Commit(id), 10).unwrap();
    assert_eq!(sketch.len(), 2);

    let blame = repo.blame("new name.txt", None).unwrap();
    assert_eq!(blame.len(), 8);
    assert_eq!(blame[7].id, Some(id));
    assert_eq!(blame[0].summary, "start");
    let versions = repo.file_history("new name.txt", None).unwrap();
    let paths: Vec<_> = versions.iter().map(|version| &*version.path).collect();
    assert_eq!(paths, ["new name.txt", "old name.txt"]);
}

#[test]
fn everything_works_before_the_first_commit() {
    let f = Fixture::new();
    f.write("new", "one\ntwo\n");
    f.write("added", "one\n");
    f.git(["add", "added"]);
    f.write("added", "one\ntwo\n");
    let repo = f.repo();
    let lines = |path: &str| {
        let diff = repo.diff(Comparison::Working, path, None, 3).unwrap();
        let lines = diff.hunks.into_iter().flat_map(|hunk| hunk.lines);
        lines.map(|line| line.is_staged).collect::<Vec<_>>()
    };
    assert_eq!(lines("new"), [false, false]);
    assert_eq!(lines("added"), [true, false]);
    assert_eq!(repo.sketch(Comparison::Working, 9).unwrap().len(), 1);
    assert!(repo.file_history("added", None).unwrap().is_empty());
    assert!(repo.blame("added", None).unwrap().is_empty());

    repo.perform(&Operation::Commit {
        message: "first".into(),
        amend: false,
        all: true,
    })
    .unwrap();
    assert!(repo.status().unwrap().is_clean());
    assert_eq!(f.history().len(), 1);
}

#[test]
fn lines_can_be_picked_or_written_and_a_resolved_file_opened_again() {
    let (f, _, _) = in_conflict();
    let with_markers = f.read("file");
    let settle = |choices| Operation::Settle {
        path: "file".into(),
        seen: f.repo().conflicts("file").unwrap().seen,
        choices,
    };
    let lines = vec![(Side::Theirs, 0), (Side::Ours, 0)];
    let text = "by hand\n\tindented".to_owned();
    f.repo()
        .perform(&settle(vec![Choice::Lines(lines), Choice::Text(text)]))
        .unwrap();
    assert_eq!(
        f.read("file"),
        "1\ntheirs 2\nours 2\n3\n4\n5\n6\n7\nby hand\n\tindented\n"
    );
    assert!(!f.repo().status().unwrap().files[0].is_conflicted());

    let reopen = Operation::Reopen {
        path: "file".into(),
    };
    assert_eq!(f.repo().risks(&reopen).unwrap().len(), 1);
    f.repo().perform(&reopen).unwrap();
    assert!(f.repo().status().unwrap().files[0].is_conflicted());
    assert_eq!(
        f.read("file").matches("=======").count(),
        with_markers.matches("=======").count()
    );

    // Nothing from either side is an answer, a line that does not exist is not.
    let nothing = Choice::Lines(Vec::new());
    let wrong = settle(vec![nothing.clone(), Choice::Lines(vec![(Side::Ours, 9)])]);
    assert!(f.repo().perform(&wrong).is_err());
    f.repo()
        .perform(&settle(vec![nothing.clone(), nothing]))
        .unwrap();
    assert_eq!(f.read("file"), "1\n3\n4\n5\n6\n7\n");
}

#[test]
fn answers_are_refused_when_the_file_has_changed_since() {
    let (f, _, _) = in_conflict();
    let seen = f.repo().conflicts("file").unwrap().seen;
    // Another program writes, and the number of conflicts stays the same.
    let changed = f.read("file").replace("theirs 2", "other 2");
    f.write("file", &changed);
    let settle = Operation::Settle {
        path: "file".into(),
        seen,
        choices: vec![Choice::Both, Choice::Both],
    };
    assert!(matches!(
        f.repo().perform(&settle),
        Err(rgit_core::Error::Outdated)
    ));
    assert_eq!(f.read("file"), changed);
}

#[test]
fn a_file_deleted_on_one_side_says_who_still_has_it() {
    let f = Fixture::new();
    f.write("file", "1\n");
    f.git(["add", "."]);
    f.git(["commit", "-m", "base"]);
    f.git(["switch", "-c", "side"]);
    f.git(["rm", "file"]);
    f.git(["commit", "-m", "side"]);
    f.git(["switch", "main"]);
    f.write("file", "2\n");
    f.git(["commit", "-am", "main"]);
    let merge = Operation::Merge {
        branch: "side".into(),
    };
    f.repo().perform(&merge).unwrap();
    let found = f.repo().conflicts("file").unwrap();
    assert!(found.has_ours && !found.has_theirs);
}

#[test]
fn stashes_stand_in_the_history_without_their_parts() {
    let f = Fixture::new();
    f.commit("one");
    let base = f.commit("two");
    let repo = f.repo();
    f.write("one.txt", "staged");
    f.git(["add", "one.txt"]);
    f.write("two.txt", "edited");
    f.write("new.txt", "new");
    repo.perform(&Operation::Stash {
        message: "Half done".into(),
    })
    .unwrap();
    // Without a message and without new files.
    f.write("two.txt", "again");
    f.git(["stash", "push"]);

    let listed = f.git(["stash", "list", "--format=%H"]);
    let stashes = repo.stashes().unwrap();
    let ids: Vec<_> = stashes.iter().map(|stash| stash.id.to_string()).collect();
    assert_eq!(ids, listed.lines().collect::<Vec<_>>());
    assert_eq!(stashes[1].message, "On main: Half done");

    let history = f.history();
    assert_eq!(history.len(), 4, "two commits and two stashes, no parts");
    let row = |id| history.iter().find(|commit| commit.id == id).unwrap();
    let stash = row(stashes[1].id);
    assert!(stash.is_stash && !stash.is_published && !stash.is_current);
    assert_eq!(&*stash.summary, "Half done");
    assert_eq!(*stash.parents, [base]);
    assert!(!row(base).is_stash);

    let comparison = Comparison::Commit(stashes[1].id);
    let changes = repo.changes(comparison).unwrap();
    let paths: Vec<_> = changes.iter().map(|file| &*file.path).collect();
    assert_eq!(paths, ["new.txt", "one.txt", "two.txt"]);
    let new = repo.diff(comparison, "new.txt", None, 3).unwrap();
    assert_eq!(&*new.hunks[0].lines[0].text, "new");
    assert_eq!(repo.sketch(comparison, 9).unwrap().len(), 3);
}

#[test]
fn a_real_merge_in_the_stash_list_hides_nothing() {
    let f = Fixture::new();
    f.commit("one");
    f.git(["switch", "-c", "side"]);
    f.commit("two");
    f.git(["switch", "main"]);
    f.git(["merge", "--no-ff", "-m", "merge", "side"]);
    f.git(["stash", "store", "-m", "kept", "HEAD"]);
    let history = f.history();
    assert_eq!(history.len(), 3);
    assert!(history.iter().all(|commit| !commit.is_stash));
}

/// Two files that a stash has brought into conflict. Git leaves no operation to abort.
#[test]
fn a_file_in_conflict_is_discarded_alone() {
    let f = Fixture::new();
    f.commit("one");
    f.commit("two");
    f.write("one.txt", "stashed");
    f.write("two.txt", "stashed");
    f.git(["stash"]);
    f.write("one.txt", "newer");
    f.write("two.txt", "newer");
    f.git(["commit", "-am", "newer"]);
    let popped = GitCommand::new(["stash", "pop"]).run(f.path());
    assert!(popped.is_err());

    let discard = |path: &str| Operation::Discard {
        paths: vec![path.into()],
    };
    // Nothing can bring a conflict back, and the question says so.
    let risks = f.repo().risks(&discard("one.txt")).unwrap();
    assert_eq!(risks, [Risk::LosesChanges { files: 1 }]);
    f.repo().perform(&discard("one.txt")).unwrap();
    assert_eq!(f.read("one.txt"), "newer");
    assert_eq!(f.git(["status", "--porcelain"]), "UU two.txt");
    f.repo().perform(&discard("two.txt")).unwrap();
    assert_eq!(f.git(["status", "--porcelain"]), "");
    // The stash is still there.
    assert_eq!(f.git(["stash", "list"]).lines().count(), 1);
}

#[test]
fn a_stash_with_staged_files_that_do_not_fit_leaves_a_conflict() {
    let f = Fixture::new();
    f.write("a", "one\n");
    f.commit("base");
    f.write("a", "stashed\n");
    f.git(["add", "a"]);
    f.git(["stash"]);
    f.write("a", "other\n");
    f.git(["commit", "--all", "-m", "other"]);
    let id = f.repo().stashes().unwrap()[0].id;
    let pop = Operation::ApplyStash {
        index: 0,
        id,
        drop: true,
    };
    let outcome = f.repo().perform(&pop).unwrap();
    assert!(matches!(outcome, Outcome::Paused { .. }), "{outcome:?}");
    assert!(f.repo().status().unwrap().files[0].is_conflicted());
    assert_eq!(f.repo().stashes().unwrap().len(), 1, "it is still there");
}

#[test]
fn settings_of_the_user_do_not_change_what_is_read() {
    let f = Fixture::new();
    f.write("файл один.txt", "a\n\nb\n");
    f.commit("base");
    for (key, value) in [
        ("diff.noprefix", "true"),
        ("diff.mnemonicPrefix", "true"),
        ("diff.suppressBlankEmpty", "true"),
        ("core.quotePath", "true"),
        ("log.showSignature", "true"),
    ] {
        f.git(["config", key, value]);
    }
    f.write("файл один.txt", "a\n\nc\n");
    let sketch = f.repo().sketch(Comparison::Working, 9).unwrap();
    assert_eq!(sketch.len(), 1);
    assert_eq!(sketch[0].0, "файл один.txt");
    let diff = working(&f, "файл один.txt");
    assert_eq!(diff.hunks[0].lines.len(), 4, "the empty line counts, too");
}

#[test]
fn lines_of_a_renamed_file_can_be_staged() {
    let f = Fixture::new();
    f.write("old", "1\n2\n3\n4\n5\n6\n7\n8\n");
    f.commit("base");
    f.git(["mv", "old", "new"]);
    f.write("new", "1\nTWO\n3\n4\n5\n6\n7\nEIGHT\n");
    let file = f.repo().status().unwrap().files.remove(0);
    assert_eq!(file.paths(), ["old", "new"]);
    let read = || {
        let diff = f.repo().diff(Comparison::Working, "new", Some("old"), 3);
        diff.unwrap()
    };
    let stage = |include: bool, added: Vec<u32>, removed: Vec<u32>| {
        let operation = Operation::StageLines(StageLines {
            path: "new".into(),
            from: Some("old".into()),
            include,
            added,
            removed,
            seen: read().seen,
        });
        f.repo().perform(&operation).unwrap();
        f.git(["show", ":new"])
    };
    assert_eq!(stage(true, vec![2], vec![2]), "1\nTWO\n3\n4\n5\n6\n7\n8");
    assert_eq!(stage(false, vec![2], vec![2]), "1\n2\n3\n4\n5\n6\n7\n8");
    assert_eq!(f.repo().status().unwrap().files.len(), 1, "still a rename");
    let paths = vec!["old".to_owned(), "new".to_owned()];
    let risks = f.repo().risks(&Operation::Discard { paths }).unwrap();
    assert_eq!(risks, [Risk::DiscardsChanges { files: 1 }]);
}

/// Reading many commits at once must give exactly what reading each of them gives.
#[test]
fn commits_read_together_are_the_same_as_alone() {
    let f = Fixture::new();
    std::fs::create_dir(f.path().join("a b")).unwrap();
    f.write("plain", "1\n");
    let long: String = (0..40).map(|line| format!("line {line}\n")).collect();
    f.write("файл один.txt", &long);
    f.write("a b/one", &long);
    std::fs::write(f.path().join("picture"), [0, 1, 2, 0]).unwrap();
    f.commit("base");
    f.write(
        "файл один.txt",
        &long
            .replace("line 3\n", "changed\n")
            .replace("line 30\n", ""),
    );
    f.git(["mv", "a b/one", "a b/two"]);
    f.write("a b/two", &long.replace("line 9\n", "diff --git a/x b/x\n"));
    std::fs::write(f.path().join("picture"), [0, 9, 2, 0]).unwrap();
    f.commit("many kinds");
    f.git(["commit", "--allow-empty", "-m", "nothing"]);
    f.git(["checkout", "-b", "side", "HEAD~1"]);
    f.commit("on the side");
    f.git(["checkout", "main"]);
    f.git(["merge", "--no-ff", "-m", "merge", "side"]);
    f.git(["rm", "plain"]);
    f.git(["commit", "-m", "deleted"]);
    f.write("new", "text\n");
    f.git(["stash", "push", "--include-untracked"]);
    let repo = f.repo();
    let ids: Vec<ObjectId> = f
        .git(["log", "--all", "--format=%H"])
        .lines()
        .map(|id| id.parse().unwrap())
        .collect();
    let contents = repo.contents(&ids, 3).unwrap();
    assert_eq!(
        contents.apart,
        [f.git(["rev-parse", "stash"]).parse::<ObjectId>().unwrap()]
    );
    assert_eq!(contents.read.len() + 1, ids.len());
    for content in contents.read {
        let id = content.details.id;
        let comparison = Comparison::Commit(id);
        assert_eq!(content.details, repo.details(id).unwrap());
        assert_eq!(content.changes, repo.changes(comparison).unwrap());
        for change in &content.changes {
            let alone = repo.diff(comparison, &change.path, change.from.as_deref(), 3);
            assert_eq!(
                content.diff(&change.path),
                Some(alone.unwrap()),
                "{change:?}"
            );
        }
        let lines = |files: Vec<(String, FileDiff)>| -> Vec<_> {
            let files = files.into_iter();
            files
                .map(|(path, diff)| {
                    (
                        path,
                        diff.hunks
                            .into_iter()
                            .flat_map(|hunk| hunk.lines)
                            .collect::<Vec<_>>(),
                    )
                })
                .collect()
        };
        assert_eq!(
            lines(content.sketch()),
            lines(repo.sketch(comparison, 99).unwrap())
        );
    }
}

#[test]
fn uncommitted_files_read_together_are_the_same_as_alone() {
    let f = Fixture::new();
    std::fs::create_dir(f.path().join("a b")).unwrap();
    let long: String = (0..40).map(|line| format!("line {line}\n")).collect();
    for name in ["a b/b", "half", "staged", "gone", "moved", "файл"] {
        f.write(name, &long);
    }
    f.write("gone", "something else\n");
    f.commit("base");
    for name in ["a b/b", "half", "staged", "файл"] {
        f.write(name, &long.replace("line 5\n", "five\n"));
    }
    f.git(["add", "half", "staged"]);
    f.write(
        "half",
        &long.replace("line 5\n", "five\n").replace("line 20\n", ""),
    );
    f.git(["mv", "moved", "elsewhere"]);
    f.write("new", "text\n");
    std::fs::remove_file(f.path().join("gone")).unwrap();
    let repo = f.repo();
    let together = repo.working_diffs(3).unwrap();
    let mut names: Vec<_> = together.iter().map(|(name, _)| name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["a b/b", "gone", "half", "staged", "файл"]);
    for (name, diff) in together {
        assert_eq!(
            diff,
            repo.diff(Comparison::Working, &name, None, 3).unwrap(),
            "{name}"
        );
    }
    let new = repo.diff(Comparison::Working, "new", None, 3).unwrap();
    assert_eq!(lines(&new), ["+text"]);
}
