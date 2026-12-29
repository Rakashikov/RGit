use std::{collections::HashMap, path::Path};

use gix::{ObjectId, bstr::ByteSlice as _, objs::tree::EntryKind};

use crate::{
    Comparison, FileVersion, GitCommand, Repo, Result,
    diff::{MAX_FILE, display, is_binary},
    error::read,
    large::Pointer,
};

/// Bigger pictures are not shown.
const MAX_PICTURE: u64 = 20 * 1024 * 1024;
/// Folders inside each other. Nobody has more, but a repository can be made to hurt.
const MAX_DEPTH: u16 = 200;
/// How far back the last change of a file is looked for.
const LOOKED_AT: usize = 2_000;
const MAX_OUTPUT: usize = 8 * 1024 * 1024;

/// All files of a commit, each folder followed by what is in it. Folders come before files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    /// The same for two commits with the same files.
    pub id: Option<ObjectId>,
    pub nodes: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub path: Box<str>,
    pub depth: u16,
    pub kind: NodeKind,
    pub id: ObjectId,
    /// The first node that is not inside this one.
    pub end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Folder,
    File,
    Link,
    /// Another repository, of which only the commit is known.
    Module,
}

impl Node {
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// The folder it is in. Empty for the root.
    pub fn folder(&self) -> &str {
        self.path.rsplit_once('/').map_or("", |(folder, _)| folder)
    }
}

impl Tree {
    pub fn find(&self, path: &str) -> Option<usize> {
        // From folder to folder, over everything that is in others.
        let (mut at, mut end) = (0, self.nodes.len());
        while at < end {
            let node = &self.nodes[at];
            if &*node.path == path {
                return Some(at);
            }
            let is_inside = node.kind == NodeKind::Folder
                && path
                    .strip_prefix(&*node.path)
                    .is_some_and(|rest| rest.starts_with('/'));
            if is_inside {
                end = node.end;
                at += 1;
            } else {
                at = node.end;
            }
        }
        None
    }

    /// What is directly in a folder. An empty path is the root.
    pub fn children(&self, folder: &str) -> Vec<usize> {
        let (mut at, end) = if folder.is_empty() {
            (0, self.nodes.len())
        } else {
            match self.find(folder) {
                Some(ix) if self.nodes[ix].kind == NodeKind::Folder => (ix + 1, self.nodes[ix].end),
                _ => return Vec::new(),
            }
        };
        let mut children = Vec::new();
        while at < end {
            children.push(at);
            at = self.nodes[at].end;
        }
        children
    }

    /// The rows of a tree in which only some folders are open.
    pub fn visible(&self, is_open: impl Fn(&str) -> bool) -> Vec<usize> {
        let mut visible = Vec::new();
        let mut at = 0;
        while let Some(node) = self.nodes.get(at) {
            visible.push(at);
            at = if node.kind == NodeKind::Folder && is_open(&node.path) {
                at + 1
            } else {
                node.end
            };
        }
        visible
    }

    pub fn files(&self) -> usize {
        let nodes = self.nodes.iter();
        nodes.filter(|node| node.kind != NodeKind::Folder).count()
    }

    /// Files and folders with all `words` in their path, the best ones first.
    pub fn search(&self, text: &str, limit: usize) -> Vec<usize> {
        let text = text.to_lowercase().replace('\\', "/");
        let words: Vec<_> = text.split_whitespace().collect();
        let Some(last) = words.last() else {
            return Vec::new();
        };
        let mut found: Vec<_> = self
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(ix, node)| {
                let path = node.path.to_lowercase();
                if !words.iter().all(|word| path.contains(word)) {
                    return None;
                }
                let name = path.rsplit('/').next().unwrap_or(&path);
                let rank = match name.find(last) {
                    Some(0) if name.len() == last.len() => 0,
                    Some(0) => 1,
                    Some(_) => 2,
                    None => 3,
                };
                Some((rank, path.len(), ix))
            })
            .collect();
        found.sort_unstable();
        found.truncate(limit);
        found.into_iter().map(|(_, _, ix)| ix).collect()
    }
}

/// A file as it was in a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileContent {
    /// In bytes.
    pub size: u64,
    /// Git LFS keeps it.
    pub is_large: bool,
    pub body: FileBody,
}

impl FileContent {
    fn missing() -> Self {
        Self {
            size: 0,
            is_large: false,
            body: FileBody::Missing,
        }
    }
}

/// A file before a change and after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TwoSides {
    pub old: FileContent,
    pub new: FileContent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileBody {
    Text(Vec<Box<str>>),
    /// Not text. The bytes are there if they may be a picture.
    Binary(Vec<u8>),
    TooBig,
    Link(String),
    Module(ObjectId),
    /// It is in Git LFS and was not downloaded.
    NotHere,
    /// There is no such file.
    Missing,
}

