//! Files that somebody else is working on, too.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use common::Fixture;
use rgit_core::Overlap;

const TEXT: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";

fn shared() -> Fixture {
    let f = Fixture::new();
    f.write("файл.txt", TEXT);
    f.write("other.txt", TEXT);
    f.commit("base");
    f
}

/// Somebody changes a line of a file on a branch of the server.
fn they_change(f: &Fixture, branch: &str, file: &str, from: &str, to: &str) {
    f.git(["switch", "--detach", "main"]);
    f.write(file, &TEXT.replace(from, to));
    f.git(["add", "."]);
    commit_as(f, "Grace", branch);
}

fn commit_as(f: &Fixture, name: &str, branch: &str) {
    let email = format!("user.email={name}@example.com");
    let name = format!("user.name={name}");
    let message = format!("change {branch}");
    f.git(["-c", &name, "-c", &email, "commit", "-m", &message]);
    let place = format!("refs/remotes/origin/{branch}");
    f.git(["update-ref", &place, "HEAD"]);
    f.git(["switch", "main"]);
}

fn overlaps(f: &Fixture, paths: &[&str]) -> Vec<(String, String, String, bool)> {
    let repo = f.repo();
    let paths: Vec<_> = paths.iter().map(ToString::to_string).collect();
    let found = repo.overlaps(&repo.refs().unwrap(), &paths).unwrap();
    let told = |one: Overlap| (one.path, one.branch, one.touch.author, one.is_same_lines);
    found.into_iter().map(told).collect()
}

fn told(path: &str, branch: &str, is_same_lines: bool) -> (String, String, String, bool) {
    (path.into(), branch.into(), "Grace".into(), is_same_lines)
}

#[test]
fn the_same_and_other_lines_are_told_apart() {
    let f = shared();
    they_change(&f, "far", "файл.txt", "9", "nine");
    they_change(&f, "near", "файл.txt", "2", "two");
    f.write("файл.txt", &TEXT.replace('2', "zwei"));
    f.write("new.txt", "new");
    assert_eq!(
        overlaps(&f, &["файл.txt", "other.txt", "new.txt"]),
        [
            told("файл.txt", "origin/near", true),
            told("файл.txt", "origin/far", false)
        ]
    );
    // The other way lines end is no change.
    f.write("файл.txt", &TEXT.replace('2', "zwei").replace('\n', "\r\n"));
    assert_eq!(overlaps(&f, &["файл.txt"]).len(), 2);
    assert_eq!(overlaps(&f, &["other.txt"]), []);
}

#[test]
fn what_is_here_already_is_nobodys_business() {
    let f = shared();
    they_change(&f, "same", "файл.txt", "2", "two");
    f.write("файл.txt", &TEXT.replace('2', "two").replace('9', "nine"));
    assert_eq!(overlaps(&f, &["файл.txt"]), []);
    f.git(["commit", "-am", "taken over"]);
    f.write("файл.txt", &TEXT.replace('2', "two").replace('9', "neun"));
    assert_eq!(overlaps(&f, &["файл.txt"]), []);
}

#[test]
fn own_branches_and_merged_ones_do_not_count() {
    let f = shared();
    f.git(["switch", "--detach", "main"]);
    f.write("файл.txt", &TEXT.replace('2', "mine"));
    f.git(["commit", "-am", "mine"]);
    f.git(["update-ref", "refs/remotes/origin/mine", "HEAD"]);
    f.git(["switch", "main"]);
    they_change(&f, "merged", "файл.txt", "9", "nine");
    f.git(["merge", "--no-edit", "origin/merged"]);
    f.write("файл.txt", "all new");
    assert_eq!(overlaps(&f, &["файл.txt"]), []);
}

#[test]
fn a_commit_is_told_once_by_the_branch_it_was_made_on() {
    let f = shared();
    they_change(&f, "topic", "файл.txt", "2", "two");
    f.git(["switch", "--detach", "origin/topic"]);
    f.write("other.txt", "more");
    f.git(["add", "."]);
    commit_as(&f, "Linus", "all");
    f.write("файл.txt", &TEXT.replace('2', "zwei"));
    assert_eq!(
        overlaps(&f, &["файл.txt"]),
        [told("файл.txt", "origin/topic", true)]
    );
}

#[test]
fn deleted_new_and_binary_files() {
    let f = shared();
    f.git(["switch", "--detach", "main"]);
    f.git(["rm", "файл.txt"]);
    f.write("new.txt", "theirs");
    f.write("binary", "\0theirs");
    f.git(["add", "."]);
    commit_as(&f, "Grace", "all");
    f.write("файл.txt", "still needed");
    f.write("new.txt", "ours");
    f.write("binary", "\0ours");
    let found = overlaps(&f, &["binary", "new.txt", "файл.txt"]);
    let expected = ["binary", "new.txt", "файл.txt"].map(|path| told(path, "origin/all", true));
    assert_eq!(found, expected);
}

#[test]
fn nothing_is_said_without_commits_or_servers() {
    let f = Fixture::new();
    f.write("a.txt", "a");
    assert_eq!(overlaps(&f, &["a.txt"]), []);
    let f = shared();
    f.write("other.txt", "x");
    assert_eq!(overlaps(&f, &["other.txt"]), []);
    // Without a common commit.
    f.git(["restore", "."]);
    f.git(["switch", "--orphan", "alone"]);
    f.write("other.txt", "alone");
    f.git(["add", "."]);
    commit_as(&f, "Grace", "alone");
    f.write("other.txt", "x");
    assert_eq!(
        overlaps(&f, &["other.txt"]),
        [told("other.txt", "origin/alone", true)]
    );
}
