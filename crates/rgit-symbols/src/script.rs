use crate::{
    Kind, Outline,
    lexer::Token,
    reader::{Around, Frame, Reader},
};

/// Followed by brackets, and yet no method.
const NO_METHODS: &[&str] = &[
    "if",
    "for",
    "while",
    "switch",
    "catch",
    "function",
    "return",
    "super",
    "import",
    "new",
    "await",
    "typeof",
    "with",
    "constructor",
    "do",
    "else",
    "in",
    "of",
    "delete",
    "void",
    "yield",
    "case",
];
const MODIFIERS: &[&str] = &[
    "public",
    "private",
    "protected",
    "static",
    "readonly",
    "abstract",
    "override",
    "declare",
    "async",
    "get",
    "set",
    "accessor",
    "*",
    "#",
    "?",
    "!",
];
/// In these parts of a component or a store every name is a member.
const PARTS: &[&str] = &[
    "props",
    "data",
    "state",
    "computed",
    "methods",
    "getters",
    "actions",
    "mutations",
    "inject",
];

pub fn read(mut r: Reader) -> Outline {
    let mut ix = 0;
    while ix < r.words.len() {
        ix = match statement(&mut r, ix) {
            Some(next) => next.max(ix + 1),
            None => {
                objects(&mut r, ix);
                r.step(ix);
                ix + 1
            }
        };
    }
    r.out
}

fn text_of<'a>(r: &Reader<'a>, ix: usize) -> Option<&'a str> {
    r.is(ix, Token::Text)
        .then(|| r.at(ix).trim_matches(['"', '\'', '`']))
}

/// Keeps track of which name an object is the value of.
fn objects(r: &mut Reader, ix: usize) {
    match r.at(ix) {
        ":" if r.is_word(ix - usize::from(ix > 0)) => {
            let key = r.before(ix).to_owned();
            if r.is_direct()
                && let Some(frame) = r.frames.last_mut()
            {
                frame.key = Some(key);
            }
        }
        "," | ";" => {
            if r.is_direct()
                && let Some(frame) = r.frames.last_mut()
            {
                frame.key = None;
            }
        }
        "{" => {
            let parent = r.top();
            let label = if r.before(ix) == "return" {
                parent.and_then(|frame| frame.label.clone())
            } else {
                parent.and_then(|frame| frame.key.clone())
            };
            let frame = r.pending.get_or_insert_with(|| Frame::new(Around::Block));
            frame.label = frame.label.take().or(label);
        }
        _ => {}
    }
}

