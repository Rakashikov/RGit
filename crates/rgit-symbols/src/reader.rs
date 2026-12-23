//! Goes through a file and knows in which class or function it is.

use crate::{
    Definition, Family, Import, Kind, Outline,
    lexer::{Lexeme, Token},
};

/// Names of types that lead nowhere.
const PLAIN: &[&str] = &[
    "null",
    "string",
    "int",
    "integer",
    "float",
    "bool",
    "boolean",
    "array",
    "mixed",
    "void",
    "never",
    "false",
    "true",
    "iterable",
    "object",
    "callable",
    "number",
    "any",
    "unknown",
    "undefined",
    "readonly",
    "const",
    "mut",
    "dyn",
    "impl",
    "ref",
    "static",
    "final",
    "let",
    "var",
    "val",
    "double",
    "long",
    "char",
    "byte",
    "short",
    "str",
    "String",
    "Vec",
    "usize",
    "u8",
    "u16",
    "u32",
    "u64",
    "i8",
    "i16",
    "i32",
    "i64",
    "f32",
    "f64",
    "isize",
    "error",
    "extends",
    "keyof",
    "typeof",
    "in",
    "out",
    "unsigned",
    "signed",
    "struct",
    "chan",
    "map",
    "None",
    "async",
    "public",
    "private",
    "protected",
    "abstract",
    "override",
    "virtual",
    "internal",
    "inline",
    "constexpr",
    "explicit",
    "extern",
    "volatile",
    "transient",
    "synchronized",
    "suspend",
    "open",
    "lateinit",
    "fileprivate",
    "weak",
    "unowned",
    "late",
    "required",
    "sealed",
    "partial",
    "new",
    "return",
];
/// Around the type that is meant.
const WRAPPERS: &[&str] = &[
    "Promise",
    "Option",
    "Result",
    "Arc",
    "Rc",
    "Box",
    "RefCell",
    "Cell",
    "Mutex",
    "RwLock",
    "Ref",
    "ComputedRef",
    "ShallowRef",
    "Readonly",
    "Partial",
    "Required",
    "Optional",
    "Future",
    "Task",
    "Awaitable",
    "Observable",
    "Nullable",
    "Lazy",
    "shared_ptr",
    "unique_ptr",
    "std",
    "Weak",
    "Entity",
    "PropType",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Around {
    Class,
    Enum,
    Module,
    Function,
    Block,
}

/// Something in braces.
#[derive(Clone, Debug)]
pub struct Frame {
    pub around: Around,
    /// The name of the class.
    pub owner: Option<Box<str>>,
    pub definition: Option<usize>,
    /// How many round and square brackets were open.
    pub round: usize,
    /// In an object: the name before the last colon, and the name it is the value of.
    pub key: Option<String>,
    pub label: Option<String>,
}

impl Frame {
    pub fn new(around: Around) -> Self {
        Self {
            around,
            owner: None,
            definition: None,
            round: 0,
            key: None,
            label: None,
        }
    }
}

pub struct Reader<'a> {
    pub text: &'a str,
    /// Without comments.
    pub words: Vec<Lexeme>,
    pub comments: Vec<Lexeme>,
    pub frames: Vec<Frame>,
    /// What the next opening brace belongs to.
    pub pending: Option<Frame>,
    pub round: usize,
    pub out: Outline,
}

impl<'a> Reader<'a> {
    pub fn new(text: &'a str, all: Vec<Lexeme>, family: Family) -> Self {
        let (comments, words) = all.into_iter().partition(|one| one.token == Token::Comment);
        Self {
            text,
            words,
            comments,
            frames: Vec::new(),
            pending: None,
            round: 0,
            out: Outline {
                family,
                namespace: "".into(),
                imports: Vec::new(),
                definitions: Vec::new(),
            },
        }
    }

