//! From a name in the code to where it is defined, and to all places that use it, in any commit.

use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
};

use gix::ObjectId;
use rgit_symbols::{Answer, Hit, Kind, Language, Outline, Place, Symbols, outline};

use crate::{
    FileBody, GitCommand, NodeKind, Repo, Result,
    diff::{MAX_FILE, display, is_binary},
    error::read,
};

/// Bigger ones are made by programs, and nobody goes to them.
const MAX_SOURCE: u64 = 1024 * 1024;
/// So many files are taken by a thread at once.
const PORTION: usize = 32;
/// Of more places the lines are not shown.
const SHOWN: usize = 100;
/// More places than that are not looked at.
const MOST_USAGES: usize = 2_000;
const MAX_OUTPUT: usize = 16 * 1024 * 1024;

type Read = HashMap<(ObjectId, Language), Arc<Outline>>;

/// What the files of a commit define.
#[derive(Debug, Default)]
pub struct Index {
    tree: Option<ObjectId>,
    symbols: Symbols,
    /// By content, so that another commit only reads what is different there.
    read: Read,
}

/// Where the file on the screen comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    Commit(ObjectId),
    /// The commit before this one: where removed lines still are.
    Before(ObjectId),
    /// As it is on disk. Names lead to the newest commit.
    Working,
}

/// A place in a file, as it is on the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub path: String,
    pub version: Version,
    /// Where names lead to. `None` for the newest commit.
    pub commit: Option<ObjectId>,
    /// The first line is 1.
    pub line: u32,
    /// In bytes.
    pub column: usize,
    /// The line itself.
    pub text: Box<str>,
}

/// What a name stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meaning {
    /// The commit the targets are in.
    pub commit: ObjectId,
    /// The name in its line, in bytes.
    pub word: Range<usize>,
    pub name: Box<str>,
    /// The most likely one first.
    pub targets: Vec<Target>,
    /// The name is the definition itself.
    pub is_definition: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: Box<str>,
    /// The first line is 1.
    pub line: u32,
    pub kind: Kind,
    /// The class it belongs to.
    pub owner: Option<Box<str>>,
    /// The line there, without the space before it.
    pub text: Box<str>,
}

impl Index {
    /// How many names it knows.
    pub fn len(&self) -> usize {
        self.symbols.len()
    }

    pub fn is_empty(&self) -> bool {
        self.symbols.is_empty()
    }

    pub(crate) fn symbols(&self) -> &Symbols {
        &self.symbols
    }
}

/// Does `work` for every number below `count` on several threads. Half of the computer stays free.
fn share(count: usize, portion: usize, work: impl Fn(Range<usize>) + Sync) {
    let threads = thread::available_parallelism().map_or(1, |all| all.get().div_ceil(2));
    let next = AtomicUsize::new(0);
    let run = || loop {
        let from = next.fetch_add(portion, Ordering::Relaxed);
        if from >= count {
            break;
        }
        work(from..(from + portion).min(count));
    };
    thread::scope(|scope| {
        for _ in 1..threads.min(count.div_ceil(portion)) {
            scope.spawn(run);
        }
        run();
    });
}

fn all<T>(found: Mutex<T>) -> T {
    found.into_inner().unwrap_or_else(PoisonError::into_inner)
}

impl Repo {
    /// Reads what the files of `commit` define. What `known` has already is not read again.
    /// `None` when it was stopped.
    pub fn index(
        &self,
        commit: ObjectId,
        known: Option<&Arc<Index>>,
        stop: &AtomicBool,
    ) -> Result<Option<Arc<Index>>> {
        let known_tree = known.and_then(|known| known.tree);
        let Some(tree) = self.tree(commit, known_tree)? else {
            return Ok(known.cloned());
        };
        let nodes = tree.nodes.iter();
        let nodes = nodes.filter(|node| node.kind == NodeKind::File);
        let files: Vec<_> = nodes
            .filter_map(|node| Some((&node.path, node.id, Language::of(&node.path)?)))
            .collect();
        let found = Mutex::new(vec![None; files.len()]);
        let old = known.map(|known| &known.read);
        share(files.len(), PORTION, |range| {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let repo = self.gix();
            let read = files[range.clone()].iter().map(|(_, id, language)| {
                let same = old.and_then(|old| old.get(&(*id, *language)));
                same.cloned().or_else(|| {
                    if repo.find_header(*id).ok()?.size() > MAX_SOURCE {
                        return None;
                    }
                    let data = std::mem::take(&mut repo.find_object(*id).ok()?.data);
                    let text = String::from_utf8_lossy(&data);
                    (!is_binary(&data)).then(|| Arc::new(outline(&text, *language)))
                })
            });
            let read: Vec<_> = read.collect();
            let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
            found[range].clone_from_slice(&read);
        });
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let mut read = HashMap::with_capacity(files.len());
        let mut outlines = Vec::with_capacity(files.len());
        for ((path, id, language), outline) in files.iter().zip(all(found)) {
            if let Some(outline) = outline {
                read.insert((*id, *language), outline.clone());
                outlines.push(((*path).clone(), outline));
            }
        }
        Ok(Some(Arc::new(Index {
            tree: tree.id,
            symbols: Symbols::new(outlines),
            read,
        })))
    }

