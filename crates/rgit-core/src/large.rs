//! Git LFS: big files are kept beside the repository, and a few lines stand for them.

use crate::{FileDiff, LineKind, Repo};

const VERSION: &[u8] = b"version https://git-lfs.github.com/spec/";
/// A pointer is never longer.
const LONGEST: u64 = 1024;
pub(crate) const ATTRIBUTES: &str = ".gitattributes";

/// What stands in the repository instead of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pointer {
    pub oid: String,
    pub size: u64,
}

impl Pointer {
    pub fn may_be(size: u64) -> bool {
        size <= LONGEST
    }

    pub fn parse(text: &[u8]) -> Option<Self> {
        if !text.starts_with(VERSION) {
            return None;
        }
        let text = std::str::from_utf8(text).ok()?;
        let field = |name| text.lines().find_map(|line| line.strip_prefix(name));
        let oid = field("oid sha256:")?.trim();
        let is_oid = oid.len() == 64 && oid.bytes().all(|byte| byte.is_ascii_hexdigit());
        Some(Self {
            oid: is_oid.then(|| oid.to_owned())?,
            size: field("size ")?.trim().parse().ok()?,
        })
    }
}

impl Repo {
    /// The file itself, when it was downloaded and is not bigger than `limit`.
    pub(crate) fn large_file(&self, pointer: &Pointer, limit: u64) -> Option<Vec<u8>> {
        if pointer.size > limit {
            return None;
        }
        let oid = &pointer.oid;
        let objects = self.gix().common_dir().join("lfs").join("objects");
        let content = std::fs::read(objects.join(&oid[..2]).join(&oid[2..4]).join(oid)).ok()?;
        (content.len() as u64 == pointer.size).then_some(content)
    }
}

impl FileDiff {
    /// How big a file in Git LFS was and is. `None` when it is a usual file.
    pub fn large(&self) -> Option<(Option<u64>, Option<u64>)> {
        let [hunk] = &self.hunks[..] else {
            return None;
        };
        let side = |other: LineKind| {
            let lines = hunk.lines.iter().filter(|line| line.kind != other);
            let text: Vec<_> = lines.map(|line| &*line.text).collect();
            (!text.is_empty()).then(|| Pointer::parse(text.join("\n").as_bytes()))
        };
        match (side(LineKind::Added), side(LineKind::Removed)) {
            // A file that has moved into LFS, or out of it, has lines to compare.
            (Some(None), _) | (_, Some(None)) | (None, None) => None,
            (old, new) => {
                let size = |side: Option<Option<Pointer>>| side.flatten().map(|file| file.size);
                Some((size(old), size(new)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Pointer;

    #[test]
    fn only_a_pointer_is_one() {
        let oid = "4d7a214614ab2935c943f9e0ff69d22eadbb8f32b1258daaa5e2ca24d17e2393";
        let text =
            format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 12345\n");
        let pointer = Pointer::parse(text.as_bytes()).map(|pointer| (pointer.oid, pointer.size));
        assert_eq!(pointer, Some((oid.into(), 12345)));
        assert_eq!(Pointer::parse(b"version 1\n"), None);
        let bad = text.replace(&oid[..4], "../x");
        assert_eq!(Pointer::parse(bad.as_bytes()), None);
    }
}
