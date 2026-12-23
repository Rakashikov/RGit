//! Names, files and text in a commit.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use std::sync::atomic::AtomicBool;

use common::Fixture;
use rgit_core::{Error, Found, Sought};

/// The place, and the text with what was found in brackets.
fn shown(found: &[Found]) -> Vec<String> {
    let shown = found.iter().map(|one| {
        let mut text = one.text.to_string();
        for mark in one.marks.iter().rev() {
            text.insert(mark.end, ']');
            text.insert(mark.start, '[');
        }
        format!("{}:{} {text}", one.path, one.line)
    });
    shown.collect()
}

fn text(text: &str) -> Sought {
    Sought {
        text: text.into(),
        ..Sought::default()
    }
}

#[test]
fn text_is_found_in_any_commit() {
    let f = Fixture::new();
    f.write("код.rs", "\tlet user = User::new();\r\n// USER_ID\n");
    let first = f.commit("one");
    f.write("код.rs", "nothing\n");
    let second = f.commit("two");
    f.write("код.rs", "User, not committed\n");
    let search = |id, sought: &Sought| shown(&f.repo().search_text(id, sought, 100).unwrap().found);
    assert_eq!(
        search(first, &text("user")),
        [
            "код.rs:1 let [user] = [User]::new();",
            "код.rs:2 // [USER]_ID"
        ]
    );
    assert_eq!(search(second, &text("user")), [""; 0]);
    let mut sought = text("User");
    sought.has_case = true;
    assert_eq!(
        search(first, &sought),
        ["код.rs:1 let user = [User]::new();"]
    );
    let mut sought = text("user");
    sought.is_word = true;
    assert_eq!(search(first, &sought).len(), 1);
    // A sign is only a sign, unless it should be a pattern.
    assert_eq!(search(first, &text("U.ER")), [""; 0]);
    let mut sought = text(r"us\w+_");
    sought.is_pattern = true;
    assert_eq!(search(first, &sought), ["код.rs:2 // [USER_]ID"]);
    sought.text = "(".into();
    let wrong = f.repo().search_text(first, &sought, 100);
    assert!(matches!(wrong, Err(Error::BadPattern(_))), "{wrong:?}");
    // Not an option of Git.
    assert_eq!(search(first, &text("--all")), [""; 0]);
}

#[test]
fn settings_and_other_alphabets_do_not_matter() {
    let f = Fixture::new();
    f.write("a", "Привет, мир\nнепривет\nпривет_всем\n[a\\E](b)\n");
    std::fs::write(f.path().join("old"), b"user \xcf\xf0\xe8 name\n").unwrap();
    let id = f.commit("one");
    f.git(["config", "grep.column", "true"]);
    f.git(["config", "submodule.recurse", "true"]);
    f.git(["config", "color.grep.matchSelected", "blue"]);
    let search = |sought: &Sought| {
        let search = f.repo().search_text(id, sought, 100).unwrap();
        shown(&search.found)
    };
    assert_eq!(search(&text("привет")).len(), 3);
    let mut word = text("привет");
    word.is_word = true;
    assert_eq!(search(&word), ["a:1 [Привет], мир"]);
    word.text = r"a\E](b".into();
    assert_eq!(search(&word), [r"a:4 [[a\E](b])"]);
    word.text = "при|не".into();
    word.is_pattern = true;
    assert_eq!(search(&word), [""; 0]);
    word.text = r"мир|прив\w+".into();
    assert_eq!(search(&word).len(), 2);
    // A file in another encoding is found by what can be read of it.
    assert_eq!(search(&text("name")).len(), 1);
}

#[test]
fn long_lines_are_cut_around_the_place() {
    let f = Fixture::new();
    let long = format!("{}needle{}", "я".repeat(5000), "ю".repeat(5000));
    f.write("min.js", &format!("{long}\nneedle\nneedle\n"));
    let id = f.commit("one");
    let search = f.repo().search_text(id, &text("needle"), 2).unwrap();
    assert!(search.is_cut);
    assert_eq!(search.found.len(), 2);
    let one = &search.found[0];
    assert!(one.text.chars().count() < 320);
    assert_eq!(&one.text[one.marks[0].clone()], "needle");
}

#[test]
fn names_and_files_are_found_by_a_part() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.path().join("src/user")).unwrap();
    f.write(
        "src/user/UserController.php",
        "<?php\nclass UserController {\n    public function save() {}\n}\n",
    );
    f.write(
        "src/Basket.php",
        "<?php\nclass Basket {\n    public function save() {}\n}\n",
    );
    let id = f.commit("one");
    let repo = f.repo();
    let index = repo.index(id, None, &AtomicBool::new(false));
    let index = index.unwrap().unwrap();
    let names = |text: &str| shown(&index.search(text, 10).found);
    assert_eq!(
        names("UC"),
        ["src/user/UserController.php:2 [U]ser[C]ontroller"]
    );
    assert_eq!(names("save").len(), 2);
    assert_eq!(names("Basket.save"), ["src/Basket.php:3 [save]"]);
    assert!(index.search("save", 1).is_cut);
    assert_eq!(names(""), [""; 0]);

    let tree = repo.tree(id, None).unwrap().unwrap();
    let files = |text: &str| shown(&tree.search_files(text, 10).found);
    assert_eq!(files("bask"), ["src/Basket.php:1 src/[Bask]et.php"]);
    assert_eq!(
        files("user contr"),
        ["src/user/UserController.php:1 src/user/[UserContr]oller.php"]
    );
}
