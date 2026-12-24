//! Submodules and big files.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

mod common;

use common::Fixture;
use rgit_core::{Comparison, FileBody, GitCommand, Operation, Outcome, Repo, Risk, pattern_for};

/// A repository with another one at `libs/ключ`.
fn with_module() -> (Fixture, Fixture) {
    let library = Fixture::new();
    library.commit("one");
    library.commit("two");
    let f = Fixture::new();
    f.commit("base");
    let from = library.path().to_string_lossy().into_owned();
    let add = ["-c", "protocol.file.allow=always", "submodule", "add", "--"];
    let add = GitCommand::new(add).arg(from).arg("libs/ключ");
    add.run(f.path()).unwrap();
    f.git(["commit", "-m", "library"]);
    (f, library)
}

#[test]
fn submodules_are_known_and_brought_back() {
    let (f, library) = with_module();
    let [module] = &f.repo().modules().unwrap()[..] else {
        panic!("one submodule");
    };
    let two = library.id("HEAD");
    assert_eq!((&*module.path, module.wanted), ("libs/ключ", two));
    assert_eq!(module.there, Some(two));
    assert!(module.url.is_some());

    // Somebody works in there, without a branch.
    let inside = f.path().join("libs/ключ");
    let run = |args: &[&str]| GitCommand::new(args.iter().copied()).run(&inside).unwrap();
    run(&["checkout", "--detach"]);
    let author = ["-c", "user.name=Ada", "-c", "user.email=ada@example.com"];
    let commit = GitCommand::new(author).args(["commit", "--allow-empty", "-m", "new"]);
    commit.run(&inside).unwrap();
    assert!(f.repo().modules().unwrap()[0].is_moved());
    let update = Operation::UpdateModules { paths: Vec::new() };
    let risks = f.repo().risks(&update).unwrap();
    assert_eq!(risks, [Risk::LeavesInModules { count: 1 }]);
    let done = f.repo().perform(&update).unwrap();
    assert!(matches!(done, Outcome::Done(None)));
    assert!(!f.repo().modules().unwrap()[0].is_moved());
    assert!(f.repo().risks(&update).unwrap().is_empty());

    // Its files are gone, and come back.
    f.git(["submodule", "deinit", "--force", "--all"]);
    assert!(!f.repo().modules().unwrap()[0].is_loaded());
    let one = Operation::UpdateModules {
        paths: vec!["libs/ключ".into()],
    };
    f.repo().perform(&one).unwrap();
    assert!(f.repo().modules().unwrap()[0].is_loaded());
    assert!(
        Repo::discover(&inside)
            .unwrap()
            .status()
            .unwrap()
            .is_clean()
    );
}

#[test]
fn without_submodules_there_are_none() {
    let f = Fixture::new();
    assert!(f.repo().modules().unwrap().is_empty());
    f.commit("base");
    assert!(f.repo().modules().unwrap().is_empty());
}

#[test]
fn a_big_file_shows_its_size_and_not_its_pointer() {
    let f = Fixture::new();
    let oid = |digit: char| digit.to_string().repeat(64);
    let pointer = |digit, size| {
        let oid = oid(digit);
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {size}\n")
    };
    f.write("big.txt", &pointer('a', 5));
    f.git(["add", "."]);
    f.git(["commit", "-m", "big"]);
    let first = f.id("HEAD");
    f.write("big.txt", &pointer('b', 7000));
    f.git(["commit", "-am", "bigger"]);
    let second = f.id("HEAD");
    let repo = f.repo();
    let diff = |id| {
        repo.diff(Comparison::Commit(id), "big.txt", None, 3)
            .unwrap()
    };
    assert_eq!(diff(first).large(), Some((None, Some(5))));
    assert_eq!(diff(second).large(), Some((Some(5), Some(7000))));

    let missing = repo.file("big.txt", first, false).unwrap();
    assert_eq!((missing.size, missing.body), (5, FileBody::NotHere));
    let place = f.path().join(".git/lfs/objects/aa/aa");
    std::fs::create_dir_all(&place).unwrap();
    std::fs::write(place.join(oid('a')), "hello").unwrap();
    let found = repo.file("big.txt", first, false).unwrap();
    assert!(found.is_large);
    assert_eq!(found.body, FileBody::Text(vec!["hello".into()]));
}

#[test]
fn a_kind_of_file_goes_into_lfs() {
    if GitCommand::new(["lfs", "version"])
        .run(&std::env::temp_dir())
        .is_err()
    {
        return; // It is not installed here.
    }
    let f = Fixture::new();
    f.commit("base");
    f.write("a.psd", "picture");
    let before = f.state();
    let track = Operation::TrackLarge {
        pattern: "*.psd".into(),
        is_file: false,
    };
    let Outcome::Done(Some(step)) = f.repo().perform(&track).unwrap() else {
        panic!("it can be undone");
    };
    let line = "*.psd filter=lfs diff=lfs merge=lfs -text";
    assert_eq!(f.read(".gitattributes").trim_end(), line);
    f.repo().revert(&step).unwrap();
    assert_eq!(f.state(), before);
    assert_eq!(pattern_for("a.psd"), "/a.psd");
}
