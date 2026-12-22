#![allow(dead_code, reason = "each test file uses a part of it")]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

use std::{ops::ControlFlow, path::Path};

use rgit_core::{Commit, GitCommand, ObjectId, Page, Repo};

/// A real repository in a temporary folder. Nothing outside of it is touched.
pub struct Fixture {
    dir: tempfile::TempDir,
    clock: std::cell::Cell<i64>,
}

impl Fixture {
    pub fn new() -> Self {
        let fixture = Self {
            dir: tempfile::tempdir().unwrap(),
            clock: std::cell::Cell::new(1_700_000_000),
        };
        fixture.git(["init", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Ада"),
            ("user.email", "ada@example.com"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            fixture.git(["config", key, value]);
        }
        fixture
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn repo(&self) -> Repo {
        Repo::discover(self.path()).unwrap()
    }

    pub fn git<const N: usize>(&self, args: [&str; N]) -> String {
        let command = GitCommand::new(args);
        let output = command
            .run(self.path())
            .unwrap_or_else(|error| panic!("{command}: {error}"));
        String::from_utf8(output).unwrap().trim().to_owned()
    }

    pub fn write(&self, file: &str, text: &str) {
        std::fs::write(self.path().join(file), text).unwrap();
    }

    pub fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.path().join(file)).unwrap()
    }

    /// Commits a file named after the message. Every commit is a minute newer than the last.
    pub fn commit(&self, message: &str) -> ObjectId {
        self.clock.set(self.clock.get() + 60);
        self.write(&format!("{message}.txt"), message);
        self.git(["add", "."]);
        let date = format!("--date=@{} +0000", self.clock.get());
        self.git(["commit", "-m", message, &date]);
        self.id("HEAD")
    }

    pub fn id(&self, name: &str) -> ObjectId {
        self.git(["rev-parse", name]).parse().unwrap()
    }

    /// Everything a user could notice: names, where they point, and the state of the files.
    pub fn state(&self) -> String {
        let head = std::fs::read_to_string(self.path().join(".git/HEAD")).unwrap();
        let refs = self.git([
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads",
        ]);
        let status = self.git(["status", "--porcelain=v2", "--untracked-files=all"]);
        format!("{head}{refs}\n{status}")
    }

    pub fn history(&self) -> Vec<Commit> {
        self.pages()
            .into_iter()
            .flat_map(|page| page.commits)
            .collect()
    }

    pub fn pages(&self) -> Vec<Page> {
        let repo = self.repo();
        let mut pages = Vec::new();
        let refs = repo.refs().unwrap();
        repo.read_history(&refs, refs.tips(), |page| {
            pages.push(page);
            ControlFlow::Continue(())
        })
        .unwrap();
        pages
    }
}
