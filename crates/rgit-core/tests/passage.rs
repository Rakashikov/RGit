//! The history of a function.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod common;

use common::Fixture;
use rgit_core::Story;

fn commit(f: &Fixture, path: &str, text: &str, message: &str) {
    f.write(path, text);
    f.git(["add", "--all"]);
    f.git(["commit", "-m", message]);
}

fn told(story: &Story) -> Vec<&str> {
    let versions = story.versions.iter();
    versions.map(|(version, _)| &*version.summary).collect()
}

#[test]
fn a_function_is_followed_through_its_file() {
    let f = Fixture::new();
    commit(
        &f,
        "a.rs",
        "fn one() {\n    1\n}\n\nfn two() {\n    2\n}\n",
        "both",
    );
    commit(
        &f,
        "a.rs",
        "fn one() {\n    10\n}\n\nfn two() {\n    2\n}\n",
        "one",
    );
    commit(
        &f,
        "a.rs",
        "fn one() {\n    10\n}\n\nfn two() {\n    20\n}\n",
        "two",
    );
    f.git(["mv", "a.rs", "б в.rs"]);
    f.git(["commit", "-m", "renamed"]);
    let text = "// more\nfn one() {\n    10\n}\n\nfn two() {\n    // more\n    20\n}\n";
    commit(&f, "б в.rs", text, "more");
    let repo = f.repo();
    let head = Some(f.id("HEAD"));

    let one = repo.story("б в.rs", head, 3..=3).unwrap();
    assert_eq!(one.name.as_deref(), Some("one"));
    assert_eq!(told(&one), ["one", "both"]);
    assert_eq!(one.versions[0].0.path, "a.rs");
    let texts = one.versions[0].1.hunks[0].lines.iter();
    let texts: Vec<_> = texts.map(|line| &*line.text).collect();
    assert_eq!(texts, ["fn one() {", "    1", "    10", "}"]);

    // Settings of the user do not change what is read.
    for (key, value) in [
        ("diff.noprefix", "true"),
        ("diff.mnemonicPrefix", "true"),
        ("log.showSignature", "true"),
        ("core.quotePath", "true"),
    ] {
        f.git(["config", key, value]);
        assert_eq!(repo.story("б в.rs", head, 3..=3).unwrap(), one, "{key}");
        let older = Some(f.id("HEAD~2"));
        assert_eq!(repo.story("a.rs", older, 2..=2).unwrap(), one, "{key}");
        f.git(["config", "--unset", key]);
    }

    let two = repo.story("б в.rs", head, 8..=8).unwrap();
    assert_eq!(told(&two), ["more", "two", "both"]);

    // Lines of two functions are only lines.
    let lines = repo.story("б в.rs", head, 1..=1).unwrap();
    assert_eq!((lines.name.as_deref(), told(&lines)), (None, vec!["more"]));

    // On disk everything has moved, but the name is the same.
    f.write("б в.rs", &format!("\n\n\n{text}\nfn new() {{\n    3\n}}\n"));
    let moved = repo.story("б в.rs", None, 6..=6).unwrap();
    assert_eq!(moved, one);
    let new = repo.story("б в.rs", None, 14..=14).unwrap();
    assert_eq!((new.name.as_deref(), new.versions.len()), (Some("new"), 0));
}

#[test]
fn there_is_no_story_without_a_commit() {
    let f = Fixture::new();
    f.write("a.rs", "fn one() {\n}\n");
    let story = f.repo().story("a.rs", None, 1..=1).unwrap();
    assert_eq!(story.name.as_deref(), Some("one"));
    assert!(story.versions.is_empty());
}