impl Repo {
    /// The files of a commit, unless they are the same as in the tree `known`.
    pub fn tree(&self, commit: ObjectId, known: Option<ObjectId>) -> Result<Option<Tree>> {
        let repo = self.gix();
        let commit = repo.find_commit(commit).map_err(read)?;
        let id = commit.tree_id().map_err(read)?.detach();
        if known == Some(id) {
            return Ok(None);
        }
        let mut nodes = Vec::new();
        list(&repo, id, "", 0, &mut nodes)?;
        Ok(Some(Tree {
            id: Some(id),
            nodes,
        }))
    }

    /// `path` in the commit `at`. Pictures come as bytes, if `is_picture`.
    pub fn file(&self, path: &str, at: ObjectId, is_picture: bool) -> Result<FileContent> {
        let repo = self.gix();
        let Some((id, kind)) = find(&repo, path, at)? else {
            return Ok(FileContent::missing());
        };
        if kind == NodeKind::Module {
            return Ok(FileContent {
                size: 0,
                is_large: false,
                body: FileBody::Module(id),
            });
        }
        let size = repo.find_header(id).map_err(read)?.size();
        if size > if is_picture { MAX_PICTURE } else { MAX_FILE } {
            return Ok(FileContent {
                size,
                is_large: false,
                body: FileBody::TooBig,
            });
        }
        let mut object = repo.find_object(id).map_err(read)?;
        Ok(self.content_of(std::mem::take(&mut object.data), kind, is_picture))
    }

    /// Both versions of a picture in a comparison. `from` is its old name, when it had another.
    pub fn picture(
        &self,
        comparison: Comparison,
        path: &str,
        from: Option<&str>,
    ) -> Result<TwoSides> {
        let was = from.unwrap_or(path);
        let (old, new) = match comparison {
            Comparison::Working => {
                let head = self.gix().head_id().ok().map(gix::Id::detach);
                (head, self.file_on_disk(path)?)
            }
            Comparison::Between(from, to) => (Some(from), self.file(path, to, true)?),
            Comparison::Commit(id) => {
                let new = self.file(path, id, true)?;
                if let (FileBody::Missing, Some(Comparison::Commit(id))) =
                    (&new.body, self.stashed_files(comparison))
                {
                    let new = self.file(path, id, true)?;
                    if new.body != FileBody::Missing {
                        return Ok(TwoSides {
                            old: FileContent::missing(),
                            new,
                        });
                    }
                }
                let repo = self.gix();
                let commit = repo.find_commit(id).map_err(read)?;
                let parent = commit.parent_ids().next().map(gix::Id::detach);
                (parent, new)
            }
        };
        let old = match old {
            Some(at) => self.file(was, at, true)?,
            None => FileContent::missing(),
        };
        Ok(TwoSides { old, new })
    }

    fn file_on_disk(&self, path: &str) -> Result<FileContent> {
        let file = self.root().join(path);
        let about = match std::fs::symlink_metadata(&file) {
            Ok(about) if about.is_file() => about,
            // A folder in its place, or a link: there is no picture any more.
            Ok(_) => return Ok(FileContent::missing()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(FileContent::missing());
            }
            Err(error) => return Err(read(error)),
        };
        if about.len() > MAX_PICTURE {
            return Ok(FileContent {
                size: about.len(),
                is_large: false,
                body: FileBody::TooBig,
            });
        }
        let data = std::fs::read(&file).map_err(read)?;
        Ok(self.content_of(data, NodeKind::File, true))
    }

    /// What is in a file. Of what stands for a file in Git LFS, that file.
    pub(crate) fn content_of(
        &self,
        mut data: Vec<u8>,
        kind: NodeKind,
        is_picture: bool,
    ) -> FileContent {
        let size = data.len() as u64;
        let pointer = Pointer::may_be(size)
            .then(|| Pointer::parse(&data))
            .flatten();
        let size = pointer.as_ref().map_or(size, |pointer| pointer.size);
        if let Some(pointer) = &pointer {
            let limit = if is_picture { MAX_PICTURE } else { MAX_FILE };
            match self.large_file(pointer, limit) {
                Some(content) => data = content,
                None => {
                    return FileContent {
                        size,
                        is_large: true,
                        body: if size > limit {
                            FileBody::TooBig
                        } else {
                            FileBody::NotHere
                        },
                    };
                }
            }
        }
        let body = if kind == NodeKind::Link {
            FileBody::Link(data.to_str_lossy().into_owned())
        } else if is_binary(&data) {
            FileBody::Binary(if is_picture { data } else { Vec::new() })
        } else {
            let text = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
            let lines = text.split_inclusive(|&byte| byte == b'\n');
            let lines = lines.map(|line| display(line.strip_suffix(b"\n").unwrap_or(line)));
            FileBody::Text(lines.collect())
        };
        FileContent {
            size,
            is_large: pointer.is_some(),
            body,
        }
    }

    /// How big files are, in bytes.
    pub fn file_sizes(&self, files: &[ObjectId]) -> HashMap<ObjectId, u64> {
        let repo = self.gix();
        let sizes = files.iter().filter_map(|id| {
            let size = repo.find_header(*id).ok()?.size();
            // Files in Git LFS are as big as they are, not as what stands for them.
            let pointer = Pointer::may_be(size)
                .then(|| Pointer::parse(&repo.find_object(*id).ok()?.data))
                .flatten();
            Some((*id, pointer.map_or(size, |pointer| pointer.size)))
        });
        sizes.collect()
    }

