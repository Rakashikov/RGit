use gix::{ObjectId, bstr::ByteSlice as _};

use crate::{GitCommand, Repo, Result, diff::display, error::read};

/// Everything about one commit that the history does not keep in memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Details {
    pub id: ObjectId,
    pub parents: Vec<ObjectId>,
    pub subject: String,
    /// The message below the first line.
    pub body: String,
    pub author: String,
    pub email: String,
    /// When it was written, in seconds since the Unix epoch.
    pub time: i64,
    /// The offset of the author's clock from UTC, in seconds.
    pub offset: i32,
}

/// One line of a file and the commit it comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameLine {
    /// `None` when it is not committed yet.
    pub id: Option<ObjectId>,
    pub author: String,
    pub summary: String,
    pub time: i64,
    pub text: Box<str>,
}

/// A commit that has changed a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileVersion {
    pub id: ObjectId,
    pub author: String,
    pub summary: String,
    pub time: i64,
    /// Its name back then.
    pub path: String,
}

impl Repo {
    pub fn details(&self, id: ObjectId) -> Result<Details> {
        let repo = self.gix();
        let commit = repo.find_commit(id).map_err(read)?;
        let author = commit.author().map_err(read)?;
        let time = author.time().map_err(read)?;
        let message = commit.message_raw().map_err(read)?.to_str_lossy();
        let message = message.trim_end();
        let (subject, body) = message.split_once('\n').unwrap_or((message, ""));
        Ok(Details {
            id,
            parents: commit.parent_ids().map(|id| id.detach()).collect(),
            subject: subject.trim_end().to_owned(),
            body: body.trim().to_owned(),
            author: author.name.to_string(),
            email: author.email.to_string(),
            time: time.seconds,
            offset: time.offset,
        })
    }

    /// Who wrote each line, in `at` or on disk.
    pub fn blame(&self, path: &str, at: Option<ObjectId>) -> Result<Vec<BlameLine>> {
        if at.is_none() && self.head_id().is_none() {
            return Ok(Vec::new());
        }
        let mut command = GitCommand::literal(["blame", "--line-porcelain"]);
        if let Some(at) = at {
            command = command.arg(at.to_string());
        } else if !self.root().join(path).exists() {
            // Deleted on disk: its last lines are in the last commit.
            command = command.arg("HEAD");
        }
        Ok(parse_blame(&command.arg("--").arg(path).run(&self.root())?))
    }

    /// The commits that have changed `path`, newest first, also under its older names.
    pub fn file_history(&self, path: &str, at: Option<ObjectId>) -> Result<Vec<FileVersion>> {
        if at.is_none() && self.head_id().is_none() {
            return Ok(Vec::new());
        }
        let command = GitCommand::literal([
            "log",
            "--follow",
            "--name-only",
            "-z",
            "--format=%x01%H%x02%an%x02%at%x02%s%x02",
            "--max-count=2000",
        ])
        .arg(at.map_or_else(|| "HEAD".into(), |at| at.to_string()));
        let output = command.arg("--").arg(path).run(&self.root())?;
        let output = String::from_utf8_lossy(&output);
        Ok(output.split('\u{1}').filter_map(version).collect())
    }
}

/// Reads `%H%x02%an%x02%at%x02%s%x02` and the name of the file after it.
pub(crate) fn version(record: &str) -> Option<FileVersion> {
    let mut fields = record.split('\u{2}');
    Some(FileVersion {
        id: fields.next()?.parse().ok()?,
        author: fields.next()?.to_owned(),
        time: fields.next()?.parse().ok()?,
        summary: fields.next()?.to_owned(),
        path: fields.next()?.trim_matches(['\0', '\n']).to_owned(),
    })
}

fn parse_blame(output: &[u8]) -> Vec<BlameLine> {
    let mut lines = Vec::new();
    let mut current = BlameLine {
        id: None,
        author: String::new(),
        summary: String::new(),
        time: 0,
        text: "".into(),
    };
    let mut is_header = true;
    for line in output.split(|&byte| byte == b'\n') {
        if let Some(text) = line.strip_prefix(b"\t") {
            current.text = display(text);
            lines.push(current.clone());
            is_header = true;
            continue;
        }
        let line = line.to_str_lossy();
        let (key, value) = line.split_once(' ').unwrap_or((&line, ""));
        if is_header {
            current.id = key.parse().ok().filter(|id: &ObjectId| !id.is_null());
            is_header = false;
            continue;
        }
        match key {
            "author" => value.clone_into(&mut current.author),
            "author-time" => current.time = value.parse().unwrap_or(0),
            "summary" => value.clone_into(&mut current.summary),
            _ => {}
        }
    }
    lines
}
