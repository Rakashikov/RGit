//! New versions of RGit: finds them, checks who made them and puts them in place.
//!
//! No UI. Every call blocks. Nothing about the user or their repositories is sent.
//!
//! A release has a signed note, [`NOTE`], with the version and the fingerprint of the program. It
//! is believed only with the signature of the key in `release.pub`, and the program only with the
//! fingerprint from the note. Neither the server nor the network has to be trusted.

mod install;
mod note;

use std::{io::Read as _, path::PathBuf, time::Duration};

use ring::digest::{Context, SHA256};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

pub use install::Ready;
pub use note::{Note, public_key, secret_key, sign};
pub use semver::Version;

/// The signed note beside the program in every release.
pub const NOTE: &str = "update.signed";
/// The key of the releases. Its other half is a secret of the workflow that builds them.
const KEY: &str = include_str!("../release.pub");
/// A note is a few lines. A server that sends more is not ours.
const NOTE_LIMIT: u64 = 64 * 1024;
const PROGRAM_LIMIT: u64 = 512 * 1024 * 1024;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("The server for updates cannot be reached: {0}")]
    Unreachable(#[source] Box<ureq::Error>),
    #[error("The server for updates answered {0}")]
    Refused(u16),
    #[error("The update is not signed by RGit. It was not installed")]
    NotSigned,
    #[error("The update arrived damaged. It was not installed")]
    Damaged,
    #[error("The update cannot be written to {folder}: {source}")]
    NotWritable {
        folder: PathBuf,
        source: std::io::Error,
    },
}

/// Looks for updates of one program on one server.
#[derive(Clone)]
pub struct Updater {
    /// Like `https://github.com/owner/name/releases`.
    base: String,
    key: Vec<u8>,
    exe: PathBuf,
    version: Version,
    agent: Agent,
}

impl Updater {
    /// `None` for a program somebody has built themselves: it is not ours to replace.
    pub fn of_this_program() -> Option<Self> {
        option_env!("RGIT_RELEASE")?;
        // Another address, for a rehearsal. Chosen when the program is built, not when it runs.
        let base = option_env!("RGIT_UPDATE_BASE").map_or_else(
            || format!("{}/releases", env!("CARGO_PKG_REPOSITORY")),
            str::to_owned,
        );
        let version = Version::parse(env!("CARGO_PKG_VERSION")).ok()?;
        Some(Self::at(
            base,
            note::from_hex(KEY.trim())?,
            std::env::current_exe().ok()?,
            version,
        ))
    }

    /// With another server, key and program than the usual ones, for tests.
    pub fn at(base: String, key: Vec<u8>, exe: PathBuf, version: Version) -> Self {
        // The certificates of the system: an office may have its own.
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .https_only(base.starts_with("https:"))
            .http_status_as_error(false)
            // A slow line may take its time, a dead one may not.
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .user_agent("RGit")
            .build()
            .new_agent();
        Self {
            base,
            key,
            exe,
            version,
            agent,
        }
    }

    /// The page that tells what is new in a version.
    pub fn page(&self, version: &Version) -> String {
        format!("{}/tag/v{version}", self.base)
    }

    /// The newest release, if it is newer than this program.
    pub fn check(&self) -> Result<Option<Note>> {
        let url = format!("{}/latest/download/{NOTE}", self.base);
        let mut signed = Vec::new();
        let Some(body) = self.get(&url)? else {
            return Ok(None);
        };
        body.into_with_config()
            .limit(NOTE_LIMIT)
            .reader()
            .read_to_end(&mut signed)
            .map_err(unreachable)?;
        let note = Note::open(&signed, &self.key).ok_or(Error::NotSigned)?;
        // An old note has a good signature, too. Nobody can use it to bring an old version back.
        Ok((note.version > self.version).then_some(note))
    }

    /// Loads the program beside the present one. `progress` hears how much is there, from 0 to 1.
    pub fn download(&self, note: &Note, mut progress: impl FnMut(f32)) -> Result<Ready> {
        let url = format!("{}/download/v{}/{}", self.base, note.version, note.file);
        let body = self.get(&url)?.ok_or(Error::Refused(404))?;
        let mut from = body.into_with_config().limit(PROGRAM_LIMIT).reader();
        let mut file = install::Aside::beside(&self.exe, &note.version)?;
        let mut digest = Context::new(&SHA256);
        let mut buffer = vec![0; 64 * 1024];
        let mut done: u64 = 0;
        loop {
            let count = from.read(&mut buffer).map_err(unreachable)?;
            let Some(part) = buffer.get(..count).filter(|part| !part.is_empty()) else {
                break;
            };
            done += count as u64;
            if done > note.size {
                return Err(Error::Damaged);
            }
            digest.update(part);
            file.write(part)?;
            #[expect(clippy::cast_precision_loss, reason = "it is only shown")]
            progress(done as f32 / note.size as f32);
        }
        if done != note.size || digest.finish().as_ref() != note.sha256()? {
            return Err(Error::Damaged);
        }
        file.finish(note.clone(), self.exe.clone())
    }

    /// Removes what earlier updates have left. The program that was replaced could not be deleted
    /// while it was running.
    pub fn clean(&self) {
        install::clean(&self.exe);
    }

    /// `None` when there is nothing at this address: no release has been made yet.
    fn get(&self, url: &str) -> Result<Option<ureq::Body>> {
        let answer = self.agent.get(url).call();
        let answer = answer.map_err(|error| Error::Unreachable(Box::new(error)))?;
        match answer.status() {
            status if status.is_success() => Ok(Some(answer.into_body())),
            status if status.as_u16() == 404 => Ok(None),
            status => Err(Error::Refused(status.as_u16())),
        }
    }
}

fn unreachable(error: std::io::Error) -> Error {
    Error::Unreachable(Box::new(ureq::Error::Io(error)))
}
