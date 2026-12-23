//! Changes that are only about spaces can be left out.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use std::fmt::Write as _;

use common::Fixture;
use rgit_core::{Comparison, FileDiff, Line, LineKind};

fn signs(diff: &FileDiff) -> Vec<String> {
    let lines = diff.hunks.iter().flat_map(|hunk| &hunk.lines);
    let shown = lines.map(|line| {
        let sign = match line.kind {
            LineKind::Context => ' ',
            LineKind::Added => '+',
            LineKind::Removed => '-',
        };
        format!("{sign}{}", line.text)
    });
    shown.collect()
}

fn diffs(before: &str, after: &str) -> (FileDiff, FileDiff) {
    let f = Fixture::new();
    f.write("file", before);
    f.commit("one");
    f.write("file", after);
    let exact = f.repo().diff(Comparison::Working, "file", None, 3).unwrap();
    (exact.clone(), exact.without_spaces(3))
}

#[test]
fn an_indented_block_shows_only_what_is_new() {
    let (exact, bare) = diffs(
        "fn a() {\nfirst();\nsecond( 1 );\nthird();\n}\n",
        "fn a() {\n    if b {\n        first();\n        second(1);\n        other();\n    }\n}\n",
    );
    assert_eq!(
        signs(&bare),
        [
            " fn a() {",
            "+    if b {",
            "         first();",
            "         second(1);",
            "-third();",
            "+        other();",
            "+    }",
            " }",
        ]
    );
    assert_eq!(bare.hidden, 2);
    assert_eq!(bare.seen, exact.seen);
    // The numbers are those of the files.
    let first = &bare.hunks[0].lines[2];
    assert_eq!((first.old, first.new), (Some(2), Some(3)));
}

#[test]
fn nothing_is_left_of_other_line_ends_and_tabs() {
    let (exact, bare) = diffs("a\n\tb\nc", "a\r\n  b\r\nc\n");
    assert!(!exact.hunks.is_empty());
    assert_eq!(bare.hunks, []);
    assert_eq!(bare.hidden, 3);
}

#[test]
fn far_changes_get_a_hunk_each() {
    let mut before = String::from("first\n");
    let mut after = String::from("FIRST\n");
    for ix in 0..20 {
        writeln!(before, "line {ix}").unwrap();
        writeln!(after, "  line {ix}").unwrap();
    }
    let (exact, bare) = diffs(&format!("{before}last\n"), &format!("{after}LAST\n"));
    assert_eq!((exact.hunks.len(), bare.hunks.len()), (1, 2));
    assert_eq!(bare.hunks[0].lines.len(), 2 + 3);
    assert_eq!(bare.hunks[1].lines.len(), 3 + 2);
}

#[test]
fn without_other_spaces_nothing_changes() {
    let (exact, bare) = diffs("a\nb\nc\n", "a\nB\nc\nd\n");
    assert_eq!(bare, exact);
}

/// Whatever the files are: all changes that are left are real ones, and the file can be put
/// together from what is shown.
#[test]
fn what_is_shown_is_true() {
    let words = ["a", " a", "a b", "ab", "", "  ", "}", "\t}", "c"];
    let mut seed = 11_usize;
    let mut chance = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) % below
    };
    let file = |chance: &mut dyn FnMut(usize) -> usize| {
        let lines = (0..chance(14)).map(|_| words[chance(words.len())]);
        lines.map(|line| format!("{line}\n")).collect::<String>()
    };
    let f = Fixture::new();
    let mut commits = vec![(f.commit("base"), String::new())];
    f.write("file", "");
    for _ in 0..12 {
        let text = file(&mut chance);
        f.write("file", &text);
        f.git(["add", "."]);
        f.git(["commit", "--allow-empty", "-m", "x"]);
        commits.push((f.id("HEAD"), text));
    }
    for pair in commits.windows(2) {
        let [(from, old), (to, new)] = pair else {
            continue;
        };
        let between = Comparison::Between(*from, *to);
        // With all lines around, everything is on the screen.
        let exact = f.repo().diff(between, "file", None, 100).unwrap();
        let bare = exact.clone().without_spaces(100);
        let is_change = |line: &&Line| line.kind != LineKind::Context;
        let lines = |diff: &FileDiff| -> Vec<Line> {
            let lines = diff.hunks.iter().flat_map(|hunk| hunk.lines.clone());
            lines.collect()
        };
        let real = lines(&exact);
        for line in lines(&bare).iter().filter(is_change) {
            assert!(real.contains(line), "{old:?} to {new:?}: {line:?}");
        }
        if bare.hunks.is_empty() {
            continue;
        }
        let side = |gone| -> Vec<String> {
            let lines = lines(&bare).into_iter().filter(|line| line.kind != gone);
            lines.map(|line| line.text.to_string()).collect()
        };
        let shown: Vec<_> = new.lines().map(|line| line.replace('\t', "    ")).collect();
        assert_eq!(side(LineKind::Removed), shown);
        let bare_text = |lines: &[String]| -> Vec<String> {
            let lines = lines.iter().map(|line| line.split_whitespace().collect());
            lines.collect()
        };
        let old: Vec<_> = old.lines().map(str::to_owned).collect();
        assert_eq!(bare_text(&side(LineKind::Added)), bare_text(&old));
    }
}
