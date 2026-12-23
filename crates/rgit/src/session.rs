//! What RGit remembers between two starts: repositories, open tabs and settings.
//!
//! The only file of the interface that touches the disk, and only in the background.

use std::path::{Path, PathBuf};
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicU64, Ordering},
};

use gpui_kit::{App, AppContext as _, BorrowAppContext as _, Global};
use rgit_hosting::Service;
use serde::{Deserialize, Serialize};

use crate::{
    diff::FileView,
    theme::{self, Look},
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// Newest first.
    pub recent: Vec<Recent>,
    /// The tabs of the last window, from left to right.
    pub open: Vec<PathBuf>,
    pub active: Option<PathBuf>,
    pub settings: Settings,
    /// The version that ran the last time.
    pub version: Option<String>,
    /// Connected accounts. Their tokens stay with Git's credential helper.
    pub accounts: Vec<Account>,
    /// Where to save. `None` in tests: they must not touch the real file.
    #[serde(skip)]
    file: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub service: Service,
    pub host: String,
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
    /// Lines run and things move. Off for people who prefer a calm screen.
    pub motion: bool,
    pub split_diff: bool,
    /// Uncommitted changes have a page of their own instead of a place below the graph.
    pub separate_changes: bool,
    /// Changes, authors or history: how the last file was looked at.
    pub file_view: FileView,
    pub pull_with_rebase: bool,
    /// Fetch in the background every so many minutes. 0 is never.
    pub fetch_minutes: u32,
    pub clone_into: Option<PathBuf>,
    /// Start with the repositories that were open the last time.
    pub reopens: bool,
    /// Look for new versions, and install them when RGit is closed.
    pub updates: bool,
    pub look: Look,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            motion: true,
            split_diff: false,
            separate_changes: false,
            file_view: FileView::Diff,
            pull_with_rebase: false,
            fetch_minutes: 0,
            clone_into: None,
            reopens: true,
            updates: true,
            look: Look::default(),
        }
    }
}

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
    session.file = file;
    show(&session.settings, cx);
    cx.set_global(session);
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

pub fn session(cx: &App) -> &Session {
    cx.global::<Session>()
}

pub fn settings(cx: &App) -> &Settings {
    &session(cx).settings
}

/// The components of the framework look and move by themselves. They have to know, too.
fn show(settings: &Settings, cx: &mut App) {
    cx.set_reduce_motion(!settings.motion);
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
        let number = CHANGES.fetch_add(1, Ordering::Relaxed) + 1;
        cx.background_spawn(async move {
            // One after another, and an older state never replaces a newer one.
            let mut saved = SAVED.lock().unwrap_or_else(PoisonError::into_inner);
            if *saved > number {
                return;
            }
            *saved = number;
            if let Err(error) = session.save() {
                tracing::warn!(%error, "could not save the session");
            }
        })
        .detach();
    }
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
