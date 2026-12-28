//! Every command RGit has run to change a repository, also those of the last weeks.
//!
//! They are kept in a file beside the session, a line for each beginning and each end. A line is
//! only ever added, so a crash costs nothing, and a command without an end was interrupted.

use std::{
    collections::{HashMap, HashSet},
    fs::OpenOptions,
    io::Write as _,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use gpui_kit::{App, AppContext as _, BorrowAppContext as _, Global};
use serde::{Deserialize, Serialize};

use crate::{repository::TYPED, time};

/// With more than `MOST` commands the oldest are forgotten at the next start.
const MOST: usize = 10_000;
const KEPT: usize = 8_000;
/// Git can say a lot. Its beginning tells what was wrong.
const SAID: usize = 4_000;
/// A command can name thousands of files.
const COMMAND: usize = 8_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum End {
    Done,
    Failed,
    /// Git waits for the user, usually with conflicts.
    Paused,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub repository: PathBuf,
    /// What the user has asked for, like "Merge side".
    pub title: String,
    /// As it would be typed. Empty when RGit did it without a command, like an undo.
    pub command: String,
    /// The beginning, in seconds since the Unix epoch, and the clock of the user then.
    pub time: i64,
    pub offset: i32,
    #[serde(default)]
    pub millis: Option<u64>,
    #[serde(default)]
    pub end: Option<End>,
    /// What Git said when it did not simply work.
    #[serde(default)]
    pub said: String,
}

#[derive(Default)]
pub struct Commands {
    /// Oldest first.
    entries: Vec<Arc<Entry>>,
    running: HashMap<u64, Instant>,
    file: Option<PathBuf>,
}

impl Global for Commands {}

/// Lines on their way to the disk. One writer at a time keeps them in order.
static QUEUE: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());
static DISK: Mutex<()> = Mutex::new(());
static LAST_ID: AtomicU64 = AtomicU64::new(0);

/// Reads the file in the background: what is run meanwhile comes after it.
pub fn init(session: Option<&Path>, cx: &mut App) {
    let file = session.map(|session| {
        let name = session.file_stem().unwrap_or_default().to_string_lossy();
        session.with_file_name(format!("{name}-commands.jsonl"))
    });
    cx.set_global(Commands {
        file: file.clone(),
        ..Commands::default()
    });
    let Some(file) = file else {
        return;
    };
    let from = file.clone();
    let reading = cx.background_spawn(async move { read(&from) });
    cx.spawn(async move |cx| {
        let mut read = reading.await;
        cx.update(|cx| {
            cx.update_global::<Commands, _>(|commands, _| {
                // Another session may have been started since.
                if commands.file.as_ref() != Some(&file) {
                    return;
                }
                read.retain(|entry| commands.position(entry.id).is_none());
                read.append(&mut commands.entries);
                commands.entries = read;
            });
            cx.refresh_windows();
        });
    })
    .detach();
}

fn read(file: &Path) -> Vec<Arc<Entry>> {
    write_queued();
    let _disk = DISK.lock().unwrap_or_else(PoisonError::into_inner);
    let Ok(text) = std::fs::read(file) else {
        return Vec::new();
    };
    let mut entries = parse(&String::from_utf8_lossy(&text));
    if entries.len() > MOST {
        entries.drain(..entries.len() - KEPT);
        if let Err(error) = replace(file, &entries) {
            tracing::warn!(%error, "could not shorten the command history");
        }
    }
    entries.into_iter().map(Arc::new).collect()
}

/// The last line about a command is the one that counts. A damaged line costs only itself.
fn parse(text: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut places: HashMap<u64, usize> = HashMap::new();
    for line in text.lines() {
        let Ok(entry) = serde_json::from_str::<Entry>(line) else {
            continue;
        };
        match places.get(&entry.id) {
            Some(place) => entries[*place] = entry,
            None => {
                places.insert(entry.id, entries.len());
                entries.push(entry);
            }
        }
    }
    entries.sort_by_key(|entry| entry.id);
    entries
}

fn line(entry: &Entry) -> Option<String> {
    let mut line = serde_json::to_string(entry).ok()?;
    line.push('\n');
    Some(line)
}

fn replace(file: &Path, entries: &[Entry]) -> std::io::Result<()> {
    let text: String = entries.iter().filter_map(line).collect();
    // Written aside first, so a crash in the middle leaves the old file.
    let aside = file.with_extension("new");
    std::fs::write(&aside, text)?;
    std::fs::rename(aside, file)
}

/// Blocks. Everything that waits is written in one go.
fn write_queued() {
    let _disk = DISK.lock().unwrap_or_else(PoisonError::into_inner);
    let lines = std::mem::take(&mut *QUEUE.lock().unwrap_or_else(PoisonError::into_inner));
    for (file, line) in lines {
        let written = file.parent().map_or(Ok(()), std::fs::create_dir_all);
        let written = written.and_then(|()| {
            let mut file = OpenOptions::new().create(true).append(true).open(&file)?;
            file.write_all(line.as_bytes())
        });
        if let Err(error) = written {
            tracing::warn!(%error, "could not save the command history");
        }
    }
}

