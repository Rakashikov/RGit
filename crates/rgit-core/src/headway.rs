//! How far a command is, told while it runs.

use std::{
    io::Read,
    sync::{Arc, Mutex, PoisonError},
};

use crate::Stop;

/// What Git does at the moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// It finds out what the other side needs.
    Preparing,
    Sending,
    Receiving,
    /// Everything is there, and is put in order.
    Unpacking,
    /// Files on disk.
    Updating,
    /// Commits get a new place.
    Moving,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Headway {
    pub stage: Stage,
    /// How much of this stage is done, from 0 to 1. `None` when Git does not know.
    pub part: Option<f32>,
    /// How much was moved and how fast, as Git writes it: `1.20 MiB | 300.00 KiB/s`.
    pub amount: Option<String>,
}

impl Headway {
    /// Reads a line like `Receiving objects:  45% (9/20), 1.20 MiB | 300.00 KiB/s`.
    fn parse(line: &str) -> Option<Self> {
        let line = line.strip_prefix("remote: ").unwrap_or(line).trim();
        if let Some(count) = line.strip_prefix("Rebasing (") {
            let (done, all) = count.split_once(')')?.0.split_once('/')?;
            let (done, all): (u16, u16) = (done.parse().ok()?, all.parse().ok()?);
            return Some(Self {
                stage: Stage::Moving,
                part: (all > 0).then(|| (f32::from(done) / f32::from(all)).min(1.)),
                amount: None,
            });
        }
        let (stage, rest) = line.split_once(": ")?;
        let stage = match stage {
            "Enumerating objects" | "Counting objects" | "Compressing objects" => Stage::Preparing,
            "Writing objects" => Stage::Sending,
            "Receiving objects" => Stage::Receiving,
            "Resolving deltas" | "Unpacking objects" => Stage::Unpacking,
            "Updating files" | "Checking out files" => Stage::Updating,
            _ => return None,
        };
        let percent = rest.split_once('%').and_then(|(number, _)| {
            let number: u8 = number.trim().parse().ok()?;
            Some(f32::from(number.min(100)) / 100.)
        });
        let amount = rest.split_once("), ").map(|(_, amount)| amount);
        let amount = amount.map(|amount| amount.trim_end_matches(", done."));
        Some(Self {
            stage,
            part: percent,
            amount: amount
                .filter(|amount| amount.contains('B'))
                .map(str::to_owned),
        })
    }

    /// How much of the whole command is done. Git counts anew in every stage.
    pub fn whole(&self) -> f32 {
        let (from, to) = match self.stage {
            Stage::Preparing => (0.02, 0.12),
            Stage::Sending | Stage::Receiving => (0.12, 0.85),
            Stage::Unpacking => (0.85, 0.95),
            Stage::Updating => (0.95, 1.),
            Stage::Moving => (0., 1.),
        };
        from + (to - from) * self.part.unwrap_or_default()
    }
}

/// What a fetch has brought. The names are written like `origin/main`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct News {
    /// New, or with new commits.
    pub changed: Vec<String>,
    pub gone: Vec<String>,
}

impl News {
    /// Reads a line like `   1a2b3c4..5d6e7f8  main       -> origin/main`.
    fn read(&mut self, line: &str) {
        let mut chars = line.chars();
        if chars.next() != Some(' ') {
            return;
        }
        let flag = chars.next();
        let Some((_, name)) = line.split_once(" -> ") else {
            return;
        };
        // What follows in brackets says why.
        let name = name.split("  ").next().unwrap_or(name);
        let name = name.split(" (").next().unwrap_or(name).trim().to_owned();
        match flag {
            Some(' ' | '*' | '+' | 't') => self.changed.push(name),
            Some('-') => self.gone.push(name),
            _ => {}
        }
    }

    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.gone.is_empty()
    }
}

/// Looks at a command from another thread, and can end it.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    seen: Arc<Mutex<Seen>>,
    pub(crate) stop: Stop,
}

