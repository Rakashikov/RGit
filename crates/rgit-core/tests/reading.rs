#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use common::Fixture;
use rgit_core::{Change, Divergence, Error, Head, PAGE_ROWS, Repo};

#[test]
fn history_contains_merges_with_both_parents() {
    let f = Fixture::new();
    f.commit("Первый");
    f.git(["switch", "-c", "side"]);
    f.commit("side");
    f.git(["switch", "main"]);
    f.commit("main");
    f.git(["merge", "--no-ff", "side", "-m", "merge\n\nDetails"]);

    let pages = f.pages();
    assert_eq!(pages.len(), 1);
    let page = &pages[0];
    assert_eq!((page.commits.len(), page.graph.len()), (4, 4));
    let merge = page
        .commits
        .iter()
        .find(|c| &*c.summary == "merge")
        .unwrap();
    assert_eq!(merge.parents.len(), 2);
    let first = page.commits.iter().find(|c| c.parents.is_empty()).unwrap();
    assert_eq!((&*first.summary, &*first.author), ("Первый", "Ада"));
    assert_eq!(page.graph.width(), 2);
}

#[test]
fn history_comes_in_full_pages_and_stops_on_request() {
    let f = Fixture::new();
    let count = PAGE_ROWS + 3;
    // One call of fast-import instead of hundreds of `git commit`.
    let stream: String = (0..count)
        .map(|n| {
            format!(
                "commit refs/heads/main\ncommitter A <a@example.com> {} +0000\ndata 1\n{}\n",
                1_700_000_000 + n,
                n % 10
            )
        })
        .collect();
    rgit_core::GitCommand::new(["fast-import", "--quiet"])
        .input(stream)
        .run(f.path())
        .unwrap();

    let sizes: Vec<_> = f.pages().iter().map(|page| page.commits.len()).collect();
    assert_eq!(sizes, [PAGE_ROWS, 3]);

    let repo = f.repo();
    let mut calls = 0;
    let refs = repo.refs().unwrap();
    repo.read_history(&refs, refs.tips(), |_| {
        calls += 1;
        std::ops::ControlFlow::Break(())
    })
    .unwrap();
    assert_eq!(calls, 1);
}

#[test]
fn a_new_repository_is_empty_and_not_an_error() {
    let f = Fixture::new();
    let refs = f.repo().refs().unwrap();
    assert_eq!(
        refs.head,
        Head::Unborn {
            name: "main".into()
        }
    );
    assert!(f.history().is_empty());
    assert!(f.repo().status().unwrap().is_clean());
}

#[test]
fn a_plain_folder_is_not_a_repository() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(
        Repo::discover(dir.path()),
        Err(Error::NotARepository { .. })
    ));
}

#[test]
fn refs_know_the_detached_head_and_annotated_tags() {
    let f = Fixture::new();
    let first = f.commit("one");
    f.git(["tag", "-a", "v1", "-m", "Version 1"]);
    f.commit("two");
    f.git(["switch", "--detach", "v1"]);

    let refs = f.repo().refs().unwrap();
    assert_eq!(refs.head, Head::Detached { id: first });
    assert_eq!((refs.tags[0].name.as_str(), refs.tags[0].id), ("v1", first));
    assert_eq!(refs.current(), None);
}

#[test]
fn unpublished_commits_and_divergence_are_counted_against_the_server() {
    let server = Fixture::new();
    server.commit("one");
    let f = Fixture::new();
    f.git(["remote", "add", "origin", server.path().to_str().unwrap()]);
    f.git(["fetch", "origin"]);
    f.git(["reset", "--hard", "origin/main"]);
    f.git(["branch", "--set-upstream-to=origin/main"]);
    f.commit("mine");
    server.commit("theirs");
    f.git(["fetch", "origin"]);

    let repo = f.repo();
    let refs = repo.refs().unwrap();
    let main = refs.current().unwrap();
    assert_eq!(main.upstream.as_ref().unwrap().name, "origin/main");
    assert_eq!(
        repo.divergence(main).unwrap(),
        Some(Divergence {
            ahead: 1,
            behind: 1
        })
    );
    let published: Vec<_> = f
        .history()
        .iter()
        .map(|c| (c.summary.to_string(), c.is_published))
        .collect();
    assert_eq!(published.len(), 3);
    assert!(
        published
            .iter()
            .all(|(summary, is)| *is == (summary != "mine")),
        "{published:?}"
    );
}

