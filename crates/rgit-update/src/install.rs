//! Puts a new program in the place of the running one.
//!
//! Windows does not let anybody write to a running program, but it can be renamed. So the old one
//! steps aside, the new one takes its name, and the old one is deleted at a later start.

use std::{
    fs::{self, File},
    io::Write as _,
    path::{Path, PathBuf},
    time::Duration,
};

use ring::digest::{SHA256, digest};
use semver::Version;

use crate::{Error, Note, Result};

/// A download that was given up. Younger ones may belong to another window that is still loading.
const STALE: Duration = Duration::from_hours(24);

/// A program that is still loading. Deleted again unless it is finished.
pub(crate) struct Aside {
    file: Option<File>,
    path: PathBuf,
}

impl Aside {
    pub(crate) fn beside(exe: &Path, version: &Version) -> Result<Self> {
        let path = exe.with_extension(format!("{version}.{}.new", std::process::id()));
        let file = File::create(&path).map_err(|source| not_writable(&path, source))?;
        Ok(Self {
            file: Some(file),
            path,
        })
    }

    pub(crate) fn write(&mut self, part: &[u8]) -> Result<()> {
        match &mut self.file {
            Some(file) => file
                .write_all(part)
                .map_err(|source| not_writable(&self.path, source)),
            None => Ok(()),
        }
    }

    pub(crate) fn finish(mut self, note: Note, exe: PathBuf) -> Result<Ready> {
        if let Some(file) = self.file.take() {
            let written = file.sync_all().and_then(|()| {
                // It has to be allowed to run, like the one it replaces.
                let allowed = fs::metadata(&exe)?.permissions();
                fs::set_permissions(&self.path, allowed)
            });
            if let Err(source) = written {
                let _ = fs::remove_file(&self.path);
                return Err(not_writable(&self.path, source));
            }
        }
        Ok(Ready {
            note,
            new: std::mem::take(&mut self.path),
            exe,
        })
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// A new version that lies beside the program and only has to take its place.
#[derive(Debug)]
pub struct Ready {
    note: Note,
    new: PathBuf,
    exe: PathBuf,
}

impl Ready {
    pub fn version(&self) -> &Version {
        &self.note.version
    }

    /// Replaces the program and returns where it is. What runs goes on until it is closed.
    pub fn install(self) -> Result<PathBuf> {
        let Self { note, new, exe } = self;
        // It may have been lying there for days.
        let program = fs::read(&new).map_err(|source| not_writable(&new, source))?;
        if digest(&SHA256, &program).as_ref() != note.sha256()? {
            let _ = fs::remove_file(&new);
            return Err(Error::Damaged);
        }
        let old = exe.with_extension(format!("{}.{}.old", note.version, std::process::id()));
        fs::rename(&exe, &old).map_err(|source| not_writable(&exe, source))?;
        if let Err(source) = fs::rename(&new, &exe) {
            // Without this there would be no program at all.
            let _ = fs::rename(&old, &exe);
            return Err(not_writable(&exe, source));
        }
        Ok(exe)
    }
}

/// Deletes replaced programs and downloads that were given up.
pub(crate) fn clean(exe: &Path) {
    let (Some(folder), Some(name)) = (exe.parent(), exe.file_stem()) else {
        return;
    };
    let start = format!("{}.", name.to_string_lossy());
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Only names as given above: `rgit.1.2.3.4567.old`.
        let Some((middle, kind)) = name
            .strip_prefix(&start)
            .and_then(|rest| rest.rsplit_once('.'))
        else {
            continue;
        };
        let is_ours = middle.rsplit_once('.').is_some_and(|(version, process)| {
            Version::parse(version).is_ok() && process.parse::<u32>().is_ok()
        });
        let is_stale = || {
            let changed = entry.metadata().and_then(|data| data.modified());
            changed.is_ok_and(|changed| changed.elapsed().is_ok_and(|age| age > STALE))
        };
        if is_ours && (kind == "old" || kind == "new" && is_stale()) {
            // Still running in another window: the next start tries again.
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn not_writable(path: &Path, source: std::io::Error) -> Error {
    Error::NotWritable {
        folder: path.parent().unwrap_or(path).to_owned(),
        source,
    }
}
