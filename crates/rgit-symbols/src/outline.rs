use crate::{Family, Language, brace, indent, lexer::lex, php, reader::Reader, script};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Class,
    Interface,
    Trait,
    Enum,
    /// Another name for a type.
    Type,
    /// A file that is a component.
    Component,
    Module,
    Function,
    Method,
    Constant,
    Property,
    /// A variable or a parameter, only known inside its function.
    Local,
}

impl Kind {
    pub fn is_type(self) -> bool {
        matches!(
            self,
            Self::Class | Self::Interface | Self::Trait | Self::Enum | Self::Type | Self::Component
        )
    }

    pub fn is_member(self) -> bool {
        matches!(self, Self::Method | Self::Property)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Interface => "interface",
            Self::Trait => "trait",
            Self::Enum => "enum",
            Self::Type => "type",
            Self::Component => "component",
            Self::Module => "module",
            Self::Function => "function",
            Self::Method => "method",
            Self::Constant => "constant",
            Self::Property => "property",
            Self::Local => "variable",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Definition {
    pub name: Box<str>,
    pub kind: Kind,
    /// The line of its name. The first one is 1.
    pub line: u32,
    /// The last line that belongs to it.
    pub end: u32,
    /// The class it is a member of. It may be in another file.
    pub owner: Option<Box<str>>,
    /// What it holds or returns.
    pub returns: Option<Box<str>>,
    /// What a class extends, implements or uses.
    pub supers: Box<[Box<str>]>,
    /// Inside a function: nobody else can see it.
    pub is_hidden: bool,
}

/// `alias` is what this file calls `name` from `from`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    /// `*` when all names of `from` are known here.
    pub alias: Box<str>,
    /// A namespace, a package or a file, as it is written. Empty for this file.
    pub from: Box<str>,
    /// `None` when `alias` stands for `from` itself.
    pub name: Option<Box<str>>,
}

/// What one file defines, and the names it knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outline {
    pub family: Family,
    pub namespace: Box<str>,
    pub imports: Vec<Import>,
    pub definitions: Vec<Definition>,
}

impl Outline {
    /// The innermost definition around a line that `is_wanted`.
    pub fn around(&self, line: u32, is_wanted: impl Fn(Kind) -> bool) -> Option<&Definition> {
        self.definitions
            .iter()
            .filter(|one| is_wanted(one.kind) && one.end > one.line || one.line == line)
            .filter(|one| is_wanted(one.kind) && (one.line..=one.end).contains(&line))
            .max_by_key(|one| one.line)
    }
}

pub fn outline(text: &str, language: Language) -> Outline {
    let reader = Reader::new(text, lex(text, language, false), language.family);
    match language.family {
        Family::Php => php::read(reader),
        Family::Script => script::read(reader),
        Family::Python | Family::Ruby => indent::read(reader),
        _ => brace::read(reader),
    }
}
