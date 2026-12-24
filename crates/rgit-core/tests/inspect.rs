//! What is found in the changes that are about to be committed.

#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use common::Fixture;
use rgit_core::{Rules, Trouble};

fn found(f: &Fixture, all: bool, rules: Rules) -> Vec<(String, Option<u32>, Trouble)> {
    let found = f.repo().inspect(all, rules).unwrap();
    let found = found.into_iter();
    found
        .map(|finding| (finding.path, finding.line, finding.trouble))
        .collect()
}

#[test]
fn only_new_lines_of_the_next_commit_count() {
    let f = Fixture::new();
    f.write("старый файл.php", "<?php\ndd(1);\n");
    f.commit("first");
    assert_eq!(found(&f, false, Rules::default()), []);
    assert_eq!(found(&f, true, Rules::default()), []);

    // What was there before stays quiet, the line below it does not.
    f.write("старый файл.php", "<?php\ndd(1);\nok();\ndd(2);\n");
    f.write("новый.js", "a()\ndebugger\n");
    let debug = |path: &str, line| (path.to_owned(), Some(line), Trouble::Debug);
    let both = [debug("новый.js", 2), debug("старый файл.php", 4)];
    assert_eq!(found(&f, true, Rules::default()), both);
    // Nothing is staged yet.
    assert_eq!(found(&f, false, Rules::default()), []);
    f.git(["add", "новый.js"]);
    assert_eq!(found(&f, false, Rules::default()), both[..1]);

    let quiet = Rules {
        debug: false,
        ..Rules::default()
    };
    assert_eq!(found(&f, true, quiet), []);
}

#[test]
fn the_first_commit_is_looked_at_too() {
    let f = Fixture::new();
    f.write(".env", "A=1\n");
    f.write(".env.example", "A=\n");
    let private = [(".env".to_owned(), None, Trouble::PrivateFile)];
    assert_eq!(found(&f, true, Rules::default()), private);
    f.git(["add", "."]);
    assert_eq!(found(&f, false, Rules::default()), private);
}

#[test]
fn big_files_are_named_unless_lfs_has_them() {
    let f = Fixture::new();
    f.commit("first");
    let big = vec![0; 6 * 1024 * 1024];
    std::fs::write(f.path().join("film.bin"), &big).unwrap();
    std::fs::write(f.path().join("film.mov"), &big).unwrap();
    f.write(".gitattributes", "*.mov filter=lfs\n");
    let expected = [("film.bin".to_owned(), None, Trouble::BigFile)];
    assert_eq!(found(&f, true, Rules::default()), expected);
    f.git(["add", "film.bin"]);
    assert_eq!(found(&f, false, Rules::default()), expected);
    // Taking it away is not a problem.
    f.git(["commit", "-qm", "big"]);
    f.git(["rm", "-q", "film.bin"]);
    assert_eq!(found(&f, false, Rules::default()), []);
}

#[test]
fn a_merge_is_only_searched_for_markers() {
    let f = Fixture::new();
    f.write("a.php", "one\n");
    f.commit("first");
    f.git(["switch", "-qc", "side"]);
    f.write("a.php", "side\n");
    f.write("b.php", "dd(1);\n");
    f.commit("side");
    f.git(["switch", "-q", "main"]);
    f.write("a.php", "main\n");
    f.commit("main");
    let merge = rgit_core::GitCommand::new(["merge", "side"]);
    merge.run(f.path()).unwrap_err();
    f.git(["add", "."]);
    let lines: Vec<_> = found(&f, false, Rules::default());
    assert_eq!(
        lines,
        [1, 5].map(|line| ("a.php".to_owned(), Some(line), Trouble::Conflict))
    );
}
