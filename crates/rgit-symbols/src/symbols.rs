use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    sync::Arc,
};

use crate::{Definition, Family, Kind, Language, Outline};

/// Everything the files of one commit define.
#[derive(Clone, Debug, Default)]
pub struct Symbols {
    files: Vec<(Box<str>, Arc<Outline>)>,
    paths: HashMap<Box<str>, u32>,
    /// A number for each name, and where it is defined. In order.
    names: Vec<(u64, Id)>,
}

/// A definition: the number of its file, and its place there. [`WHOLE`] is the file itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Id {
    pub file: u32,
    pub place: u32,
}

pub(crate) const WHOLE: u32 = u32::MAX;

/// A place somebody can go to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: Box<str>,
    /// The first line is 1.
    pub line: u32,
    pub name: Box<str>,
    pub kind: Kind,
    pub owner: Option<Box<str>>,
}

fn number(name: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

fn index(ix: usize) -> u32 {
    u32::try_from(ix).unwrap_or(WHOLE - 1)
}

/// How a component is called by its file: `UserCard.vue`, or `UserCard/index.vue`.
fn component_name(path: &str) -> Option<&str> {
    let language = Language::of(path)?;
    if !language.is_component {
        return None;
    }
    let (stem, _) = path.rsplit_once('.')?;
    let mut names = stem.rsplit('/');
    let name = names.next()?;
    if name == "index" {
        names.next()
    } else {
        Some(name)
    }
}

impl Symbols {
    pub fn new(files: Vec<(Box<str>, Arc<Outline>)>) -> Self {
        let mut names = Vec::new();
        let mut paths = HashMap::with_capacity(files.len());
        for (file, (path, outline)) in files.iter().enumerate() {
            let file = index(file);
            paths.insert(path.clone(), file);
            if let Some(name) = component_name(path) {
                names.push((number(name), Id { file, place: WHOLE }));
            }
            for (place, one) in outline.definitions.iter().enumerate() {
                if !one.is_hidden {
                    let place = index(place);
                    names.push((number(&one.name), Id { file, place }));
                }
            }
        }
        names.sort_unstable();
        Self {
            files,
            paths,
            names,
        }
    }

    /// How many definitions there are.
    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn outline(&self, path: &str) -> Option<&Arc<Outline>> {
        let file = *self.paths.get(path)?;
        Some(&self.file(file)?.1)
    }

    pub(crate) fn ids(&self) -> impl Iterator<Item = Id> {
        self.names.iter().map(|(_, id)| *id)
    }

    pub(crate) fn file_of(&self, path: &str) -> Option<u32> {
        self.paths.get(path).copied()
    }

    pub(crate) fn file(&self, file: u32) -> Option<&(Box<str>, Arc<Outline>)> {
        self.files.get(file as usize)
    }

    pub(crate) fn definition(&self, id: Id) -> Option<&Definition> {
        self.file(id.file)?.1.definitions.get(id.place as usize)
    }

    pub(crate) fn named<'a>(
        &'a self,
        name: &'a str,
        family: Family,
    ) -> impl Iterator<Item = Id> + 'a {
        let number = number(name);
        let from = self.names.partition_point(|(one, _)| *one < number);
        let same = self.names[from..].iter();
        let same = same.take_while(move |(one, _)| *one == number);
        same.map(|(_, id)| *id).filter(move |id| {
            let Some((path, outline)) = self.file(id.file) else {
                return false;
            };
            outline.family == family
                && match self.definition(*id) {
                    Some(one) => *one.name == *name,
                    None => component_name(path) == Some(name),
                }
        })
    }

    pub(crate) fn whole(path: &str) -> Hit {
        let name = component_name(path);
        let kind = if name.is_some() {
            Kind::Component
        } else {
            Kind::Module
        };
        let name = name.or_else(|| path.rsplit('/').next()).unwrap_or(path);
        Hit {
            path: path.into(),
            line: 1,
            name: name.into(),
            kind,
            owner: None,
        }
    }
}
