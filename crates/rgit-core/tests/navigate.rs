//! From a name to its definition and back, in real repositories.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

mod common;

use std::sync::{Arc, atomic::AtomicBool};

use common::Fixture;
use rgit_core::{Index, Look, Meaning, ObjectId, Version};

const USER: &str = "<?php\nnamespace App;\n\nclass User\n{\n\tpublic function name() {}\n}\n";
const JOB: &str = "<?php\nnamespace App;\n\nclass Job\n{\n\tpublic function run(User $user) { $user->name(); }\n}\n";

fn index(f: &Fixture, at: ObjectId, known: Option<&Arc<Index>>) -> Arc<Index> {
    let index = f.repo().index(at, known, &AtomicBool::new(false));
    index.unwrap().unwrap()
}

/// Asks for `name` in a line that is on the screen.
fn ask(f: &Fixture, path: &str, version: Version, at: (u32, &str), name: &str) -> Option<Meaning> {
    let commit = match version {
        Version::Commit(id) | Version::Before(id) => Some(id),
        Version::Working => None,
    };
    let look = Look {
        path: path.into(),
        version,
        commit,
        line: at.0,
        column: at.1.rfind(name).unwrap(),
        text: at.1.into(),
    };
    let to = f.repo().destination(&look)?;
    f.repo().meaning(&look, &index(f, to, None)).unwrap()
}

fn places(meaning: &Meaning) -> Vec<String> {
    let targets = meaning.targets.iter();
    targets
        .map(|one| format!("{}:{}", one.path, one.line))
        .collect()
}

const CALL: (u32, &str) = (6, "    public function run(User $user) { $user->name(); }");

#[test]
fn a_name_leads_to_the_definition_in_the_same_commit() {
    let f = Fixture::new();
    std::fs::create_dir(f.path().join("src")).unwrap();
    f.write("src/Имя User.php", USER);
    f.write("src/Job.php", JOB);
    let first = f.commit("one");
    f.git(["mv", "src/Имя User.php", "src/User.php"]);
    f.write("src/User.php", &USER.replace("class", "\n\nclass"));
    let second = f.commit("two");

    let old = ask(&f, "src/Job.php", Version::Commit(first), CALL, "name").unwrap();
    assert_eq!(places(&old), ["src/Имя User.php:6"]);
    assert_eq!(&*old.targets[0].text, "public function name() {}");
    let new = ask(&f, "src/Job.php", Version::Commit(second), CALL, "name").unwrap();
    assert_eq!(places(&new), ["src/User.php:8"]);

    // What is known already gives the same answers.
    let known = index(&f, first, None);
    let index = index(&f, second, Some(&known));
    assert_eq!(index.len(), known.len());
    let used = f.repo().usages(&new, &index).unwrap();
    let used: Vec<_> = used.iter().map(|one| (&*one.path, one.line)).collect();
    assert_eq!(used, [("src/Job.php", 6)]);
}

#[test]
fn uncommitted_and_removed_lines_know_names_too() {
    let f = Fixture::new();
    f.write("User.php", USER);
    f.write("Job.php", JOB);
    f.commit("one");
    f.write("Job.php", &JOB.replace("\tpublic", "\n\n\tpublic"));
    let working = ask(&f, "Job.php", Version::Working, (8, CALL.1), "name").unwrap();
    assert_eq!(places(&working), ["User.php:6"]);
    // A line that is no longer there: only its types are known.
    let gone = ask(&f, "Job.php", Version::Working, (6, CALL.1), "User").unwrap();
    assert_eq!(places(&gone), ["User.php:4"]);

    f.write("Job.php", "<?php\n");
    let second = f.commit("two");
    let removed = ask(&f, "Job.php", Version::Before(second), CALL, "name").unwrap();
    assert_eq!(places(&removed), ["User.php:6"]);
}

#[test]
fn nothing_leads_nowhere() {
    let f = Fixture::new();
    f.write("a.php", "<?php\n");
    assert_eq!(
        ask(&f, "a.php", Version::Working, (1, "<?php User"), "User"),
        None
    );
    f.write("notes.txt", "User");
    f.write("lonely.php", "<?php\nclass Lonely {}\n");
    let id = f.commit("one");
    let at = Version::Commit(id);
    assert_eq!(ask(&f, "notes.txt", at, (1, "User"), "User"), None);
    let lonely = ask(&f, "lonely.php", at, (2, "class Lonely {}"), "Lonely").unwrap();
    assert!(lonely.is_definition);
    let index = index(&f, id, None);
    assert_eq!(f.repo().usages(&lonely, &index).unwrap(), []);
    // Somebody has closed the repository meanwhile.
    let stopped = f.repo().index(id, None, &AtomicBool::new(true));
    assert!(stopped.unwrap().is_none());
}