#[derive(Debug, Default)]
struct Seen {
    headway: Option<Headway>,
    news: News,
}

impl Watch {
    pub fn headway(&self) -> Option<Headway> {
        self.seen(|seen| seen.headway.clone())
    }

    pub fn news(&self) -> News {
        self.seen(|seen| seen.news.clone())
    }

    /// Ends the command and everything it has started. Blocks.
    pub fn stop(&self) {
        self.stop.stop();
    }

    fn seen<T>(&self, look: impl FnOnce(&mut Seen) -> T) -> T {
        look(&mut self.seen.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Reads what a command writes to stderr, and returns what is not about its progress.
    pub(crate) fn listen(&self, mut from: impl Read) -> Vec<u8> {
        let (mut rest, mut line) = (Vec::new(), Vec::new());
        let mut buffer = [0; 4096];
        loop {
            let count = match from.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            for byte in &buffer[..count] {
                line.push(*byte);
                // Progress is written over itself again and again.
                if matches!(byte, b'\r' | b'\n') {
                    self.hear(&line, &mut rest);
                    line.clear();
                }
            }
        }
        self.hear(&line, &mut rest);
        rest
    }

    fn hear(&self, line: &[u8], rest: &mut Vec<u8>) {
        let text = String::from_utf8_lossy(line);
        let text = text.trim_end();
        if let Some(headway) = Headway::parse(text) {
            return self.seen(|seen| seen.headway = Some(headway));
        }
        self.seen(|seen| seen.news.read(text));
        rest.extend_from_slice(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_and_news_are_told_apart_from_troubles() {
        let watch = Watch::default();
        let said = "remote: Enumerating objects: 42, done.        \n\
                    remote: Counting objects: 100% (42/42), done.        \n\
                    Receiving objects:  45% (19/42), 1.20 MiB | 300.00 KiB/s\r\
                    warning: something is odd\n   \
                    1a2b3c4..5d6e7f8  main       -> origin/main\n \
                    * [new branch]      a/b        -> origin/a/b\n \
                    + 1a2b3c4...5d6e7f8 old        -> origin/old  (forced update)\n \
                    - [deleted]         (none)     -> origin/gone\n \
                    ! [rejected]        no         -> origin/no  (non-fast-forward)\n";
        let rest = watch.listen(said.as_bytes());
        let rest = String::from_utf8(rest).unwrap();
        assert!(rest.starts_with("warning: something is odd\n"), "{rest}");
        assert!(!rest.contains("objects"), "{rest}");
        let headway = watch.headway().unwrap();
        assert_eq!(headway.stage, Stage::Receiving);
        assert_eq!(headway.part, Some(0.45));
        assert_eq!(headway.amount.as_deref(), Some("1.20 MiB | 300.00 KiB/s"));
        assert_eq!(
            watch.news(),
            News {
                changed: vec![
                    "origin/main".into(),
                    "origin/a/b".into(),
                    "origin/old".into()
                ],
                gone: vec!["origin/gone".into()],
            }
        );
    }

    #[test]
    fn every_stage_goes_on_where_the_one_before_has_ended() {
        let whole = |line: &str| Headway::parse(line).unwrap().whole();
        let line = [
            "Enumerating objects: 5, done.",
            "Counting objects: 100% (5/5), done.",
            "Writing objects:  50% (3/6)",
            "Writing objects: 100% (6/6), 2.35 MiB | 7.80 MiB/s, done.",
            "remote: Resolving deltas: 100% (1/1), done.",
            "Updating files: 100% (9/9), done.",
        ]
        .map(whole);
        assert!(line.is_sorted(), "{line:?}");
        assert_eq!(Headway::parse("Rebasing (1/4)").unwrap().part, Some(0.25));
        for other in [
            "error: 5% of nothing",
            "Total 42 (delta 0)",
            "remote: hello: 7",
        ] {
            assert_eq!(Headway::parse(other), None);
        }
    }
}