    /// The commit names lead to from here. `None` before the first one.
    pub fn destination(&self, look: &Look) -> Option<ObjectId> {
        look.commit.or_else(|| self.head_id())
    }

    /// What the name at a place stands for, where `index` is that of [`Repo::destination`].
    pub fn meaning(&self, look: &Look, index: &Index) -> Result<Option<Meaning>> {
        let Some(commit) = self.destination(look) else {
            return Ok(None);
        };
        if Language::of(&look.path).is_none() {
            return Ok(None);
        }
        let lines = self.lines_of(&look.path, look.version)?;
        let ix = (look.line as usize).checked_sub(1);
        // The file may have changed since the line was read.
        let is_there = ix.and_then(|ix| lines.get(ix)) == Some(&look.text);
        let place = if is_there {
            Place::In {
                line: look.line,
                column: look.column,
            }
        } else {
            Place::Loose {
                text: &look.text,
                column: look.column,
            }
        };
        let Some(answer) = index.symbols.find(&look.path, &lines.join("\n"), place) else {
            return Ok(None);
        };
        let Answer {
            word,
            hits,
            is_definition,
        } = answer;
        // A variable is in the file on the screen, everything else in the commit.
        let targets = if hits.iter().all(|hit| hit.kind == Kind::Local) {
            let text = |hit: &Hit| lines.get((hit.line as usize).checked_sub(1)?).cloned();
            hits.iter()
                .map(|hit| target(hit, text(hit).as_deref()))
                .collect()
        } else {
            self.with_lines(&hits, commit)
        };
        Ok(Some(Meaning {
            commit,
            name: look.text.get(word.clone()).unwrap_or_default().into(),
            word,
            targets,
            is_definition,
        }))
    }

    /// Every place in the commit that means the same as `meaning`, those in comments last. The
    /// definitions are left out.
    pub fn usages(&self, meaning: &Meaning, index: &Index) -> Result<Vec<Target>> {
        let wanted: Vec<_> = meaning
            .targets
            .iter()
            .map(|one| (&*one.path, one.line))
            .collect();
        let last = meaning.name.rsplit('\\').next().unwrap_or(&meaning.name);
        let name = last.trim_start_matches('$');
        let mut names = vec![name.to_owned()];
        if meaning
            .targets
            .iter()
            .any(|one| one.kind == Kind::Component)
        {
            names.push(kebab(name));
        }
        // Nobody else knows a variable.
        let is_local = meaning.targets.iter().all(|one| one.kind == Kind::Local);
        let only = meaning.targets.first().filter(|_| is_local);
        let mut places = self.lines_with(&names, meaning.commit, only.map(|one| &*one.path))?;
        places.truncate(MOST_USAGES);
        // By file: its text is read once.
        let mut files: Vec<(Box<str>, Vec<u32>)> = Vec::new();
        for (path, line) in places {
            match files.last_mut().filter(|(last, _)| *last == path) {
                Some((_, lines)) => lines.push(line),
                None => files.push((path, vec![line])),
            }
        }
        let found = Mutex::new(Vec::new());
        share(files.len(), 1, |range| {
            for (path, numbers) in &files[range] {
                let Ok(file) = self.file(path, meaning.commit, false) else {
                    continue;
                };
                let FileBody::Text(lines) = file.body else {
                    continue;
                };
                let text = lines.join("\n");
                let is_usage = |line: u32, text_of_line: &str| {
                    let columns = names.iter().flat_map(|name| words(text_of_line, name));
                    let mut answers = columns.filter_map(|column| {
                        index.symbols.find(path, &text, Place::In { line, column })
                    });
                    answers.any(|answer| {
                        let mut hits = answer.hits.iter();
                        !answer.is_definition
                            && hits.any(|hit| wanted.contains(&(&*hit.path, hit.line)))
                    })
                };
                for number in numbers {
                    let ix = (*number as usize).saturating_sub(1);
                    let Some(line) = lines.get(ix).filter(|line| is_usage(*number, line)) else {
                        continue;
                    };
                    let around = index.symbols.outline(path);
                    let around = around.and_then(|one| {
                        one.around(*number, |kind| {
                            matches!(kind, Kind::Method | Kind::Function)
                        })
                    });
                    let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
                    found.push(Target {
                        path: path.clone(),
                        line: *number,
                        kind: around.map_or(Kind::Module, |one| one.kind),
                        owner: around.map(|one| one.name.clone()),
                        text: line.trim().into(),
                    });
                }
            }
        });
        let mut found = all(found);
        // Code first: comments only talk about it.
        let is_comment = |one: &Target| {
            let signs = ["*", "/*", "//", "#", "<!--"];
            signs.iter().any(|sign| one.text.starts_with(sign)) && !one.text.starts_with("#[")
        };
        found.sort_by(|a, b| {
            let first = is_comment(a).cmp(&is_comment(b));
            first
                .then_with(|| a.path.cmp(&b.path))
                .then(a.line.cmp(&b.line))
        });
        Ok(found)
    }

