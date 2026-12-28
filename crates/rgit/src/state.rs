//! How RGit looked when it was closed: the window, and every repository. The settings are what
//! the user has decided, this is where the user was.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui_kit::{App, Window, WindowBounds};
use rgit_core::{Choice, Seen};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};

use crate::{actions::Scope, drafts::Draft, files::FileList};

/// Where the window is when it is not maximized, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPlace {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub is_maximized: bool,
}

impl WindowPlace {
    /// Where the window is seen. The system tells of a window at the edge of the screen where it was
    /// before. `None` when it is minimized, which is no place to come back to.
    pub fn of(window: &Window, cx: &App) -> Option<Self> {
        let bounds = match window.window_bounds() {
            WindowBounds::Windowed(_) => window.bounds(),
            other => return Some(other.into()),
        };
        let is_seen = cx
            .displays()
            .iter()
            .any(|display| display.bounds().contains(&bounds.center()));
        (is_seen && !bounds.is_empty()).then(|| WindowBounds::Windowed(bounds).into())
    }
}

impl From<WindowBounds> for WindowPlace {
    fn from(bounds: WindowBounds) -> Self {
        let is_maximized = matches!(bounds, WindowBounds::Maximized(_));
        let bounds = bounds.get_bounds();
        Self {
            x: bounds.origin.x.as_f32(),
            y: bounds.origin.y.as_f32(),
            width: bounds.size.width.as_f32(),
            height: bounds.size.height.as_f32(),
            is_maximized,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectState {
    pub path: PathBuf,
    pub scope: Scope,
    /// Sections and folders in the list of branches.
    pub collapsed: BTreeSet<String>,
    /// The commit that was selected last.
    pub commit: Option<String>,
    /// Whose commits stand out in the history.
    #[serde(deserialize_with = "lenient")]
    pub author: Option<String>,
    /// The uncommitted changes were on the screen, and not that commit.
    pub is_on_changes: bool,
    /// The summary was on the screen.
    pub shows_summary: bool,
    /// All files of a commit were on the screen.
    pub shows_explorer: bool,
    /// What the service has built and tested was on the screen.
    pub shows_runs: bool,
    /// The stack of this branch was on the screen.
    #[serde(deserialize_with = "lenient")]
    pub stack: Option<String>,
    /// The file or folder that was chosen there, and the open folders.
    #[serde(deserialize_with = "lenient")]
    pub browsed: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub unfolded: BTreeSet<String>,
    pub file: Option<String>,
    /// Folders that were closed among the uncommitted files.
    #[serde(deserialize_with = "lenient")]
    pub closed_folders: BTreeSet<(FileList, String)>,
    /// The message that was begun.
    pub subject: String,
    pub body: String,
    /// The commit this message was meant to amend. Another one must not get it.
    pub amends: Option<String>,
    /// Conflicts leave the history its place.
    pub has_narrow_conflicts: bool,
    pub decisions: Vec<Decisions>,
    /// Which versions of pull requests were looked at. The last one was looked at last.
    #[serde(deserialize_with = "lenient_list")]
    pub looks: Vec<Looked>,
    /// Remarks on pull requests that were not sent yet.
    #[serde(deserialize_with = "lenient_list")]
    pub drafts: Vec<Draft>,
}

/// A look at a pull request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Looked {
    pub number: u64,
    pub last: Version,
    /// The version before that one. What has come since can still be found.
    pub before: Option<Version>,
}

impl Looked {
    /// The version to compare `head` with, and whether what came after it was never looked at.
    pub fn before(&self, head: &str) -> Option<(&Version, bool)> {
        if self.last.head == head {
            Some((self.before.as_ref()?, false))
        } else {
            Some((&self.last, true))
        }
    }
}

/// The newest commit of a pull request at some time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub head: String,
    pub seen_at: i64,
}

/// What was decided in a file with conflicts, and is not in the file yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Decisions {
    pub file: String,
    /// They are only good for the content they were made for.
    pub seen: Seen,
    pub choices: Vec<Option<Choice>>,
}

/// A value that cannot be read is as good as none. It must not cost the rest of the session.
pub fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(
    from: D,
) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// The same for every single entry of a list.
pub fn lenient_list<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    from: D,
) -> Result<Vec<T>, D::Error> {
    let values: Vec<serde_json::Value> = lenient(from)?;
    let values = values.into_iter();
    Ok(values
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}
