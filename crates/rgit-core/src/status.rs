use gix::bstr::{BString, ByteSlice as _};

/// How many lines a change adds and removes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub added: u32,
    pub removed: u32,
}

/// Changed files of the working tree, in the order Git lists them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub files: Vec<FileStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStatus {
    /// Relative to the root, with forward slashes. Not always UTF-8.
    pub path: BString,
    /// The old path of a renamed or copied file.
    pub from: Option<BString>,
    /// The change that the next commit will contain.
    pub staged: Option<Change>,
    /// The change that it will not contain.
    pub unstaged: Option<Change>,
    /// Against `HEAD`. `None` for binary files.
    pub counts: Option<Counts>,
}

impl FileStatus {
    /// The path as text, for commands and for the screen.
    pub fn name(&self) -> String {
        self.path.to_string()
    }

    /// All paths a command has to name to cover the whole change. The source of a copy is a file
    /// of its own.
    pub fn paths(&self) -> Vec<String> {
        let is_renamed = [self.staged, self.unstaged].contains(&Some(Change::Renamed));
        let from = self.from.iter().filter(|_| is_renamed);
        let from = from.map(ToString::to_string);
        from.chain([self.name()]).collect()
    }

    pub fn is_conflicted(&self) -> bool {
        self.unstaged == Some(Change::Conflicted)
    }

    /// What has happened to the file since the last commit.
    pub fn change(&self) -> Change {
        match (self.staged, self.unstaged) {
            (_, Some(change @ (Change::Conflicted | Change::Deleted))) => change,
            (Some(change), _) | (None, Some(change)) => change,
            (None, None) => Change::Modified,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Conflicted,
}

impl Change {
    pub(crate) fn parse(code: u8) -> Option<Self> {
        Some(match code {
            b'A' => Self::Added,
            b'M' => Self::Modified,
            b'D' => Self::Deleted,
            b'R' => Self::Renamed,
            b'C' => Self::Copied,
            b'T' => Self::TypeChanged,
            _ => return None,
        })
    }
}

impl Status {
    pub fn is_clean(&self) -> bool {
        self.files.is_empty()
    }

    /// Files Git knows about: the ones that a hard reset throws away.
    pub fn tracked(&self) -> impl Iterator<Item = &FileStatus> {
        self.files
            .iter()
            .filter(|file| file.unstaged != Some(Change::Untracked))
    }

    /// Reads `git status --porcelain=v2 -z`. Lines of an unknown kind are skipped, as its
    /// documentation asks.
    pub(crate) fn parse(output: &[u8]) -> Self {
        let mut files = Vec::new();
        let mut records = output.split(|&byte| byte == 0);
        while let Some(record) = records.next() {
            // The path is the last field and may contain spaces.
            let (fields, renamed) = match record.first() {
                Some(b'1') => (9, false),
                Some(b'2') => (10, true),
                Some(b'u') => (11, false),
                Some(b'?') => (2, false),
                _ => continue,
            };
            let from = if renamed { records.next() } else { None };
            let fields: Vec<_> = record.splitn(fields, |&byte| byte == b' ').collect();
            let (Some(code), Some(path)) = (fields.get(1), fields.last()) else {
                continue;
            };
            let (staged, unstaged) = match record.first() {
                Some(b'?') => (None, Some(Change::Untracked)),
                Some(b'u') => (None, Some(Change::Conflicted)),
                _ => (
                    code.first().copied().and_then(Change::parse),
                    code.get(1).copied().and_then(Change::parse),
                ),
            };
            files.push(FileStatus {
                path: path.as_bstr().to_owned(),
                from: from.map(|from| from.as_bstr().to_owned()),
                staged,
                unstaged,
                counts: None,
            });
        }
        Self { files }
    }
}
