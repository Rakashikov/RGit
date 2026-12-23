//! Conflicts are known before anything is merged.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use common::Fixture;
use rgit_core::Operation;

fn objects(f: &Fixture) -> String {
    f.git(["count-objects", "-v"])
}

#[test]
fn a_merge_is_tried_without_a_trace() {
    let f = Fixture::new();
    f.write("мой файл", "1\n2\n3\n");
    f.write("gone", "a\n");
    let base = f.commit("base");
    f.git(["switch", "-c", "side"]);
    f.write("мой файл", "1\ntheirs\n3\n");
    f.commit("before");
    f.write("gone", "b\n");
    let side = f.commit("side");
    f.git(["switch", "-c", "clean", "main"]);
    let clean = f.commit("clean");
    f.git(["switch", "main"]);
    f.write("мой файл", "1\nours\n3\n");
    std::fs::remove_file(f.path().join("gone")).unwrap();
    let head = f.commit("main");
    f.git(["checkout", "--orphan", "alone"]);
    let alone = f.commit("alone");
    f.git(["switch", "main"]);
    f.write("мой файл", "not committed\n");

    let before = (f.state(), objects(&f));
    let forecast = f.repo().forecast(head, &[base, side, alone, clean]);
    let mut forecast = forecast.unwrap();
    assert_eq!((f.state(), objects(&f)), before);
    forecast.sort_by_key(|(_, files)| files.len());
    let mut without = [forecast[0].0, forecast[1].0];
    without.sort_unstable();
    let mut expected = [base, clean];
    expected.sort_unstable();
    assert_eq!(without, expected);
    assert_eq!(forecast.len(), 3, "a branch of its own cannot be merged");
    let (id, files) = &forecast[2];
    assert_eq!((*id, files.len()), (side, 2));

    let clashes = f.repo().clashes(head, side, files).unwrap();
    let file = clashes.iter().find(|one| one.path == "мой файл").unwrap();
    assert_eq!(file.theirs.as_ref().unwrap().summary, "before");
    assert_eq!(file.ours.as_ref().unwrap().id, head);
    assert_eq!(file.ours.as_ref().unwrap().author, "Ада");

    // It comes as it was told.
    f.git(["checkout", "."]);
    let merge = Operation::Merge {
        branch: "side".into(),
    };
    f.repo().perform(&merge).unwrap();
    let mut told = files.clone();
    told.sort();
    let real = f.git(["diff", "--name-only", "--diff-filter=U", "-z"]);
    let mut real: Vec<_> = real
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect();
    real.sort();
    assert_eq!(real, told);
}

#[test]
fn a_tool_of_the_user_does_not_run() {
    let f = Fixture::new();
    f.write("file", "1\n");
    f.write(".gitattributes", "* merge=mine\n");
    f.commit("base");
    f.git(["switch", "-c", "side"]);
    f.write("file", "theirs\n");
    let side = f.commit("side");
    f.git(["switch", "main"]);
    f.write("file", "ours\n");
    let head = f.commit("main");
    f.git(["config", "merge.mine.driver", "echo ran > ran; false"]);
    let forecast = f.repo().forecast(head, &[side]).unwrap();
    assert_eq!(forecast, [(side, vec!["file".to_owned()])]);
    assert!(!f.path().join("ran").exists());
}

#[test]
fn a_branch_with_the_same_commits_is_fine() {
    let f = Fixture::new();
    let head = f.commit("one");
    let forecast = f.repo().forecast(head, &[head]).unwrap();
    assert_eq!(forecast, [(head, Vec::new())]);
    assert_eq!(f.repo().forecast(head, &[]).unwrap(), []);
}
