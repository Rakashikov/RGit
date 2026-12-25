#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
#![allow(clippy::panic, reason = "a wrong outcome must fail the test")]

mod common;

use common::Fixture;
use rgit_core::{Error, Journal, Operation, Outcome, Piece, Portion, Share, propose};

fn numbered(changed: &[u32]) -> String {
    let line = |ix: u32| {
        if changed.contains(&ix) {
            format!("changed {ix}\n")
        } else {
            format!("line {ix}\n")
        }
    };
    (1..=60).map(line).collect()
}

fn portion(message: &str, pieces: &[&Piece]) -> Portion {
    Portion {
        message: message.into(),
        shares: pieces.iter().map(|piece| piece.share.clone()).collect(),
    }
}

fn of<'a>(pieces: &'a [Piece], path: &str) -> Vec<&'a Piece> {
    pieces.iter().filter(|one| one.share.path == path).collect()
}

fn split(f: &Fixture, portions: Vec<Portion>) -> rgit_core::Result<Journal> {
    let mut journal = Journal::default();
    match f.repo().perform(&Operation::Split { portions })? {
        Outcome::Done(step) => journal.record(*step.unwrap()),
        other => panic!("{other:?}"),
    }
    Ok(journal)
}

#[test]
fn one_file_goes_into_several_commits_and_the_rest_stays() {
    let f = Fixture::new();
    f.write("код.txt", &numbered(&[]));
    f.write("old.txt", "old\n");
    f.write("picture", "\0\u{1}");
    f.commit("base");
    let head = f.id("HEAD");
    f.write("код.txt", &numbered(&[2, 30, 58]));
    f.write("new file.txt", "new\n");
    f.write("staged.txt", "staged\n");
    f.write("picture", "\0\u{2}");
    std::fs::remove_file(f.path().join("old.txt")).unwrap();
    f.git(["add", "staged.txt", "код.txt"]);
    let pieces = f.repo().pieces().unwrap();
    let code = of(&pieces, "код.txt");
    assert_eq!(code.len(), 3);
    assert_eq!(pieces.len(), 7);
    assert_eq!((code[1].share.added[0], code[1].share.removed[0]), (30, 30));
    assert!(of(&pieces, "picture")[0].hunks.is_empty());
    assert_eq!(of(&pieces, "new file.txt")[0].hunks.len(), 1);

    let mut journal = split(
        &f,
        vec![
            portion("Первый", &[code[2], of(&pieces, "new file.txt")[0]]),
            portion("second", &[code[0], of(&pieces, "old.txt")[0]]),
        ],
    )
    .unwrap();
    assert_eq!(f.git(["log", "--format=%s", "-3"]), "second\nПервый\nbase");
    let shown = |name: &str| f.git(["show", name]);
    assert_eq!(shown("HEAD~1:код.txt"), numbered(&[58]).trim());
    assert_eq!(shown("HEAD:код.txt"), numbered(&[2, 58]).trim());
    assert_eq!(shown("HEAD~1:new file.txt"), "new");
    assert_eq!(shown("HEAD~1:old.txt"), "old");
    assert!(
        !f.git(["ls-tree", "--name-only", "HEAD"])
            .contains("old.txt")
    );
    // Nothing on disk has moved, and what was staged besides still is.
    assert_eq!(f.read("код.txt"), numbered(&[2, 30, 58]));
    assert_eq!(f.git(["diff", "--cached", "--name-only"]), "staged.txt");
    assert!(!f.git(["diff", "HEAD", "--", "код.txt"]).contains("58"));

    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    journal.undone();
    assert_eq!(f.id("HEAD"), head);
    assert_eq!(f.read("код.txt"), numbered(&[2, 30, 58]));
}

#[test]
fn the_first_commits_of_a_repository_can_be_several() {
    let f = Fixture::new();
    f.write("a.txt", "a\n");
    f.write("b.txt", "b\n");
    let pieces = f.repo().pieces().unwrap();
    let portions = vec![portion("a", &[&pieces[0]]), portion("b", &[&pieces[1]])];
    split(&f, portions).unwrap();
    assert_eq!(f.git(["log", "--format=%s"]), "b\na");
    assert!(f.repo().status().unwrap().is_clean());
}

