//! The search for the commit that has broken something. Git halves what is left with every answer.

use gix::{ObjectId, bstr::ByteSlice as _};

use crate::{GitCommand, Repo, Result, error::read};

/// A search that goes on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bisect {
    pub broken: Option<ObjectId>,
    pub working: Vec<ObjectId>,
    /// Commits that could not be tried.
    pub skipped: Vec<ObjectId>,
    /// Every commit that may have broken it, newest first. The broken one is one of them.
    pub suspects: Vec<ObjectId>,
}

/// What the user has found out about a commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Working,
    Broken,
    Unknown,
}

impl Bisect {
    /// The first broken commit.
    pub fn found(&self) -> Option<ObjectId> {
        match self.suspects[..] {
            [only] if !self.working.is_empty() => Some(only),
            _ => None,
        }
    }

    /// How many answers are still needed, at most.
    pub fn steps(&self) -> u32 {
        self.suspects.len().max(1).next_power_of_two().ilog2()
    }

    /// Only commits that could not be tried are left.
    pub fn is_stuck(&self) -> bool {
        let mut open = self.suspects.iter().filter(|id| Some(**id) != self.broken);
        self.found().is_none()
            && self.suspects.len() > 1
            && open.all(|id| self.skipped.contains(id))
    }

    pub fn verdict(&self, id: ObjectId) -> Option<Verdict> {
        if self.broken == Some(id) {
            Some(Verdict::Broken)
        } else if self.working.contains(&id) {
            Some(Verdict::Working)
        } else {
            self.skipped.contains(&id).then_some(Verdict::Unknown)
        }
    }
}

impl Repo {
    /// `None` when nothing is searched for.
    pub fn bisect(&self) -> Result<Option<Bisect>> {
        let repo = self.gix();
        if !repo.git_dir().join("BISECT_START").exists() {
            return Ok(None);
        }
        let [bad, good] = self.bisect_words();
        let good = format!("{good}-");
        let mut bisect = Bisect::default();
        let platform = repo.references().map_err(read)?;
        for reference in platform.prefixed("refs/bisect/").map_err(read)? {
            let mut reference = reference.map_err(read)?;
            let name = reference.name().as_bstr().to_str_lossy().into_owned();
            let name = name.trim_start_matches("refs/bisect/");
            let id = reference.peel_to_id().map_err(read)?.detach();
            if name == bad {
                bisect.broken = Some(id);
            } else if name.starts_with(&good) {
                bisect.working.push(id);
            } else if name.starts_with("skip-") {
                bisect.skipped.push(id);
            }
        }
        if !bisect.working.is_empty() {
            bisect.suspects = self.reachable(bisect.broken, bisect.working.iter().copied())?;
        }
        Ok(Some(bisect))
    }

    /// What Git calls a broken and a working commit. Whoever began the search in a terminal may
    /// have chosen other words.
    fn bisect_words(&self) -> [String; 2] {
        let words = std::fs::read_to_string(self.gix().git_dir().join("BISECT_TERMS"));
        let words = words.unwrap_or_default();
        let mut words = words.lines();
        ["bad", "good"].map(|usual| words.next().unwrap_or(usual).to_owned())
    }

    pub(crate) fn judge(&self, commit: ObjectId, verdict: Verdict) -> GitCommand {
        let [bad, good] = self.bisect_words();
        let word = match verdict {
            Verdict::Working => good,
            Verdict::Broken => bad,
            Verdict::Unknown => "skip".to_owned(),
        };
        GitCommand::new(["bisect"]).args([word, commit.to_string()])
    }
}
