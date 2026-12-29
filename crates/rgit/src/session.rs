//! What RGit remembers between two starts: repositories, open tabs, settings, and how
//! everything looked.
//!
//! The only file of the interface that touches the disk, and only in the background.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicU64, Ordering},
};

use gpui_kit::{App, AppContext as _, BorrowAppContext as _, Global};
use rgit_core::{Editor, Rules};
use rgit_hosting::Service;
use rgit_mcp::Assistants;
use serde::{Deserialize, Serialize};

use crate::{
    authors::Person,
    diff::{FileView, PictureView},
    inbox::Wanted,
    motion::{self, Motion},
    state::{self, ProjectState, WindowPlace},
    summary::Period,
    theme::{self, Look},
    wording::IssuePlace,
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// Newest first.
    pub recent: Vec<Recent>,
    /// The tabs of the last window, from left to right.
    pub open: Vec<PathBuf>,
    pub active: Option<PathBuf>,
    /// The page with everything that waits was open.
    pub shows_mine: bool,
    pub settings: Settings,
    /// The version that ran the last time.
    pub version: Option<String>,
    /// Connected accounts. Their tokens stay with Git's credential helper.
    pub accounts: Vec<Account>,
    /// What AI assistants may look at and change. `rgit --mcp` reads it from the file.
    #[serde(deserialize_with = "state::lenient")]
    pub assistants: Assistants,
    /// Names to commit under.
    #[serde(deserialize_with = "state::lenient_list")]
    pub people: Vec<Person>,
    #[serde(deserialize_with = "state::lenient")]
    pub window: Option<WindowPlace>,
    /// How big the panels are that can be dragged, by the name of their group.
    #[serde(deserialize_with = "state::lenient")]
    pub panels: BTreeMap<String, f32>,
    /// Tabs that can be opened again. The last one was closed last.
    #[serde(deserialize_with = "state::lenient")]
    pub closed: Vec<PathBuf>,
    /// The account whose repositories the start page lists.
    #[serde(deserialize_with = "state::lenient")]
    pub source: Option<Account>,
    /// How each repository was left. The last one has changed last.
    #[serde(deserialize_with = "state::lenient_list")]
    pub projects: Vec<ProjectState>,
    /// Where to save. `None` in tests: they must not touch the real file.
    #[serde(skip)]
    file: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub service: Service,
    pub host: String,
    /// Only on Azure, where everything belongs to one.
    #[serde(default)]
    pub organisation: Option<String>,
    pub name: String,
    /// It signs in with a token given to RGit, not with the sign-in of Git.
    #[serde(default)]
    pub has_token: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recent {
    pub path: PathBuf,
    #[serde(default)]
    pub is_pinned: bool,
    /// In seconds since the Unix epoch.
    pub opened: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// How much moves. Older versions knew only on and off.
    #[serde(alias = "motion", deserialize_with = "motion::read")]
    pub animations: Motion,
    pub split_diff: bool,
    #[serde(deserialize_with = "state::lenient")]
    pub picture_view: PictureView,
    /// Lines that differ only in spaces count as the same.
    #[serde(deserialize_with = "state::lenient")]
    pub hides_spaces: bool,
    /// Uncommitted changes have a page of their own instead of a place below the graph.
    pub separate_changes: bool,
    /// Changed files stand in their folders, not one below the other.
    #[serde(deserialize_with = "state::lenient")]
    pub files_in_folders: bool,
    /// Changes, authors or history: how the last file was looked at.
    pub file_view: FileView,
    pub pull_with_rebase: bool,
    /// Fetch in the background every so many minutes. 0 is never.
    pub fetch_minutes: u32,
    pub clone_into: Option<PathBuf>,
    /// Start with the repositories that were open the last time.
    pub reopens: bool,
    /// The terminal is open, in all tabs.
    #[serde(deserialize_with = "state::lenient")]
    pub shows_terminal: bool,
    /// The graph below the files of a commit, to go through time with.
    pub shows_timeline: bool,
    /// Look for new versions, and install them when RGit is closed.
    pub updates: bool,
    /// How far back the summary of a project goes.
    #[serde(deserialize_with = "state::lenient")]
    pub summary_period: Period,
    /// Copy the uncommitted files every so many minutes. 0 is never.
    #[serde(deserialize_with = "snapshot_minutes")]
    pub snapshot_minutes: u32,
    /// Where the issue goes that the branch is named after.
    #[serde(deserialize_with = "state::lenient")]
    pub issue_place: IssuePlace,
    /// Messages to begin a commit with.
    #[serde(deserialize_with = "state::lenient_list")]
    pub templates: Vec<String>,
    /// Look for accidents before a commit, and for which.
    pub inspects: bool,
    #[serde(deserialize_with = "state::lenient")]
    pub rules: Rules,
    /// What opens a file to change it.
    #[serde(deserialize_with = "state::lenient")]
    pub editor: EditorChoice,
    /// What is worth a notification.
    #[serde(deserialize_with = "state::lenient")]
    pub news: Wanted,
    pub look: Look,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditorChoice {
    /// The first one that is installed.
    #[default]
    Automatic,
    /// Whatever the system opens the file with. It does not know about lines.
    System,
    Own(Editor),
}

const SNAPSHOT_MINUTES: u32 = 3;

/// What cannot be read must not turn the copies off.
fn snapshot_minutes<'de, D: serde::Deserializer<'de>>(from: D) -> Result<u32, D::Error> {
    let minutes: Option<u32> = state::lenient(from)?;
    Ok(minutes.unwrap_or(SNAPSHOT_MINUTES))
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            animations: Motion::default(),
            split_diff: false,
            picture_view: PictureView::default(),
            hides_spaces: false,
            separate_changes: false,
            files_in_folders: false,
            file_view: FileView::Diff,
            pull_with_rebase: false,
            fetch_minutes: 0,
            clone_into: None,
            reopens: true,
            shows_terminal: false,
            shows_timeline: true,
            updates: true,
            summary_period: Period::default(),
            snapshot_minutes: SNAPSHOT_MINUTES,
            issue_place: IssuePlace::default(),
            templates: Vec::new(),
            inspects: true,
            rules: Rules::default(),
            editor: EditorChoice::default(),
            news: Wanted::default(),
            look: Look::default(),
        }
    }
}

