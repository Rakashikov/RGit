//! What a job has printed, as lines that can be folded, searched and followed.
//!
//! GitHub and GitLab put their own marks into the text: when a line came, and where a part of it
//! begins and ends. They are read here and taken out.

use std::{collections::HashSet, ops::Range};

use rgit_core::Tree;

use crate::ansi::{Printed, Style};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Plain,
    /// The first line of a part that can be folded, by the number of the part.
    Head(usize),
    Error,
    Warning,
    /// What the service has run.
    Command,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub looks: Vec<(Range<usize>, Style)>,
    pub kind: Kind,
    /// The part it is in.
    part: Option<usize>,
    /// When it was printed, in seconds since 1970.
    pub time: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Part {
    inside: Option<usize>,
    name: String,
    is_folded: bool,
}

/// A place in a file of the project that a line names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub at: Range<usize>,
    pub path: String,
    pub line: u32,
}

#[derive(Default)]
pub struct Log {
    pub lines: Vec<Line>,
    parts: Vec<Part>,
    /// The lines where something went wrong.
    pub errors: Vec<usize>,
    pub is_cut: bool,
}

/// GitHub's own words for the end of a step. The reason stands above it.
const LAST_WORDS: [&str; 2] = ["Process completed with exit code", "Job failed: exit code"];

impl Log {
    pub fn read(text: &[u8], is_cut: bool) -> Self {
        let mut log = Self {
            is_cut,
            ..Self::default()
        };
        let mut printed = Printed::default();
        let mut open: Vec<usize> = Vec::new();
        let mut metas = Vec::new();
        let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(text);
        // Together with its ends, so that a carriage return within a line still means something.
        for raw in text.split_inclusive(|byte| *byte == b'\n') {
            let raw = raw.strip_suffix(b"\n").unwrap_or(raw);
            let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
            let (time, goes_on, rest) = stamp(raw);
            let mut line = rest.to_vec();
            let mut head = None;
            let mut had_mark = false;
            while let Some(mark) = section(&line) {
                had_mark = true;
                if mark.is_start {
                    head = Some(log.begin(&mut open, mark.name, mark.is_folded));
                } else if let Some(at) = open
                    .iter()
                    .rposition(|part| log.parts[*part].name == mark.name)
                {
                    open.truncate(at);
                    head = None;
                }
                line.drain(mark.at);
            }
            let mut kind = Kind::Plain;
            if let Some((word, cut)) = command(&line) {
                let word = word.to_vec();
                match &*word {
                    b"group" => {
                        head = Some(log.begin(&mut open, String::new(), true));
                        line.drain(..cut);
                    }
                    b"endgroup" => {
                        open.pop();
                        continue;
                    }
                    b"error" => kind = Kind::Error,
                    b"warning" => kind = Kind::Warning,
                    b"command" => kind = Kind::Command,
                    _ => {}
                }
                if kind != Kind::Plain || matches!(&*word, b"notice" | b"debug" | b"section") {
                    line.drain(..cut);
                }
            }
            if had_mark && head.is_none() && is_blank(&line) {
                continue;
            }
            // GitLab breaks long output into pieces.
            if goes_on && !metas.is_empty() && head.is_none() {
                printed.append(&line);
                continue;
            }
            let part = match head {
                // A head is not in its own part, or it would hide itself.
                Some(part) => {
                    kind = Kind::Head(part);
                    log.parts[part].inside
                }
                None => open.last().copied(),
            };
            line.push(b'\n');
            printed.push(&line, usize::MAX);
            metas.push((kind, part, time));
        }
        let lines = printed.into_lines().into_iter().zip(metas);
        log.lines = lines
            .map(|(line, (kind, part, time))| Line {
                kind: match kind {
                    Kind::Plain if is_error(&line.text) => Kind::Error,
                    kind => kind,
                },
                text: line.text,
                looks: line.spans,
                part,
                time,
            })
            .collect();
        let errors = log.lines.iter().enumerate();
        let errors = errors.filter(|(_, line)| line.kind == Kind::Error);
        log.errors = errors.map(|(ix, _)| ix).collect();
        log
    }

    fn begin(&mut self, open: &mut Vec<usize>, name: String, is_folded: bool) -> usize {
        // GitHub's groups do not stand inside each other. A new one ends the last one.
        if name.is_empty()
            && let Some(last) = open.last()
            && self.parts[*last].name.is_empty()
        {
            open.pop();
        }
        self.parts.push(Part {
            inside: open.last().copied(),
            name,
            is_folded,
        });
        open.push(self.parts.len() - 1);
        self.parts.len() - 1
    }

