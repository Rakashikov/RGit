//! What a name at some place stands for.

use std::cell::Cell;
use std::ops::Range;

use crate::{
    Definition, Family, Hit, Kind, Language, Outline, Symbols,
    lexer::{Token, is_name, lex},
    outline::outline,
    reader::{Reader, named_type},
    symbols::{Id, WHOLE},
};

/// The file somebody looks at. It may differ from the one in the index.
const HERE: u32 = u32::MAX;
/// Steps from one type to the next. More is a circle.
const STEPS: u8 = 24;
/// So many values are looked at for one name. A variable that is replaced again and again has a
/// new way at every step, and all of them together have no end.
const VALUES: u32 = 200;
/// Whoever gets more places than that does not read them.
const MOST: usize = 100;
/// Members every value has. Of an unknown value they are almost never those of the project.
const USUAL: &[&str] = &[
    "map",
    "filter",
    "forEach",
    "reduce",
    "push",
    "pop",
    "shift",
    "slice",
    "splice",
    "concat",
    "join",
    "split",
    "includes",
    "indexOf",
    "find",
    "findIndex",
    "some",
    "every",
    "sort",
    "reverse",
    "keys",
    "values",
    "entries",
    "length",
    "then",
    "catch",
    "finally",
    "toString",
    "trim",
    "replace",
    "match",
    "test",
    "exec",
    "call",
    "apply",
    "bind",
    "log",
    "error",
    "warn",
    "startsWith",
    "endsWith",
    "toLowerCase",
    "toUpperCase",
    "flat",
    "flatMap",
    "padStart",
    "has",
    "get",
    "set",
    "add",
    "delete",
    "clear",
    "size",
    "clone",
    "unwrap",
    "expect",
    "iter",
    "into",
    "collect",
    "len",
    "is_empty",
    "as_ref",
    "to_owned",
    "to_string",
    "as_str",
    "is_some",
    "is_none",
    "unwrap_or",
    "unwrap_or_default",
    "ok",
    "and_then",
    "append",
    "items",
    "format",
    "strip",
    "equals",
    "hashCode",
    "isEmpty",
    "contains",
    "stream",
    "toList",
];
/// Words of the language itself in all of them.
const KEYWORDS: &[&str] = &[
    "if",
    "else",
    "for",
    "while",
    "return",
    "new",
    "class",
    "import",
    "public",
    "private",
    "protected",
    "static",
    "switch",
    "case",
    "break",
    "continue",
    "try",
    "catch",
    "finally",
    "throw",
    "null",
    "true",
    "false",
    "enum",
    "struct",
    "do",
    "in",
    "as",
    "default",
    "const",
    "void",
];

/// Words that are free to use as names elsewhere.
fn own_keywords(family: Family) -> &'static [&'static str] {
    match family {
        Family::Php => &[
            "function",
            "use",
            "namespace",
            "foreach",
            "instanceof",
            "echo",
            "fn",
            "match",
            "int",
            "string",
            "bool",
            "float",
            "array",
            "mixed",
            "trait",
            "interface",
            "extends",
            "implements",
            "abstract",
            "final",
            "readonly",
            "and",
            "or",
            "yield",
            "var",
            "elseif",
            "never",
            "iterable",
            "callable",
            "object",
            "isset",
            "empty",
            "unset",
            "require_once",
        ],
        Family::Script => &[
            "function",
            "let",
            "var",
            "from",
            "export",
            "typeof",
            "instanceof",
            "async",
            "await",
            "yield",
            "of",
            "extends",
            "implements",
            "undefined",
            "interface",
            "delete",
            "string",
            "number",
            "boolean",
            "unknown",
            "any",
            "never",
            "keyof",
            "readonly",
        ],
        Family::Go => &[
            "func",
            "go",
            "defer",
            "range",
            "type",
            "package",
            "var",
            "nil",
            "map",
            "chan",
            "select",
            "interface",
            "string",
            "int",
            "bool",
            "error",
        ],
        Family::Rust => &[
            "fn", "let", "mut", "ref", "move", "where", "loop", "mod", "crate", "pub", "impl",
            "trait", "use", "match", "type", "dyn", "async", "await", "unsafe", "str", "bool",
        ],
        Family::Python => &[
            "def", "elif", "pass", "lambda", "with", "not", "and", "or", "is", "from", "None",
            "True", "False", "yield", "async", "await", "raise", "except", "global", "nonlocal",
        ],
        Family::Ruby => &[
            "def", "end", "module", "begin", "nil", "unless", "elsif", "then", "rescue", "ensure",
            "yield", "and", "or", "not",
        ],
        _ => &[
            "var",
            "let",
            "val",
            "fun",
            "func",
            "interface",
            "extends",
            "implements",
            "abstract",
            "final",
            "readonly",
            "package",
            "using",
            "namespace",
            "int",
            "bool",
            "boolean",
            "float",
            "double",
            "string",
            "char",
            "long",
            "instanceof",
            "override",
            "nil",
            "guard",
            "when",
            "async",
            "await",
            "typedef",
            "template",
            "typename",
            "auto",
            "unsigned",
        ],
    }
}

/// Where the name was clicked.
#[derive(Clone, Copy, Debug)]
pub enum Place<'a> {
    /// In a line of the file. The first one is 1, `column` counts bytes.
    In { line: u32, column: usize },
    /// In a line that is not in the file any more.
    Loose { text: &'a str, column: usize },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// The name in its line, in bytes.
    pub word: Range<usize>,
    /// Where it is defined, the most likely place first.
    pub hits: Vec<Hit>,
    /// The name was clicked where it is defined itself.
    pub is_definition: bool,
}

struct Finder<'a> {
    symbols: &'a Symbols,
    path: &'a str,
    /// The number of this file in the index.
    own: Option<u32>,
    outline: Outline,
    r: Reader<'a>,
    /// The line of the name. `None` when it is not in the file any more.
    line: Option<u32>,
    is_component: bool,
    /// How many values may still be looked at.
    values: Cell<u32>,
}

