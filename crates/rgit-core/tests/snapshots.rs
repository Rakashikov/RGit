#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
#![allow(clippy::panic, reason = "a wrong outcome must fail the test")]

mod common;

use common::Fixture;
use rgit_core::{Colleague, Error, Journal, Operation, Outcome, Suggestion};

#[test]
fn what_was_overwritten_elsewhere_comes_back() {
    let f = Fixture::new();
    f.write("a.txt", "a\n");
    f.write("b.txt", "b\n");
    f.commit("base");
    assert!(!f.repo().take_snapshot().unwrap(), "nothing to keep");
    f.write("a.txt", "a\nmine\n");
    f.write("новый.txt", "new\n");
    f.git(["add", "a.txt"]);
    let state = f.state();
    assert!(f.repo().take_snapshot().unwrap());
    assert!(!f.repo().take_snapshot().unwrap(), "nothing new");
    assert_eq!(f.state(), state);

    // Somebody else throws it away, and goes on.
    f.git(["checkout", "HEAD", "--", "a.txt"]);
    std::fs::remove_file(f.path().join("новый.txt")).unwrap();
    f.write("b.txt", "b\nlater\n");
    assert!(f.repo().take_snapshot().unwrap());

    let kept = f.repo().snapshots();
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0].files, ["b.txt"]);
    assert_eq!((kept[1].count, &*kept[1].branch), (2, "main"));
    let changes = f.repo().changes_since(&kept[1]).unwrap();
    let names: Vec<_> = changes.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(names, ["a.txt", "новый.txt"]);
    assert_eq!(changes[0].1.hunks[0].lines[1].text.as_ref(), "mine");

    let mut journal = Journal::default();
    let back = Operation::BringBack {
        paths: names.iter().map(|&name| name.to_owned()).collect(),
        tree: kept[1].tree,
    };
    let before = f.state();
    match f.repo().perform(&back).unwrap() {
        Outcome::Done(step) => journal.record(*step.unwrap()),
        other => panic!("{other:?}"),
    }
    assert_eq!(f.read("a.txt"), "a\nmine\n");
    assert_eq!(f.read("новый.txt"), "new\n");
    assert_eq!(f.read("b.txt"), "b\nlater\n");
    assert_eq!(f.git(["diff", "--cached", "--name-only"]), "");
    assert!(f.repo().changes_since(&kept[1]).unwrap().is_empty());
    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    assert_eq!(f.state(), before);
}

#[test]
fn a_copy_is_made_in_the_middle_of_a_merge_and_before_the_first_commit() {
    let f = Fixture::new();
    f.write("a.txt", "a\n");
    assert!(f.repo().take_snapshot().unwrap());
    f.commit("base");
    f.git(["switch", "-c", "side"]);
    f.write("a.txt", "side\n");
    f.commit("side");
    f.git(["switch", "main"]);
    f.write("a.txt", "main\n");
    f.commit("main");
    let command = rgit_core::GitCommand::new(["merge", "side"]);
    assert!(command.run(f.path()).is_err());
    f.write("a.txt", "both\n");
    let state = f.state();
    assert!(f.repo().take_snapshot().unwrap());
    assert_eq!(f.state(), state);
    let kept = f.repo().snapshots();
    f.write("a.txt", "oops\n");
    let back = Operation::BringBack {
        paths: vec!["a.txt".into()],
        tree: kept[0].tree,
    };
    f.repo().perform(&back).unwrap();
    assert_eq!(f.read("a.txt"), "both\n");
    assert_eq!(f.state(), state, "still a conflict");
}

#[test]
fn a_suggestion_only_goes_where_it_belongs() {
    let f = Fixture::new();
    f.write("a.txt", "one\ntwo\nthree\n");
    f.commit("base");
    let head = f.id("HEAD");
    f.write("a.txt", "zero\none\ntwo\nthree\n");
    let suggest = |path: &str, first| {
        Operation::Suggest(Suggestion {
            path: path.into(),
            head,
            first,
            last: first,
            text: Some("TWO".into()),
        })
    };
    f.repo().perform(&suggest("a.txt", 2)).unwrap();
    assert_eq!(f.read("a.txt"), "zero\none\nTWO\nthree\n");
    for (path, line) in [("a.txt", 2), ("../a.txt", 1), ("none.txt", 1), ("a.txt", 9)] {
        let refused = f.repo().perform(&suggest(path, line)).unwrap_err();
        assert!(
            matches!(refused, Error::Outdated | Error::Command { .. }),
            "{path}"
        );
    }
    assert_eq!(f.read("a.txt"), "zero\none\nTWO\nthree\n");
}

#[test]
fn lines_are_found_again_in_a_newer_version() {
    let f = Fixture::new();
    f.write("a.txt", "1\n2\n3\n4\n5\n6\n");
    let old = f.commit("old");
    f.write("a.txt", "0\n1\n2\nx\n5\n6\n");
    let new = f.commit("new");
    let follow = |lines: &[u32], from, to| f.repo().follow("a.txt", lines, from, to).unwrap();
    assert_eq!(
        follow(&[1, 2, 3, 4, 5, 6], old, new),
        [Some(2), Some(3), None, None, Some(5), Some(6)]
    );
    assert_eq!(follow(&[1, 2, 6], new, old), [None, Some(1), Some(6)]);
    assert_eq!(follow(&[3], old, old), [Some(3)]);
}

#[test]
fn colleagues_and_the_template_are_known() {
    let f = Fixture::new();
    assert!(f.repo().colleagues().unwrap_or_default().is_empty());
    f.commit("mine");
    f.git([
        "commit",
        "--allow-empty",
        "-m",
        "x",
        "--author=Боб <bob@example.com>",
    ]);
    f.git([
        "commit",
        "--allow-empty",
        "-m",
        "y",
        "--author=Bob <BOB@example.com>",
    ]);
    let found = f.repo().colleagues().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].trailer(), "Co-authored-by: Bob <BOB@example.com>");
    assert!(found.iter().all(|one: &Colleague| one.name == "Bob"));

    assert_eq!(f.repo().message_template(), None);
    f.write("template", "# a hint\nWhat:\n\nWhy:\n");
    f.git(["config", "commit.template", "template"]);
    assert_eq!(f.repo().message_template().unwrap(), "What:\n\nWhy:");
}