fn statement(r: &mut Reader, ix: usize) -> Option<usize> {
    if r.is(ix, Token::Text) && matches!(r.before(ix), "(") && ix >= 2 {
        lazy_import(r, ix);
        return None;
    }
    if !r.is_word(ix) || matches!(r.before(ix), "." | "?.") {
        return None;
    }
    if r.is_in_class()
        && r.around() == Around::Class
        && let Some(next) = member(r, ix)
    {
        return Some(next);
    }
    let next_is_name = r.is_word(ix + 1) && r.line(ix) == r.line(ix + 1);
    match r.at(ix) {
        "import" if r.at(ix + 1) != "(" && r.at(ix + 1) != "." => imports(r, ix + 1),
        "export" => exports(r, ix),
        word @ ("class" | "interface" | "enum" | "namespace")
            if next_is_name && !matches!(r.at(ix + 2), ":" | "=" | ",") =>
        {
            let kind = match word {
                "interface" => Kind::Interface,
                "enum" => Kind::Enum,
                "namespace" => Kind::Module,
                _ => Kind::Class,
            };
            let name = r.at(ix + 1);
            let body = (ix..r.words.len()).find(|at| r.at(*at) == "{")?;
            let class = r.define(name, kind, ix + 1);
            r.out.definitions[class].supers = r.types_in(r.after_generics(ix + 2), body).into();
            let around = match kind {
                Kind::Module => Around::Module,
                Kind::Enum => Around::Enum,
                _ => Around::Class,
            };
            r.expect_body(around, Some(name), Some(class));
            Some(body)
        }
        "class" if matches!(r.at(ix + 1), "{" | "extends") => {
            r.expect_body(Around::Class, None, None);
            None
        }
        "type" if next_is_name && matches!(r.at(r.after_generics(ix + 2)), "=") => {
            let name = r.at(ix + 1);
            let alias = r.define(name, Kind::Type, ix + 1);
            let from = r.after_generics(ix + 2) + 1;
            if r.at(from) == "{" {
                // Its fields are members like those of an interface.
                r.expect_body(Around::Class, Some(name), Some(alias));
            } else {
                r.out.definitions[alias].supers = r.type_in(from, from + 1).into_iter().collect();
            }
            Some(from)
        }
        "function" => {
            let at = if r.at(ix + 1) == "*" { ix + 2 } else { ix + 1 };
            if !r.is_word(at) {
                r.expect_body(Around::Function, None, None);
                return None;
            }
            let function = r.define(r.at(at), Kind::Function, at);
            Some(signature(r, at, function))
        }
        "const" | "let" | "var" if r.is_word(ix + 1) => {
            if r.is_hidden() || r.round > 0 || r.around() == Around::Block {
                return None;
            }
            variable(r, ix + 1);
            Some(ix + 2)
        }
        word => {
            // `name(…) {` in an object: a method of a component or a store.
            let is_first = matches!(r.before(ix), "{" | "," | "async" | "get" | "set" | "*");
            if r.around() != Around::Block || !is_first || !r.is_direct() {
                return None;
            }
            let is_part = r
                .top()
                .and_then(|frame| frame.label.as_deref())
                .is_some_and(|label| PARTS.contains(&label));
            if r.at(ix + 1) == "(" && !NO_METHODS.contains(&word) {
                let close = r.close(ix + 1);
                if has_body(r, close + 1) {
                    let method = r.define(word, Kind::Method, ix);
                    let next = signature(r, ix, method);
                    if let Some(frame) = &mut r.pending {
                        frame.label = Some(word.to_owned());
                    }
                    return Some(next);
                }
            } else if r.at(ix + 1) == ":" {
                let is_function = is_function(r, ix + 2);
                if is_function || is_part {
                    let kind = if is_function {
                        Kind::Method
                    } else {
                        Kind::Property
                    };
                    r.define(word, kind, ix);
                }
            } else if is_part && matches!(r.at(ix + 1), "," | "}") {
                r.define(word, Kind::Property, ix);
            }
            None
        }
    }
}

/// `{` after the brackets, or after a type there.
fn has_body(r: &Reader, ix: usize) -> bool {
    if r.at(ix) != ":" {
        return r.at(ix) == "{";
    }
    let end = r.words.len().min(ix + 60);
    let mut at = ix + 1;
    while at < end {
        match r.at(at) {
            // A type in braces is followed by the body.
            "{" => return !matches!(r.at(at - 1), ":" | "|" | "&") || r.at(r.close(at) + 1) == "{",
            "(" | "[" => at = r.close(at),
            "<" => at = r.after_generics(at) - 1,
            ";" | "," | ")" | "}" | "=" => return false,
            _ => {}
        }
        at += 1;
    }
    false
}

/// `(a) =>`, `a =>`, `async () =>` or `function`.
fn is_function(r: &Reader, ix: usize) -> bool {
    let ix = if r.at(ix) == "async" { ix + 1 } else { ix };
    let ix = r.after_generics(ix);
    match r.at(ix) {
        "function" => true,
        "(" => {
            let after = r.close(ix) + 1;
            r.at(after) == "=>"
                || r.at(after) == ":" && (after..after + 30).any(|at| r.at(at) == "=>")
        }
        _ => r.at(ix + 1) == "=>",
    }
}

/// Reads what comes after the name at `ix`, up to the body.
fn signature(r: &mut Reader, ix: usize, definition: usize) -> usize {
    let open = r.after_generics(ix + 1);
    if r.at(open) != "(" {
        return ix + 1;
    }
    let close = r.close(open);
    if r.at(close + 1) == ":" {
        let end = (close + 2..r.words.len().min(close + 40))
            .find(|at| matches!(r.at(*at), "{" | ";" | "=>"));
        r.out.definitions[definition].returns = r.type_in(close + 2, end.unwrap_or(close));
    } else {
        let line = r.line(ix);
        r.out.definitions[definition].returns = r
            .documented(line, "@returns {")
            .or_else(|| r.documented(line, "@return {"));
    }
    r.expect_body(Around::Function, None, Some(definition));
    close + 1
}