impl Symbols {
    /// What the name at `place` in the file `path` stands for. `text` is that file.
    pub fn find(&self, path: &str, text: &str, place: Place) -> Option<Answer> {
        let language = Language::of(path)?;
        let (line_text, column, line, words) = match place {
            Place::In { line, column } => {
                let text_of_line = text.split('\n').nth(line.checked_sub(1)? as usize)?;
                (text_of_line, column, Some(line), lex(text, language, false))
            }
            Place::Loose { text, column } => (text, column, None, lex(text, language, true)),
        };
        let source = if line.is_some() { text } else { line_text };
        let begin = if line.is_some() {
            line_text.as_ptr() as usize - text.as_ptr() as usize
        } else {
            0
        };
        let finder = Finder {
            symbols: self,
            path,
            own: self.file_of(path),
            outline: outline(text, language),
            r: Reader::new(source, words, language.family),
            line,
            is_component: language.is_component,
            values: Cell::new(VALUES),
        };
        let at = begin + column;
        let ix = finder.r.words.iter().position(|one| {
            matches!(one.token, Token::Word | Token::Variable) && (one.start..one.end).contains(&at)
        });
        let (word, ids, is_definition) = match ix {
            Some(ix) => {
                let word = &finder.r.words[ix];
                let (ids, is_definition) = finder.meant(ix);
                (word.start - begin..word.end - begin, ids, is_definition)
            }
            None => {
                let word = word_around(line_text, column, language)?;
                let found = finder.outside(line_text, &word);
                (word, found, false)
            }
        };
        let mut hits: Vec<Hit> = Vec::new();
        for found in ids {
            if let Some(hit) = finder.hit(found)
                && !hits
                    .iter()
                    .any(|one| one.path == hit.path && one.line == hit.line)
            {
                hits.push(hit);
            }
        }
        hits.truncate(MOST);
        (!hits.is_empty()).then_some(Answer {
            word,
            hits,
            is_definition,
        })
    }
}

/// The word in a text, a comment or a template.
fn word_around(line: &str, column: usize, language: Language) -> Option<Range<usize>> {
    let belongs = |c: char| {
        is_name(c)
            || c == '\\' && language.family == Family::Php
            || c == '-' && language.is_component
    };
    let before = line.get(..column)?;
    let start = before.len()
        - before
            .chars()
            .rev()
            .take_while(|c| belongs(*c))
            .map(char::len_utf8)
            .sum::<usize>();
    let after: usize = line[column..]
        .chars()
        .take_while(|c| belongs(*c))
        .map(char::len_utf8)
        .sum();
    (start < column + after).then_some(start..column + after)
}

/// `user-card` as `UserCard`.
fn pascal(name: &str) -> String {
    let parts = name.split('-').map(|part| {
        let mut letters = part.chars();
        let first = letters.next().map(|c| c.to_uppercase().to_string());
        first.unwrap_or_default() + letters.as_str()
    });
    parts.collect()
}

#[derive(Clone, Debug)]
enum Found {
    One(Id),
    /// A variable, on this line of the file.
    Local(u32, String),
}