    /// The newest commit that has changed each file or folder directly in `folder`, by name.
    /// What was not touched for very long is left out.
    pub fn last_changes(&self, at: ObjectId, folder: &str) -> Result<HashMap<String, FileVersion>> {
        let command = GitCommand::literal([
            "log",
            "--name-only",
            "--no-renames",
            "-z",
            "--format=%x01%H%x02%an%x02%at%x02%s%x02",
        ])
        .arg(format!("--max-count={LOOKED_AT}"))
        .arg(at.to_string())
        .arg("--");
        let command = if folder.is_empty() {
            command
        } else {
            command.arg(folder)
        };
        let (output, _) = command.run_up_to(&self.root(), MAX_OUTPUT)?;
        let output = String::from_utf8_lossy(&output);
        let mut last = HashMap::new();
        for record in output.split('\u{1}') {
            let mut fields = record.splitn(5, '\u{2}');
            let mut version = || {
                Some(FileVersion {
                    id: fields.next()?.parse().ok()?,
                    author: fields.next()?.to_owned(),
                    time: fields.next()?.parse().ok()?,
                    summary: fields.next()?.to_owned(),
                    path: String::new(),
                })
            };
            let Some(version) = version() else {
                continue;
            };
            for path in fields.next().unwrap_or_default().split('\0') {
                let path = path.trim_start_matches('\n');
                let inside = if folder.is_empty() {
                    Some(path)
                } else {
                    let rest = path.strip_prefix(folder);
                    rest.and_then(|rest| rest.strip_prefix('/'))
                };
                let name = inside.and_then(|path| path.split('/').next());
                if let Some(name) = name.filter(|name| !name.is_empty())
                    && !last.contains_key(name)
                {
                    let mut version = version.clone();
                    path.clone_into(&mut version.path);
                    last.insert(name.to_owned(), version);
                }
            }
        }
        Ok(last)
    }

    /// Writes a file of a commit to `to`, byte by byte as it was.
    pub fn save_file(&self, path: &str, at: ObjectId, to: &Path) -> Result<()> {
        let repo = self.gix();
        let Some((id, _)) = find(&repo, path, at)? else {
            return Err(read(format!("{path} is not in this commit")));
        };
        let blob = repo.find_blob(id).map_err(read)?;
        std::fs::write(to, &blob.data).map_err(read)
    }
}

fn find(repo: &gix::Repository, path: &str, at: ObjectId) -> Result<Option<(ObjectId, NodeKind)>> {
    let object = repo.find_object(at).map_err(read)?;
    let tree = object.peel_to_tree().map_err(read)?;
    // Not as a path of this computer: names are bytes, whatever is in them.
    let names = path.split('/').map(str::as_bytes);
    let entry = tree.lookup_entry(names).map_err(read)?;
    Ok(entry
        .map(|entry| (entry.object_id(), kind_of(entry.mode().kind())))
        .filter(|(_, kind)| *kind != NodeKind::Folder))
}

/// The content of a file in a commit. `None` when there is none, or it is no file.
pub(crate) fn blob_at(repo: &gix::Repository, at: ObjectId, path: &str) -> Result<Option<Vec<u8>>> {
    match find(repo, path, at)? {
        Some((id, NodeKind::File)) => {
            let mut blob = repo.find_blob(id).map_err(read)?;
            Ok(Some(blob.take_data()))
        }
        _ => Ok(None),
    }
}

fn kind_of(kind: EntryKind) -> NodeKind {
    match kind {
        EntryKind::Tree => NodeKind::Folder,
        EntryKind::Blob | EntryKind::BlobExecutable => NodeKind::File,
        EntryKind::Link => NodeKind::Link,
        EntryKind::Commit => NodeKind::Module,
    }
}

fn list(
    repo: &gix::Repository,
    tree: ObjectId,
    folder: &str,
    depth: u16,
    nodes: &mut Vec<Node>,
) -> Result<()> {
    let tree = repo.find_tree(tree).map_err(read)?;
    let mut entries = Vec::new();
    for entry in tree.iter() {
        let entry = entry.map_err(read)?;
        let name = entry.filename().to_str_lossy().into_owned();
        entries.push((kind_of(entry.mode().kind()), name, entry.object_id()));
    }
    entries.sort_by_cached_key(|(kind, name, _)| (*kind != NodeKind::Folder, name.to_lowercase()));
    for (kind, name, id) in entries {
        let path = if folder.is_empty() {
            name
        } else {
            format!("{folder}/{name}")
        };
        let ix = nodes.len();
        nodes.push(Node {
            path: path.as_str().into(),
            depth,
            kind,
            id,
            end: ix + 1,
        });
        if kind == NodeKind::Folder && depth < MAX_DEPTH {
            list(repo, id, &path, depth + 1, nodes)?;
            nodes[ix].end = nodes.len();
        }
    }
    Ok(())
}
