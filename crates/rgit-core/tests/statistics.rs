//! What a project says about itself, counted from real repositories.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use common::Fixture;
use rgit_core::{Slice, Statistics};

const DAY: i64 = 24 * 60 * 60;
/// Tuesday, 14 November 2023, 22:13 in UTC.
const START: i64 = 1_700_000_000;

fn commit(f: &Fixture, name: &str, time: i64, zone: &str, message: &str) {
    f.git(["add", "."]);
    let date = format!("--date=@{time} {zone}");
    let author = format!("--author={name} <{name}@example.com>");
    f.git(["commit", "-m", message, &date, &author]);
}

fn read(f: &Fixture) -> Statistics {
    let repo = f.repo();
    let refs = repo.refs().unwrap();
    let mut statistics = repo.statistics(&refs, &Statistics::default()).unwrap();
    repo.count_lines(&mut statistics, 100).unwrap();
    statistics
}

fn project() -> Fixture {
    let f = Fixture::new();
    f.write("a.rs", "1\n2\n3\n");
    commit(&f, "Ada", START, "+0000", "Add a");
    f.write("a.rs", "1\n2\n4\n");
    f.write("b.md", "x\n");
    commit(&f, "Bob", START + DAY, "+0300", "fix: a");
    f.git(["mv", "a.rs", "c.rs"]);
    commit(&f, "Ada", START + 40 * DAY, "+0000", "Move a");
    f
}

#[test]
fn an_empty_repository_has_nothing_to_tell() {
    let f = Fixture::new();
    let statistics = read(&f);
    assert!(statistics.commits.is_empty() && statistics.is_counted());
    let digest = statistics.digest(Slice::default(), START);
    assert_eq!(digest.totals.commits, 0);
    assert_eq!(digest.buckets.len(), 1);
}

#[test]
fn commits_people_lines_and_files_are_counted() {
    let f = project();
    let statistics = read(&f);
    let digest = statistics.digest(Slice::default(), START + 41 * DAY);
    let totals = digest.totals;
    assert_eq!(
        (totals.commits, totals.people, totals.active_days),
        (3, 2, 3)
    );
    assert_eq!((totals.added, totals.removed), (5, 1));
    assert_eq!(digest.buckets.len(), 42);
    assert_eq!(digest.buckets.iter().map(|day| day.commits).sum::<u32>(), 3);
    assert_eq!(
        digest.calendar.iter().map(|day| day.commits).sum::<u32>(),
        3
    );
    // Bob's clock was three hours ahead: past midnight, so on Thursday.
    assert_eq!(digest.clock[1][22], 1);
    assert_eq!(digest.clock[3][1], 1);
    assert_eq!(&*statistics.people[digest.people[0].ix], "Ada");
    assert_eq!(digest.people[0].trend.iter().sum::<u32>(), 2);
    assert_eq!(digest.people[0].commits, 2);
    assert_eq!(digest.people[0].active_days, 2);
    assert_eq!(digest.people[0].last, START + 40 * DAY);
    // Moving a file changes no lines, and it goes on under its new name.
    let names: Vec<_> = digest.files.iter().map(|file| &*file.name).collect();
    assert_eq!(names, ["a.rs", "b.md", "c.rs"]);
    assert_eq!(&*digest.kinds[0].name, ".rs");
    let words: Vec<_> = digest.words.iter().map(|word| &*word.name).collect();
    assert_eq!(words, ["Add", "Fix", "Move"]);
    assert_eq!(digest.biggest.len(), 2);
}

#[test]
fn a_slice_counts_its_period_and_its_person() {
    let f = project();
    let statistics = read(&f);
    let now = START + 41 * DAY;
    let month = Slice {
        days: Some(30),
        person: None,
    };
    let digest = statistics.digest(month, now);
    assert_eq!(digest.totals.commits, 1);
    assert_eq!(digest.before.unwrap().commits, 2);
    assert_eq!(digest.buckets.len(), 30);
    let bob = statistics.people.iter().position(|name| &**name == "Bob");
    let digest = statistics.digest(
        Slice {
            days: None,
            person: bob,
        },
        now,
    );
    assert_eq!(digest.totals.commits, 1);
    // The others stay in the list, to choose them next.
    assert_eq!(digest.people.len(), 2);
}

#[test]
fn stashes_are_left_out_and_counted_commits_are_kept() {
    let f = project();
    f.write("c.rs", "other\n");
    f.git(["stash"]);
    let statistics = read(&f);
    assert_eq!(statistics.commits.len(), 3);
    let repo = f.repo();
    let again = repo.statistics(&repo.refs().unwrap(), &statistics).unwrap();
    assert!(again.is_counted());
    assert_eq!(again.commits, statistics.commits);
}
