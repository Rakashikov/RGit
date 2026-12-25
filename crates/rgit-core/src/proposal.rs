//! Guesses which changes belong together. It looks at names only, so it is quick and never sure:
//! the user has the last word.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::{Change, LineKind, Piece};

/// A name that is new in more pieces than this says nothing about them.
const COMMON: usize = 8;
/// Shorter names are too often the same by chance.
const SHORT: usize = 5;
/// More commits than this at once help nobody.
const MOST: usize = 8;

impl Piece {
    /// Only spaces have changed.
    pub fn is_only_spaces(&self) -> bool {
        let side = |kind: LineKind| -> String {
            let lines = self.hunks.iter().flat_map(|hunk| &hunk.lines);
            let lines = lines.filter(|line| line.kind == kind);
            lines
                .flat_map(|line| line.text.chars())
                .filter(|letter| !letter.is_whitespace())
                .collect()
        };
        self.change == Change::Modified
            && !self.hunks.is_empty()
            && side(LineKind::Added) == side(LineKind::Removed)
    }

    /// Names that it brings, or takes away.
    fn news(&self) -> HashSet<&str> {
        let mut changed = HashSet::new();
        let mut known = HashSet::new();
        for hunk in &self.hunks {
            for line in &hunk.lines {
                let names = names(&line.text);
                if line.kind == LineKind::Context {
                    known.extend(names);
                } else {
                    changed.extend(names);
                }
            }
        }
        changed.retain(|name| !known.contains(name));
        changed
    }
}

/// Puts pieces into groups, each of them given by its places in `pieces`. The first commit is the
/// one that others most likely need.
pub fn propose(pieces: &[Piece]) -> Vec<Vec<usize>> {
    let mut sets = Sets::new(pieces.len());
    let is_spaces: Vec<_> = pieces.iter().map(Piece::is_only_spaces).collect();
    let all_spaces = is_spaces.iter().all(|is| *is);
    let is_apart = |ix: usize| is_spaces[ix] && !all_spaces;

    // The same new name in two places: one of them probably needs the other.
    let mut places: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (ix, piece) in pieces.iter().enumerate().filter(|(ix, _)| !is_apart(*ix)) {
        for name in piece.news() {
            places.entry(name).or_default().push(ix);
        }
    }
    let mut is_linked = vec![false; pieces.len()];
    for together in places.values() {
        if (2..=COMMON).contains(&together.len()) {
            for ix in together {
                sets.join(together[0], *ix);
                is_linked[*ix] = true;
            }
        }
    }

    // A test goes with what it tests, and a list of versions with what asks for them.
    let mut stems: HashMap<String, usize> = HashMap::new();
    for (ix, piece) in pieces.iter().enumerate().filter(|(ix, _)| !is_apart(*ix)) {
        let first = *stems.entry(stem(&piece.share.path)).or_insert(ix);
        let is_same_file = pieces[first].share.path == piece.share.path;
        // Parts of one file stay together, unless something leads them elsewhere.
        if !is_same_file || !is_linked[ix] || !is_linked[first] {
            sets.join(first, ix);
        }
    }

    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut spaces = Vec::new();
    for ix in 0..pieces.len() {
        if is_apart(ix) {
            spaces.push(ix);
        } else {
            groups.entry(sets.find(ix)).or_default().push(ix);
        }
    }
    // What is left alone goes with its neighbours.
    let mut done: Vec<Vec<usize>> = Vec::new();
    let mut alone: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for group in groups.into_values() {
        let paths: HashSet<_> = group.iter().map(|ix| &pieces[*ix].share.path).collect();
        if paths.len() > 1 {
            done.push(group);
        } else {
            let place = place(&pieces[group[0]].share.path);
            alone.entry(place).or_default().extend(group);
        }
    }
    done.extend(alone.into_values());
    done.sort_by_key(|group| {
        (
            rank(pieces, group),
            std::cmp::Reverse(group.len()),
            group[0],
        )
    });
    let most = MOST - usize::from(!spaces.is_empty());
    while done.len() > most {
        if let Some(mut last) = done.pop()
            && let Some(before) = done.last_mut()
        {
            before.append(&mut last);
            before.sort_unstable();
        }
    }
    // First of all: then nobody has to look for changes between moved lines.
    if !spaces.is_empty() {
        done.insert(0, spaces);
    }
    done
}

