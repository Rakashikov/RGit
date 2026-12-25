//! Branches that stand on each other.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod common;

use common::Fixture;
use rgit_core::{
    Error, GitCommand, Journal, Operation, Outcome, Progress, Sending, Sent, Side, Stack,
};

fn perform(f: &Fixture, journal: &mut Journal, operation: &Operation) -> bool {
    match f.repo().perform(operation).unwrap() {
        Outcome::Done(step) => {
            if let Some(step) = step {
                journal.record(*step);
            }
            true
        }
        Outcome::Paused { step, .. } => {
            journal.record(*step.unwrap());
            false
        }
        Outcome::Failed { error, .. } => panic!("{operation:?}: {error}"),
    }
}

/// Names, settings, files and index.
fn whole(f: &Fixture) -> String {
    let settings = f.git(["config", "--local", "--list"]);
    format!("{}\n{settings}", f.state())
}

fn stack(f: &Fixture) -> Stack {
    let repo = f.repo();
    let mut stacks = repo.stacks(&repo.refs().unwrap()).unwrap();
    assert_eq!(stacks.len(), 1, "{stacks:?}");
    stacks.remove(0)
}

/// `name+` stands well, `name-` stands on an old version, and the number of its own commits.
fn shape(f: &Fixture) -> String {
    let floors = stack(f).floors;
    let floors = floors.iter().map(|floor| {
        let mark = if floor.stands { '+' } else { '-' };
        format!("{}{mark}{}", floor.branch, floor.own.len())
    });
    floors.collect::<Vec<_>>().join(" ")
}

fn on(name: &str, on: &str, f: &Fixture) -> Operation {
    Operation::StackBranch {
        name: name.into(),
        on: on.into(),
        at: f.id(on),
        links: Vec::new(),
    }
}

/// main, and on it `поиск` with two commits, `page` and `top` with one each.
fn stacked() -> (Fixture, Journal) {
    let f = Fixture::new();
    f.commit("base");
    let mut journal = Journal::default();
    perform(&f, &mut journal, &on("поиск", "main", &f));
    f.commit("one");
    f.commit("two");
    perform(&f, &mut journal, &on("page", "поиск", &f));
    f.commit("three");
    perform(&f, &mut journal, &on("top", "page", &f));
    f.commit("four");
    (f, Journal::default())
}

fn restack(f: &Fixture) -> Operation {
    let (onto, floors) = stack(f).moving().unwrap();
    Operation::Restack {
        onto,
        floors,
        links: Vec::new(),
    }
}

fn subjects(f: &Fixture, branch: &str) -> String {
    f.git(["log", "--reverse", "--format=%s", branch])
        .replace('\n', " ")
}

#[test]
fn branches_follow_what_is_below_them() {
    let (f, mut journal) = stacked();
    assert_eq!(shape(&f), "поиск+2 page+1 top+1");
    f.git(["switch", "поиск"]);
    f.commit("fix");
    f.write("notes", "not committed");
    f.write("one.txt", "edited, and not committed");
    assert_eq!(shape(&f), "поиск+3 page-1 top+1");
    let before = whole(&f);
    assert!(perform(&f, &mut journal, &restack(&f)));
    assert_eq!(shape(&f), "поиск+3 page+1 top+1");
    assert_eq!(subjects(&f, "top"), "base one two fix three four");
    // Whoever stood in the middle stays there, with everything that was not committed.
    assert_eq!(f.git(["branch", "--show-current"]), "поиск");
    assert_eq!(f.read("one.txt"), "edited, and not committed");
    let after = whole(&f);
    for _ in 0..2 {
        f.repo().revert(journal.next_undo().unwrap()).unwrap();
        journal.undone();
        assert_eq!(whole(&f), before);
        f.repo().revert(journal.next_redo().unwrap()).unwrap();
        journal.redone();
        assert_eq!(whole(&f), after);
    }
}

fn rewrites_from(from: &str) {
    let (f, mut journal) = stacked();
    f.git(["switch", "поиск"]);
    f.write("two.txt", "better");
    f.git(["commit", "-a", "--amend", "-m", "two again"]);
    assert_eq!(shape(&f), "поиск+2 page-1 top+1");
    f.git(["switch", from]);
    perform(&f, &mut journal, &restack(&f));
    assert_eq!(subjects(&f, "top"), "base one two again three four");
    assert_eq!(shape(&f), "поиск+2 page+1 top+1");
    assert_eq!(f.git(["branch", "--show-current"]), from);
    assert_eq!(f.git(["status", "--porcelain"]), "");
    assert_eq!(subjects(&f, "main"), "base");
}

#[test]
fn a_rewritten_commit_is_gone_from_below() {
    rewrites_from("поиск");
}