/// So many repositories are remembered with all that was open in them.
const PROJECTS: usize = 50;

impl Global for Session {}

/// Loads the session. Blocks, so call it before the first window opens.
pub fn init(file: Option<PathBuf>, cx: &mut App) {
    let text = file.as_ref().and_then(|file| std::fs::read(file).ok());
    let mut session: Session = text
        .and_then(|text| {
            serde_json::from_slice(&text)
                .inspect_err(|error| tracing::warn!(%error, "the session file is damaged"))
                .ok()
        })
        .unwrap_or_default();
    crate::commands::init(file.as_deref(), cx);
    session.file = file;
    show(&session.settings, cx);
    cx.set_global(session);
    cx.on_app_quit(|cx| {
        flush(cx);
        async {}
    })
    .detach();
}

/// `%APPDATA%\RGit\session.json` and its counterparts on other systems. `RGIT_SESSION` names
/// another file, so that trying something out does not mix with real work.
pub fn default_file() -> Option<PathBuf> {
    let from = |name| std::env::var_os(name).map(PathBuf::from);
    if let Some(file) = from("RGIT_SESSION") {
        return Some(file);
    }
    let dir = if cfg!(windows) {
        from("APPDATA")
    } else {
        from("XDG_CONFIG_HOME").or_else(|| from("HOME").map(|home| home.join(".config")))
    };
    dir.map(|dir| dir.join("RGit").join("session.json"))
}

impl Session {
    /// Where it is saved.
    pub fn file(&self) -> Option<&PathBuf> {
        self.file.as_ref()
    }
}

pub fn session(cx: &App) -> &Session {
    cx.global::<Session>()
}

pub fn settings(cx: &App) -> &Settings {
    &session(cx).settings
}

/// The components of the framework look and move by themselves. They have to know, too.
fn show(settings: &Settings, cx: &mut App) {
    cx.set_reduce_motion(settings.animations == Motion::Off);
    theme::apply(&settings.look, cx);
}

/// How often the session has changed, and which of these states was written last.
static CHANGES: AtomicU64 = AtomicU64::new(0);
static SAVED: Mutex<u64> = Mutex::new(0);

/// Changes the session and saves it.
pub fn update(cx: &mut App, change: impl FnOnce(&mut Session)) {
    let session = cx.update_global::<Session, _>(|session, _| {
        let before = session.clone();
        change(session);
        (*session != before).then(|| session.clone())
    });
    if let Some(session) = session {
        show(&session.settings, cx);
        cx.refresh_windows();
        save(session, cx);
    }
}

/// Saves what is already on the screen: nothing has to be drawn again.
pub fn note(cx: &mut App, change: impl FnOnce(&mut Session)) {
    let mut noted = session(cx).clone();
    change(&mut noted);
    if noted != *session(cx) {
        cx.set_global(noted.clone());
        save(noted, cx);
    }
}

fn save(session: Session, cx: &App) {
    let number = CHANGES.fetch_add(1, Ordering::Relaxed) + 1;
    cx.background_spawn(async move { session.save_as(number) })
        .detach();
}

/// Waits until everything is on the disk. Only for the end: nothing runs after that.
pub fn flush(cx: &App) {
    crate::commands::flush();
    session(cx).save_as(CHANGES.load(Ordering::Relaxed));
}

impl Session {
    pub fn remember(&mut self, path: &Path, now: i64) {
        let is_pinned = self
            .recent
            .iter()
            .any(|recent| recent.path == path && recent.is_pinned);
        self.forget(path);
        self.recent.insert(
            0,
            Recent {
                path: path.to_owned(),
                is_pinned,
                opened: now,
            },
        );
    }

    pub fn forget(&mut self, path: &Path) {
        self.recent.retain(|recent| recent.path != path);
    }

    /// How a repository was left.
    pub fn project(&self, path: &Path) -> Option<&ProjectState> {
        self.projects.iter().find(|project| project.path == path)
    }

    pub fn keep(&mut self, project: ProjectState) {
        if self.projects.contains(&project) {
            return;
        }
        self.projects.retain(|other| other.path != project.path);
        self.projects.push(project);
        let too_many = self.projects.len().saturating_sub(PROJECTS);
        self.projects.drain(..too_many);
    }

    /// One after another, and an older state never replaces a newer one.
    fn save_as(&self, number: u64) {
        let mut saved = SAVED.lock().unwrap_or_else(PoisonError::into_inner);
        if *saved >= number {
            return;
        }
        *saved = number;
        if let Err(error) = self.save() {
            tracing::warn!(%error, "could not save the session");
        }
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Written aside first, so a crash in the middle leaves the old file.
        let new = file.with_extension("new");
        std::fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(new, file)
    }
}
