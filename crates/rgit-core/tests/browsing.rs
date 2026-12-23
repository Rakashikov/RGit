#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use common::Fixture;
use rgit_core::{FileBody, NodeKind, ObjectId, Tree};

fn paths(tree: &Tree, rows: Vec<usize>) -> Vec<&str> {
    rows.into_iter().map(|ix| &*tree.nodes[ix].path).collect()
}

fn write(f: &Fixture, file: &str, text: &str) {
    let path = f.path().join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Everything there is, and nothing else.
fn commit(f: &Fixture, message: &str) -> ObjectId {
    f.git(["add", "."]);
    f.git(["commit", "-m", message]);
    f.id("HEAD")
}

fn project() -> Fixture {
    let f = Fixture::new();
    write(&f, "README.md", "\u{feff}Hello\r\n\tworld");
    write(&f, "src/net/client.rs", "one\ntwo\n");
    write(&f, "src/main.rs", "main\n");
    write(&f, "src/папка/[a] файл.txt", "текст");
    write(&f, "build.rs", "");
    f
}

#[test]
fn a_tree_lists_folders_before_files_and_opens_one_by_one() {
    let f = project();
    let id = commit(&f, "all");
    let tree = f.repo().tree(id, None).unwrap().unwrap();
    assert_eq!(tree.files(), 5);
    let closed = tree.visible(|_| false);
    assert_eq!(paths(&tree, closed), ["src", "build.rs", "README.md"]);
    let open = tree.visible(|path| path == "src");
    assert_eq!(
        paths(&tree, open),
        [
            "src",
            "src/net",
            "src/папка",
            "src/main.rs",
            "build.rs",
            "README.md"
        ]
    );
    assert_eq!(
        paths(&tree, tree.children("src")),
        ["src/net", "src/папка", "src/main.rs"]
    );
    assert!(tree.children("src/main.rs").is_empty());
    for (ix, node) in tree.nodes.iter().enumerate() {
        assert_eq!(tree.find(&node.path), Some(ix));
    }
    assert_eq!(tree.find("src/net/none"), None);
    assert_eq!(tree.find("sr"), None);

    // Nothing is read twice for the same files.
    f.git(["commit", "--allow-empty", "-m", "nothing"]);
    assert_eq!(f.repo().tree(f.id("HEAD"), tree.id).unwrap(), None);
}

#[test]
fn a_search_finds_names_before_folders() {
    let f = project();
    let id = commit(&f, "all");
    let tree = f.repo().tree(id, None).unwrap().unwrap();
    let find = |text| paths(&tree, tree.search(text, 10));
    assert_eq!(find("CLIENT"), ["src/net/client.rs"]);
    assert_eq!(find("net"), ["src/net", "src/net/client.rs"]);
    assert_eq!(find("src rs").len(), 2);
    assert_eq!(find(r"src\main"), ["src/main.rs"]);
    assert_eq!(find("ФАЙЛ"), ["src/папка/[a] файл.txt"]);
    assert!(find("  ").is_empty());
}

#[test]
fn a_file_is_shown_as_it_was_in_its_commit() {
    let f = project();
    std::fs::write(f.path().join("logo.png"), b"\x89PNG\0\x01").unwrap();
    let old = commit(&f, "all");
    write(&f, "src/main.rs", "changed\n");
    std::fs::remove_file(f.path().join("build.rs")).unwrap();
    let new = commit(&f, "second");
    let repo = f.repo();
    let body = |path: &str, at| repo.file(path, at, false).unwrap().body;
    let text = |lines: &[&str]| FileBody::Text(lines.iter().map(|line| (*line).into()).collect());
    assert_eq!(body("src/main.rs", old), text(&["main"]));
    assert_eq!(body("src/main.rs", new), text(&["changed"]));
    assert_eq!(body("README.md", new), text(&["Hello", "    world"]));
    assert_eq!(body("src/папка/[a] файл.txt", new), text(&["текст"]));
    assert_eq!(body("build.rs", old), text(&[]));
    assert_eq!(body("build.rs", new), FileBody::Missing);
    assert_eq!(body("src", new), FileBody::Missing);
    assert_eq!(body("logo.png", new), FileBody::Binary(Vec::new()));
    let picture = repo.file("logo.png", new, true).unwrap();
    assert_eq!(picture.size, 6);
    assert_eq!(picture.body, FileBody::Binary(b"\x89PNG\0\x01".to_vec()));

    let copy = f.path().join("copy");
    repo.save_file("src/main.rs", old, &copy).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), b"main\n");
    assert!(repo.save_file("build.rs", new, &copy).is_err());
}

#[test]
fn links_and_other_repositories_are_told_apart() {
    let f = project();
    commit(&f, "all");
    let head = f.id("HEAD");
    std::fs::write(f.path().join("target"), "src/main.rs").unwrap();
    let blob = f.git(["hash-object", "-w", "target"]);
    std::fs::remove_file(f.path().join("target")).unwrap();
    f.git([
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("120000,{blob},link"),
    ]);
    f.git([
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{head},module"),
    ]);
    f.git(["commit", "-m", "special"]);
    let id = f.id("HEAD");
    let repo = f.repo();
    let tree = repo.tree(id, None).unwrap().unwrap();
    let kind = |path| tree.nodes[tree.find(path).unwrap()].kind;
    assert_eq!(
        (kind("link"), kind("module")),
        (NodeKind::Link, NodeKind::Module)
    );
    let body = |path| repo.file(path, id, false).unwrap().body;
    assert_eq!(body("link"), FileBody::Link("src/main.rs".into()));
    assert_eq!(body("module"), FileBody::Module(head));
}

#[test]
fn a_folder_knows_who_changed_what_last() {
    let f = project();
    let first = commit(&f, "first");
    write(&f, "src/net/client.rs", "three\n");
    let second = commit(&f, "second");
    let repo = f.repo();
    let last = |at, folder: &str| {
        let mut last: Vec<_> = repo.last_changes(at, folder).unwrap().into_iter().collect();
        last.sort_by(|a, b| a.0.cmp(&b.0));
        last.into_iter()
            .map(|(name, version)| (name, version.id))
            .collect::<Vec<_>>()
    };
    let list = |entries: &[(&str, _)]| -> Vec<_> {
        entries
            .iter()
            .map(|(name, id)| ((*name).to_owned(), *id))
            .collect()
    };
    assert_eq!(
        last(second, ""),
        list(&[("README.md", first), ("build.rs", first), ("src", second)])
    );
    assert_eq!(
        last(second, "src"),
        list(&[("main.rs", first), ("net", second), ("папка", first)])
    );
    assert_eq!(last(first, "src/net"), list(&[("client.rs", first)]));
    let tree = repo.tree(second, None).unwrap().unwrap();
    let file = tree.nodes[tree.find("src/main.rs").unwrap()].id;
    assert_eq!(repo.file_sizes(&[file])[&file], 5);
}
