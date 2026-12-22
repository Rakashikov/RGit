//! The signed note about a release: a line with the signature, then the text it is for.

use ring::{
    digest::{SHA256, digest},
    rand::SystemRandom,
    signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey},
};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub version: Version,
    /// The name of the program in the release.
    pub(crate) file: String,
    pub(crate) size: u64,
    sha256: String,
}

impl Note {
    pub fn new(version: Version, file: &str, program: &[u8]) -> Self {
        Self {
            version,
            file: file.to_owned(),
            size: program.len() as u64,
            sha256: to_hex(digest(&SHA256, program).as_ref()),
        }
    }

    /// Reads a note. `None` without the right signature, whatever it says.
    pub(crate) fn open(signed: &[u8], key: &[u8]) -> Option<Self> {
        let end = signed.iter().position(|byte| *byte == b'\n')?;
        let (signature, text) = (signed.get(..end)?, signed.get(end + 1..)?);
        let signature = from_hex(std::str::from_utf8(signature).ok()?)?;
        let key = UnparsedPublicKey::new(&ED25519, key);
        key.verify(text, &signature).ok()?;
        serde_json::from_slice(text).ok()
    }

    pub(crate) fn sha256(&self) -> Result<Vec<u8>> {
        from_hex(&self.sha256).ok_or(Error::Damaged)
    }
}

/// Signs a note with the secret key, a PKCS #8 document in hexadecimal digits.
pub fn sign(note: &Note, secret: &str) -> Option<Vec<u8>> {
    let text = serde_json::to_vec(note).ok()?;
    let signature = key_pair(secret)?.sign(&text);
    let mut signed = to_hex(signature.as_ref()).into_bytes();
    signed.push(b'\n');
    signed.extend(text);
    Some(signed)
}

/// The public half of a secret key.
pub fn public_key(secret: &str) -> Option<String> {
    Some(to_hex(key_pair(secret)?.public_key().as_ref()))
}

/// A new secret key.
pub fn secret_key() -> Option<String> {
    let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).ok()?;
    Some(to_hex(key.as_ref()))
}

fn key_pair(secret: &str) -> Option<Ed25519KeyPair> {
    Ed25519KeyPair::from_pkcs8(&from_hex(secret.trim())?).ok()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let pairs = (0..text.len()).step_by(2);
    pairs
        .map(|ix| u8::from_str_radix(text.get(ix..ix + 2)?, 16).ok())
        .collect()
}
