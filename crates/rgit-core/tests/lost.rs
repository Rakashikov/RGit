//! Commits that nothing leads to any more, and the ways to bring them back.

#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use common::Fixture;
use rgit_core::{Lost, Operation, Stop};

/// What is lost, as `summary commits how`.
fn told(lost: &[Lost]) -> Vec<String> {
    let told = lost.iter().map(|lost| {
        let how = lost.left.as_ref().map_or("?", |left| left.how.as_str());
        format!("{} {} {how}", lost.summary, lost.commits)
    });
    told.collect()
}

#[test]
fn a_reset_an_amend_and_a_deleted_branch_are_found() {
    let f = Fixture::new();
    f.commit("one");
    assert_eq!(f.repo().lost().unwrap(), []);
    f.commit("two");
    f.commit("three");
    f.git(["reset", "-q", "--hard", "HEAD~2"]);
    let lost = f.repo().lost().unwrap();
    assert_eq!(told(&lost), ["three 2 reset: moving to HEAD~2"]);

    f.git(["switch", "-qc", "тема"]);
    f.commit("on a branch");
    f.git(["switch", "-q", "main"]);
    assert_eq!(f.repo().lost().unwrap().len(), 1, "the branch still has it");
    f.git(["branch", "-qD", "тема"]);
    let lost = f.repo().lost().unwrap();
    let left = |name: &str| {
        let lost = lost.iter().find(|lost| lost.summary == name).unwrap();
        lost.left.clone().unwrap()
    };
    assert_eq!(left("on a branch").branch(), Some("тема"));

    f.commit("draft");
    f.git(["commit", "-q", "--amend", "-m", "final"]);
    let lost = f.repo().lost().unwrap();
    assert_eq!(lost.len(), 3);
    assert!(
        lost.iter()
            .any(|lost| lost.summary == "draft" && lost.commits == 1)
    );

    // A name is enough, of whatever kind.
    f.git(["tag", "-am", "kept", "kept", &lost[0].id.to_string()]);
    assert_eq!(f.repo().lost().unwrap().len(), 2);
}

#[test]
fn a_lost_commit_comes_back_as_a_branch() {
    let f = Fixture::new();
    f.commit("one");
    let id = f.commit("two");
    f.git(["reset", "-q", "--hard", "HEAD~1"]);
    let name = "back".to_owned();
    let back = Operation::CreateBranch {
        name,
        at: id,
        switch: false,
    };
    f.repo().perform(&back).unwrap();
    assert_eq!(f.repo().lost().unwrap(), []);
    assert_eq!(f.id("back"), id);
}

#[test]
fn a_deleted_stash_is_found_by_looking_deeper() {
    let f = Fixture::new();
    f.commit("one");
    for text in ["first", "second"] {
        f.write("one.txt", text);
        f.write("new file", text);
        f.git(["stash", "push", "-qu", "-m", text]);
    }
    let look = || f.repo().lost_anywhere(&Stop::default()).unwrap().unwrap();
    assert_eq!(look(), [], "what is on the list is not lost");
    f.git(["stash", "drop", "-q", "stash@{1}"]);
    assert_eq!(f.repo().lost().unwrap(), [], "no log knows about it");
    let lost = look();
    assert_eq!(told(&lost), ["On main: first 1 ?"]);
    assert!(lost[0].is_stash);

    // Back on the list.
    let store = Operation::StoreStash {
        id: lost[0].id,
        message: lost[0].summary.clone(),
    };
    f.repo().perform(&store).unwrap();
    let titles = || -> Vec<_> {
        let stashes = f.repo().stashes().unwrap();
        stashes.iter().map(|one| one.title().to_owned()).collect()
    };
    assert_eq!(titles(), ["first", "second"]);
    assert_eq!(look(), []);
}

#[test]
fn a_stopped_look_says_nothing() {
    let f = Fixture::new();
    f.commit("one");
    let stop = Stop::default();
    stop.stop();
    assert_eq!(f.repo().lost_anywhere(&stop).unwrap(), None);
}

#[test]
fn the_work_of_another_worktree_is_not_lost() {
    let f = Fixture::new();
    f.commit("one");
    let other = tempfile::tempdir().unwrap();
    let path = other.path().join("beside");
    let path = path.to_str().unwrap();
    f.git(["worktree", "add", "-q", "--detach", path]);
    f.git(["-C", path, "commit", "-q", "--allow-empty", "-m", "there"]);
    assert_eq!(f.repo().lost().unwrap(), []);
    // Its own log is read from here as well.
    f.git(["-C", path, "reset", "-q", "--hard", "HEAD~1"]);
    let lost = f.repo().lost().unwrap();
    assert_eq!(told(&lost), ["there 1 reset: moving to HEAD~1"]);
}