    pub fn is_folded(&self, part: usize) -> bool {
        self.parts.get(part).is_some_and(|part| part.is_folded)
    }

    pub fn toggle(&mut self, part: usize) {
        if let Some(part) = self.parts.get_mut(part) {
            part.is_folded = !part.is_folded;
        }
    }

    pub fn has_parts(&self) -> bool {
        !self.parts.is_empty()
    }

    pub fn fold_all(&mut self, is_folded: bool) {
        for part in &mut self.parts {
            part.is_folded = is_folded;
        }
    }

    /// The parts that are folded, to fold the same ones in a longer version of this log.
    pub fn folds(&self) -> Vec<bool> {
        self.parts.iter().map(|part| part.is_folded).collect()
    }

    pub fn fold_like(&mut self, folds: &[bool]) {
        for (part, is_folded) in self.parts.iter_mut().zip(folds) {
            part.is_folded = *is_folded;
        }
    }

    /// Opens whatever hides this line.
    pub fn uncover(&mut self, line: usize) {
        let mut part = self.lines.get(line).and_then(|line| line.part);
        while let Some(ix) = part {
            self.parts[ix].is_folded = false;
            part = self.parts[ix].inside;
        }
    }

    /// How deep a line stands inside the parts.
    pub fn depth(&self, line: usize) -> usize {
        self.around(line).count()
    }

    fn around(&self, line: usize) -> impl Iterator<Item = &Part> {
        let first = self.lines.get(line).and_then(|line| line.part);
        std::iter::successors(first, |part| self.parts.get(*part)?.inside)
            .filter_map(|part| self.parts.get(part))
    }

    /// The lines that can be seen.
    pub fn visible(&self) -> Vec<usize> {
        // A part comes after the one it is in, so one pass is enough.
        let mut hidden = Vec::with_capacity(self.parts.len());
        for part in &self.parts {
            let inside = part.inside.is_some_and(|ix| hidden[ix]);
            hidden.push(part.is_folded || inside);
        }
        let shown = |line: &Line| line.part.is_none_or(|part| !hidden[part]);
        let lines = self.lines.iter().enumerate();
        lines
            .filter(|(_, line)| shown(line))
            .map(|(ix, _)| ix)
            .collect()
    }

    /// Where to look first: the reason, and not the last words of the service about it.
    pub fn reason(&self) -> Option<usize> {
        let is_reason = |ix: &&usize| {
            let text = &self.lines[**ix].text;
            !LAST_WORDS.iter().any(|words| text.contains(words))
        };
        self.errors
            .iter()
            .find(is_reason)
            .or(self.errors.first())
            .copied()
    }

    /// The first line that was printed at this time or later.
    pub fn at(&self, time: i64) -> Option<usize> {
        let mut lines = self.lines.iter();
        lines.position(|line| line.time.is_some_and(|printed| printed >= time))
    }

    /// The lines with this text, whatever the size of its letters.
    pub fn find(&self, text: &str) -> Vec<usize> {
        if text.is_empty() {
            return Vec::new();
        }
        let text = text.to_lowercase();
        let lines = self.lines.iter().enumerate();
        lines
            .filter(|(_, line)| line.text.to_lowercase().contains(&text))
            .map(|(ix, _)| ix)
            .collect()
    }
}

/// `2026-01-02T03:04:05.1234567Z ` before every line, and at GitLab also which stream it was. A
/// plus there means that the line before goes on.
fn stamp(line: &[u8]) -> (Option<i64>, bool, &[u8]) {
    let nothing = (None, false, line);
    let Some(end) = line.iter().take(36).position(|byte| *byte == b' ') else {
        return nothing;
    };
    let (word, rest) = (&line[..end], &line[end + 1..]);
    let is_time = end >= 20
        && word.last() == Some(&b'Z')
        && word[4] == b'-'
        && word[10] == b'T'
        && word[13] == b':';
    let time = std::str::from_utf8(word).ok().filter(|_| is_time);
    let Some(time) = time.and_then(rgit_hosting::seconds) else {
        return nothing;
    };
    match rest {
        [a, b, b'O' | b'E', sign @ (b' ' | b'+'), rest @ ..]
            if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() =>
        {
            (Some(time), *sign == b'+', rest)
        }
        // An empty line loses the space at its end on the way.
        [a, b, b'O' | b'E'] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => {
            (Some(time), false, b"")
        }
        _ => (Some(time), false, rest),
    }
}