/// Waits until everything is on the disk. Only for the end: nothing runs after that.
pub fn flush() {
    write_queued();
}

fn save(entry: &Entry, file: Option<PathBuf>, cx: &App) {
    let Some((file, line)) = file.zip(line(entry)) else {
        return;
    };
    let mut queue = QUEUE.lock().unwrap_or_else(PoisonError::into_inner);
    queue.push((file, line));
    drop(queue);
    cx.background_spawn(async { write_queued() }).detach();
}

/// Bigger than all before, also after the clock was set back.
fn next_id() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |now| u64::try_from(now.as_micros()).unwrap_or(0));
    let last = LAST_ID.fetch_max(now, Ordering::Relaxed);
    if last >= now {
        LAST_ID.fetch_add(1, Ordering::Relaxed) + 1
    } else {
        now
    }
}

/// Notes that a command begins. Tell its end with the number that comes back.
pub fn begin(repository: &Path, title: &str, command: &str, cx: &mut App) -> u64 {
    let entry = Entry {
        id: next_id(),
        repository: repository.to_owned(),
        title: without_secrets(title),
        command: shortened(without_secrets(command), COMMAND),
        time: time::now(),
        offset: rgit_core::local_offset(),
        millis: None,
        end: None,
        said: String::new(),
    };
    let id = entry.id;
    if !cx.has_global::<Commands>() {
        return id;
    }
    let file = cx.global::<Commands>().file.clone();
    save(&entry, file, cx);
    cx.update_global::<Commands, _>(|commands, _| {
        commands.running.insert(id, Instant::now());
        commands.entries.push(Arc::new(entry));
    });
    id
}

pub fn finish(id: u64, end: End, said: &str, cx: &mut App) {
    if !cx.has_global::<Commands>() {
        return;
    }
    let entry = cx.update_global::<Commands, _>(|commands, _| {
        let since = commands.running.remove(&id);
        let place = commands.position(id)?;
        let entry = Arc::make_mut(commands.entries.get_mut(place)?);
        entry.end = Some(end);
        entry.said = shortened(without_secrets(said.trim()), SAID);
        if let Some(since) = since {
            entry.millis = u64::try_from(since.elapsed().as_millis()).ok();
        }
        Some(entry.clone())
    });
    if let Some(entry) = entry {
        let file = cx.global::<Commands>().file.clone();
        save(&entry, file, cx);
    }
}

/// The same for a job that has nothing more to say than whether it worked.
pub fn ended<T>(id: u64, result: &rgit_core::Result<T>, cx: &mut App) {
    match result {
        Ok(_) => finish(id, End::Done, "", cx),
        Err(error) => finish(id, End::Failed, &error.to_string(), cx),
    }
}

/// Nobody will tell the end any more: the tab was closed meanwhile.
pub fn abandon(id: u64, cx: &mut App) {
    if cx.has_global::<Commands>() {
        cx.update_global::<Commands, _>(|commands, _| commands.running.remove(&id));
    }
}

/// Forgets the commands of one repository, or all of them. What runs stays.
pub fn clear(repository: Option<&Path>, cx: &mut App) {
    if !cx.has_global::<Commands>() {
        return;
    }
    let repository = repository.map(Path::to_owned);
    let running: Vec<_> = cx.global::<Commands>().running.keys().copied().collect();
    let is_meant = move |entry: &Entry| {
        !running.contains(&entry.id)
            && repository
                .as_ref()
                .is_none_or(|path| entry.repository == *path)
    };
    remove(is_meant, cx);
}

fn remove(is_meant: impl Fn(&Entry) -> bool + Send + 'static, cx: &mut App) {
    if !cx.has_global::<Commands>() {
        return;
    }
    let file = cx.update_global::<Commands, _>(|commands, _| {
        commands.entries.retain(|entry| !is_meant(entry));
        commands.file.clone()
    });
    let Some(file) = file else {
        return;
    };
    cx.background_spawn(async move {
        write_queued();
        let _disk = DISK.lock().unwrap_or_else(PoisonError::into_inner);
        let Ok(text) = std::fs::read(&file) else {
            return;
        };
        // From the file: another window may have written there, too.
        let mut entries = parse(&String::from_utf8_lossy(&text));
        entries.retain(|entry| !is_meant(entry));
        if let Err(error) = replace(&file, &entries) {
            tracing::warn!(%error, "could not clear the command history");
        }
    })
    .detach();
}

/// Oldest first, of all repositories.
pub fn all(cx: &App) -> &[Arc<Entry>] {
    cx.try_global::<Commands>()
        .map_or(&[], |commands| &commands.entries)
}

/// The newest command of a repository.
pub fn last<'a>(repository: &Path, cx: &'a App) -> Option<&'a Arc<Entry>> {
    let mut entries = all(cx).iter().rev();
    entries.find(|entry| entry.repository == repository)
}

/// What the user has typed in a repository, newest first, every command once.
pub fn typed<'a>(repository: &Path, cx: &'a App) -> impl Iterator<Item = &'a str> {
    let mut seen = HashSet::new();
    let entries = all(cx).iter().rev();
    entries
        .filter(move |entry| entry.repository == repository && entry.title == TYPED)
        .map(|entry| &*entry.command)
        .filter(move |command| seen.insert(*command))
}