    /// The file on the screen, as it is shown.
    pub(crate) fn lines_of(&self, path: &str, version: Version) -> Result<Vec<Box<str>>> {
        let commit = match version {
            Version::Commit(id) => Some(id),
            Version::Before(id) => {
                let repo = self.gix();
                let commit = repo.find_commit(id).map_err(read)?;
                commit.parent_ids().next().map(gix::Id::detach)
            }
            Version::Working => {
                let path = self.root().join(path);
                if std::fs::metadata(&path).is_ok_and(|file| file.len() > MAX_FILE) {
                    return Ok(Vec::new());
                }
                let text = std::fs::read(path).unwrap_or_default();
                let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text);
                return Ok(text.split(|byte| *byte == b'\n').map(display).collect());
            }
        };
        let Some(commit) = commit else {
            return Ok(Vec::new());
        };
        Ok(match self.file(path, commit, false)?.body {
            FileBody::Text(lines) => lines,
            _ => Vec::new(),
        })
    }

    fn with_lines(&self, hits: &[Hit], commit: ObjectId) -> Vec<Target> {
        let mut files: HashMap<&str, Vec<Box<str>>> = HashMap::new();
        for hit in hits.iter().take(SHOWN) {
            files.entry(&hit.path).or_insert_with(|| {
                match self.file(&hit.path, commit, false).map(|file| file.body) {
                    Ok(FileBody::Text(lines)) => lines,
                    _ => Vec::new(),
                }
            });
        }
        let text = |hit: &Hit| {
            let lines = files.get(&*hit.path)?;
            // Of a component or a module the file itself is meant, not its first line.
            let is_file = matches!(hit.kind, Kind::Component | Kind::Module) && hit.line == 1;
            (!is_file).then(|| lines.get((hit.line as usize).checked_sub(1)?))?
        };
        hits.iter()
            .map(|hit| target(hit, text(hit).map(|line| &**line)))
            .collect()
    }

    /// The lines of a commit in which one of `names` is a whole word, in the order of files.
    fn lines_with(
        &self,
        names: &[String],
        commit: ObjectId,
        only: Option<&str>,
    ) -> Result<Vec<(Box<str>, u32)>> {
        let command = GitCommand::literal(["grep", "-I", "-z", "-n", "-w", "-F", "--full-name"])
            .args(names.iter().flat_map(|name| ["-e", name]))
            .arg(commit.to_string())
            .arg("--")
            .args(only);
        let output = command.search(&self.root(), MAX_OUTPUT)?;
        let before = format!("{commit}:");
        let mut found = Vec::new();
        for record in output.split(|byte| *byte == b'\n') {
            let mut fields = record.splitn(3, |byte| *byte == 0);
            let (Some(path), Some(line)) = (fields.next(), fields.next()) else {
                continue;
            };
            let (path, line) = (String::from_utf8_lossy(path), String::from_utf8_lossy(line));
            if let (Some(path), Ok(line)) = (path.strip_prefix(&before), line.parse())
                && Language::of(path).is_some()
            {
                found.push((path.into(), line));
            }
        }
        Ok(found)
    }
}

fn target(hit: &Hit, line: Option<&str>) -> Target {
    Target {
        path: hit.path.clone(),
        line: hit.line,
        kind: hit.kind,
        owner: hit.owner.clone(),
        text: line.map_or_else(|| hit.name.clone(), |line| line.trim().into()),
    }
}

/// `UserCard` as `user-card`.
fn kebab(name: &str) -> String {
    let mut kebab = String::new();
    for c in name.chars() {
        if c.is_uppercase() && !kebab.is_empty() {
            kebab.push('-');
        }
        kebab.extend(c.to_lowercase());
    }
    kebab
}

/// Where `name` stands in a line as a whole word, in bytes.
fn words(line: &str, name: &str) -> Vec<usize> {
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    let found = line.match_indices(name).map(|(at, _)| at);
    let found = found.filter(|at| {
        let after = &line[at + name.len()..];
        !line[..*at].chars().next_back().is_some_and(is_part)
            && !after.chars().next().is_some_and(is_part)
    });
    found.collect()
}