#[test]
fn status_tells_staged_unstaged_renamed_and_untracked_apart() {
    let f = Fixture::new();
    f.commit("a");
    f.commit("old name");
    f.write("a.txt", "staged");
    f.git(["add", "a.txt"]);
    f.write("a.txt", "and changed again");
    f.git(["mv", "old name.txt", "имя с пробелом.txt"]);
    f.write("new.txt", "");

    let status = f.repo().status().unwrap();
    let find = |path: &str| status.files.iter().find(|file| file.path == path).unwrap();
    let a = find("a.txt");
    assert_eq!(
        (a.staged, a.unstaged),
        (Some(Change::Modified), Some(Change::Modified))
    );
    let renamed = find("имя с пробелом.txt");
    assert_eq!(renamed.staged, Some(Change::Renamed));
    assert_eq!(renamed.from.as_ref().unwrap(), "old name.txt");
    assert_eq!(find("new.txt").unstaged, Some(Change::Untracked));
    assert_eq!((status.files.len(), status.tracked().count()), (3, 2));
}

#[test]
fn a_parent_comes_after_its_child_even_within_one_second() {
    let f = Fixture::new();
    // A rebase writes many commits in one second, and a branch may point into the middle.
    for ix in 0..6 {
        f.write("file", &ix.to_string());
        f.git(["add", "."]);
        f.git(["commit", "-m", &ix.to_string(), "--date=@1000000000 +0000"]);
        f.git(["branch", &format!("at-{ix}")]);
    }
    let history = f.history();
    assert_eq!(history.len(), 6);
    for (ix, commit) in history.iter().enumerate() {
        for parent in &commit.parents {
            let row = history.iter().position(|other| other.id == *parent);
            assert!(row.unwrap() > ix, "a parent is above its child");
        }
    }
}

#[test]
fn the_size_of_a_commit_is_its_number_of_files() {
    let f = Fixture::new();
    f.commit("one");
    for name in ["a", "commit b"] {
        std::fs::write(f.path().join(name), name).unwrap();
    }
    f.git(["add", "."]);
    f.git(["commit", "-m", "two"]);
    let sizes = f.repo().sizes(1).unwrap();
    assert_eq!(sizes.values().copied().collect::<Vec<_>>(), [2]);
}

#[test]
fn a_deleted_file_still_tells_who_wrote_it() {
    let f = Fixture::new();
    f.write("gone", "one\n");
    f.git(["add", "."]);
    f.git(["commit", "-m", "one"]);
    std::fs::remove_file(f.path().join("gone")).unwrap();
    assert_eq!(f.repo().blame("gone", None).unwrap().len(), 1);
}

/// Clocks go wrong. A parent can be newer than its children, and still each commit of the server
/// is known as such, in the row it has already as well as below.
#[test]
fn published_commits_are_known_with_wrong_clocks() {
    let f = Fixture::new();
    // With names of files as messages nothing has to be merged.
    let commit = |name: &str, time: u32| {
        f.write(name, name);
        f.git(["add", "."]);
        let date = format!("@{time} +0000");
        let done = std::process::Command::new("git")
            .args(["commit", "--quiet", "-m", name])
            .env("GIT_COMMITTER_DATE", date)
            .current_dir(f.path())
            .status()
            .unwrap();
        assert!(done.success());
    };
    commit("first", 1_000);
    commit("early", 9_000);
    f.git(["branch", "there"]);
    commit("mine", 8_000);
    f.git(["switch", "there"]);
    // The walk comes to "mine" first, and from there to "early", long before this one.
    commit("theirs", 2_000);
    let there = f.id("HEAD").to_string();
    f.git(["remote", "add", "origin", "nowhere"]);
    f.git(["update-ref", "refs/remotes/origin/there", &there]);
    f.git(["switch", "main"]);
    let mut unsent: Vec<_> = f
        .history()
        .iter()
        .filter(|commit| !commit.is_published)
        .map(|commit| commit.id.to_string())
        .collect();
    unsent.sort_unstable();
    let said = f.git(["rev-list", "--branches", "--not", "--remotes"]);
    assert_eq!(unsent.join("\n"), said);
}

#[test]
fn servers_are_read_from_the_settings() {
    let f = Fixture::new();
    f.git(["remote", "add", "origin", "https://example.com/a.git"]);
    f.git(["remote", "add", "fork.of/ada", "../other place"]);
    f.git([
        "remote",
        "set-url",
        "--add",
        "origin",
        "https://example.com/b.git",
    ]);
    let repo = f.repo();
    let remote = |name: &str, url: &str| (name.to_owned(), url.to_owned());
    let origin = remote("origin", "https://example.com/a.git");
    let fork = remote("fork.of/ada", "../other place");
    assert_eq!(repo.remotes().unwrap(), [origin.clone(), fork]);
    // The same repository sees what has changed since.
    f.git(["remote", "remove", "fork.of/ada"]);
    assert_eq!(repo.remotes().unwrap(), [origin]);
}