#[test]
fn a_rewritten_commit_is_gone_from_the_middle() {
    rewrites_from("page");
}

#[test]
fn a_rewritten_commit_is_gone_from_the_top() {
    rewrites_from("top");
}

#[test]
fn a_rewritten_commit_is_gone_from_outside() {
    rewrites_from("main");
}

fn clash(ends: bool) {
    let (f, mut journal) = stacked();
    f.git(["switch", "поиск"]);
    f.write("three.txt", "the same place");
    f.git(["add", "."]);
    f.git(["commit", "-m", "clash"]);
    let before = whole(&f);
    let (onto, floors) = stack(&f).moving().unwrap();
    let forecast = f.repo().restack_forecast(onto, &floors).unwrap();
    assert_eq!(forecast, [("page".into(), vec!["three.txt".into()])]);
    assert_eq!(whole(&f), before);
    assert!(!perform(&f, &mut journal, &restack(&f)));
    if ends {
        let take = Operation::TakeSide {
            path: "three.txt".into(),
            side: Side::Theirs,
            is_deleted: false,
        };
        perform(&f, &mut journal, &take);
        let go_on = Operation::Continue(Progress::Rebase);
        assert!(perform(&f, &mut journal, &go_on));
        assert_eq!(shape(&f), "поиск+3 page+1 top+1");
        assert_eq!(subjects(&f, "top"), "base one two clash three four");
        while journal.next_undo().is_some() {
            f.repo().revert(journal.next_undo().unwrap()).unwrap();
            journal.undone();
        }
    } else {
        perform(&f, &mut journal, &Operation::Abort(Progress::Rebase));
    }
    assert_eq!(whole(&f), before);
}

#[test]
fn after_a_conflict_the_rest_follows() {
    clash(true);
}

#[test]
fn after_an_abort_everything_is_as_before() {
    clash(false);
}

#[test]
fn a_branch_that_was_squashed_into_the_trunk_is_not_moved_again() {
    let (f, mut journal) = stacked();
    let old = f.id("поиск");
    f.git(["switch", "main"]);
    f.git(["merge", "--squash", "поиск"]);
    f.git(["commit", "-m", "one and two"]);
    f.commit("others");
    let repo = f.repo();
    assert!(repo.is_contained(f.id("main"), old).unwrap());
    assert!(!repo.is_contained(f.id("main"), f.id("page")).unwrap());
    let gone = Operation::DeleteBranch {
        name: "поиск".into(),
    };
    perform(&f, &mut journal, &gone);
    assert_eq!(stack(&f).trunk, "main");
    assert_eq!(shape(&f), "page-1 top+1");
    perform(&f, &mut journal, &restack(&f));
    assert_eq!(subjects(&f, "top"), "base one and two others three four");
    assert_eq!(shape(&f), "page+1 top+1");
}

#[test]
fn a_merged_branch_is_known() {
    let (f, _) = stacked();
    f.git(["switch", "main"]);
    f.git(["merge", "--no-ff", "поиск"]);
    let floors = stack(&f).floors;
    let merged: Vec<_> = floors.iter().map(|floor| floor.is_merged).collect();
    assert_eq!(merged, [true, false, false]);
    // One without commits is new, not merged.
    perform(&f, &mut Journal::default(), &on("empty", "top", &f));
    assert!(!stack(&f).floors[3].is_merged);
}

#[test]
fn another_order() {
    let (f, mut journal) = stacked();
    let before = whole(&f);
    let order = ["page", "top", "поиск"].map(String::from);
    let (onto, floors, links) = stack(&f).rearranged(&order).unwrap();
    assert!(stack(&f).rearranged(&order[..2]).is_none());
    let change = Operation::Restack {
        onto,
        floors,
        links,
    };
    assert!(perform(&f, &mut journal, &change));
    assert_eq!(shape(&f), "page+1 top+1 поиск+2");
    assert_eq!(subjects(&f, "поиск"), "base three four one two");
    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    assert_eq!(whole(&f), before);
}

#[test]
fn out_of_the_stack_and_other_names() {
    let (f, mut journal) = stacked();
    let rename = Operation::RenameBranch {
        from: "page".into(),
        to: "the/page.v2".into(),
    };
    perform(&f, &mut journal, &rename);
    assert_eq!(shape(&f), "поиск+2 the/page.v2+1 top+1");
    let links = stack(&f).without("the/page.v2");
    perform(&f, &mut journal, &Operation::Link { links });
    assert_eq!(shape(&f), "поиск+2 top-1");
    perform(&f, &mut journal, &restack(&f));
    assert_eq!(subjects(&f, "top"), "base one two four");
    assert_eq!(subjects(&f, "the/page.v2"), "base one two three");
}