impl Finder<'_> {
    fn is_keyword(&self, word: &str) -> bool {
        KEYWORDS.contains(&word) || own_keywords(self.outline.family).contains(&word)
    }

    fn outline_of(&self, file: u32) -> Option<&Outline> {
        if file == HERE {
            return Some(&self.outline);
        }
        Some(&self.symbols.file(file)?.1)
    }

    fn path_of(&self, file: u32) -> &str {
        if file == HERE {
            return self.path;
        }
        self.symbols.file(file).map_or("", |(path, _)| path)
    }

    fn definition(&self, id: Id) -> Option<&Definition> {
        self.outline_of(id.file)?.definitions.get(id.place as usize)
    }

    fn file(&self, path: &str) -> Option<u32> {
        if path == self.path {
            return Some(HERE);
        }
        self.symbols.file_of(path)
    }

    /// Everything with this name, those of this file first.
    fn named(&self, name: &str) -> Vec<Id> {
        let own = self.places(HERE, |one| *one.name == *name);
        let others = self.symbols.named(name, self.outline.family);
        let others = others.filter(|id| Some(id.file) != self.own || id.place == WHOLE);
        own.into_iter().chain(others).collect()
    }

    fn places(&self, file: u32, is_wanted: impl Fn(&Definition) -> bool) -> Vec<Id> {
        let all = self
            .outline_of(file)
            .map_or(&[][..], |one| &one.definitions);
        let all = (0_u32..).zip(all);
        all.filter(|(_, one)| is_wanted(one))
            .map(|(place, _)| Id { file, place })
            .collect()
    }

    fn hit(&self, found: Found) -> Option<Hit> {
        let id = match found {
            Found::Local(line, name) => {
                return Some(Hit {
                    path: self.path.into(),
                    line,
                    name: name.into(),
                    kind: Kind::Local,
                    owner: None,
                });
            }
            Found::One(id) => id,
        };
        if id.place == WHOLE {
            return Some(Symbols::whole(self.path_of(id.file)));
        }
        let one = self.definition(id)?;
        let mut line = one.line;
        if let Some(own) = self.own.filter(|_| id.file == HERE) {
            // Lines may have moved since the version that is in the index.
            let is_same = |other: &&Definition| {
                (&other.name, other.kind, &other.owner) == (&one.name, one.kind, &one.owner)
            };
            let known = &self.symbols.file(own)?.1.definitions;
            let twins = self.outline.definitions.iter().filter(is_same);
            let before = twins.take_while(|other| other.line < one.line).count();
            line = known
                .iter()
                .filter(is_same)
                .nth(before)
                .map_or(line, |one| one.line);
        }
        Some(Hit {
            path: self.path_of(id.file).into(),
            line,
            name: one.name.clone(),
            kind: one.kind,
            owner: one.owner.clone(),
        })
    }

    /// What word `ix` stands for, and whether it is the definition itself.
    fn meant(&self, ix: usize) -> (Vec<Found>, bool) {
        let name = self.name(ix);
        let last = name.rsplit('\\').next().unwrap_or(name);
        if let Some(line) = self.line {
            let itself = self.places(HERE, |one| {
                one.line <= line && self.line_of(ix) == one.line && *one.name == *last
            });
            let is_variable = self.r.is(ix, Token::Variable);
            let itself: Vec<_> = itself
                .into_iter()
                .filter(|id| {
                    let kind = self.definition(*id).map(|one| one.kind);
                    !is_variable || kind == Some(Kind::Property)
                })
                .collect();
            if !itself.is_empty() && !self.is_member_access(ix) {
                return (itself.into_iter().map(Found::One).collect(), true);
            }
        }
        if let Some(local) = self.local(ix) {
            let is_itself = matches!(&local, Found::Local(line, _) if *line == self.line_of(ix));
            return (vec![local], is_itself);
        }
        let ids = self.targets(ix, STEPS);
        (ids.into_iter().map(Found::One).collect(), false)
    }

    /// A word as it is called where it is defined. In a script `$` belongs to the name.
    fn name(&self, ix: usize) -> &str {
        let word = self.r.at(ix);
        if self.outline.family == Family::Php {
            word.trim_start_matches('$')
        } else {
            word
        }
    }

    fn line_of(&self, ix: usize) -> u32 {
        self.r.line(ix)
    }

    fn is_member_access(&self, ix: usize) -> bool {
        matches!(self.r.before(ix), "." | "?." | "->" | "?->" | "::")
    }

    fn is_call(&self, ix: usize) -> bool {
        self.r.at(self.r.after_generics(ix + 1)) == "("
            || self.outline.family == Family::Rust && self.r.at(ix + 1) == "!"
            || self.r.at(ix + 1) == "::" && self.r.at(ix + 2) == "<"
    }

    /// The definitions a name outside of its own definition leads to.
    fn targets(&self, ix: usize, steps: u8) -> Vec<Id> {
        let Some(steps) = steps.checked_sub(1) else {
            return Vec::new();
        };
        let word = self.r.at(ix);
        if self.is_member_access(ix) {
            return self.member_targets(ix, steps);
        }
        if let Some(class) = self.enclosing(word) {
            return vec![class];
        }
        if self.is_keyword(word) || self.r.is(ix, Token::Variable) {
            return Vec::new();
        }
        // `{ name: value }` and `name = value` in a call are names of the other side.
        let is_call = self.is_call(ix) && self.r.before(ix) != "new";
        let family = self.outline.family;
        let types = || self.types(word, HERE);
        if is_call && family == Family::Php {
            return self.free(word, &[Kind::Function], ix);
        }
        if family == Family::Script
            && let Some(found) = self.imported(word, HERE, STEPS)
        {
            return found;
        }
        if is_call {
            let found = self.free(word, &[Kind::Function], ix);
            if !found.is_empty() {
                return found;
            }
            // Methods can be called without `this` in many languages.
            let class = self.enclosing("this").filter(|_| family != Family::Script);
            let found = class.map(|class| self.members(class, word, true));
            if let Some(found) = found.filter(|found| !found.is_empty()) {
                return found;
            }
        }
        let found = types();
        if !found.is_empty() {
            return found;
        }
        let found = self.free(word, &[Kind::Constant, Kind::Function, Kind::Module], ix);
        if !found.is_empty() {
            return found;
        }
        let class = self.enclosing("this");
        class.map_or(Vec::new(), |class| self.members(class, word, false))
    }

    /// The class around the name for `this`, or the one it extends for `parent`.
    fn enclosing(&self, word: &str) -> Option<Id> {
        let is_parent = matches!(word, "parent" | "super" | "base");
        if !is_parent && !matches!(word, "$this" | "this" | "self" | "static" | "Self") {
            return None;
        }
        let line = self.line?;
        let class = |kind: Kind| kind.is_type();
        let class = match self.outline.around(line, class) {
            Some(class) => &class.name,
            // Rust and Go: the class may be elsewhere, and its methods know its name.
            None => self
                .outline
                .around(line, |kind| kind == Kind::Method)?
                .owner
                .as_ref()?,
        };
        let class = self.types(class, HERE).into_iter().next()?;
        if !is_parent {
            return Some(class);
        }
        let parent = self.definition(class)?.supers.first()?;
        self.types(parent, class.file).into_iter().next()
    }

    fn member_targets(&self, ix: usize, steps: u8) -> Vec<Id> {
        let name = self.name(ix);
        let is_call = self.is_call(ix);
        let Some(end) = ix.checked_sub(2) else {
            return Vec::new();
        };
        let receiver = self.r.at(end);
        let is_simple = self.r.is_word(end) && !self.is_member_access(end);
        // A namespace, a package or a whole module: `models.User`, `store::User`.
        if (is_simple || self.r.before(ix) == "::")
            && let Some(found) = self.in_module(receiver, name)
        {
            return found;
        }
        if self.is_component && matches!(receiver, "this") {
            let own = self.places(HERE, |one| one.kind.is_member() && *one.name == *name);
            if !own.is_empty() {
                return own;
            }
        }
        if let Some(class) = self.value(end, steps) {
            let found = self.members(class, name, is_call);
            if !found.is_empty() {
                return found;
            }
            // `App\Models` in the middle of a name, or a member that comes from elsewhere.
            if self.r.before(ix) == "::" && self.outline.family != Family::Php {
                return self.types(name, HERE);
            }
            if self.is_whole(class) {
                return Vec::new();
            }
        }
        if USUAL.contains(&name) {
            return Vec::new();
        }
        // Nothing says what it belongs to, so all of this name are offered.
        let found = self.named(name).into_iter().filter(|id| {
            self.definition(*id).is_some_and(|one| match one.kind {
                Kind::Method => true,
                Kind::Property => !is_call,
                Kind::Constant => one.owner.is_some() && !is_call,
                _ => false,
            })
        });
        self.nearest(found.collect(), HERE)
    }

    /// All of its ancestors are known, so what is not there does not exist.
    fn is_whole(&self, class: Id) -> bool {
        let mut open = vec![class];
        for _ in 0..usize::from(STEPS) {
            let Some(next) = open.pop() else {
                return true;
            };
            let Some(one) = self.definition(next) else {
                return false;
            };
            for parent in &one.supers {
                match self.types(parent, next.file).first() {
                    Some(parent) => open.push(*parent),
                    None => return false,
                }
            }
        }
        false
    }

    /// `name` in what `module` is called here.
    fn in_module(&self, module: &str, name: &str) -> Option<Vec<Id>> {
        let import = self
            .outline
            .imports
            .iter()
            .find(|one| *one.alias == *module);
        let family = self.outline.family;
        if family == Family::Script {
            let import = import.filter(|one| one.name.is_none())?;
            let file = self.module(self.path, &import.from)?;
            return Some(self.exported(file, name, STEPS));
        }
        let from = match (import, family) {
            (Some(import), Family::Go | Family::Python) if import.name.is_none() => &*import.from,
            (Some(import), Family::Python) => import.name.as_deref()?,
            (Some(import), Family::Rust) => &*import.from,
            (None, Family::Rust | Family::C | Family::Ruby)
                if !module.starts_with(char::is_uppercase) =>
            {
                module
            }
            _ => return None,
        };
        let last = from.rsplit(['/', '.', ':']).next().unwrap_or(from);
        if family == Family::Rust && last.starts_with(char::is_uppercase) {
            return None;
        }
        let is_there = |id: &Id| {
            let path = self.path_of(id.file);
            let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
            let stem = file.split('.').next().unwrap_or(file);
            let package = self.outline_of(id.file).map(|one| &*one.namespace);
            let folder = folder.rsplit('/').next().unwrap_or(folder);
            stem == last
                || folder == last
                || package == Some(last)
                || folder.replace('-', "_") == last
        };
        let found: Vec<_> = self.named(name).into_iter().filter(is_there).collect();
        let found: Vec<_> = found
            .into_iter()
            .filter(|id| self.definition(*id).is_none_or(|one| one.owner.is_none()))
            .collect();
        (!found.is_empty()).then(|| self.nearest(found, HERE))
    }

    /// The class of the value that ends with word `end`.
    fn value(&self, end: usize, steps: u8) -> Option<Id> {
        let steps = steps.checked_sub(1)?;
        self.values.set(self.values.get().checked_sub(1)?);
        let family = self.outline.family;
        match self.r.at(end) {
            "!" | "?" if end > 0 => return self.value(end - 1, steps),
            ")" => {
                let open = self.open(end)?;
                let mut callee = open.checked_sub(1);
                if callee.is_some_and(|ix| self.r.at(ix) == ">") {
                    callee = (0..open).rev().find(|at| self.r.at(*at) == "<");
                    callee = callee.and_then(|ix| ix.checked_sub(1));
                }
                let callee = callee.filter(|ix| {
                    self.r.is_word(*ix)
                        && !matches!(self.r.at(*ix), "return" | "await" | "if" | "in")
                });
                let Some(callee) = callee else {
                    // `(new A($b))->c()` and `(await a.b()).c`.
                    let first = (open + 1..end).find(|at| self.r.at(*at) != "await")?;
                    if self.r.at(first) == "new" {
                        return self.types(self.r.at(first + 1), HERE).into_iter().next();
                    }
                    return self.value(end - 1, steps);
                };
                if self.r.before(callee) == "new" {
                    return self.types(self.r.at(callee), HERE).into_iter().next();
                }
                let targets = self.targets(callee, steps);
                let target = *targets.first()?;
                // Of several with the same name nobody knows which one it is.
                if targets.len() > 1 && !self.is_type(target) {
                    return None;
                }
                return self.held(target, steps);
            }
            // `User{…}` in Go and Rust.
            "}" if matches!(family, Family::Go | Family::Rust) => {
                let name = self.open(end)?.checked_sub(1)?;
                return self.types(self.r.at(name), HERE).into_iter().next();
            }
            _ => {}
        }
        if !self.r.is_word(end) && !self.r.is(end, Token::Variable) {
            return None;
        }
        if self.is_member_access(end) {
            let targets = self.targets(end, steps);
            return match targets[..] {
                [target] => self.held(target, steps),
                _ => None,
            };
        }
        let word = self.r.at(end);
        if let Some(class) = self.enclosing(word) {
            return Some(class);
        }
        if let Some(class) = self.variable_type(word, end, steps) {
            return Some(class);
        }
        if self.r.is(end, Token::Variable) {
            return None;
        }
        let targets = self.targets(end, steps);
        let target = *targets.first()?;
        if self.is_type(target) {
            return Some(target);
        }
        self.held(target, steps).filter(|_| targets.len() == 1)
    }

    fn is_type(&self, id: Id) -> bool {
        id.place == WHOLE || self.definition(id).is_some_and(|one| one.kind.is_type())
    }

    /// The class of what a definition holds or returns.
    fn held(&self, id: Id, steps: u8) -> Option<Id> {
        steps.checked_sub(1)?;
        if self.is_type(id) {
            return Some(id);
        }
        let one = self.definition(id)?;
        let owner = || {
            let owner = one.owner.as_deref()?;
            self.types(owner, id.file).into_iter().next()
        };
        match one.returns.as_deref() {
            Some("self" | "static" | "this" | "Self" | "$this") => owner(),
            Some(name) => self.types(name, id.file).into_iter().next(),
            // `Suit::Hearts` is a `Suit`.
            None if one.kind == Kind::Constant => owner().filter(|owner| {
                let owner = self.definition(*owner);
                owner.is_some_and(|owner| owner.kind == Kind::Enum)
            }),
            None => None,
        }
    }

    /// The bracket that is closed at `end`.
    fn open(&self, end: usize) -> Option<usize> {
        let mut depth = 0_usize;
        for ix in (0..=end).rev() {
            if !self.r.is(ix, Token::Sign) {
                continue;
            }
            match self.r.at(ix) {
                ")" | "]" | "}" => depth += 1,
                "(" | "[" | "{" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(ix);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The words of the function around a line, with its brackets.
    fn function(&self) -> Option<Range<usize>> {
        let line = self.line?;
        let is_function = |kind| matches!(kind, Kind::Function | Kind::Method);
        // The outermost one: the inner ones see its variables.
        let all = self.outline.definitions.iter();
        let around = all
            .filter(|one| is_function(one.kind) && (one.line..=one.end).contains(&line))
            .min_by_key(|one| one.line);
        let words = &self.r.words;
        let Some(around) = around else {
            return (self.outline.family == Family::Php || self.is_component)
                .then_some(0..words.len());
        };
        let from = words.partition_point(|one| one.line < around.line);
        let to = words.partition_point(|one| one.line <= around.end);
        Some(from..to)
    }

    /// The type that is written beside a variable, or that of its last value before `at`.
    fn variable_type(&self, name: &str, at: usize, steps: u8) -> Option<Id> {
        let steps = steps.checked_sub(1)?;
        let family = self.outline.family;
        let function = self.function();
        let from = function.clone().map_or(0, |one| one.start);
        let first = |name: &str| self.types(name, HERE).into_iter().next();
        for ix in (from..at).rev() {
            if self.r.at(ix) != name || self.is_member_access(ix) {
                continue;
            }
            let before = ix.checked_sub(1);
            let has_type_before = matches!(
                family,
                Family::Php | Family::Java | Family::CSharp | Family::Dart | Family::C
            ) && before.is_some_and(|before| {
                self.r.is_word(before) && !self.is_keyword(self.r.at(before))
                    || matches!(self.r.at(before), "*" | "&" | ">")
            });
            if has_type_before {
                let mut start = ix;
                while start > from
                    && !matches!(self.r.at(start - 1), "(" | "," | ";" | "{" | "}" | "=")
                {
                    start -= 1;
                }
                if let Some(class) = self.r.type_in(start, ix) {
                    return first(&class);
                }
            }
            let next = self.r.at(ix + 1);
            if family == Family::Go && !matches!(next, ":=" | "=" | "," | "." | ")") {
                let line = self.line_of(ix);
                let end = (ix + 1..ix + 6).find(|at| {
                    self.line_of(*at) != line || matches!(self.r.at(*at), "," | ")" | "=" | "{")
                });
                if let Some(class) = self.r.type_in(ix + 1, end.unwrap_or(ix + 1)) {
                    return first(&class);
                }
            }
            if next == ":" && !matches!(family, Family::Php | Family::C | Family::Go) {
                let end = (ix + 2..self.r.words.len().min(ix + 40))
                    .find(|at| matches!(self.r.at(*at), "," | ")" | "=" | ";" | "{" | "}"));
                if let Some(class) = self.r.type_in(ix + 2, end.unwrap_or(ix + 2))
                    && let Some(class) = first(&class)
                {
                    return Some(class);
                }
            }
            if matches!(next, "=" | ":=")
                && !matches!(self.r.at(ix + 2), "=" | ">")
                && let Some(end) = self.value_end(ix + 2, at)
                && let Some(class) = self.value(end, steps)
            {
                return Some(class);
            }
        }
        if family == Family::Php {
            return self.documented_type(name, function);
        }
        None
    }

    /// The last word of the value that begins at `from`.
    fn value_end(&self, from: usize, limit: usize) -> Option<usize> {
        let line = self.line_of(from);
        let mut at = from;
        while at < limit.min(self.r.words.len()) {
            match self.r.at(at) {
                ";" | "," | ")" | "}" | "??" => break,
                "(" | "[" | "{" => at = self.r.close(at) + 1,
                _ => {
                    // Without `;` a value ends with its line, unless the next one goes on with it.
                    let goes_on = matches!(self.r.at(at), "." | "->" | "?." | "?->");
                    let is_open = matches!(self.r.before(at), "." | "->" | "=");
                    if at > from
                        && self.r.begins_line(at)
                        && self.line_of(at) != line
                        && !goes_on
                        && !is_open
                        && self.outline.family != Family::Php
                    {
                        break;
                    }
                    at += 1;
                }
            }
        }
        (at > from).then(|| at - 1)
    }

    /// `@var User $user` or `@param User $user` in a comment of the function.
    fn documented_type(&self, name: &str, function: Option<Range<usize>>) -> Option<Id> {
        let (from, to) = match function {
            Some(words) => (
                self.line_of(words.start),
                self.line_of(words.end.saturating_sub(1)),
            ),
            None => (1, u32::MAX),
        };
        let above = self.r.comment_above(from);
        let inside = self.r.comments.iter();
        let inside = inside.filter(|one| (from..=to).contains(&one.line));
        let inside = inside.map(|one| &self.r.text[one.start..one.end]);
        for comment in inside.chain(above) {
            for line in comment.lines() {
                let words: Vec<_> = line.split_whitespace().collect();
                let at = words.iter().position(|word| *word == name);
                let written = at.and_then(|at| words.get(at.checked_sub(1)?));
                if let Some(class) = written.and_then(|written| named_type(written))
                    && let Some(class) = self.types(&class, HERE).into_iter().next()
                {
                    return Some(class);
                }
            }
        }
        None
    }

    /// Where a variable gets its name: the first time it is written in its function.
    fn local(&self, ix: usize) -> Option<Found> {
        let word = self.r.at(ix);
        let is_variable = self.r.is(ix, Token::Variable);
        if self.is_member_access(ix) || matches!(word, "$this" | "this" | "self" | "Self") {
            return None;
        }
        if !is_variable && (self.is_keyword(word) || self.outline.family == Family::Php) {
            return None;
        }
        // A key: `{ name: value }`.
        if !is_variable && self.r.at(ix + 1) == ":" && matches!(self.r.before(ix), "{" | ",") {
            let is_script = self.outline.family == Family::Script;
            if is_script {
                return None;
            }
        }
        let function = self.function()?;
        let first = function.clone().find(|at| {
            self.r.at(*at) == word
                && !self.is_member_access(*at)
                && (is_variable || self.declares(*at))
        })?;
        // A name of the whole file is a definition, and found as such.
        if !is_variable && function.start == 0 && self.is_component {
            return None;
        }
        (first <= ix).then(|| Found::Local(self.line_of(first), word.to_owned()))
    }

    fn declares(&self, ix: usize) -> bool {
        let (before, after) = (self.r.before(ix), self.r.at(ix + 1));
        // `&mut App` is a type.
        let is_type = self.r.at(ix).starts_with(char::is_uppercase);
        if self.outline.family == Family::Rust && is_type {
            return false;
        }
        if matches!(before, "let" | "const" | "var" | "val" | "mut" | "for") {
            return true;
        }
        if after == ":=" {
            return true;
        }
        let family = self.outline.family;
        let is_after = |signs: &[&str]| signs.contains(&after);
        match family {
            // In the brackets of a function, or taken out of an object.
            Family::Script => {
                is_after(&[",", ")", "=", ":", "?", "}"])
                    && matches!(before, "(" | "," | "{" | "[" | "...")
                    && self.is_in_signature(ix)
                    || after == "=>"
            }
            Family::Java | Family::CSharp | Family::Dart | Family::C => {
                let has_type = ix > 0
                    && (self.r.is_word(ix - 1) && !self.is_keyword(before)
                        || matches!(before, ">" | "*" | "&" | "]"));
                has_type && is_after(&["=", ";", ",", ")", ":"])
                    || after == ":" && matches!(before, "(" | ",")
            }
            Family::Python | Family::Ruby => {
                after == "=" && self.r.at(ix + 2) != "=" && self.r.begins_line(ix)
                    || matches!(before, "(" | "," | "*") && self.is_in_signature(ix)
            }
            Family::Go | Family::Rust | Family::Swift => {
                matches!(before, "(" | "," | "|") && self.is_in_signature(ix)
            }
            Family::Php => false,
        }
    }

    /// Between the brackets after the name of a function, of an arrow, or in `const { a } = b`.
    fn is_in_signature(&self, ix: usize) -> bool {
        let mut at = ix;
        for _ in 0..4 {
            let mut depth = 0_usize;
            let open = (0..at).rev().take(400).find(|at| match self.r.at(*at) {
                ")" | "]" | "}" => {
                    depth += 1;
                    false
                }
                "(" | "[" | "{" => {
                    depth = depth.saturating_sub(1);
                    if self.r.at(*at) != "(" && depth == 0 {
                        return true;
                    }
                    depth == 0 && !self.closes_before(*at, ix)
                }
                "|" => self.outline.family == Family::Rust,
                _ => false,
            });
            let Some(open) = open else {
                return false;
            };
            let before = self.r.before(open);
            if self.r.at(open) != "(" {
                if matches!(before, "const" | "let" | "var") {
                    return true;
                }
                at = open;
                continue;
            }
            if before == "function" || self.r.at(self.r.close(open) + 1) == "=>" {
                return true;
            }
            let line = self.line_of(open);
            return self.outline.definitions.iter().any(|one| {
                one.line == line
                    && matches!(one.kind, Kind::Function | Kind::Method)
                    && *one.name == *before
            }) || matches!(before, "constructor");
        }
        false
    }

    fn closes_before(&self, open: usize, ix: usize) -> bool {
        self.r.close(open) < ix
    }

    /// Methods, fields and constants called `name` of a class, or of what it extends.
    fn members(&self, class: Id, name: &str, is_call: bool) -> Vec<Id> {
        let mut open = std::collections::VecDeque::from([class]);
        let mut seen = Vec::new();
        while let Some(class) = open.pop_front() {
            if seen.contains(&class) || seen.len() > 60 {
                continue;
            }
            seen.push(class);
            if class.place == WHOLE {
                return self.places(class.file, |one| {
                    one.kind.is_member() && *one.name == *name && one.owner.is_none()
                });
            }
            let Some(one) = self.definition(class) else {
                continue;
            };
            let is_member = |member: &Definition| {
                *member.name == *name && member.owner.as_ref() == Some(&one.name)
            };
            let mut found = self.places(class.file, is_member);
            if found.is_empty() && self.is_spread() {
                let others = self.named(name).into_iter();
                let others = others.filter(|id| self.definition(*id).is_some_and(is_member));
                found = self.nearest(others.collect(), class.file);
            }
            // `$this->user` and `user()` may both be there.
            let is_fitting = |id: &Id| {
                let kind = self.definition(*id).map(|one| one.kind);
                (kind == Some(Kind::Method)) == is_call
            };
            if found.iter().any(is_fitting) {
                found.retain(is_fitting);
            }
            if !found.is_empty() {
                return found;
            }
            for parent in &one.supers {
                open.extend(self.types(parent, class.file).first());
            }
        }
        Vec::new()
    }

    /// Whether the methods of a class can be in other files than the class.
    fn is_spread(&self) -> bool {
        matches!(
            self.outline.family,
            Family::Go | Family::Rust | Family::C | Family::CSharp | Family::Swift | Family::Ruby
        )
    }

    /// Functions and constants that belong to no class.
    fn free(&self, word: &str, kinds: &[Kind], ix: usize) -> Vec<Id> {
        let last = word.rsplit('\\').next().unwrap_or(word);
        let line = self.line_of(ix);
        let found = self.named(last).into_iter().filter(|id| {
            self.definition(*id).is_some_and(|one| {
                kinds.contains(&one.kind)
                    && one.owner.is_none()
                    // One inside another function is only seen from there.
                    && (!one.is_hidden || id.file == HERE && one.line <= line)
                    && self.is_reachable(*id, last)
            })
        });
        let found: Vec<_> = found.collect();
        if let Some(own) = found.iter().find(|id| id.file == HERE) {
            return vec![*own];
        }
        let wanted = self.imported_name(word, HERE);
        if let Some(wanted) = wanted {
            let exact: Vec<_> = found
                .iter()
                .copied()
                .filter(|id| self.is_called(*id, &wanted))
                .collect();
            if !exact.is_empty() {
                return exact;
            }
        }
        self.nearest(found, HERE)
    }

    /// A script sees nothing of another file without an import, except what is declared for all of
    /// them, or what frameworks import by themselves: components and `use…` functions.
    fn is_reachable(&self, id: Id, name: &str) -> bool {
        self.outline.family != Family::Script
            || id.file == HERE
            || self.path_of(id.file).ends_with(".d.ts")
            || name.starts_with("use")
            || name.starts_with(char::is_uppercase)
    }

    /// The whole name a short one stands for in a file: `App\Models\User`.
    fn imported_name(&self, name: &str, file: u32) -> Option<String> {
        let outline = self.outline_of(file)?;
        let sign = match outline.family {
            Family::Php => "\\",
            Family::Rust | Family::C | Family::Ruby => "::",
            _ => ".",
        };
        if let Some(full) = name.strip_prefix('\\') {
            return Some(full.to_owned());
        }
        let (first, rest) = name
            .split_once(sign)
            .map_or((name, None), |(a, b)| (a, Some(b)));
        let import = outline.imports.iter().find(|one| *one.alias == *first)?;
        let mut full = import.from.to_string();
        if let Some(name) = &import.name {
            full = format!("{full}{sign}{name}");
        }
        if let Some(rest) = rest {
            full = format!("{full}{sign}{rest}");
        }
        Some(full)
    }

    /// Whether `full` is the whole name of a definition, as far as its file tells.
    fn is_called(&self, id: Id, full: &str) -> bool {
        let (Some(outline), Some(one)) = (self.outline_of(id.file), self.definition(id)) else {
            return false;
        };
        let parts: Vec<_> = full
            .split(['\\', '.', ':', '/'])
            .filter(|part| !part.is_empty())
            .collect();
        let Some((last, before)) = parts.split_last() else {
            return false;
        };
        if **last != *one.name {
            return false;
        }
        match outline.family {
            Family::Php | Family::Java | Family::CSharp => {
                let own = outline
                    .namespace
                    .split(['\\', '.'])
                    .filter(|part| !part.is_empty());
                own.eq(before.iter().copied())
            }
            _ => {
                // Folders and files stand for packages and modules.
                let path = self.path_of(id.file);
                let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
                let own: Vec<_> = stem
                    .split('/')
                    .filter(|part| !matches!(*part, "src" | "mod" | "lib" | "__init__" | "index"))
                    .map(|part| part.replace('-', "_"))
                    .collect();
                let before = before
                    .iter()
                    .filter(|part| !matches!(**part, "crate" | "super" | "self"));
                let before: Vec<_> = before.map(|part| part.replace('-', "_")).collect();
                own.ends_with(&before)
            }
        }
    }

    /// The types `name` can mean in a file.
    fn types(&self, name: &str, file: u32) -> Vec<Id> {
        let Some(outline) = self.outline_of(file) else {
            return Vec::new();
        };
        if outline.family == Family::Script
            && let Some(found) = self.imported(name, file, STEPS)
        {
            return found;
        }
        let last = name.rsplit(['\\', '.', ':']).next().unwrap_or(name);
        let full = self.imported_name(name, file);
        // Behind an alias is another name.
        let last = match &full {
            Some(full) => full.rsplit(['\\', '.', ':']).next().unwrap_or(last),
            None => last,
        };
        let all: Vec<_> = self
            .named(last)
            .into_iter()
            .filter(|id| self.is_type(*id) && self.is_reachable(*id, last))
            .collect();
        if let Some(full) = &full {
            let exact: Vec<_> = all
                .iter()
                .copied()
                .filter(|id| self.is_called(*id, full))
                .collect();
            if !exact.is_empty() {
                return exact;
            }
        }
        if outline.family == Family::Php {
            if full.is_some() {
                // It says exactly which one, and that one is not in this repository.
                return Vec::new();
            }
            let own = if outline.namespace.is_empty() {
                name.to_owned()
            } else {
                format!("{}\\{name}", outline.namespace)
            };
            let exact = all.iter().copied().filter(|id| self.is_called(*id, &own));
            let exact: Vec<_> = exact.collect();
            if !exact.is_empty() {
                return exact;
            }
            // In `use App\Models\User` it is the whole name.
            if name.contains('\\') {
                return all
                    .into_iter()
                    .filter(|id| self.is_called(*id, name))
                    .collect();
            }
        }
        let own: Vec<_> = all.iter().copied().filter(|id| id.file == file).collect();
        if !own.is_empty() {
            return own;
        }
        let same = |id: &Id| {
            let other = self.outline_of(id.file);
            let folder = |path: &str| {
                path.rsplit_once('/')
                    .map_or(String::new(), |(a, _)| a.to_owned())
            };
            let has_packages = matches!(outline.family, Family::Java | Family::CSharp | Family::Go);
            has_packages
                && other.is_some_and(|other| other.namespace == outline.namespace)
                && (outline.family != Family::Go
                    || folder(self.path_of(id.file)) == folder(self.path_of(file)))
        };
        let near: Vec<_> = all.iter().copied().filter(same).collect();
        if !near.is_empty() {
            return near;
        }
        // `import a.b.*`
        let wide = outline.imports.iter().filter(|one| *one.alias == *"*");
        let wide: Vec<_> = wide.map(|one| format!("{}.{last}", one.from)).collect();
        let wide: Vec<_> = all
            .iter()
            .copied()
            .filter(|id| wide.iter().any(|full| self.is_called(*id, full)))
            .collect();
        if !wide.is_empty() {
            return wide;
        }
        self.nearest(all, file)
    }

    /// The best guesses first: not from libraries, not from tests, close to the file.
    fn nearest(&self, mut all: Vec<Id>, file: u32) -> Vec<Id> {
        let here = self.path_of(file).to_owned();
        let is_test = |path: &str| {
            path.split(['/', '.', '_', '-']).any(|part| {
                matches!(
                    part,
                    "test" | "tests" | "spec" | "specs" | "fixtures" | "mock" | "mocks"
                )
            })
        };
        let from_test = is_test(&here);
        all.sort_by_cached_key(|id| {
            let path = self.path_of(id.file);
            let is_library = path
                .split('/')
                .any(|part| matches!(part, "vendor" | "node_modules" | "dist" | "third_party"));
            let common = path
                .split('/')
                .zip(here.split('/'))
                .take_while(|(a, b)| a == b);
            (
                id.file != file && id.file != HERE,
                is_library,
                is_test(path) && !from_test,
                std::cmp::Reverse(common.count()),
                path.to_owned(),
                id.place,
            )
        });
        all
    }

    /// What a script has imported as `name`. An empty list when it comes from a library.
    fn imported(&self, name: &str, file: u32, steps: u8) -> Option<Vec<Id>> {
        let steps = steps.checked_sub(1)?;
        let outline = self.outline_of(file)?;
        let (first, _) = name.split_once('.').unwrap_or((name, ""));
        let import = outline
            .imports
            .iter()
            .find(|one| *one.alias == *first && !one.from.is_empty())?;
        let Some(module) = self.module(self.path_of(file), &import.from) else {
            return Some(Vec::new());
        };
        Some(match import.name.as_deref() {
            Some(name) => self.exported(module, name, steps),
            None => vec![Id {
                file: module,
                place: WHOLE,
            }],
        })
    }

    /// What a file gives others under `name`, also when it only passes it on.
    fn exported(&self, file: u32, name: &str, steps: u8) -> Vec<Id> {
        let Some(steps) = steps.checked_sub(1) else {
            return Vec::new();
        };
        let Some(outline) = self.outline_of(file) else {
            return Vec::new();
        };
        let whole = Id { file, place: WHOLE };
        if name == "default" && Language::of(self.path_of(file)).is_some_and(|one| one.is_component)
        {
            return vec![whole];
        }
        let own = self.places(file, |one| {
            *one.name == *name && one.owner.is_none() && !one.is_hidden && !one.kind.is_member()
        });
        if !own.is_empty() {
            return own;
        }
        if let Some(import) = outline.imports.iter().find(|one| *one.alias == *name) {
            let original = import.name.as_deref().unwrap_or(name);
            if import.from.is_empty() {
                let found = self.exported(file, original, steps);
                return if found.is_empty() { vec![whole] } else { found };
            }
            if let Some(module) = self.module(self.path_of(file), &import.from) {
                return match &import.name {
                    Some(name) => self.exported(module, name, steps),
                    None => vec![Id {
                        file: module,
                        place: WHOLE,
                    }],
                };
            }
        }
        for import in outline.imports.iter().filter(|one| *one.alias == *"*") {
            if let Some(module) = self.module(self.path_of(file), &import.from) {
                let found = self.exported(module, name, steps);
                if !found.is_empty() && name != "default" {
                    return found;
                }
            }
        }
        if name == "default" {
            vec![whole]
        } else {
            Vec::new()
        }
    }

    /// The file behind `./users`, `@/stores/users` or `@scope/package`.
    fn module(&self, from: &str, source: &str) -> Option<u32> {
        const ENDINGS: [&str; 15] = [
            "",
            ".ts",
            ".tsx",
            ".vue",
            ".js",
            ".jsx",
            ".mjs",
            ".svelte",
            ".d.ts",
            "/index.ts",
            "/index.tsx",
            "/index.js",
            "/index.vue",
            "/index.jsx",
            "/index.d.ts",
        ];
        let folder = from.rsplit_once('/').map_or("", |(folder, _)| folder);
        let existing = |path: &str| {
            let path = path.trim_start_matches('/');
            let found = ENDINGS
                .iter()
                .find_map(|end| self.file(&format!("{path}{end}")));
            // TypeScript imports `./a.js` and means `a.ts`.
            found.or_else(|| self.file(&format!("{}.ts", path.strip_suffix(".js")?)))
        };
        if source.starts_with('.') {
            let mut parts: Vec<_> = folder.split('/').filter(|part| !part.is_empty()).collect();
            for part in source.split('/') {
                match part {
                    "." | "" => {}
                    ".." => {
                        parts.pop()?;
                    }
                    part => parts.push(part),
                }
            }
            return existing(&parts.join("/"));
        }
        let alias = source
            .strip_prefix("@/")
            .or_else(|| source.strip_prefix("~/"));
        let alias = alias
            .or_else(|| source.strip_prefix("#/"))
            .or_else(|| source.strip_prefix('/'));
        let path = alias.unwrap_or(source);
        // The root of the alias is in some settings. It is always a folder above.
        let mut above = Some(folder);
        while let Some(folder) = above {
            for root in ["", "/src", "/app", "/resources/js", "/resources"] {
                if let Some(file) = existing(&format!("{folder}{root}/{path}")) {
                    return Some(file);
                }
            }
            if alias.is_none() {
                // Another package of the same repository.
                let (package, inside) = match source.strip_prefix('@') {
                    Some(scoped) => scoped.split_once('/')?,
                    None => ("", source),
                };
                let _ = package;
                let (name, rest) = inside.split_once('/').unwrap_or((inside, ""));
                for root in [
                    format!("{folder}/packages/{name}"),
                    format!("{folder}/{name}"),
                ] {
                    let found = [
                        format!("{root}/src/{rest}"),
                        format!("{root}/{rest}"),
                        format!("{root}/src/index"),
                    ];
                    let found = found
                        .iter()
                        .find_map(|path| existing(path.trim_end_matches('/')));
                    if found.is_some() {
                        return found;
                    }
                }
            }
            above = if folder.is_empty() {
                None
            } else {
                Some(folder.rsplit_once('/').map_or("", |(folder, _)| folder))
            };
        }
        None
    }

    /// A name in a template, a text or a comment.
    fn outside(&self, line: &str, word: &Range<usize>) -> Vec<Found> {
        let name = &line[word.clone()];
        let all = |ids: Vec<Id>| ids.into_iter().map(Found::One).collect::<Vec<_>>();
        let before = line[..word.start].chars().next_back();
        if self.outline.family == Family::Php {
            // `[Users::class, 'index']` and `'Users@index'`.
            let head = line[..word.start].trim_end_matches(['\'', '"', ' ', ',']);
            let class = head
                .strip_suffix("::class")
                .or_else(|| head.strip_suffix('@'));
            if let Some(class) = class {
                let from = class
                    .rfind(|c| !(is_name(c) || c == '\\'))
                    .map_or(0, |ix| ix + 1);
                let class = self.types(&class[from..], HERE).into_iter().next();
                if let Some(class) = class {
                    return all(self.members(class, name, true));
                }
            }
            return all(self.types(name, HERE));
        }
        if self.is_component {
            if matches!(before, Some('<' | '/')) {
                let name = pascal(name);
                let found = self.imported(&name, HERE, STEPS);
                return all(found.unwrap_or_else(|| self.types(&name, HERE)));
            }
            if before == Some('.') || name.contains('-') {
                return Vec::new();
            }
            let own = self.places(HERE, |one| *one.name == *name && !one.is_hidden);
            if !own.is_empty() {
                return all(own);
            }
            return all(self.imported(name, HERE, STEPS).unwrap_or_default());
        }
        // Only what looks like a type. Every other word may be just a word.
        if name.starts_with(char::is_uppercase) {
            let found = self.types(name, HERE);
            return all(found);
        }
        Vec::new()
    }
}
