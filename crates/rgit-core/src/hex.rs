//! Object ids in saved files: `#[serde(with = "hex")]`. An id that is not there is an empty text.

use gix::ObjectId;
use serde::{Deserialize as _, Deserializer, Serializer, de::Error as _};

use crate::journal::Pair;

pub(crate) trait Hex: Sized {
    fn write(&self) -> String;
    fn read(text: &str) -> Option<Self>;
}

impl Hex for ObjectId {
    fn write(&self) -> String {
        self.to_string()
    }

    fn read(text: &str) -> Option<Self> {
        text.parse().ok()
    }
}

impl<T: Hex> Hex for Option<T> {
    fn write(&self) -> String {
        self.as_ref().map(T::write).unwrap_or_default()
    }

    fn read(text: &str) -> Option<Self> {
        if text.is_empty() {
            return Some(None);
        }
        T::read(text).map(Some)
    }
}

impl<T: Hex> Hex for Pair<T> {
    fn write(&self) -> String {
        format!("{}..{}", self.before.write(), self.after.write())
    }

    fn read(text: &str) -> Option<Self> {
        let (before, after) = text.split_once("..")?;
        Some(Self {
            before: T::read(before)?,
            after: T::read(after)?,
        })
    }
}

pub(crate) fn serialize<T: Hex, S: Serializer>(id: &T, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&id.write())
}

pub(crate) fn deserialize<'de, T: Hex, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<T, D::Error> {
    let text = String::deserialize(deserializer)?;
    T::read(&text).ok_or_else(|| D::Error::custom("not an object id"))
}