fn variable(r: &mut Reader, ix: usize) {
    let (mut value, mut returns) = (ix + 1, None);
    if r.at(ix + 1) == ":" {
        let end = (ix + 2..r.words.len().min(ix + 60)).find(|at| matches!(r.at(*at), "=" | ";"));
        value = end.unwrap_or(ix + 2);
        returns = r.type_in(ix + 2, value);
    }
    let is_function = r.at(value) == "=" && is_function(r, value + 1);
    let kind = if is_function {
        Kind::Function
    } else {
        Kind::Constant
    };
    if r.at(value + 1) == "new" {
        returns = r.type_in(value + 2, value + 5);
    }
    let variable = r.define(r.at(ix), kind, ix);
    r.out.definitions[variable].returns = returns;
    if is_function {
        r.expect_body(Around::Function, None, Some(variable));
    }
}

/// A field or a method of a class.
fn member(r: &mut Reader, ix: usize) -> Option<usize> {
    let word = r.at(ix);
    let is_modifier =
        MODIFIERS.contains(&word) && !matches!(r.at(ix + 1), "(" | "=" | ":" | ";" | "}");
    let is_first = r.begins_line(ix)
        || matches!(r.before(ix), "{" | "}" | ";" | "," | ")")
        || MODIFIERS.contains(&r.before(ix));
    if is_modifier || !is_first {
        return None;
    }
    let mut after = ix + 1;
    while matches!(r.at(after), "?" | "!") {
        after += 1;
    }
    match r.at(after) {
        "(" | "<" => {
            let open = r.after_generics(after);
            if r.at(open) != "(" {
                return None;
            }
            if word == "constructor" {
                let close = r.close(open);
                fields_of_constructor(r, open + 1, close);
                r.expect_body(Around::Function, None, None);
                return Some(close + 1);
            }
            let method = r.define(word, Kind::Method, ix);
            Some(signature(r, ix, method))
        }
        ":" | "=" | ";" | "}" | "," => {
            let end = (after..r.words.len().min(after + 60)).find(|at| {
                matches!(r.at(*at), "=" | ";" | "}") || *at > after && r.begins_line(*at)
            });
            let is_arrow =
                r.at(end.unwrap_or(after)) == "=" && is_function(r, end.unwrap_or(after) + 1);
            let kind = if is_arrow {
                Kind::Method
            } else {
                Kind::Property
            };
            let mut returns = r.type_in(after, end.unwrap_or(after));
            if r.at(after) == "=" && r.at(after + 1) == "new" {
                returns = r.type_in(after + 2, after + 5);
            }
            let field = r.define(word, kind, ix);
            r.out.definitions[field].returns = returns;
            if is_arrow {
                r.expect_body(Around::Function, None, Some(field));
            }
            Some(after)
        }
        _ => None,
    }
}

/// `constructor(private users: Users)` also makes a field.
fn fields_of_constructor(r: &mut Reader, from: usize, to: usize) {
    for ix in from..to {
        let is_field = matches!(
            r.before(ix),
            "private" | "public" | "protected" | "readonly"
        );
        if r.is_word(ix) && is_field && !MODIFIERS.contains(&r.at(ix)) {
            let end = (ix..to).find(|at| r.at(*at) == ",").unwrap_or(to);
            let returns = r.type_in(ix + 1, end);
            let field = r.define(r.at(ix), Kind::Property, ix);
            r.out.definitions[field].returns = returns;
        }
    }
}

