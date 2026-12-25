//! What is new in a branch since it was looked at, and pictures before and after a change.

#![allow(clippy::unwrap_used, reason = "a failed test may panic")]

mod common;

use common::Fixture;
use rgit_core::{Change, Comparison, FileBody, ObjectId, TwoSides};

const LINES: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n";

/// A branch with two commits on its way into `main`.
fn asked() -> (Fixture, ObjectId) {
    let f = Fixture::new();
    f.write("a.txt", LINES);
    f.commit("start");
    f.git(["checkout", "-b", "work"]);
    f.write("a.txt", &LINES.replace("two", "TWO"));
    f.commit("first");
    let seen = f.id("HEAD");
    (f, seen)
}

fn new_files(f: &Fixture, seen: ObjectId) -> Vec<(String, Change)> {
    let repo = f.repo();
    let since = repo.since(seen, f.id("work"), f.id("main")).unwrap();
    let changes = repo.changes(since.comparison()).unwrap();
    assert_eq!(changes.is_empty(), since.is_empty);
    let changes = changes.into_iter();
    changes.map(|file| (file.path, file.change)).collect()
}

fn on_main(f: &Fixture, text: &str) {
    f.git(["checkout", "main"]);
    f.write("a.txt", text);
    f.commit("theirs");
    f.git(["checkout", "work"]);
}

#[test]
fn only_later_commits_are_new() {
    let (f, seen) = asked();
    f.commit("second");
    f.commit("third");
    let since = f.repo().since(seen, f.id("work"), f.id("main")).unwrap();
    assert_eq!((since.from, since.commits), (seen, Some(2)));
    assert!(!since.is_mixed && !since.is_empty);
    let files = [("second.txt", Change::Added), ("third.txt", Change::Added)];
    assert_eq!(
        new_files(&f, seen),
        files.map(|(name, change)| (name.to_owned(), change))
    );
}

#[test]
fn what_was_merged_from_the_target_is_not_new() {
    let (f, seen) = asked();
    on_main(&f, &LINES.replace("nine", "NINE"));
    f.git(["merge", "--no-edit", "main"]);
    let since = f.repo().since(seen, f.id("work"), f.id("main")).unwrap();
    assert_eq!(since.commits, Some(1));
    assert!(since.is_empty && !since.is_mixed);
    f.commit("second");
    assert_eq!(
        new_files(&f, seen),
        [("second.txt".to_owned(), Change::Added)]
    );
}

#[test]
fn a_rebase_is_not_new_but_what_came_with_it_is() {
    let (f, seen) = asked();
    on_main(&f, &LINES.replace("nine", "NINE"));
    f.git(["rebase", "main"]);
    let since = f.repo().since(seen, f.id("work"), f.id("main")).unwrap();
    assert_eq!(since.commits, None);
    assert!(since.is_empty && !since.is_mixed);
    let before = f.git(["status", "--porcelain"]);
    assert_eq!(before, "", "nothing in the repository has changed");
    f.write("a.txt", &LINES.replace("two", "2").replace("nine", "NINE"));
    f.git(["commit", "-a", "--amend", "--no-edit"]);
    assert_eq!(
        new_files(&f, seen),
        [("a.txt".to_owned(), Change::Modified)]
    );
    // Only the line of the author, not the one that has changed below them.
    let repo = f.repo();
    let since = repo.since(seen, f.id("work"), f.id("main")).unwrap();
    let diff = repo.diff(since.comparison(), "a.txt", None, 0).unwrap();
    let lines = diff.hunks.iter().flat_map(|hunk| &hunk.lines);
    let lines: Vec<_> = lines.map(|line| &*line.text).collect();
    assert_eq!(lines, ["TWO", "2"]);
}

#[test]
fn what_cannot_be_told_apart_is_said_so() {
    let (f, seen) = asked();
    on_main(&f, &LINES.replace("two", "zwei"));
    f.git(["rebase", "-X", "theirs", "main"]);
    let since = f.repo().since(seen, f.id("work"), f.id("main")).unwrap();
    assert!(since.is_mixed);
    assert_eq!(since.from, seen);
}

const OLD: &[u8] = b"\x89PNG\0old";
const NEW: &[u8] = b"\x89PNG\0new and bigger";

fn save(f: &Fixture, name: &str, bytes: &[u8]) {
    std::fs::write(f.path().join(name), bytes).unwrap();
}

fn bodies(sides: TwoSides) -> (FileBody, FileBody) {
    (sides.old.body, sides.new.body)
}

fn bytes(bytes: &[u8]) -> FileBody {
    FileBody::Binary(bytes.to_vec())
}

#[test]
fn a_picture_has_two_sides() {
    let f = Fixture::new();
    save(&f, "я.png", OLD);
    let first = f.commit("first");
    save(&f, "я.png", NEW);
    let repo = f.repo();
    let sides =
        |comparison, path: &str, from| bodies(repo.picture(comparison, path, from).unwrap());
    let working = Comparison::Working;
    assert_eq!(sides(working, "я.png", None), (bytes(OLD), bytes(NEW)));
    // Staged or not, it is one change.
    f.git(["add", "."]);
    assert_eq!(sides(working, "я.png", None), (bytes(OLD), bytes(NEW)));
    f.git(["mv", "я.png", "b.png"]);
    let second = f.commit("second");
    let moved = (bytes(OLD), bytes(NEW));
    assert_eq!(
        sides(Comparison::Commit(second), "b.png", Some("я.png")),
        moved
    );
    let between = Comparison::Between(first, second);
    assert_eq!(sides(between, "b.png", Some("я.png")), moved);
    let made = (FileBody::Missing, bytes(OLD));
    assert_eq!(sides(Comparison::Commit(first), "я.png", None), made);
    std::fs::remove_file(f.path().join("b.png")).unwrap();
    assert_eq!(
        sides(working, "b.png", None),
        (bytes(NEW), FileBody::Missing)
    );
}

#[test]
fn a_new_picture_in_a_stash_is_found() {
    let f = Fixture::new();
    f.commit("first");
    save(&f, "a.png", NEW);
    f.git(["stash", "-u"]);
    let stash = Comparison::Commit(f.id("stash"));
    let sides = f.repo().picture(stash, "a.png", None).unwrap();
    assert_eq!(bodies(sides), (FileBody::Missing, bytes(NEW)));
}

#[test]
fn pictures_before_the_first_commit_and_from_large_storage() {
    let f = Fixture::new();
    save(&f, "a.png", NEW);
    let sides = f.repo().picture(Comparison::Working, "a.png", None);
    assert_eq!(bodies(sides.unwrap()), (FileBody::Missing, bytes(NEW)));
    let oid = "4d7a214614ab2935c943f9e0ff69d22eadbb8f32b1258daaa5e2ca24d17e2393";
    let pointer = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 9\n");
    f.write("a.png", &pointer);
    f.commit("first");
    let sides = f
        .repo()
        .picture(Comparison::Commit(f.id("HEAD")), "a.png", None);
    let new = sides.unwrap().new;
    assert_eq!((new.body, new.size), (FileBody::NotHere, 9));
}