#[test]
fn branches_that_stand_on_each_other_are_noticed() {
    let f = Fixture::new();
    f.commit("base");
    for name in ["a", "b", "c"] {
        f.git(["switch", "-c", name]);
        f.commit(name);
    }
    let repo = f.repo();
    let refs = repo.refs().unwrap();
    assert!(repo.stacks(&refs).unwrap().is_empty());
    assert!(repo.chain(&refs, "a", "main").unwrap().is_empty());
    let links = repo.chain(&refs, "c", "main").unwrap();
    perform(&f, &mut Journal::default(), &Operation::Link { links });
    assert_eq!(shape(&f), "a+1 b+1 c+1");
    assert!(repo.chain(&refs, "c", "main").unwrap().is_empty());
}

#[test]
fn a_change_for_an_older_commit_takes_the_branches_along() {
    let (f, mut journal) = stacked();
    let one = f.id("поиск~1");
    f.write("one.txt", "one, corrected");
    let operation = Operation::AddTo {
        commit: one,
        base: Some(f.id("main")),
        paths: Some(vec!["one.txt".into()]),
    };
    let before = whole(&f);
    assert!(perform(&f, &mut journal, &operation));
    assert_eq!(shape(&f), "поиск+2 page+1 top+1");
    assert_eq!(f.git(["show", "поиск:one.txt"]), "one, corrected");
    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    assert_eq!(whole(&f), before);
}

#[test]
fn a_branch_in_another_folder_stays() {
    let (f, _) = stacked();
    f.git(["switch", "поиск"]);
    f.commit("fix");
    let beside = tempfile::tempdir().unwrap();
    let path = beside.path().join("there");
    f.git(["worktree", "add", &path.to_string_lossy(), "page"]);
    let before = whole(&f);
    let refused = f.repo().perform(&restack(&f));
    assert!(matches!(refused, Err(Error::OpenElsewhere { .. })));
    assert_eq!(whole(&f), before);
}

#[test]
fn all_branches_arrive_or_none() {
    let (f, mut journal) = stacked();
    let server = tempfile::tempdir().unwrap();
    let url = server.path().to_string_lossy().into_owned();
    let there = |args: &[&str]| {
        let said = GitCommand::new(args.iter().copied()).run(server.path());
        String::from_utf8(said.unwrap()).unwrap().trim().to_owned()
    };
    there(&["init", "--bare", "-b", "main"]);
    f.git(["remote", "add", "origin", &url]);
    let send = |f: &Fixture| {
        let refs = f.repo().refs().unwrap();
        let branches = stack(f).floors.into_iter().map(|floor| {
            let name = format!("origin/{}", floor.branch);
            let known = refs.remotes.iter().find(|one| one.name == name);
            Sending {
                branch: floor.branch,
                replaces: known.map(|one| one.id),
            }
        });
        Operation::SendStack {
            remote: "origin".into(),
            branches: branches.collect(),
        }
    };
    let sent = |f: &Fixture| {
        stack(f)
            .floors
            .iter()
            .map(|one| one.sent)
            .collect::<Vec<_>>()
    };
    assert_eq!(sent(&f), [Sent::Never; 3]);
    perform(&f, &mut journal, &send(&f));
    assert_eq!(sent(&f), [Sent::All; 3]);

    f.git(["switch", "поиск"]);
    f.commit("fix");
    perform(&f, &mut journal, &restack(&f));
    let replaces = |count| Sent::Replaces { count };
    assert_eq!(sent(&f), [Sent::Adds(1), replaces(1), replaces(2)]);
    let names = ["for-each-ref", "--format=%(refname) %(objectname)"];
    let old = there(&names);
    perform(&f, &mut journal, &send(&f));
    assert_eq!(sent(&f), [Sent::All; 3]);
    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    assert_eq!(there(&names), old);
    journal.undone();

    // Somebody else was faster with one of them.
    let other = tempfile::tempdir().unwrap();
    GitCommand::new(["clone", "-q", "-b", "page", &url, "."])
        .run(other.path())
        .unwrap();
    std::fs::write(other.path().join("theirs"), "theirs").unwrap();
    for args in [
        vec!["add", "."],
        vec![
            "-c",
            "user.name=B",
            "-c",
            "user.email=b@example.com",
            "commit",
            "-m",
            "theirs",
        ],
        vec!["push", "-q"],
    ] {
        GitCommand::new(args).run(other.path()).unwrap();
    }
    let now = there(&names);
    assert!(f.repo().perform(&send(&f)).is_err());
    assert_eq!(there(&names), now);
    f.git(["fetch", "-q"]);
    assert_eq!(sent(&f)[1], Sent::Foreign { count: 2 });
}

