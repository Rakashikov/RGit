//! The answers about a repository. Nothing here changes anything.

use std::collections::{HashMap, HashSet};

use rgit_core::{
    Change, Comparison, FileBody, FileDiff, FileStatus, LineKind, LogFilter, Look, ObjectId, Refs,
    Repo, Sent, Sought, Version, hide_secrets, is_private,
};
use serde::Deserialize;

use crate::{
    House,
    words::{Answer, count, date, short},
};

pub type Said = Result<String, String>;

/// Files whose changes are shown at once. Each of them starts Git.
const MOST_FILES: usize = 60;
/// Branches that are tried when none was named.
const TRIED: usize = 30;
const LINES: usize = 600;
const CONTEXT: u32 = 3;
const PRIVATE: &str = "This file usually holds passwords or keys, so RGit does not show it.";

pub fn told<T>(result: rgit_core::Result<T>) -> Result<T, String> {
    result.map_err(|error| error.to_string())
}

pub fn commit(repo: &Repo, name: Option<&str>) -> Result<ObjectId, String> {
    let name = name.unwrap_or("HEAD");
    repo.resolve(name).ok_or_else(|| {
        if name == "HEAD" {
            "There is no commit yet.".to_owned()
        } else {
            format!("There is no branch, tag or commit “{name}” here. A new one may have to be fetched first.")
        }
    })
}

pub fn status(repo: &Repo) -> Said {
    let refs = told(repo.refs())?;
    let status = told(repo.status())?;
    let mut answer = Answer::default();
    answer.line(match &refs.head {
        rgit_core::Head::Branch { name, id } => format!("On branch {name} at {}", short(*id)),
        rgit_core::Head::Detached { id } => format!("On no branch, at commit {}", short(*id)),
        rgit_core::Head::Unborn { name } => format!("On branch {name}, without commits yet"),
    });
    if let Some(branch) = refs.current() {
        let distance = told(repo.divergence(branch))?;
        answer.line(match (&branch.upstream, distance) {
            (Some(upstream), Some(apart)) => format!(
                "Follows {}: {} ahead, {} behind, as of the last fetch",
                upstream.name, apart.ahead, apart.behind
            ),
            (Some(upstream), None) => format!("Follows {}, which is gone", upstream.name),
            (None, _) => "Was never pushed".to_owned(),
        });
    }
    if let Some(progress) = repo.progress() {
        answer.line(format!(
            "Unfinished: {progress:?}. Conflicts have to be settled first."
        ));
    }
    if status.is_clean() {
        answer.line("Nothing is uncommitted.");
    } else {
        answer.line(format!(
            "{} uncommitted:",
            count(status.files.len(), "file")
        ));
        for file in &status.files {
            if !answer.line(described(file)) {
                break;
            }
        }
    }
    if !refs.stashes.is_empty() {
        answer.line(format!("Stashes: {}", refs.stashes.len()));
    }
    let others = refs.branches.iter().map(|branch| &*branch.name);
    let others: Vec<_> = others
        .filter(|name| refs.head.branch() != Some(*name))
        .collect();
    if !others.is_empty() {
        let shown = others[..others.len().min(40)].join(", ");
        let more = others.len().saturating_sub(40);
        let more = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        answer.line(format!("Other local branches: {shown}{more}"));
    }
    Ok(answer.end("Use changes with paths for single files."))
}

/// `M staged+unstaged +3 -1 src/a.rs`
fn described(file: &FileStatus) -> String {
    let place = match (file.staged, file.unstaged) {
        (_, Some(Change::Conflicted)) => "in conflict",
        (_, Some(Change::Untracked)) => "new, not staged",
        (Some(_), Some(_)) => "partly staged",
        (Some(_), None) => "staged",
        _ => "not staged",
    };
    let counts = file.counts.map_or(String::new(), |counts| {
        format!(", +{} -{}", counts.added, counts.removed)
    });
    let from = file
        .from
        .as_ref()
        .map_or(String::new(), |from| format!(", was {from}"));
    format!(
        "- {} ({}, {place}{counts}{from})",
        file.name(),
        kind(file.change())
    )
}