/// Code first, then what is about it.
fn rank(pieces: &[Piece], group: &[usize]) -> u8 {
    let is_all = |test: fn(&str) -> bool| group.iter().all(|ix| test(&pieces[*ix].share.path));
    match () {
        () if is_all(is_document) => 2,
        () if is_all(is_setting) => 1,
        () => 0,
    }
}

fn is_document(path: &str) -> bool {
    let ending = path.rsplit_once('.').map_or("", |(_, ending)| ending);
    path.starts_with("docs/") || matches!(ending, "md" | "rst" | "adoc" | "txt")
}

fn is_setting(path: &str) -> bool {
    path.starts_with('.') || matches!(path, "Dockerfile" | "Makefile" | "justfile")
}

/// Where a file is, as far as commits are concerned.
fn place(path: &str) -> String {
    if is_document(path) {
        return "documents".into();
    }
    if is_setting(path) {
        return "settings".into();
    }
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    folder.to_owned()
}

/// What the file and its test have in common.
fn stem(path: &str) -> String {
    let name = path.rsplit_once('/').map_or(path, |(_, name)| name);
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    let (base, ending) = name.split_once('.').unwrap_or((name, ""));
    let lower = base.to_lowercase();
    match &*name.to_lowercase() {
        // Every crate of a workspace shares one list of versions.
        "cargo.lock" | "cargo.toml" => return ":cargo".into(),
        "package.json" | "package-lock.json" | "yarn.lock" | "pnpm-lock.yaml" => {
            return format!("{folder}:node");
        }
        "composer.json" | "composer.lock" => return format!("{folder}:composer"),
        "go.mod" | "go.sum" => return format!("{folder}:go"),
        _ => {}
    }
    let is_test = ending.starts_with("test.") || ending.starts_with("spec.");
    let bare = lower
        .strip_prefix("test_")
        .or_else(|| lower.strip_suffix("_test"))
        .or_else(|| lower.strip_suffix("_spec"))
        .or_else(|| {
            lower
                .strip_suffix("test")
                .filter(|_| base.ends_with("Test"))
        });
    let in_tests = folder
        .split('/')
        .any(|part| matches!(part, "tests" | "test" | "spec" | "__tests__"));
    let subject = bare.unwrap_or(&lower);
    // `mod.rs` and `index.ts` stand for their folder.
    if matches!(subject, "mod" | "index" | "main" | "lib" | "" | "readme") {
        return path.to_owned();
    }
    if is_test || bare.is_some() || in_tests || !is_document(path) {
        return subject.to_owned();
    }
    path.to_owned()
}

/// Words that look like names in code.
fn names(text: &str) -> impl Iterator<Item = &str> {
    text.split(|letter: char| !letter.is_alphanumeric() && letter != '_')
        .filter(|word| {
            let is_name = word.chars().next().is_some_and(char::is_alphabetic);
            let has_shape = word.contains('_')
                || word.chars().skip(1).any(char::is_uppercase)
                || word.chars().next().is_some_and(char::is_uppercase);
            is_name && has_shape && word.chars().count() >= SHORT
        })
}

/// Which of the pieces are in the same group.
struct Sets(Vec<usize>);

impl Sets {
    fn new(count: usize) -> Self {
        Self((0..count).collect())
    }

    fn find(&mut self, ix: usize) -> usize {
        let mut root = ix;
        while self.0[root] != root {
            root = self.0[root];
        }
        let mut at = ix;
        while self.0[at] != root {
            at = std::mem::replace(&mut self.0[at], root);
        }
        root
    }

    fn join(&mut self, one: usize, other: usize) {
        let (one, other) = (self.find(one), self.find(other));
        self.0[one.max(other)] = one.min(other);
    }
}