    /// What is written at `ix`. Empty after the end.
    pub fn at(&self, ix: usize) -> &'a str {
        let word = self.words.get(ix);
        word.map_or("", |word| &self.text[word.start..word.end])
    }

    pub fn before(&self, ix: usize) -> &'a str {
        ix.checked_sub(1).map_or("", |ix| self.at(ix))
    }

    pub fn is(&self, ix: usize, token: Token) -> bool {
        self.words.get(ix).is_some_and(|word| word.token == token)
    }

    pub fn is_word(&self, ix: usize) -> bool {
        self.is(ix, Token::Word)
    }

    pub fn line(&self, ix: usize) -> u32 {
        let word = self.words.get(ix).or(self.words.last());
        word.map_or(1, |word| word.line)
    }

    /// Whether it is the first on its line.
    pub fn begins_line(&self, ix: usize) -> bool {
        ix == 0 || self.line(ix - 1) != self.line(ix)
    }

    /// The place of the bracket that closes the one at `ix`.
    pub fn close(&self, ix: usize) -> usize {
        let mut depth = 0_usize;
        for at in ix..self.words.len() {
            if !self.is(at, Token::Sign) {
                continue;
            }
            match self.at(at) {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return at;
                    }
                }
                _ => {}
            }
        }
        self.words.len()
    }

    /// After `<…>`, when it begins at `ix`.
    pub fn after_generics(&self, ix: usize) -> usize {
        if self.at(ix) != "<" {
            return ix;
        }
        let mut depth = 0_usize;
        for at in ix..self.words.len().min(ix + 400) {
            match self.at(at) {
                "<" => depth += 1,
                ">" => {
                    depth -= 1;
                    if depth == 0 {
                        return at + 1;
                    }
                }
                ";" | "{" if depth == 1 && self.at(at) == ";" => break,
                _ => {}
            }
        }
        ix + 1
    }

    /// The first type in `from..to` that says something.
    pub fn type_in(&self, from: usize, to: usize) -> Option<Box<str>> {
        let mut at = from;
        while at < to.min(self.words.len()) {
            let word = self.at(at);
            // `: static` in PHP, but not `static User $user`.
            let is_alone = at + 1 >= to || !self.is_word(at + 1);
            if word == "static" && self.out.family == Family::Php && is_alone {
                return Some(word.into());
            }
            if !self.is_word(at) || PLAIN.contains(&word) || WRAPPERS.contains(&word) {
                at += 1;
                continue;
            }
            // `package.Type` and `module::Type`.
            let mut name = word.to_owned();
            while at + 2 < to && matches!(self.at(at + 1), "." | "::") && self.is_word(at + 2) {
                at += 2;
                if WRAPPERS.contains(&self.at(at)) {
                    return self.type_in(at + 1, to);
                }
                name = format!("{name}{}{}", self.at(at - 1), self.at(at));
            }
            return Some(name.into());
        }
        None
    }

    /// Every type in `from..to` that is not inside `<…>` or `(…)`.
    pub fn types_in(&self, from: usize, to: usize) -> Vec<Box<str>> {
        let mut found = Vec::new();
        let mut at = from;
        while at < to {
            match self.at(at) {
                "<" => at = self.after_generics(at),
                "(" => at = self.close(at) + 1,
                "extends" | "implements" | "with" | "public" | "private" | "protected"
                | "virtual" | "where" | "permits" => at += 1,
                _ if self.is_word(at) => {
                    let mut end = at + 1;
                    while matches!(self.at(end), "." | "::") && self.is_word(end + 1) {
                        end += 2;
                    }
                    let name: String = (at..end).map(|ix| self.at(ix)).collect();
                    found.push(name.into());
                    at = end;
                }
                _ => at += 1,
            }
        }
        found
    }

    pub fn top(&self) -> Option<&Frame> {
        self.frames.last()
    }

    pub fn around(&self) -> Around {
        self.top().map_or(Around::Module, |frame| frame.around)
    }

    /// Directly in the braces around it, not in the brackets of a call there.
    pub fn is_direct(&self) -> bool {
        self.round == self.top().map_or(0, |frame| frame.round)
    }

    pub fn is_in_class(&self) -> bool {
        matches!(self.around(), Around::Class | Around::Enum) && self.is_direct()
    }

    pub fn owner(&self) -> Option<Box<str>> {
        let class = |frame: &&Frame| matches!(frame.around, Around::Class | Around::Enum);
        self.frames.iter().rev().find(class)?.owner.clone()
    }

    /// Inside of a function.
    pub fn is_hidden(&self) -> bool {
        let mut frames = self.frames.iter().rev();
        let mut frames = frames
            .by_ref()
            .skip_while(|one| one.around == Around::Block);
        frames
            .next()
            .is_some_and(|one| one.around == Around::Function)
    }

    pub fn define(&mut self, name: &str, kind: Kind, ix: usize) -> usize {
        let line = self.line(ix);
        let is_member = self.is_in_class() || kind.is_member();
        self.out.definitions.push(Definition {
            name: name.into(),
            kind,
            line,
            end: line,
            owner: if is_member { self.owner() } else { None },
            returns: None,
            supers: Box::default(),
            is_hidden: self.is_hidden() && !kind.is_member(),
        });
        self.out.definitions.len() - 1
    }

    /// The braces that follow are the body of this definition.
    pub fn expect_body(&mut self, around: Around, owner: Option<&str>, definition: Option<usize>) {
        self.pending = Some(Frame {
            owner: owner.map(Into::into),
            definition,
            ..Frame::new(around)
        });
    }

    pub fn import(&mut self, alias: &str, from: &str, name: Option<&str>) {
        self.out.imports.push(Import {
            alias: alias.into(),
            from: from.into(),
            name: name.map(Into::into),
        });
    }

    /// Goes over one word that means nothing by itself.
    pub fn step(&mut self, ix: usize) {
        if !self.is(ix, Token::Sign) {
            return;
        }
        match self.at(ix) {
            "(" | "[" => self.round += 1,
            ")" | "]" => self.round = self.round.saturating_sub(1),
            "{" => {
                let mut frame = self
                    .pending
                    .take()
                    .unwrap_or_else(|| Frame::new(Around::Block));
                frame.round = self.round;
                self.frames.push(frame);
            }
            "}" => {
                if let Some(frame) = self.frames.pop() {
                    self.round = frame.round;
                    let line = self.line(ix);
                    self.end(&frame, line);
                }
                self.pending = None;
            }
            ";" => self.pending = None,
            _ => {}
        }
    }

    pub fn end(&mut self, frame: &Frame, line: u32) {
        let definition = frame.definition;
        if let Some(definition) = definition.and_then(|ix| self.out.definitions.get_mut(ix)) {
            definition.end = line;
        }
    }

    /// The comment right above a line, with room for attributes between them.
    pub fn comment_above(&self, line: u32) -> Option<&'a str> {
        let next = self.comments.partition_point(|one| one.line < line);
        let comment = self.comments.get(next.checked_sub(1)?)?;
        let text = &self.text[comment.start..comment.end];
        let lines = u32::try_from(text.matches('\n').count()).unwrap_or(0);
        (comment.line + lines + 4 >= line).then_some(text)
    }

    /// The type after `tag` in a comment: `@return User|null`.
    pub fn documented(&self, line: u32, tag: &str) -> Option<Box<str>> {
        let text = self.comment_above(line)?;
        let after = &text[text.find(tag)? + tag.len()..];
        named_type(after.split_whitespace().next()?)
    }
}

/// The type that says something in `?User`, `User|null`, `Collection<User>` or `User[]`.
pub fn named_type(written: &str) -> Option<Box<str>> {
    written
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '\\' | '.' | '$')))
        .find(|name| !name.is_empty() && !PLAIN.contains(name) && !WRAPPERS.contains(name))
        .map(Into::into)
}