fn kind(change: Change) -> &'static str {
    match change {
        Change::Added | Change::Untracked => "added",
        Change::Modified => "modified",
        Change::Deleted => "deleted",
        Change::Renamed => "renamed",
        Change::Copied => "copied",
        Change::TypeChanged => "type changed",
        Change::Conflicted => "conflicted",
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Logged {
    project: Option<String>,
    from: Option<String>,
    author: Option<String>,
    message: Option<String>,
    code: Option<String>,
    path: Option<String>,
    skip: usize,
    limit: Option<usize>,
}

pub fn history(repo: &Repo, asked: Logged) -> Said {
    let from = commit(repo, asked.from.as_deref())?;
    let limit = asked.limit.unwrap_or(30).clamp(1, 200);
    let filter = LogFilter {
        author: asked.author,
        message: asked.message,
        code: asked.code,
        path: asked.path.map(|path| slashes(&path)),
        skip: asked.skip,
        limit: limit + 1,
    };
    let entries = told(repo.log(from, &filter))?;
    if entries.is_empty() {
        return Ok("No commit fits.".into());
    }
    let mut answer = Answer::default();
    for one in entries.iter().take(limit) {
        let time = date(one.time);
        if !answer.line(format!(
            "{} {time} {}: {}",
            short(one.id),
            one.author,
            one.subject
        )) {
            break;
        }
    }
    if entries.len() > limit {
        answer.line(format!(
            "[There are more. Go on with skip {}.]",
            asked.skip + limit
        ));
    }
    Ok(answer.end("Ask for fewer."))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Compared {
    project: Option<String>,
    commit: Option<String>,
    from: Option<String>,
    to: Option<String>,
    paths: Vec<String>,
    ignore_spaces: bool,
    only_names: bool,
}

struct Changed {
    path: String,
    from: Option<String>,
    line: String,
}

pub fn changes(repo: &Repo, asked: &Compared) -> Said {
    let mut answer = Answer::default();
    let comparison = match (&asked.commit, &asked.from, &asked.to) {
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
            return Err("Give either a commit, or from and to.".into());
        }
        (Some(name), None, None) => {
            let id = commit(repo, Some(name))?;
            let about = told(repo.details(id))?;
            answer.line(format!(
                "Commit {id}\n{} {}\n",
                date(about.time),
                about.author
            ));
            answer.line(format!("{}\n\n{}", about.subject, about.body).trim_end());
            answer.line("");
            Comparison::Commit(id)
        }
        (None, None, None) => Comparison::Working,
        (None, from, to) => {
            let to = commit(repo, to.as_deref())?;
            let from = commit(repo, from.as_deref())?;
            // What happened on the other side meanwhile is not a part of the change.
            let base =
                told(repo.merge_base(from, to))?.ok_or("These two have no commit in common.")?;
            Comparison::Between(base, to)
        }
    };
    let is_wanted = |path: &str| {
        let mut wanted = asked.paths.iter().map(|one| slashes(one));
        asked.paths.is_empty() || wanted.any(|one| is_within(path, &one))
    };
    let files: Vec<_> = if comparison == Comparison::Working {
        let status = told(repo.status())?;
        let files = status.files.iter().map(|file| Changed {
            path: file.name(),
            from: file.from.as_ref().map(ToString::to_string),
            line: described(file),
        });
        files.filter(|file| is_wanted(&file.path)).collect()
    } else {
        let files = told(repo.changes(comparison))?.into_iter().map(|file| {
            let counts = file.counts.map_or(String::new(), |counts| {
                format!(", +{} -{}", counts.added, counts.removed)
            });
            Changed {
                line: format!("- {} ({}{counts})", file.path, kind(file.change)),
                path: file.path,
                from: file.from,
            }
        });
        files.filter(|file| is_wanted(&file.path)).collect()
    };
    if files.is_empty() {
        answer.line("No file is different.");
        return Ok(answer.end(""));
    }
    answer.line(format!("{}:", count(files.len(), "changed file")));
    for file in &files {
        answer.line(&file.line);
    }
    let more = "Ask for single files with paths, or for only_names.";
    if asked.only_names {
        return Ok(answer.end(more));
    }
    // Together they are read faster.
    let known: HashMap<_, _> = if comparison == Comparison::Working && files.len() > 2 {
        told(repo.working_diffs(CONTEXT))?.into_iter().collect()
    } else {
        HashMap::new()
    };
    for (ix, file) in files.iter().enumerate() {
        if ix == MOST_FILES {
            answer.line(format!(
                "\n[Only the first {MOST_FILES} files are shown. {more}]"
            ));
        }
        if ix >= MOST_FILES || answer.is_full() {
            break;
        }
        answer.line(format!("\n=== {}", file.path));
        if is_private(&file.path) {
            answer.line(PRIVATE);
            continue;
        }
        let diff = match known.get(&file.path) {
            Some(diff) => diff.clone(),
            None => told(repo.diff(comparison, &file.path, file.from.as_deref(), CONTEXT))?,
        };
        let diff = if asked.ignore_spaces {
            diff.without_spaces(CONTEXT)
        } else {
            diff
        };
        write_diff(&diff, &mut answer);
    }
    Ok(answer.end(more))
}

fn write_diff(diff: &FileDiff, answer: &mut Answer) {
    if diff.is_binary {
        answer.line("[not text]");
    } else if diff.hunks.is_empty() && diff.hidden == 0 {
        answer.line("[no line is different]");
    }
    for hunk in &diff.hunks {
        let first = |number: fn(&rgit_core::Line) -> Option<u32>| {
            hunk.lines.iter().find_map(number).unwrap_or(0)
        };
        let (old, new) = (first(|line| line.old), first(|line| line.new));
        answer.line(format!("@@ line {old} before, {new} now @@ {}", hunk.place).trim_end());
        // All of them together: a key goes over several lines.
        let text: Vec<_> = hunk.lines.iter().map(|line| &*line.text).collect();
        let text = hide_secrets(&text.join("\n"));
        for (line, text) in hunk.lines.iter().zip(text.split('\n')) {
            let sign = match line.kind {
                LineKind::Context => ' ',
                LineKind::Added => '+',
                LineKind::Removed => '-',
            };
            if !answer.line(format!("{sign}{}", text.trim_end_matches('\r'))) {
                return;
            }
        }
    }
    if diff.hidden > 0 {
        answer.line(format!(
            "[{} only about spaces left out]",
            count(diff.hidden, "line")
        ));
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Opened {
    project: Option<String>,
    path: String,
    at: Option<String>,
    from_line: Option<usize>,
    to_line: Option<usize>,
}

pub fn file(repo: &Repo, asked: &Opened) -> Said {
    let path = slashes(&asked.path);
    if is_private(&path) {
        return Err(PRIVATE.into());
    }
    let content = match &asked.at {
        Some(at) => told(repo.file(&path, commit(repo, Some(at))?, false))?,
        None => told(repo.file_now(&path))?.ok_or_else(|| {
            format!("{path} is not a file of this repository. Ignored files are not shown. To see an older version give “at”.")
        })?,
    };
    let lines = match content.body {
        FileBody::Text(lines) => lines,
        FileBody::Binary(_) => return Ok(format!("Not text, {} bytes.", content.size)),
        FileBody::TooBig => return Ok(format!("Too big to show: {} bytes.", content.size)),
        FileBody::Link(to) => return Ok(format!("A link to {to}")),
        FileBody::Module(id) => return Ok(format!("A submodule at commit {id}")),
        FileBody::NotHere => return Ok("It is in Git LFS and was not downloaded.".into()),
        FileBody::Missing => return Err(format!("There is no file {path} in that version.")),
    };
    let first = asked.from_line.unwrap_or(1).max(1);
    let last = asked.to_line.unwrap_or(first.saturating_add(LINES - 1));
    let last = last.min(lines.len());
    if lines.is_empty() {
        return Ok("The file is empty.".into());
    }
    if first > last {
        return Err(format!("The file has {}.", count(lines.len(), "line")));
    }
    let all = hide_secrets(&lines.join("\n"));
    let mut answer = Answer::default();
    answer.line(format!(
        "{path}, lines {first} to {last} of {}:",
        lines.len()
    ));
    for (ix, line) in all.split('\n').enumerate().take(last).skip(first - 1) {
        if !answer.line(format!("{}\t{}", ix + 1, line.trim_end_matches('\r'))) {
            break;
        }
    }
    Ok(answer.end("Ask for a part with from_line and to_line."))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Searched {
    project: Option<String>,
    text: String,
    /// `text`, `names` or `files`.
    #[serde(rename = "in")]
    place: Option<String>,
    at: Option<String>,
    path: Option<String>,
    match_case: bool,
    whole_word: bool,
    regex: bool,
    limit: Option<usize>,
}

pub fn search(repo: &Repo, asked: &Searched, house: &House) -> Said {
    if asked.text.trim().is_empty() {
        return Err("Say what to look for in “text”.".into());
    }
    let at = commit(repo, asked.at.as_deref())?;
    let limit = asked.limit.unwrap_or(60).clamp(1, 300);
    // What is filtered below must not use up the room.
    let within = asked.path.as_deref().map(slashes);
    let wide = if within.is_some() { 5_000 } else { limit * 2 };
    let found = match asked.place.as_deref().unwrap_or("text") {
        "text" => {
            let sought = Sought {
                text: asked.text.clone(),
                has_case: asked.match_case,
                is_word: asked.whole_word,
                is_pattern: asked.regex,
            };
            told(repo.search_text(at, &sought, wide))?
        }
        "names" => house.index(repo, at)?.search(&asked.text, wide),
        "files" => {
            let tree = told(repo.tree(at, None))?.unwrap_or_default();
            tree.search_files(&asked.text, wide)
        }
        other => return Err(format!("“in” is text, names or files, not {other}.")),
    };
    let fits = |path: &str| within.as_ref().is_none_or(|folder| is_within(path, folder));
    let is_file = asked.place.as_deref() == Some("files");
    let mut places = found
        .found
        .iter()
        .filter(|one| fits(&one.path) && (is_file || !is_private(&one.path)))
        .peekable();
    if places.peek().is_none() {
        return Ok("Nothing was found. Uncommitted text is not searched.".into());
    }
    let mut answer = Answer::default();
    for one in places.by_ref().take(limit) {
        let line = match one.kind {
            _ if is_file => one.path.to_string(),
            Some(kind) => {
                let owner = one
                    .owner
                    .as_ref()
                    .map_or(String::new(), |of| format!(" of {of}"));
                format!("{}:{}: {kind:?} {}{owner}", one.path, one.line, one.text)
            }
            None => format!("{}:{}: {}", one.path, one.line, one.text),
        };
        if !answer.line(line) {
            break;
        }
    }
    if places.next().is_some() || found.is_cut {
        answer.line("[There is more. Look for something longer, or in one folder with path.]");
    }
    Ok(answer.end("Look for something longer."))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Used {
    project: Option<String>,
    path: String,
    line: u32,
    name: String,
    at: Option<String>,
}

pub fn usages(repo: &Repo, asked: &Used, house: &House) -> Said {
    let path = slashes(&asked.path);
    let at = commit(repo, asked.at.as_deref())?;
    let FileBody::Text(lines) = told(repo.file(&path, at, false))?.body else {
        return Err(format!("There is no text file {path} in that commit."));
    };
    let ix = (asked.line as usize).checked_sub(1);
    let text = ix
        .and_then(|ix| lines.get(ix))
        .ok_or_else(|| format!("{path} has {}.", count(lines.len(), "line")))?;
    let is_letter = |letter: char| letter.is_alphanumeric() || letter == '_';
    let column = text
        .match_indices(&*asked.name)
        .map(|(at, _)| at)
        .find(|&at| {
            !asked.name.is_empty()
                && !text[..at].ends_with(is_letter)
                && !text[at + asked.name.len()..].starts_with(is_letter)
        })
        .ok_or_else(|| {
            format!(
                "“{}” is not in line {} of the commit: {}",
                asked.name,
                asked.line,
                text.trim()
            )
        })?;
    let index = house.index(repo, at)?;
    let look = Look {
        path,
        version: Version::Commit(at),
        commit: Some(at),
        line: asked.line,
        column,
        text: text.clone(),
    };
    let Some(meaning) = told(repo.meaning(&look, &index))? else {
        return Ok("RGit does not know what this name stands for.".into());
    };
    let mut answer = Answer::default();
    answer.line("Defined:");
    for one in &meaning.targets {
        answer.line(format!("- {}:{}: {}", one.path, one.line, one.text));
    }
    let used = told(repo.usages(&meaning, &index))?;
    answer.line(format!("{}:", count(used.len(), "place")));
    for one in used.iter().filter(|one| !is_private(&one.path)) {
        if !answer.line(format!("- {}:{}: {}", one.path, one.line, one.text)) {
            break;
        }
    }
    Ok(answer.end("Use search in one folder."))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tried {
    project: Option<String>,
    branch: Option<String>,
    with: Vec<String>,
}

pub fn conflicts(repo: &Repo, asked: &Tried) -> Said {
    let refs = told(repo.refs())?;
    let head = commit(repo, asked.branch.as_deref())?;
    let mut names: Vec<(String, ObjectId)> = Vec::new();
    for name in &asked.with {
        names.push((name.clone(), commit(repo, Some(name))?));
    }
    let is_named = !names.is_empty();
    if !is_named {
        let mut seen = HashSet::from([head]);
        let local = refs.branches.iter().map(|one| (&one.name, one.id));
        let all = local.chain(refs.remotes.iter().map(|one| (&one.name, one.id)));
        let all = all.filter(|(_, id)| seen.insert(*id));
        names.extend(all.map(|(name, id)| (name.clone(), id)));
    }
    let left_out = names
        .len()
        .saturating_sub(if is_named { 100 } else { TRIED });
    names.truncate(names.len() - left_out);
    let ids: Vec<_> = names.iter().map(|(_, id)| *id).collect();
    let forecast: HashMap<_, _> = told(repo.forecast(head, &ids))?.into_iter().collect();
    let mut answer = Answer::default();
    let mut clean = Vec::new();
    for (name, id) in &names {
        match forecast.get(id) {
            None => {
                answer.line(format!(
                    "{name}: cannot be merged, it has no commit in common"
                ));
            }
            Some(files) if files.is_empty() => clean.push(&**name),
            Some(files) => {
                answer.line(format!(
                    "{name}: conflicts in {}",
                    count(files.len(), "file")
                ));
                for clash in told(repo.clashes(head, *id, files))? {
                    let touch = |one: &Option<rgit_core::Touch>| {
                        one.as_ref().map_or("nobody".to_owned(), |one| {
                            format!("{} in {} “{}”", one.author, short(one.id), one.summary)
                        })
                    };
                    answer.line(format!(
                        "- {}, here last by {}, there by {}",
                        clash.path,
                        touch(&clash.ours),
                        touch(&clash.theirs)
                    ));
                }
            }
        }
    }
    if !clean.is_empty() {
        answer.line(format!(
            "Would merge without conflicts: {}",
            clean.join(", ")
        ));
    }
    if left_out > 0 {
        answer.line(format!(
            "{} more were not tried. Name them in “with”.",
            count(left_out, "branch")
        ));
    }
    if asked.branch.is_none() {
        overlaps(repo, &refs, &mut answer)?;
    }
    if names.is_empty() {
        answer.line("There is no other branch.");
    }
    Ok(answer.end("Name single branches in “with”."))
}

/// Uncommitted files that somebody else has changed, too.
fn overlaps(repo: &Repo, refs: &Refs, answer: &mut Answer) -> Result<(), String> {
    let status = told(repo.status())?;
    let paths: Vec<_> = status.files.iter().map(FileStatus::name).collect();
    if paths.is_empty() {
        return Ok(());
    }
    let others = told(repo.overlaps(refs, &paths))?;
    if !others.is_empty() {
        answer
            .line("Uncommitted files that others have changed on branches that are not here yet:");
    }
    for one in others {
        let how = if one.is_same_lines {
            "the same lines"
        } else {
            "other lines"
        };
        answer.line(format!(
            "- {}: {how} on {} by {}",
            one.path, one.branch, one.touch.author
        ));
    }
    Ok(())
}

pub fn stacks(repo: &Repo) -> Said {
    let refs = told(repo.refs())?;
    let stacks = told(repo.stacks(&refs))?;
    if stacks.is_empty() {
        return Ok("There is no stack of branches here.".into());
    }
    let mut answer = Answer::default();
    for stack in &stacks {
        answer.line(format!("On {}, from the bottom to the top:", stack.trunk));
        for floor in &stack.floors {
            let state = if floor.is_merged {
                "merged already"
            } else if floor.stands {
                "stands on the newest version below it"
            } else {
                "has to be moved: what is below it has changed"
            };
            let sent = match floor.sent {
                Sent::Never => "never pushed".to_owned(),
                Sent::Gone => "gone from the server".to_owned(),
                Sent::All => "pushed".to_owned(),
                Sent::Adds(count) => format!("{count} not pushed"),
                Sent::Replaces { .. } => "an older version is on the server".to_owned(),
                Sent::Foreign { .. } => "somebody else has pushed to it".to_owned(),
            };
            answer.line(format!("- {}: {state}, {sent}", floor.branch));
            for own in &floor.own {
                answer.line(format!("    {} {}", short(own.id), own.subject));
            }
        }
        // Git may be too old to try it.
        if let Ok(outlook) = repo.outlook(&refs, stack) {
            for (branch, files) in &outlook.clashes {
                answer.line(format!(
                    "Moving {branch} would conflict in {}",
                    files.join(", ")
                ));
            }
        }
    }
    Ok(answer.end("Ask for the history of one branch."))
}

/// As Git writes paths.
pub fn slashes(path: &str) -> String {
    let path = path.trim().replace('\\', "/");
    let path = path.strip_prefix("./").unwrap_or(&path);
    path.trim_end_matches('/').to_owned()
}

/// Whether it is this file, or in this folder.
pub fn is_within(path: &str, folder: &str) -> bool {
    folder.is_empty()
        || folder == "."
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Every question names its project, or leaves it out.
pub trait About {
    fn project(&self) -> Option<&str>;
}

macro_rules! about {
    ($($question:ty),*) => {
        $(impl About for $question {
            fn project(&self) -> Option<&str> {
                self.project.as_deref()
            }
        })*
    };
}
about!(Logged, Compared, Opened, Searched, Used, Tried);
