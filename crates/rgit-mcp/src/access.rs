use std::path::{Path, PathBuf};

use rgit_core::Repo;
use rgit_hosting::Service;
use serde::{Deserialize, Serialize};

/// What the user lets AI assistants do. A part of the settings of RGit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Assistants {
    pub is_on: bool,
    pub projects: Vec<Allowed>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allowed {
    pub path: PathBuf,
    #[serde(default)]
    pub edits: Edits,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edits {
    /// It only reads.
    #[default]
    Never,
    /// The user is asked about every change.
    AskAlways,
    /// The user is asked when something may be lost, and about everything on a server.
    AskWhenRisky,
}

/// An account of a service, as RGit keeps it. The token is with Git.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Account {
    pub service: Service,
    pub host: String,
    #[serde(default)]
    pub organisation: Option<String>,
    #[serde(default)]
    pub has_token: bool,
}

/// The parts of the settings that matter here.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Access {
    pub assistants: Assistants,
    pub accounts: Vec<Account>,
}

impl Access {
    /// What the user allows now. Settings that cannot be read allow nothing.
    pub fn read(session: &Path) -> Self {
        let text = std::fs::read(session).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    /// The projects that are open to assistants.
    pub fn projects(&self) -> &[Allowed] {
        if self.assistants.is_on {
            &self.assistants.projects
        } else {
            &[]
        }
    }

    /// The project meant by a name, by its folder or by a folder inside. It can be left out when
    /// there is only one.
    ///
    /// # Errors
    ///
    /// Tells the assistant what to do instead.
    pub fn find(&self, name: Option<&str>) -> Result<&Allowed, String> {
        if !self.assistants.is_on {
            return Err(
                "The user has not turned on access for AI assistants. It is in RGit, in \
                        the settings, under AI Assistants."
                    .into(),
            );
        }
        let projects = self.projects();
        let list = || {
            let paths = projects.iter().map(|one| one.path.display().to_string());
            paths.collect::<Vec<_>>().join(", ")
        };
        let Some(name) = name.filter(|name| !name.trim().is_empty()) else {
            return match projects {
                [only] => Ok(only),
                [] => Err(
                    "The user has not allowed any project yet. It is in RGit, in the \
                           settings, under AI Assistants."
                        .into(),
                ),
                _ => Err(format!("Say which project: {}", list())),
            };
        };
        let wanted = plain(name);
        let inside = projects.iter().filter(|one| {
            let path = plain(&one.path.to_string_lossy());
            wanted == path || wanted.starts_with(&format!("{path}/"))
        });
        if let Some(found) = inside.max_by_key(|one| one.path.as_os_str().len()) {
            return Ok(found);
        }
        let named: Vec<_> = projects
            .iter()
            .filter(|one| {
                let folder = one.path.file_name().unwrap_or_default();
                plain(&folder.to_string_lossy()) == wanted
            })
            .collect();
        match named[..] {
            [found] => Ok(found),
            [] => Err(format!(
                "The user has not allowed this project. Allowed are: {}. Others can be added in \
                 the settings of RGit, under AI Assistants.",
                if projects.is_empty() {
                    "none".into()
                } else {
                    list()
                }
            )),
            _ => Err(format!(
                "Several projects have this name. Give the path: {}",
                list()
            )),
        }
    }
}

/// A path the same way, however it was written.
fn plain(path: &str) -> String {
    let path = path.trim().replace('\\', "/");
    let path = path.trim_end_matches('/');
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_owned()
    }
}

impl Allowed {
    /// # Errors
    ///
    /// When there is no repository any more, or only one around the folder: that one was never
    /// allowed.
    pub fn open(&self) -> Result<Repo, String> {
        let repo = Repo::discover(&self.path).map_err(|error| error.to_string())?;
        let same = |one: &Path| one.canonicalize().ok();
        if same(&repo.root()).is_none() || same(&repo.root()) != same(&self.path) {
            return Err(format!(
                "{} is not the root of a repository any more.",
                self.path.display()
            ));
        }
        Ok(repo)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

    use super::*;

    fn access(paths: &[&str]) -> Access {
        let projects = paths.iter().map(|path| Allowed {
            path: path.into(),
            edits: Edits::Never,
        });
        Access {
            assistants: Assistants {
                is_on: true,
                projects: projects.collect(),
            },
            accounts: Vec::new(),
        }
    }

    #[test]
    fn a_project_is_found_by_name_and_by_folder() {
        let access = access(&["/work/shop", "/work/shop/docs", "/old/shop2"]);
        let found = |name| access.find(Some(name)).map(|one| one.path.clone());
        assert_eq!(found("shop2").unwrap(), PathBuf::from("/old/shop2"));
        assert_eq!(
            found("/work/shop/src/a.rs").unwrap(),
            PathBuf::from("/work/shop")
        );
        assert_eq!(
            found("/work/shop/docs/").unwrap(),
            PathBuf::from("/work/shop/docs")
        );
        // The beginning of a name is another folder.
        assert!(found("/work/shopping").is_err());
        assert!(found("/work").is_err());
        assert!(access.find(None).unwrap_err().contains("/old/shop2"));
    }

    #[test]
    fn nothing_is_open_by_default() {
        let mut access = access(&["/work/shop"]);
        assert!(access.find(None).is_ok());
        access.assistants.is_on = false;
        assert!(access.find(None).is_err() && access.projects().is_empty());
        let damaged: Access = serde_json::from_str("{}").unwrap();
        assert!(!damaged.assistants.is_on);
        let old: Allowed = serde_json::from_str(r#"{"path":"/a"}"#).unwrap();
        assert_eq!(old.edits, Edits::Never);
    }
}