#[test]
fn all_commits_are_made_or_none() {
    let f = Fixture::new();
    f.write("a.txt", &numbered(&[]));
    f.commit("base");
    f.write("a.txt", &numbered(&[1, 50]));
    f.write("b.txt", "b\n");
    f.git(["add", "b.txt"]);
    let before = f.state();
    let hook = f.path().join(".git/hooks/commit-msg");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\n! grep -q bad \"$1\"\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let pieces = f.repo().pieces().unwrap();
    let portions = |second: &str| {
        vec![
            portion("good", &[&pieces[0]]),
            portion(second, &[&pieces[1], &pieces[2]]),
        ]
    };
    let refused = split(&f, portions("bad")).unwrap_err();
    assert!(matches!(refused, Error::Command { .. }));
    assert_eq!(f.state(), before);

    // Another picture of the file: nothing is guessed.
    f.write("a.txt", &numbered(&[1, 2, 50]));
    let before = f.state();
    let refused = split(&f, portions("fine")).unwrap_err();
    assert!(matches!(refused, Error::Outdated));
    assert_eq!(f.state(), before);
}

#[test]
fn a_renamed_file_and_one_with_other_line_ends_are_divided_too() {
    let f = Fixture::new();
    f.write("before.txt", &numbered(&[]));
    f.write("dos.txt", &numbered(&[]).replace('\n', "\r\n"));
    f.commit("base");
    f.git(["mv", "before.txt", "after.txt"]);
    f.write("dos.txt", &numbered(&[3, 40]).replace('\n', "\r\n"));
    let pieces = f.repo().pieces().unwrap();
    let moved = of(&pieces, "after.txt")[0];
    assert_eq!(moved.share.from.as_deref(), Some("before.txt"));
    let dos = of(&pieces, "dos.txt");
    let portions = vec![portion("one", &[moved, dos[0]]), portion("two", &[dos[1]])];
    split(&f, portions).unwrap();
    assert!(
        f.git(["show", "--name-status", "-M", "HEAD~1"])
            .contains("R100")
    );
    let first = f.git(["cat-file", "blob", "HEAD~1:dos.txt"]);
    assert_eq!(first, numbered(&[3]).replace('\n', "\r\n").trim());
    assert!(f.repo().status().unwrap().is_clean());
}

#[test]
fn what_belongs_together_is_proposed_together() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.path().join("src")).unwrap();
    std::fs::create_dir_all(f.path().join("tests")).unwrap();
    std::fs::create_dir_all(f.path().join("docs")).unwrap();
    let tall = |name: &str| format!("fn {name}() {{\n{}}}\n", "    step();\n".repeat(30));
    f.write("src/cart.rs", &tall("cart"));
    f.write("src/login.rs", &tall("login"));
    f.write("docs/guide.md", "guide\n");
    f.commit("base");
    f.write(
        "src/cart.rs",
        &format!(
            "{}fn with_discount() {{}}\n",
            tall("cart").replacen("    step", "\tstep", 1)
        ),
    );
    f.write(
        "tests/cart_test.rs",
        "fn cart_is_empty() { with_discount(); }\n",
    );
    f.write(
        "src/login.rs",
        &format!("{}fn log_out() {{}}\n", tall("login")),
    );
    f.write("docs/guide.md", "guide\nmore\n");
    let pieces = f.repo().pieces().unwrap();
    let names = |group: &Vec<usize>| -> Vec<_> {
        let paths = group.iter().map(|ix| pieces[*ix].share.path.clone());
        paths.collect()
    };
    let proposed: Vec<_> = propose(&pieces).iter().map(names).collect();
    assert_eq!(
        proposed,
        [
            vec!["src/cart.rs".to_owned()],
            vec!["src/cart.rs".into(), "tests/cart_test.rs".into()],
            vec!["src/login.rs".into()],
            vec!["docs/guide.md".into()],
        ]
    );
    assert_eq!(propose(&[]), Vec::<Vec<usize>>::new());
    let share = Share {
        seen: 1,
        ..pieces[0].share.clone()
    };
    let same = Piece {
        share,
        ..pieces[0].clone()
    };
    assert_eq!(propose(&[same]).len(), 1);
}