/// `import A, { b as c } from "x"`, from after the first word.
fn imports(r: &mut Reader, from: usize) -> Option<usize> {
    let limit = r.words.len().min(from + 2_000);
    let end = (from..limit).find(|at| r.is(*at, Token::Text))?;
    let source = text_of(r, end)?;
    let mut at = if r.at(from) == "type" && r.at(from + 1) != "from" {
        from + 1
    } else {
        from
    };
    if r.is_word(at) && r.at(at) != "from" {
        r.import(r.at(at), source, Some("default"));
        at += 1;
    }
    while at < end {
        if r.at(at) == "*" {
            r.import(r.at(at + 2), source, None);
            at += 3;
        } else if r.at(at) == "{" {
            let close = r.close(at);
            for (name, alias) in names(r, at + 1, close) {
                r.import(alias, source, Some(name));
            }
            at = close + 1;
        } else {
            at += 1;
        }
    }
    Some(end + 1)
}

/// `a, b as c, type d` as pairs of the name and what it is called here.
fn names<'a>(r: &Reader<'a>, from: usize, to: usize) -> Vec<(&'a str, &'a str)> {
    let mut found = Vec::new();
    let mut at = from;
    while at < to {
        if r.at(at) == "type" && r.is_word(at + 1) && r.at(at + 1) != "as" {
            at += 1;
        }
        if r.is_word(at) {
            let name = r.at(at);
            if matches!(r.at(at + 1), "as" | ":") && r.is_word(at + 2) {
                found.push((name, r.at(at + 2)));
                at += 2;
            } else {
                found.push((name, name));
            }
        }
        // To the next comma, over a default value.
        while at < to && r.at(at) != "," {
            at = if matches!(r.at(at), "{" | "(" | "[") {
                r.close(at)
            } else {
                at + 1
            };
        }
        at += 1;
    }
    found
}

fn exports(r: &mut Reader, ix: usize) -> Option<usize> {
    match r.at(ix + 1) {
        "default" => {
            let at = ix + 2;
            if r.is_word(at)
                && !matches!(
                    r.at(at),
                    "class" | "function" | "async" | "new" | "abstract"
                )
                && !matches!(r.at(at + 1), "(" | "<" | ".")
            {
                r.import("default", "", Some(r.at(at)));
            } else {
                let name = (at..at + 4).find(|at| {
                    r.is_word(*at)
                        && !matches!(r.at(*at), "class" | "function" | "async" | "abstract")
                });
                let is_named = (at..at + 3).any(|at| matches!(r.at(at), "class" | "function"));
                if let Some(name) = name.filter(|_| is_named) {
                    r.import("default", "", Some(r.at(name)));
                }
            }
            Some(at)
        }
        "*" => {
            let end = (ix..ix + 6).find(|at| r.is(*at, Token::Text))?;
            let source = text_of(r, end)?;
            if r.at(ix + 2) == "as" {
                r.import(r.at(ix + 3), source, None);
            } else {
                r.import("*", source, None);
            }
            Some(end + 1)
        }
        "{" => {
            let close = r.close(ix + 1);
            let source = if r.at(close + 1) == "from" {
                text_of(r, close + 2)?
            } else {
                ""
            };
            for (name, alias) in names(r, ix + 2, close) {
                if !source.is_empty() || name != alias {
                    r.import(alias, source, Some(name));
                }
            }
            Some(close + 1)
        }
        _ => None,
    }
}

/// `const A = () => import("./A.vue")` and `const { a } = require("./a")`.
fn lazy_import(r: &mut Reader, ix: usize) {
    let how = r.at(ix - 2);
    if !matches!(how, "import" | "require") {
        return;
    }
    let Some(source) = text_of(r, ix) else {
        return;
    };
    let begin = ix.saturating_sub(40);
    let first = (begin..ix).rev().find(|at| {
        matches!(r.at(*at), "const" | "let" | "var" | ";") || r.at(*at) == ":" && how == "import"
    });
    let Some(first) = first else {
        return;
    };
    match r.at(first) {
        ":" if r.is_word(first - usize::from(first > 0)) => {
            r.import(r.at(first - 1), source, Some("default"));
        }
        ";" | ":" => {}
        _ if r.at(first + 1) == "{" => {
            for (name, alias) in names(r, first + 2, r.close(first + 1)) {
                r.import(alias, source, Some(name));
            }
        }
        _ => r.import(r.at(first + 1), source, Some("default")),
    }
}