/// A server that has merged the lowest branch as one commit, and has moved the others itself.
fn merged_on_the_server() -> (Fixture, Journal, tempfile::TempDir) {
    let (f, journal) = stacked();
    let server = tempfile::tempdir().unwrap();
    let url = server.path().to_string_lossy().into_owned();
    GitCommand::new(["init", "--bare", "-q", "-b", "main"])
        .run(server.path())
        .unwrap();
    f.git(["remote", "add", "origin", &url]);
    f.git(["push", "-q", "-u", "origin", "main", "поиск", "page", "top"]);
    let service = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let who = ["-c", "user.name=Service", "-c", "user.email=s@example.com"];
        GitCommand::new(who.iter().chain(args).copied())
            .run(service.path())
            .unwrap();
    };
    run(&["clone", "-q", &url, "."]);
    run(&["merge", "-q", "--squash", "origin/поиск"]);
    run(&["commit", "-q", "-m", "All of it (#1)"]);
    run(&["switch", "-q", "page"]);
    run(&["rebase", "-q", "--onto", "main", "origin/поиск"]);
    run(&["switch", "-q", "top"]);
    run(&["rebase", "-q", "--onto", "page", "origin/page"]);
    run(&["push", "-q", "--force", "origin", "main", "page", "top"]);
    run(&["push", "-q", "origin", ":поиск"]);
    f.git(["fetch", "-q", "--prune"]);
    (f, journal, server)
}

fn outlook(f: &Fixture) -> rgit_core::Outlook {
    let repo = f.repo();
    repo.outlook(&repo.refs().unwrap(), &stack(f)).unwrap()
}

fn tidies(here: &str) {
    let (f, mut journal, _server) = merged_on_the_server();
    f.git(["switch", "-q", here]);
    f.write("notes", "not committed");
    let before = whole(&f);
    let seen = outlook(&f);
    assert_eq!(seen.merged, 1);
    assert!(perform(&f, &mut journal, &seen.tidy.unwrap()));
    assert_eq!(shape(&f), "page+1 top+1");
    assert!(stack(&f).floors.iter().all(|floor| floor.sent == Sent::All));
    let now = if here == "поиск" { "page" } else { here };
    assert_eq!(f.git(["branch", "--show-current"]), now);
    assert_eq!(f.read("notes"), "not committed");
    assert_eq!(outlook(&f), rgit_core::Outlook::default());
    f.repo().revert(journal.next_undo().unwrap()).unwrap();
    assert_eq!(whole(&f), before);
}

#[test]
fn a_merged_branch_goes_from_under_us() {
    tidies("поиск");
}

#[test]
fn a_merged_branch_goes_and_the_others_follow_the_server() {
    tidies("top");
}

#[test]
fn own_new_commits_stay_on_top_of_what_the_server_has() {
    let (f, mut journal, _server) = merged_on_the_server();
    f.git(["switch", "-q", "page"]);
    f.commit("only here");
    let seen = outlook(&f);
    assert!(perform(&f, &mut journal, &seen.tidy.unwrap()));
    assert_eq!(subjects(&f, "page"), "base All of it (#1) three only here");
    assert_eq!(shape(&f), "page+2 top-1");
    assert_eq!(stack(&f).floors[0].sent, Sent::Adds(1));
    let seen = outlook(&f);
    assert_eq!(seen.tidy, None);
    assert_eq!(seen.clashes, [("top".to_owned(), Vec::new())]);
}

#[test]
fn a_branch_becomes_a_stack_with_the_one_on_top() {
    let f = Fixture::new();
    f.commit("base");
    f.git(["switch", "-c", "a"]);
    f.commit("one");
    let repo = f.repo();
    let refs = repo.refs().unwrap();
    assert_eq!(repo.main_branch(&refs).as_deref(), Some("main"));
    let links = repo.foundation(&refs, "a", "main").unwrap();
    let above = Operation::StackBranch {
        name: "b".into(),
        on: "a".into(),
        at: f.id("a"),
        links,
    };
    perform(&f, &mut Journal::default(), &above);
    assert_eq!(shape(&f), "a+1 b+0");
    assert_eq!(stack(&f).trunk, "main");
    assert_eq!(stack(&f).floors[0].own[0].subject, "one");
    // A branch that goes on where a stack ends belongs to it.
    f.git(["switch", "-c", "c"]);
    f.commit("two");
    let links = f
        .repo()
        .foundation(&f.repo().refs().unwrap(), "c", "main")
        .unwrap();
    perform(&f, &mut Journal::default(), &Operation::Link { links });
    assert!(shape(&f).ends_with("c+1"), "{}", shape(&f));
}