pub fn is_running(id: u64, cx: &App) -> bool {
    cx.try_global::<Commands>()
        .is_some_and(|commands| commands.running.contains_key(&id))
}

impl Commands {
    fn position(&self, id: u64) -> Option<usize> {
        // It is nearly always one of the last.
        self.entries.iter().rposition(|entry| entry.id == id)
    }
}

impl Entry {
    pub fn duration(&self) -> Option<Duration> {
        self.millis.map(Duration::from_millis)
    }
}

fn shortened(mut text: String, most: usize) -> String {
    if text.len() > most {
        text.truncate(text.floor_char_boundary(most));
        text.push_str(" …");
    }
    text
}

/// An address can carry a password or a token. Neither belongs into a file or on the screen.
pub fn without_secrets(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        clean.push_str(before);
        let end = after
            .find(|c: char| c == '/' || c.is_whitespace() || "'\"".contains(c))
            .unwrap_or(after.len());
        let (host, following) = after.split_at(end);
        match host.rsplit_once('@') {
            // `ssh://git@host`: a name that everybody uses.
            Some((user, _)) if before.ends_with("ssh://") && !user.contains(':') => {
                clean.push_str(host);
            }
            Some((_, host)) => {
                clean.push_str("***@");
                clean.push_str(host);
            }
            None => clean.push_str(host),
        }
        rest = following;
    }
    clean.push_str(rest);
    without_headers(&clean)
}

/// What comes after `http.extraHeader` or `Authorization:` lets anybody in, too.
fn without_headers(text: &str) -> String {
    const SETTING: &str = "extraheader";
    const HEADER: &str = "authorization:";
    let lower = text.to_ascii_lowercase();
    let mut clean = String::with_capacity(text.len());
    let mut from = 0;
    loop {
        let rest = &lower[from..];
        let (setting, header) = (rest.find(SETTING), rest.find(HEADER));
        let is_setting = setting.is_some_and(|at| header.is_none_or(|header| at < header));
        let end = match (setting.filter(|_| is_setting), header) {
            (Some(at), _) => at + SETTING.len(),
            (None, Some(at)) => at + HEADER.len(),
            (None, None) => break,
        };
        let value = &rest[end..];
        let gap = value.len() - value.trim_start_matches(['=', ' ']).len();
        let value = &value[gap..];
        let line = value.find('\n').unwrap_or(value.len());
        let quote = value.starts_with(['\'', '"']).then(|| &value[..1]);
        let length = match quote {
            Some(quote) => value[1..line].find(quote).map_or(line, |at| at + 2),
            None => value[..line].find(['\'', '"']).unwrap_or(line),
        };
        clean.push_str(&text[from..from + end + gap]);
        if length > 0 && (gap > 0 || !is_setting) {
            clean.push_str("***");
        } else {
            clean.push_str(&text[from + end + gap..from + end + gap + length]);
        }
        from += end + gap + length;
    }
    clean.push_str(&text[from..]);
    clean
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64, end: Option<End>) -> Entry {
        Entry {
            id,
            repository: "a".into(),
            title: "Fetch".into(),
            command: "git fetch".into(),
            time: 0,
            offset: 0,
            millis: None,
            end,
            said: String::new(),
        }
    }

    #[test]
    fn tokens_and_passwords_are_never_kept() {
        for (text, clean) in [
            (
                "git clone https://me:secret@host.com/a.git x",
                "git clone https://***@host.com/a.git x",
            ),
            ("add https://token@host.com/a", "add https://***@host.com/a"),
            (
                "'https://a:p@ss@h/x' https://b/c",
                "'https://***@h/x' https://b/c",
            ),
            ("ssh://git@host/a", "ssh://git@host/a"),
            ("ssh://me:pw@host/a", "ssh://***@host/a"),
            ("git@host.com:a/b.git", "git@host.com:a/b.git"),
            (
                "git -c 'http.extraHeader=Authorization: Basic abc=' fetch",
                "git -c 'http.extraHeader=***' fetch",
            ),
            (
                "git config http.https://a.com/.extraheader 'AUTHORIZATION: bearer x y'",
                "git config http.https://a.com/.extraheader ***",
            ),
            (
                "Authorization: bearer abc\nnext",
                "Authorization: ***\nnext",
            ),
        ] {
            assert_eq!(without_secrets(text), clean);
        }
    }

    #[test]
    fn the_last_line_counts_and_a_damaged_one_costs_only_itself() {
        let mut text = line(&entry(2, None)).unwrap();
        text.push_str("{\"id\": 3, \"titl\n");
        text.push_str(&line(&entry(1, None)).unwrap());
        text.push_str(&line(&entry(2, Some(End::Done))).unwrap());
        assert_eq!(parse(&text), [entry(1, None), entry(2, Some(End::Done))]);
    }

    #[test]
    fn numbers_only_grow() {
        let ids: Vec<_> = (0..100).map(|_| next_id()).collect();
        assert!(ids.is_sorted_by(|a, b| a < b));
    }
}
