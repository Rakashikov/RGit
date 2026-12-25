//! A change that somebody has proposed in a remark, put into the file on disk.

use gix::ObjectId;

use crate::{Error, Repo, Result, error::read};

/// Lines of a file that others replace.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Suggestion {
    pub path: String,
    /// The version that was looked at, and its lines from the first to the last one.
    pub head: ObjectId,
    pub first: u32,
    pub last: u32,
    /// What takes their place. `None` removes them.
    pub text: Option<String>,
}

impl Repo {
    /// The file with the suggestion in it. The lines may have moved, but not changed.
    pub(crate) fn suggested(&self, wanted: &Suggestion) -> Result<Vec<u8>> {
        let repo = self.gix();
        let tree = repo.find_commit(wanted.head).map_err(read)?;
        let tree = tree.tree().map_err(read)?;
        // The path comes from a server. What is in a commit cannot lead out of the folder.
        let entry = tree.lookup_entry_by_path(&wanted.path).map_err(read)?;
        let entry = entry.filter(|entry| entry.mode().is_blob());
        let entry = entry.ok_or(Error::Outdated)?;
        let place = self.root().join(&wanted.path);
        if !place.symlink_metadata().is_ok_and(|about| about.is_file()) {
            return Err(Error::Outdated);
        }
        let then = entry.object().map_err(read)?.data.clone();
        let now = std::fs::read(&place).map_err(read)?;
        replaced(&then, &now, wanted).ok_or(Error::Outdated)
    }
}

fn replaced(then: &[u8], now: &[u8], wanted: &Suggestion) -> Option<Vec<u8>> {
    let then: Vec<_> = then.split_inclusive(|&byte| byte == b'\n').collect();
    let now: Vec<_> = now.split_inclusive(|&byte| byte == b'\n').collect();
    let (first, last) = (wanted.first.checked_sub(1)? as usize, wanted.last as usize);
    let old = then.get(first..last).filter(|old| !old.is_empty())?;
    let is_at = |at: usize| {
        let here = at.checked_add(old.len()).and_then(|end| now.get(at..end));
        here.is_some_and(|here| {
            here.iter()
                .zip(old)
                .all(|(one, other)| bare(one) == bare(other))
        })
    };
    // Changes above move the lines. Then there must be no doubt which ones are meant.
    let at = if is_at(first) {
        first
    } else {
        let mut places = (0..now.len()).filter(|at| is_at(*at));
        places.next().filter(|_| places.next().is_none())?
    };
    let end = at + old.len();
    let ending: &[u8] = if now.iter().any(|line| line.ends_with(b"\r\n")) {
        b"\r\n"
    } else {
        b"\n"
    };
    let mut content = now[..at].concat();
    if let Some(text) = &wanted.text {
        for line in text.split('\n') {
            content.extend_from_slice(line.trim_end_matches('\r').as_bytes());
            content.extend_from_slice(ending);
        }
        // The last line of the file may have no end.
        if end == now.len() && !now[end - 1].ends_with(b"\n") {
            content.truncate(content.len() - ending.len());
        }
    }
    content.extend(now[end..].concat());
    Some(content)
}

fn bare(line: &[u8]) -> &[u8] {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_suffix(b"\r").unwrap_or(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(then: &str, now: &str, lines: (u32, u32), text: Option<&str>) -> Option<String> {
        let wanted = Suggestion {
            path: String::new(),
            head: ObjectId::null(gix::hash::Kind::Sha1),
            first: lines.0,
            last: lines.1,
            text: text.map(str::to_owned),
        };
        let content = replaced(then.as_bytes(), now.as_bytes(), &wanted)?;
        String::from_utf8(content).ok()
    }

    #[test]
    fn a_suggestion_finds_its_lines_or_does_nothing() {
        let then = "a\nb\nc\n";
        assert_eq!(
            put(then, then, (2, 2), Some("x\ny")).unwrap(),
            "a\nx\ny\nc\n"
        );
        assert_eq!(put(then, then, (2, 3), None).unwrap(), "a\n");
        assert_eq!(put(then, then, (1, 1), Some("")).unwrap(), "\nb\nc\n");
        // Moved, with other line ends, and without an end at all.
        assert_eq!(
            put(then, "0\r\na\r\nb\r\nc", (2, 2), Some("x")).unwrap(),
            "0\r\na\r\nx\r\nc"
        );
        assert_eq!(put(then, "a\nb\nc", (3, 3), Some("x")).unwrap(), "a\nb\nx");
        // Changed, or in two places.
        assert_eq!(put(then, "a\nB\nc\n", (2, 2), Some("x")), None);
        assert_eq!(
            put(then, "b\nb\nc\n", (2, 2), Some("x")).unwrap(),
            "b\nx\nc\n"
        );
        assert_eq!(put(then, "b\na\nb\n", (2, 2), Some("x")), None);
        assert_eq!(put(then, then, (4, 4), Some("x")), None);
        assert_eq!(put(then, then, (0, 1), Some("x")), None);
    }
}
