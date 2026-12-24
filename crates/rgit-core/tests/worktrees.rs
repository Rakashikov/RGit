//! Several folders of one repository.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod common;

use std::path::{Path, PathBuf};

use common::Fixture;
use rgit_core::{Error, GitCommand, Head, Journal, Operation, Outcome, Repo, Risk, WorktreeFrom};

struct Beside {
    f: Fixture,
    dir: tempfile::TempDir,
}

impl Beside {
    fn new() -> Self {
        let f = Fixture::new();
        f.commit("base");
        f.git(["branch", "side"]);
        f.commit("main");
        let dir = tempfile::tempdir().unwrap();
        Self { f, dir }
    }

    fn place(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn add(&self, name: &str, branch: &str, from: WorktreeFrom) -> Operation {
        Operation::AddWorktree {
            path: self.place(name).to_string_lossy().into_owned(),
            branch: branch.into(),
            from,
        }
    }

    /// The way the list names it.
    fn remove(&self, name: &str) -> Operation {
        let refs = self.f.repo().refs().unwrap();
        let known = refs.worktrees.iter().find(|one| one.name() == name);
        Operation::RemoveWorktree {
            path: known.unwrap().path.to_string_lossy().into_owned(),
        }
    }

    fn perform(&self, journal: &mut Journal, operation: &Operation) {
        match self.f.repo().perform(operation).unwrap() {
            Outcome::Done(Some(step)) => journal.record(*step),
            other => panic!("{operation:?}: {other:?}"),
        }
    }

    fn undo(&self, journal: &mut Journal) -> rgit_core::Result<()> {
        self.f.repo().revert(journal.next_undo().unwrap())?;
        journal.undone();
        Ok(())
    }

    fn redo(&self, journal: &mut Journal) {
        self.f.repo().revert(journal.next_redo().unwrap()).unwrap();
        journal.redone();
    }

    fn names(&self) -> Vec<String> {
        let refs = self.f.repo().refs().unwrap();
        refs.worktrees.iter().map(|one| one.name()).collect()
    }
}

fn git<const N: usize>(dir: &Path, args: [&str; N]) -> String {
    let output = GitCommand::new(args).run(dir).unwrap();
    String::from_utf8(output).unwrap().trim().to_owned()
}

#[test]
fn worktrees_are_listed_from_each_of_them() {
    let b = Beside::new();
    assert!(b.f.repo().refs().unwrap().worktrees.is_empty());
    b.perform(
        &mut Journal::default(),
        &b.add("рядом", "side", WorktreeFrom::Existing),
    );

    let refs = b.f.repo().refs().unwrap();
    let [main, side] = &refs.worktrees[..] else {
        panic!("{:?}", refs.worktrees);
    };
    assert!(main.is_main && main.is_current && !side.is_main && !side.is_current);
    assert_eq!(side.name(), "рядом");
    assert_eq!(side.head.branch(), Some("side"));
    assert_eq!(refs.elsewhere("side"), Some(side));
    assert_eq!(refs.elsewhere("main"), None);

    let there = Repo::discover(b.place("рядом")).unwrap().refs().unwrap();
    assert!(there.worktrees[0].is_main && there.worktrees[1].is_current);
    assert!(there.elsewhere("main").is_some());

    std::fs::remove_dir_all(b.place("рядом")).unwrap();
    assert!(b.f.repo().refs().unwrap().worktrees[1].is_missing);
    // One that is gone can still be taken off the list.
    let remove = b.remove("рядом");
    assert_eq!(b.f.repo().risks(&remove).unwrap(), []);
    b.perform(&mut Journal::default(), &remove);
    assert!(b.names().is_empty());
}

#[test]
fn a_new_worktree_is_undone_and_redone() {
    let b = Beside::new();
    b.f.git(["update-ref", "refs/remotes/origin/topic", "side"]);
    b.f.git(["config", "remote.origin.url", "nowhere"]);
    b.f.git([
        "config",
        "remote.origin.fetch",
        "+refs/heads/*:refs/remotes/origin/*",
    ]);
    let base = b.f.id("side");
    for (branch, from) in [
        ("side", WorktreeFrom::Existing),
        ("fresh", WorktreeFrom::New(base)),
        ("topic", WorktreeFrom::Remote("origin/topic".into())),
    ] {
        let mut journal = Journal::default();
        let before = b.f.state();
        b.perform(&mut journal, &b.add("there", branch, from));
        let after = b.f.state();
        assert_eq!(git(&b.place("there"), ["branch", "--show-current"]), branch);
        b.undo(&mut journal).unwrap();
        assert_eq!(b.f.state(), before, "{branch}");
        assert!(!b.place("there").exists() && b.names().is_empty());
        b.redo(&mut journal);
        assert_eq!(b.f.state(), after, "{branch}");
        assert!(b.place("there").exists());
        b.undo(&mut journal).unwrap();
    }
}

#[test]
fn a_removed_worktree_comes_back_with_its_changes() {
    let b = Beside::new();
    let mut journal = Journal::default();
    b.perform(
        &mut journal,
        &b.add("there", "side", WorktreeFrom::Existing),
    );
    let there = b.place("there");
    std::fs::write(there.join("base.txt"), "staged").unwrap();
    git(&there, ["add", "."]);
    std::fs::write(there.join("base.txt"), "not staged").unwrap();
    std::fs::write(there.join("new.txt"), "new").unwrap();
    let status = || {
        git(
            &there,
            ["status", "--porcelain=v2", "--untracked-files=all"],
        )
    };
    let before = status();

    let remove = b.remove("there");
    assert_eq!(
        b.f.repo().risks(&remove).unwrap(),
        [Risk::DiscardsChanges { files: 2 }]
    );
    b.perform(&mut journal, &remove);
    assert!(!there.exists());

    b.undo(&mut journal).unwrap();
    assert_eq!(status(), before);
    let read = |name: &str| std::fs::read_to_string(there.join(name)).unwrap();
    assert_eq!(read("base.txt"), "not staged");
    assert_eq!(read("new.txt"), "new");
    assert_eq!(git(&there, ["show", ":base.txt"]), "staged");

    b.redo(&mut journal);
    assert!(!there.exists());
    b.undo(&mut journal).unwrap();
    // With more work in it, it stays.
    std::fs::write(there.join("later.txt"), "later").unwrap();
    let mut again = journal.clone();
    b.f.repo().revert(again.next_redo().unwrap()).unwrap_err();
    again = journal;
    let refused = b.undo(&mut again).unwrap_err();
    assert!(
        matches!(refused, Error::WorktreeInUse { .. }),
        "{refused:?}"
    );
    assert_eq!(read("later.txt"), "later");
}

#[test]
fn a_detached_worktree_and_ignored_files_are_a_risk() {
    let b = Beside::new();
    let there = b.place("there");
    b.f.git(["worktree", "add", "--detach", &there.to_string_lossy()]);
    git(
        &there,
        [
            "-c",
            "user.name=a",
            "-c",
            "user.email=a@b",
            "commit",
            "--allow-empty",
            "-m",
            "loose",
        ],
    );
    std::fs::write(b.f.path().join(".git/info/exclude"), "target/\n.env\n").unwrap();
    std::fs::create_dir(there.join("target")).unwrap();
    for name in ["target/a", "target/b", ".env"] {
        std::fs::write(there.join(name), "x").unwrap();
    }
    let remove = b.remove("there");
    assert_eq!(
        b.f.repo().risks(&remove).unwrap(),
        [
            Risk::LosesIgnored { count: 2 },
            Risk::LosesCommits { count: 1 }
        ]
    );
    let mut journal = Journal::default();
    let head = git(&there, ["rev-parse", "HEAD"]);
    b.perform(&mut journal, &remove);
    b.undo(&mut journal).unwrap();
    assert_eq!(git(&there, ["rev-parse", "HEAD"]), head);
    let refs = Repo::discover(&there).unwrap().refs().unwrap();
    assert!(matches!(refs.head, Head::Detached { .. }));
}

#[test]
fn work_in_one_folder_leaves_the_undo_of_the_other_alone() {
    let b = Beside::new();
    let mut journal = Journal::default();
    b.perform(
        &mut journal,
        &b.add("there", "side", WorktreeFrom::Existing),
    );
    b.perform(
        &mut journal,
        &Operation::CreateBranch {
            name: "here".into(),
            at: b.f.id("main"),
            switch: false,
        },
    );
    let there = b.place("there");
    std::fs::write(there.join("side.txt"), "side").unwrap();
    git(&there, ["add", "."]);
    git(&there, ["commit", "-m", "side"]);
    b.undo(&mut journal).unwrap();
    assert!(b.f.repo().refs().unwrap().branch("here").is_none());
}

#[test]
fn the_open_and_the_main_worktree_stay() {
    let b = Beside::new();
    b.perform(
        &mut Journal::default(),
        &b.add("there", "side", WorktreeFrom::Existing),
    );
    let there = Repo::discover(b.place("there")).unwrap();
    let refused = there.perform(&b.remove("there")).unwrap_err();
    assert!(matches!(refused, Error::InsideWorktree), "{refused:?}");
    let main = b.f.repo().refs().unwrap().worktrees[0].path.clone();
    there
        .perform(&Operation::RemoveWorktree {
            path: main.to_string_lossy().into_owned(),
        })
        .unwrap_err();
    assert!(b.f.path().join("main.txt").exists());
}