struct Mark {
    at: Range<usize>,
    is_start: bool,
    name: String,
    is_folded: bool,
}

/// GitLab: `ESC[0Ksection_start:1560896352:name[collapsed=true]\r ESC[0K`.
fn section(line: &[u8]) -> Option<Mark> {
    let find = |word: &[u8]| line.windows(word.len()).position(|part| part == word);
    let (start, end) = (find(b"section_start:"), find(b"section_end:"));
    let is_start = match (start, end) {
        (Some(start), Some(end)) => start < end,
        (start, end) => {
            start.or(end)?;
            start.is_some()
        }
    };
    let at = if is_start { start? } else { end? };
    let length = line[at..].iter().position(|byte| *byte == b'\r')?;
    let words = std::str::from_utf8(&line[at..at + length]).ok()?;
    let mut words = words.splitn(3, ':').skip(1);
    words.next()?.parse::<u64>().ok()?;
    let name = words.next()?;
    let (name, options) = name.split_once('[').unwrap_or((name, ""));
    let mut after = at + length + 1;
    if line[after..].starts_with(b"\x1b[0K") {
        after += 4;
    }
    let before = if line[..at].ends_with(b"\x1b[0K") {
        at - 4
    } else {
        at
    };
    Some(Mark {
        at: before..after,
        is_start,
        name: name.to_owned(),
        is_folded: options.contains("collapsed=true"),
    })
}

/// GitHub: `##[error]The text`. The word, and where the text begins.
fn command(line: &[u8]) -> Option<(&[u8], usize)> {
    let rest = line.strip_prefix(b"##[")?;
    let end = rest.iter().take(20).position(|byte| *byte == b']')?;
    Some((&rest[..end], end + 4))
}

fn is_blank(line: &[u8]) -> bool {
    crate::ansi::plain(line).trim().is_empty()
}

/// Whether a program says here that something went wrong. It is a guess: there is no common way.
fn is_error(text: &str) -> bool {
    const FIRST: [&str; 13] = [
        "error:",
        "error[",
        "error ",
        "fatal:",
        "fatal error",
        "panic:",
        "failures:",
        "npm err!",
        "npm error",
        "uncaught ",
        "traceback (most",
        "--- fail:",
        "exception:",
    ];
    let text = text.trim_start();
    // Nothing worth reading is longer, and logs have lines with whole files in them.
    let end = text
        .char_indices()
        .nth(400)
        .map_or(text.len(), |(ix, _)| ix);
    let text = &text[..end];
    let small = text.to_lowercase();
    FIRST.iter().any(|word| small.starts_with(word))
        || text.starts_with("FAIL")
        || ["✕", "✘", "✖", "×"]
            .iter()
            .any(|sign| text.starts_with(sign))
        || small.contains(": error")
        || small.contains(" error:")
        || small.contains(" fatal error")
        || small.contains("panicked at ")
        || text.ends_with("... FAILED")
}

/// The files of the project that a line names together with a line of theirs: `src/a.rs:4:2`,
/// `src\a.ts(4,2)` or `/home/runner/work/a/src/a.rs:4`.
pub fn links(text: &str, tree: &Tree) -> Vec<Link> {
    let mut found = Vec::new();
    let is_path = |c: char| c.is_alphanumeric() || "_-./\\@+".contains(c);
    let bytes = text.as_bytes();
    for (ix, _) in text.match_indices([':', '(']) {
        let digits = bytes[ix + 1..].iter().take_while(|b| b.is_ascii_digit());
        let end = ix + 1 + digits.count();
        let Some(line) = text[ix + 1..end].parse().ok().filter(|line| *line > 0) else {
            continue;
        };
        let start = text[..ix]
            .char_indices()
            .rev()
            .take_while(|(_, c)| is_path(*c))
            .last();
        let Some((start, _)) = start else {
            continue;
        };
        let word = text[start..ix].replace('\\', "/");
        if let Some(path) = in_project(&word, tree) {
            found.push(Link {
                at: start..end,
                path,
                line,
            });
        }
    }
    found
}

