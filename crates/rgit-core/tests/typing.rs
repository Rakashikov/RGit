//! Commands that the user types, on real repositories.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use std::time::{Duration, Instant};

use common::Fixture;
use rgit_core::{Answer, Journal, Stop, Typed};

fn type_in(f: &Fixture, line: &str) -> (Answer, String) {
    let mut said = Vec::new();
    let typed = Typed::parse(line).unwrap();
    let mut say = |text: &[u8]| said.extend_from_slice(text);
    let answer = f.repo().type_in(&typed, 80, &Stop::default(), &mut say);
    (answer, String::from_utf8(said).unwrap())
}

fn started() -> Fixture {
    let f = Fixture::new();
    for name in ["first", "second"] {
        f.write(name, name);
        f.git(["add", "."]);
        f.git(["commit", "-m", name]);
    }
    f
}

#[test]
fn it_prints_in_colour_and_says_how_it_ended() {
    let f = started();
    let (answer, said) = type_in(&f, "git log --oneline");
    assert!(answer.is_success());
    assert!(
        said.contains("second") && said.contains("\u{1b}["),
        "{said}"
    );
    let (answer, said) = type_in(&f, "switch missing");
    assert!(!answer.is_success());
    assert!(said.contains("missing"), "{said}");
    assert!(String::from_utf8_lossy(&answer.said).contains("missing"));
}

#[test]
fn what_was_typed_can_be_taken_back() {
    let f = started();
    let before = f.git(["rev-parse", "HEAD"]);
    f.write("third", "third");
    let (answer, _) = type_in(&f, "add . && commit -m 'my third'");
    assert!(answer.is_success());
    assert_eq!(f.git(["log", "-1", "--format=%s"]), "my third");
    // One for each of the two commands.
    assert_eq!(answer.steps.len(), 2);
    f.repo().revert(&answer.steps[1]).unwrap();
    assert_eq!(f.git(["rev-parse", "HEAD"]), before);
    // Like the undo of a commit made with the button: the work is still there.
    assert_eq!(f.git(["diff", "--cached", "--name-only"]), "third");
    f.repo().revert(&answer.steps[0]).unwrap();
    assert_eq!(f.git(["status", "--porcelain"]), "?? third");
}

#[test]
fn an_alias_is_taken_back_like_what_it_stands_for() {
    let f = started();
    f.git(["config", "alias.ci", "commit"]);
    f.write("third", "third");
    f.git(["add", "."]);
    let (answer, _) = type_in(&f, "ci -m x");
    f.repo().revert(&answer.steps[0]).unwrap();
    assert_eq!(f.git(["diff", "--cached", "--name-only"]), "third");
}

#[test]
fn the_rest_does_not_run_after_a_failure() {
    let f = started();
    let (answer, _) = type_in(&f, "switch missing && branch new");
    assert!(!answer.is_success());
    assert_eq!(f.git(["branch", "--list", "new"]), "");
}

#[test]
fn a_merge_with_conflicts_is_left_for_the_user() {
    let f = started();
    f.git(["switch", "-c", "side", "HEAD~1"]);
    f.write("second", "other");
    f.git(["add", "."]);
    f.git(["commit", "-m", "other"]);
    let head = f.git(["rev-parse", "HEAD"]);
    let (answer, _) = type_in(&f, "merge main");
    assert!(answer.is_paused);
    let mut journal = Journal::default();
    answer
        .steps
        .into_iter()
        .for_each(|step| journal.record(step));
    f.write("second", "both");
    let typed = Typed::parse("add . && commit --no-edit").unwrap();
    let answer = f.repo().type_in(&typed, 80, &Stop::default(), &mut |_| ());
    assert!(!answer.is_paused);
    answer
        .steps
        .into_iter()
        .for_each(|step| journal.record(step));
    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    assert_eq!(f.git(["rev-parse", "HEAD"]), head);
}

#[test]
fn a_running_command_can_be_stopped() {
    let f = started();
    f.git(["config", "alias.wait", "!echo begun; sleep 30"]);
    let stop = Stop::default();
    let typed = Typed::parse("wait").unwrap();
    let begun = Instant::now();
    let answer = std::thread::scope(|scope| {
        let mut say = |_: &[u8]| {
            let stop = stop.clone();
            scope.spawn(move || stop.stop());
        };
        f.repo().type_in(&typed, 80, &stop, &mut say)
    });
    assert!(answer.was_stopped && !answer.is_success());
    assert!(begun.elapsed() < Duration::from_secs(15));
}