/// The file that is meant. The folder of the machine that ran the job stands before it.
fn in_project(word: &str, tree: &Tree) -> Option<String> {
    let word = word.trim_start_matches("./");
    if !word.contains('.') {
        return None;
    }
    let is_file = |path: &str| {
        let node = tree.find(path).and_then(|ix| tree.nodes.get(ix));
        node.is_some_and(|node| node.kind != rgit_core::NodeKind::Folder)
    };
    if is_file(word) {
        return Some(word.to_owned());
    }
    // A name alone is not enough: every library has a `lib.rs`.
    word.match_indices('/')
        .map(|(ix, _)| &word[ix + 1..])
        .find(|rest| rest.contains('/') && is_file(rest))
        .map(str::to_owned)
}

/// Lines from one to the other as text, for the clipboard.
pub fn text_of(log: &Log, visible: &[usize], lines: &HashSet<usize>) -> String {
    let lines = visible.iter().filter(|ix| lines.contains(ix));
    let lines: Vec<_> = lines
        .filter_map(|ix| Some(&*log.lines.get(*ix)?.text))
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(log: &Log) -> Vec<&str> {
        let visible = log.visible();
        visible.iter().map(|ix| &*log.lines[*ix].text).collect()
    }

    #[test]
    fn groups_of_github_fold_and_the_reason_is_found() {
        let text = "\u{feff}2026-01-02T00:00:01.0000000Z ##[group]Run cargo test\r\n\
            2026-01-02T00:00:01.0000000Z shell: bash\r\n\
            2026-01-02T00:00:02.0000000Z ##[endgroup]\r\n\
            2026-01-02T00:00:03.5000000Z test sums ... \u{1b}[31mFAILED\u{1b}[0m\r\n\
            2026-01-02T00:00:04.0000000Z ##[error]Process completed with exit code 1.\r\n";
        let mut log = Log::read(text.as_bytes(), false);
        assert_eq!(
            shown(&log),
            [
                "Run cargo test",
                "test sums ... FAILED",
                "Process completed with exit code 1."
            ]
        );
        assert_eq!(log.reason(), Some(2));
        assert_eq!(log.errors, [2, 3]);
        let first = rgit_hosting::seconds("2026-01-02T00:00:00Z").unwrap_or_default();
        assert_eq!(log.at(first + 3), Some(2));
        log.uncover(1);
        assert_eq!(shown(&log)[1], "shell: bash");
        assert_eq!((log.depth(0), log.depth(1)), (0, 1));
    }

    #[test]
    fn sections_of_gitlab_stand_inside_each_other() {
        let text = "\u{1b}[0Ksection_start:1:outer\r\u{1b}[0KPrepare\n\
            \u{1b}[0Ksection_start:2:inner[collapsed=true]\r\u{1b}[0KDetails\n\
            hidden\n\
            \u{1b}[0Ksection_end:3:inner\r\u{1b}[0K\n\
            seen\n\
            \u{1b}[0Ksection_end:4:outer\r\u{1b}[0Ksection_start:5:run\r\u{1b}[0KScript\n\
            \u{1b}[31;1mERROR: Job failed: exit code 1\u{1b}[0;m\n";
        let mut log = Log::read(text.as_bytes(), false);
        let all = [
            "Prepare",
            "Details",
            "seen",
            "Script",
            "ERROR: Job failed: exit code 1",
        ];
        assert_eq!(shown(&log), all);
        log.toggle(0);
        assert_eq!(shown(&log), [all[0], all[3], all[4]], "both are hidden");
        assert_eq!(log.reason(), Some(5), "there is no other");
    }

    #[test]
    fn stamps_of_gitlab_go_away_and_pieces_come_together() {
        let text = "2026-01-02T00:00:01.123456Z 01O one\n\
            2026-01-02T00:00:01.123456Z 01O+ and a half\n\
            2026-01-02T00:00:02.123456Z 00E\n\
            2026-01-02T00:00:02.123456Z 00E two\n";
        let log = Log::read(text.as_bytes(), false);
        assert_eq!(shown(&log), ["one and a half", "", "two"]);
    }

    #[test]
    fn what_looks_like_an_error() {
        for text in [
            "error[E0308]: mismatched types",
            "src/a.ts(3,1): error TS2304: Cannot find name",
            "  Error: no such file",
            "thread 'main' panicked at src/main.rs:4:5:",
            "FAILED tests/test_a.py::test_b",
            "PHP Fatal error:  Uncaught",
        ] {
            assert!(is_error(text), "{text}");
        }
        for text in ["0 errors", "test error_is_told ... ok", "Errors: none", ""] {
            assert!(!is_error(text), "{text}");
        }
    }
}
