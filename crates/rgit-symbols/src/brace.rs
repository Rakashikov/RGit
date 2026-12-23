//! Java, C#, Go, Rust, C and their relatives: braces, and types before or after a name.

use crate::{
    Family, Kind, Outline,
    lexer::Token,
    reader::{Around, Reader},
};

/// Followed by brackets, and yet no method.
const NO_METHODS: &[&str] = &[
    "if",
    "for",
    "while",
    "switch",
    "catch",
    "return",
    "new",
    "throw",
    "super",
    "this",
    "foreach",
    "using",
    "lock",
    "sizeof",
    "synchronized",
    "assert",
    "when",
    "else",
    "do",
    "try",
    "guard",
    "typeof",
    "nameof",
    "defined",
    "alignas",
    "decltype",
    "static_assert",
    "init",
    "base",
    "where",
    "delete",
    "case",
    "await",
    "yield",
    "get",
    "set",
    "constructor",
    "operator",
    "noexcept",
    "__attribute__",
    "fixed",
    "checked",
    "unchecked",
];

pub fn read(mut r: Reader) -> Outline {
    let mut ix = 0;
    while ix < r.words.len() {
        let next = match r.out.family {
            Family::Go => go(&mut r, ix),
            Family::Rust => rust(&mut r, ix),
            Family::C => c(&mut r, ix),
            _ => typed(&mut r, ix),
        };
        ix = match next {
            Some(next) => next.max(ix + 1),
            None => {
                r.step(ix);
                ix + 1
            }
        };
    }
    r.out
}

/// `a.b.c` from `ix`, and what is after it.
fn dotted(r: &Reader, ix: usize, sign: &str) -> (String, usize) {
    let mut name = r.at(ix).to_owned();
    let mut at = ix + 1;
    while r.at(at) == sign && r.is_word(at + 1) {
        name = format!("{name}{sign}{}", r.at(at + 1));
        at += 2;
    }
    (name, at)
}

fn find(r: &Reader, from: usize, signs: &[&str]) -> usize {
    let limit = r.words.len();
    let found = (from..limit).find(|at| signs.contains(&r.at(*at)));
    found.unwrap_or(limit)
}

/// Java, Kotlin, Scala, C#, Swift and Dart.
fn typed(r: &mut Reader, ix: usize) -> Option<usize> {
    if !r.is_word(ix) || matches!(r.before(ix), "." | "?." | "::") {
        return None;
    }
    let family = r.out.family;
    match r.at(ix) {
        "package" | "namespace" if r.is_word(ix + 1) => {
            let (name, next) = dotted(r, ix + 1, ".");
            r.out.namespace = name.into();
            if r.at(next) == "{" {
                r.expect_body(Around::Module, None, None);
            }
            return Some(next);
        }
        "import" | "using" if family != Family::Swift && r.frames.is_empty() => {
            return Some(import(r, ix + 1));
        }
        word @ ("class" | "interface" | "enum" | "struct" | "record" | "object" | "trait"
        | "protocol" | "extension" | "actor" | "mixin")
            if r.is_word(ix + 1) && !matches!(r.at(ix + 2), "=" | "." | ";") || {
                // Swift: `extension A.B {`.
                r.at(ix) == "extension" && r.is_word(ix + 1)
            } =>
        {
            // `enum class A` in Kotlin, `record struct A` in C#.
            let at = if matches!(r.at(ix + 1), "class" | "struct") {
                ix + 2
            } else {
                ix + 1
            };
            let name = r.at(at);
            let body = find(r, at, &["{", ";"]);
            let kind = match word {
                "interface" | "protocol" => Kind::Interface,
                "trait" | "mixin" => Kind::Trait,
                "enum" => Kind::Enum,
                _ => Kind::Class,
            };
            let class = (word != "extension").then(|| {
                let class = r.define(name, kind, at);
                r.out.definitions[class].owner = None;
                r.out.definitions[class].is_hidden = false;
                class
            });
            let mut from = r.after_generics(at + 1);
            if r.at(from) == "(" {
                // What it is made of: `class A(val b: B)` and `record A(B b)`.
                let close = r.close(from);
                r.expect_body(Around::Class, Some(name), None);
                parts(r, from + 1, close, name, word == "record");
                from = close + 1;
            }
            // A class without a body ends with its line.
            let is_whole = (from..body).all(|at| !starts_statement(r, at));
            let end = if is_whole { body } else { from };
            if let Some(class) = class {
                r.out.definitions[class].supers = r.types_in(from, end).into();
            }
            if !is_whole {
                r.pending = None;
                return Some(from);
            }
            let around = if kind == Kind::Enum {
                Around::Enum
            } else {
                Around::Class
            };
            r.expect_body(around, Some(name), class);
            return Some(body);
        }
        "typealias" | "typedef" if r.is_word(ix + 1) => {
            r.define(r.at(ix + 1), Kind::Type, ix + 1);
            return Some(ix + 2);
        }
        "fun" | "func" | "def" if r.is_word(ix + 1) || r.at(ix + 1) == "<" => {
            let mut at = r.after_generics(ix + 1);
            // `fun String.name()` in Kotlin.
            while r.at(at + 1) == "." && r.is_word(at + 2) {
                at += 2;
            }
            return Some(function(r, at));
        }
        "init" | "constructor" if r.is_in_class() && r.at(ix + 1) == "(" => {
            r.expect_body(Around::Function, None, None);
            return Some(r.close(ix + 1) + 1);
        }
        "val" | "var" | "let"
            if r.is_word(ix + 1)
                && !r.is_hidden()
                && r.is_direct()
                && matches!(r.around(), Around::Class | Around::Module) =>
        {
            return Some(field_after(r, ix + 1));
        }
        _ => {}
    }
    if r.around() == Around::Enum && r.is_direct() {
        let is_first = matches!(r.before(ix), "{" | "," | ")" | "case" | "]");
        if is_first && matches!(r.at(ix + 1), "," | "(" | ";" | "}" | "=" | "{") {
            r.define(r.at(ix), Kind::Constant, ix);
            return None;
        }
    }
    let is_free = family == Family::Dart && r.frames.is_empty() && r.round == 0;
    if r.is_in_class() || is_free {
        return typed_member(r, ix);
    }
    None
}

fn starts_statement(r: &Reader, ix: usize) -> bool {
    r.begins_line(ix)
        && matches!(
            r.at(ix),
            "class"
                | "fun"
                | "val"
                | "var"
                | "interface"
                | "object"
                | "data"
                | "sealed"
                | "private"
                | "internal"
                | "enum"
                | "def"
                | "case"
                | "@"
        )
}

/// `Type name(…)`, `Type name;` and `Type name = …`.
fn typed_member(r: &mut Reader, ix: usize) -> Option<usize> {
    let name = r.at(ix);
    let after = r.after_generics(ix + 1);
    if r.at(after) == "(" && !NO_METHODS.contains(&name) {
        let is_constructor = r.owner().as_deref() == Some(name);
        let has_type = ix > 0 && (r.is_word(ix - 1) || matches!(r.before(ix), ">" | "]" | "?"));
        if !has_type && !is_constructor || matches!(r.before(ix), "new" | "return" | "=" | "=>") {
            return None;
        }
        let close = r.close(after);
        if is_constructor {
            r.expect_body(Around::Function, None, None);
            return Some(close + 1);
        }
        let from = statement_begin(r, ix);
        let returns = r.type_in(from, ix);
        let kind = if r.owner().is_some() {
            Kind::Method
        } else {
            Kind::Function
        };
        let method = r.define(name, kind, ix);
        r.out.definitions[method].returns = returns;
        r.expect_body(Around::Function, None, Some(method));
        return Some(close + 1);
    }
    let has_type = ix > 0
        && (r.is_word(ix - 1) && !matches!(r.before(ix), "return" | "package" | "import" | "in")
            || matches!(r.before(ix), ">" | "]" | "?" | "*"));
    if has_type && matches!(r.at(ix + 1), ";" | "=" | "{" | "," | "=>") {
        let from = statement_begin(r, ix);
        let returns = r.type_in(from, ix)?;
        let kind = if r.owner().is_some() {
            Kind::Property
        } else {
            Kind::Constant
        };
        let field = r.define(name, kind, ix);
        r.out.definitions[field].returns = Some(returns);
        if matches!(r.at(ix + 1), "=" | "=>") {
            return Some(over_value(r, ix + 1));
        }
        if r.at(ix + 1) == "{" {
            // `{ get; set; }`
            r.expect_body(Around::Function, None, Some(field));
        }
        return Some(ix + 1);
    }
    None
}

/// To the `;` after a value. Classes and functions inside of it are of no interest.
fn over_value(r: &Reader, from: usize) -> usize {
    let mut at = from;
    while at < r.words.len() {
        match r.at(at) {
            ";" | "}" => return at,
            "(" | "[" | "{" => at = r.close(at) + 1,
            _ => at += 1,
        }
    }
    at
}

fn statement_begin(r: &Reader, ix: usize) -> usize {
    let mut from = ix;
    while from > 0 && !matches!(r.at(from - 1), ";" | "{" | "}" | ")" | "]") {
        from -= 1;
    }
    from
}

fn import(r: &mut Reader, from: usize) -> usize {
    let mut at = from;
    while matches!(r.at(at), "static" | "global" | "type") {
        at += 1;
    }
    if !r.is_word(at) {
        // Dart: `import "package:a/b.dart";`
        return at;
    }
    let is_namespace = r.out.family == Family::CSharp;
    // `using A = B.C;`
    if r.at(at + 1) == "=" {
        let (full, next) = dotted(r, at + 2, ".");
        r.import(r.at(at), &full, None);
        return next;
    }
    let (full, next) = dotted(r, at, ".");
    let last = full.rsplit('.').next().unwrap_or(&full).to_owned();
    let has_all = is_namespace || r.at(next) == "." && matches!(r.at(next + 1), "*" | "_");
    if has_all {
        r.import("*", &full, None);
    } else if r.at(next) == "as" {
        r.import(r.at(next + 1), &full, None);
    } else if r.at(next) == "." && r.at(next + 1) == "{" {
        // Scala: `import a.b.{C, D}`.
        let close = r.close(next + 1);
        for at in next + 2..close {
            if r.is_word(at) {
                r.import(r.at(at), &format!("{full}.{}", r.at(at)), None);
            }
        }
        return close + 1;
    } else {
        r.import(&last, &full, None);
    }
    next
}

/// `name(…): Type {` or `name(…) -> Type {`.
fn function(r: &mut Reader, at: usize) -> usize {
    let open = r.after_generics(at + 1);
    let kind = if r.is_in_class() {
        Kind::Method
    } else {
        Kind::Function
    };
    let function = r.define(r.at(at), kind, at);
    if r.at(open) != "(" {
        return open.max(at + 1);
    }
    let mut close = r.close(open);
    while r.at(close + 1) == "(" {
        close = r.close(close + 1);
    }
    let end = (close + 1..r.words.len().min(close + 60))
        .find(|at| matches!(r.at(*at), "{" | "=" | ";") || r.begins_line(*at) && *at > close + 1);
    let end = end.unwrap_or(close + 1);
    if matches!(r.at(close + 1), ":" | "->") || r.out.family == Family::Swift {
        r.out.definitions[function].returns = r.type_in(close + 2, end);
    }
    if r.at(end) == "{" {
        r.expect_body(Around::Function, None, Some(function));
    }
    end
}

/// `name: Type` after `val`, `var` or `let`.
fn field_after(r: &mut Reader, ix: usize) -> usize {
    let mut returns = None;
    if r.at(ix + 1) == ":" {
        let end = (ix + 2..r.words.len().min(ix + 40))
            .find(|at| matches!(r.at(*at), "=" | ";" | "{" | "}") || r.begins_line(*at));
        returns = r.type_in(ix + 2, end.unwrap_or(ix + 2));
    } else if r.at(ix + 1) == "=" {
        let at = if r.at(ix + 2) == "new" {
            ix + 3
        } else {
            ix + 2
        };
        let is_type = r.at(at).starts_with(char::is_uppercase);
        returns = (is_type && r.at(at + 1) == "(").then(|| r.at(at).into());
    }
    let kind = if r.is_in_class() {
        Kind::Property
    } else {
        Kind::Constant
    };
    let field = r.define(r.at(ix), kind, ix);
    r.out.definitions[field].returns = returns;
    ix + 1
}

/// The fields a class gets from the brackets after its name.
fn parts(r: &mut Reader, from: usize, to: usize, owner: &str, is_record: bool) {
    let mut begin = from;
    for ix in from..=to {
        if r.at(ix) != "," && ix != to {
            continue;
        }
        let is_field = is_record || (begin..ix).any(|at| matches!(r.at(at), "val" | "var"));
        let colon = (begin..ix).find(|at| r.at(*at) == ":");
        let (name, returns) = match colon {
            Some(colon) => (colon.checked_sub(1), r.type_in(colon + 1, ix)),
            None => (ix.checked_sub(1), r.type_in(begin, ix.saturating_sub(1))),
        };
        if let Some(name) = name.filter(|name| is_field && r.is_word(*name) && *name >= begin) {
            let field = r.define(r.at(name), Kind::Property, name);
            r.out.definitions[field].returns = returns;
            r.out.definitions[field].owner = Some(owner.into());
        }
        begin = ix + 1;
    }
}

fn go(r: &mut Reader, ix: usize) -> Option<usize> {
    let is_outside = r.frames.is_empty();
    if !r.is_word(ix) && !(r.is(ix, Token::Text) && r.round > 0) {
        return None;
    }
    match r.at(ix) {
        "package" if is_outside => {
            r.out.namespace = r.at(ix + 1).into();
            Some(ix + 2)
        }
        "import" if is_outside => {
            let end = if r.at(ix + 1) == "(" {
                r.close(ix + 1)
            } else {
                ix + 3
            };
            for at in ix + 1..end {
                if r.is(at, Token::Text) {
                    let path = r.at(at).trim_matches(['"', '`']).to_owned();
                    let last = path.rsplit('/').next().unwrap_or(&path).to_owned();
                    let has_alias = r.is_word(at - 1) && r.before(at) != "import";
                    let alias = if has_alias { r.before(at) } else { &last };
                    r.import(alias, &path, None);
                }
            }
            Some(end)
        }
        "type" if r.is_word(ix + 1) => {
            go_type(r, ix + 1);
            Some(ix + 2)
        }
        "type" if r.at(ix + 1) == "(" => {
            let close = r.close(ix + 1);
            let mut at = ix + 2;
            while at < close {
                if r.is_word(at) && r.begins_line(at) {
                    let body = go_type(r, at);
                    r.pending = None;
                    at = body.map_or(at + 1, |body| r.close(body) + 1);
                } else {
                    at += 1;
                }
            }
            Some(close + 1)
        }
        "func" if is_outside => {
            let (at, owner) = if r.at(ix + 1) == "(" {
                let close = r.close(ix + 1);
                let name = (ix + 2..close).rev().find(|at| {
                    r.is_word(*at) && !matches!(r.at(at + 1), "," | "]") && r.before(*at) != "["
                });
                (close + 1, name.map(|at| r.at(at)))
            } else {
                (ix + 1, None)
            };
            if !r.is_word(at) {
                return None;
            }
            let kind = if owner.is_some() {
                Kind::Method
            } else {
                Kind::Function
            };
            let function = r.define(r.at(at), kind, at);
            let mut open = at + 1;
            if r.at(open) == "[" {
                open = r.close(open) + 1;
            }
            let close = r.close(open);
            let line = r.line(close);
            let body = (close + 1..r.words.len())
                .find(|at| r.at(*at) == "{" || r.line(*at) != line)
                .unwrap_or(close + 1);
            let returns = r.type_in(close + 1, body);
            let function_ = &mut r.out.definitions[function];
            function_.returns = returns;
            function_.owner = owner.map(Into::into);
            r.expect_body(Around::Function, None, Some(function));
            Some(body)
        }
        "const" | "var" if is_outside => {
            if r.at(ix + 1) == "(" {
                let close = r.close(ix + 1);
                let mut at = ix + 2;
                while at < close {
                    if r.is_word(at) && r.begins_line(at) {
                        r.define(r.at(at), Kind::Constant, at);
                    }
                    at = if matches!(r.at(at), "(" | "{") {
                        r.close(at) + 1
                    } else {
                        at + 1
                    };
                }
                Some(close + 1)
            } else {
                let variable = r.define(r.at(ix + 1), Kind::Constant, ix + 1);
                r.out.definitions[variable].returns = (r.at(ix + 2) != "=")
                    .then(|| r.type_in(ix + 2, ix + 6))
                    .flatten();
                Some(ix + 2)
            }
        }
        _ => None,
    }
}

/// `Name struct { … }`. Returns where its braces open.
fn go_type(r: &mut Reader, ix: usize) -> Option<usize> {
    let name = r.at(ix);
    let mut at = ix + 1;
    if r.at(at) == "[" {
        at = r.close(at) + 1;
    }
    let kind = match r.at(at) {
        "struct" => Kind::Class,
        "interface" => Kind::Interface,
        _ => Kind::Type,
    };
    let is_hidden = r.is_hidden();
    let class = r.define(name, kind, ix);
    if kind == Kind::Type {
        r.out.definitions[class].supers = r.type_in(at, at + 3).into_iter().collect();
        return None;
    }
    let (open, close) = (at + 1, r.close(at + 1));
    r.out.definitions[class].end = r.line(close);
    let mut supers = Vec::new();
    let mut at = open + 1;
    while at < close {
        if r.begins_line(at) && (r.is_word(at) || r.at(at) == "*") {
            let line = r.line(at);
            let end = (at..=close).find(|at| r.line(*at) != line);
            let end = end.unwrap_or(close).min(close);
            let first = if r.at(at) == "*" { at + 1 } else { at };
            let is_method = r.at(first + 1) == "(";
            let is_embedded = !is_method
                && (first + 1..end)
                    .all(|at| r.at(at) == "." || r.before(at) == "." || r.is(at, Token::Text));
            if is_embedded {
                supers.extend(r.type_in(first, end));
            } else {
                let kind = if is_method {
                    Kind::Method
                } else {
                    Kind::Property
                };
                let from = if is_method {
                    r.close(first + 1) + 1
                } else {
                    first + 1
                };
                let returns = r.type_in(from, end);
                let member = r.define(r.at(first), kind, first);
                let member = &mut r.out.definitions[member];
                member.owner = Some(name.into());
                member.returns = returns;
                member.is_hidden = is_hidden;
            }
        }
        at = if matches!(r.at(at), "(" | "{") {
            r.close(at) + 1
        } else {
            at + 1
        };
    }
    r.out.definitions[class].supers = supers.into();
    Some(open)
}

fn rust(r: &mut Reader, ix: usize) -> Option<usize> {
    if !r.is_word(ix) || matches!(r.before(ix), "." | "::") {
        return None;
    }
    let next_is_name = r.is_word(ix + 1);
    match r.at(ix) {
        "use" => {
            let end = find(r, ix, &[";"]);
            use_tree(r, ix + 1, end, String::new());
            Some(end)
        }
        "mod" if next_is_name => {
            let module = r.define(r.at(ix + 1), Kind::Module, ix + 1);
            r.expect_body(Around::Module, None, Some(module));
            Some(ix + 2)
        }
        word @ ("struct" | "enum" | "trait" | "union") if next_is_name => {
            let kind = match word {
                "enum" => Kind::Enum,
                "trait" => Kind::Trait,
                _ => Kind::Class,
            };
            let name = r.at(ix + 1);
            let class = r.define(name, kind, ix + 1);
            r.out.definitions[class].owner = None;
            let mut body = r.after_generics(ix + 2);
            if r.at(body) == "(" {
                return Some(r.close(body) + 1);
            }
            let from = body;
            body = find(r, body, &["{", ";"]);
            if kind == Kind::Trait {
                r.out.definitions[class].supers = r.types_in(from, body).into();
            }
            let around = if kind == Kind::Enum {
                Around::Enum
            } else {
                Around::Class
            };
            r.expect_body(around, Some(name), Some(class));
            Some(body)
        }
        "impl" if !r.is_hidden() && r.round == 0 => {
            let from = r.after_generics(ix + 1);
            let body = find(r, from, &["{", ";"]);
            let end = (from..body).find(|at| r.at(*at) == "where").unwrap_or(body);
            let target = (from..end).find(|at| r.at(*at) == "for");
            // Not the traits in `impl dyn A`.
            let owner = r.types_in(target.map_or(from, |at| at + 1), end);
            let owner = owner
                .into_iter()
                .find(|name| !matches!(&**name, "dyn" | "mut"))?;
            let owner = owner.rsplit("::").next().unwrap_or(&owner).to_owned();
            r.expect_body(Around::Class, Some(&owner), None);
            Some(body)
        }
        "fn" if next_is_name => Some(function(r, ix + 1)),
        "type" if next_is_name => {
            let kind = if r.is_in_class() {
                Kind::Property
            } else {
                Kind::Type
            };
            let alias = r.define(r.at(ix + 1), kind, ix + 1);
            let from = r.after_generics(ix + 2);
            let end = find(r, from, &[";"]);
            r.out.definitions[alias].supers = r.type_in(from, end).into_iter().collect();
            Some(end)
        }
        "const" | "static" if next_is_name || r.at(ix + 1) == "mut" => {
            let at = if r.at(ix + 1) == "mut" {
                ix + 2
            } else {
                ix + 1
            };
            if r.at(at + 1) != ":" {
                return None;
            }
            let constant = r.define(r.at(at), Kind::Constant, at);
            let end = find(r, at, &["=", ";"]);
            r.out.definitions[constant].returns = r.type_in(at + 2, end);
            Some(at + 1)
        }
        "macro_rules" => {
            let macro_ = r.define(r.at(ix + 2), Kind::Function, ix + 2);
            let open = ix + 3;
            let close = r.close(open);
            r.out.definitions[macro_].end = r.line(close);
            Some(close + 1)
        }
        _ if r.around() == Around::Class && r.is_direct() && r.at(ix + 1) == ":" => {
            // Up to the comma that is not inside `<…>`.
            let mut end = ix + 2;
            while end < r.words.len() && !matches!(r.at(end), "," | "}") {
                end = match r.at(end) {
                    "<" => r.after_generics(end),
                    "(" | "[" => r.close(end) + 1,
                    _ => end + 1,
                };
            }
            let field = r.define(r.at(ix), Kind::Property, ix);
            r.out.definitions[field].returns = r.type_in(ix + 2, end);
            Some(end)
        }
        _ if r.around() == Around::Enum
            && r.is_direct()
            && matches!(r.before(ix), "{" | "," | "]") =>
        {
            r.define(r.at(ix), Kind::Constant, ix);
            None
        }
        _ => None,
    }
}

/// `a::{b, c::{d as e, self}, f::*}`
fn use_tree(r: &mut Reader, from: usize, to: usize, before: String) {
    let mut path = before.clone();
    let mut at = from;
    let join = |path: &str, name: &str| {
        if path.is_empty() {
            name.to_owned()
        } else {
            format!("{path}::{name}")
        }
    };
    while at < to {
        match r.at(at) {
            "{" => {
                let close = r.close(at).min(to);
                use_tree(r, at + 1, close, path.clone());
                at = close + 1;
            }
            "," => {
                path.clone_from(&before);
                at += 1;
            }
            "*" => {
                r.import("*", &path, None);
                at += 1;
            }
            "self" if at > from || !before.is_empty() => {
                let last = path.rsplit("::").next().unwrap_or(&path).to_owned();
                r.import(&last, &path, None);
                at += 1;
            }
            name if r.is_word(at) => {
                path = join(&path, name);
                if r.at(at + 1) == "as" {
                    r.import(r.at(at + 2), &path, None);
                    at += 3;
                } else {
                    if r.at(at + 1) != "::" {
                        r.import(name, &path, None);
                    }
                    at += 1;
                }
            }
            _ => at += 1,
        }
    }
}

fn c(r: &mut Reader, ix: usize) -> Option<usize> {
    if r.at(ix) == "#" && r.begins_line(ix) {
        let line = r.line(ix);
        if r.at(ix + 1) == "define" && r.is_word(ix + 2) {
            r.define(r.at(ix + 2), Kind::Constant, ix + 2);
        }
        // The rest is no code: it may have only one of two braces.
        let mut at = ix + 1;
        let mut last = line;
        while at < r.words.len() && r.line(at) <= last {
            if r.at(at) == "\\" {
                last = r.line(at) + 1;
            }
            at += 1;
        }
        return Some(at);
    }
    if !r.is_word(ix) || matches!(r.before(ix), "." | "->") {
        return None;
    }
    let is_outside = r.is_direct() && matches!(r.around(), Around::Module | Around::Class);
    match r.at(ix) {
        "namespace" => {
            let body = find(r, ix, &["{", ";", "="]);
            r.expect_body(Around::Module, None, None);
            Some(body)
        }
        word @ ("class" | "struct" | "union" | "enum") => {
            let mut at = ix + 1;
            while matches!(r.at(at), "class" | "struct")
                || r.is_word(at) && r.is_word(at + 1) && r.at(at + 1) != "final"
            {
                at += 1;
            }
            if !r.is_word(at) {
                r.expect_body(Around::Class, None, None);
                return None;
            }
            let from = r.after_generics(at + 1);
            let from = if r.at(from) == "final" {
                from + 1
            } else {
                from
            };
            if !matches!(r.at(from), "{" | ":") {
                // Only mentioned, not defined.
                return None;
            }
            let name = r.at(at);
            let body = find(r, from, &["{", ";"]);
            let (kind, around) = if word == "enum" {
                (Kind::Enum, Around::Enum)
            } else {
                (Kind::Class, Around::Class)
            };
            let class = r.define(name, kind, at);
            r.out.definitions[class].owner = None;
            r.out.definitions[class].supers = r.types_in(from, body).into();
            r.expect_body(around, Some(name), Some(class));
            Some(body)
        }
        "typedef" => {
            let open = find(r, ix, &["{", ";"]);
            let end = if r.at(open) == "{" {
                find(r, r.close(open), &[";"])
            } else {
                open
            };
            if r.is_word(end.saturating_sub(1)) {
                r.define(r.before(end), Kind::Type, end - 1);
            }
            None
        }
        "using" if r.at(ix + 2) == "=" => {
            r.define(r.at(ix + 1), Kind::Type, ix + 1);
            Some(ix + 2)
        }
        name if is_outside && r.at(ix + 1) == "(" && !NO_METHODS.contains(&name) => {
            let close = r.close(ix + 1);
            let owner = (r.before(ix) == "::" && ix >= 2).then(|| r.at(ix - 2));
            let has_type = ix > 0
                && (r.is_word(ix - 1) || matches!(r.before(ix), "*" | "&" | ">" | "::" | "~"));
            let mut at = close + 1;
            while at < r.words.len() && !matches!(r.at(at), "{" | ";" | "}" | "=" | ",") {
                // The fields a constructor sets: `: a(b), c{d}`.
                if r.at(at) == ":" {
                    at = find(r, at, &["{", ";"]);
                    while r.is_word(at - 1) && r.at(at) == "{" && r.at(r.close(at) + 1) != "}" {
                        let next = r.close(at) + 1;
                        if !matches!(r.at(next), "," | "{") {
                            break;
                        }
                        at = find(r, next, &["{", ";"]);
                    }
                    break;
                }
                at += 1;
            }
            let has_body = r.at(at) == "{";
            let is_class = r.around() == Around::Class;
            if !has_type || !has_body && !is_class && r.at(at) != ";" {
                return None;
            }
            let kind = if is_class || owner.is_some() {
                Kind::Method
            } else {
                Kind::Function
            };
            let from = statement_begin(r, ix);
            let returns = r.type_in(from, ix.saturating_sub(owner.map_or(0, |_| 2)));
            let function = r.define(name, kind, ix);
            let function_ = &mut r.out.definitions[function];
            function_.returns = returns;
            if let Some(owner) = owner {
                function_.owner = Some(owner.into());
            }
            if has_body {
                r.expect_body(Around::Function, None, Some(function));
            }
            Some(at)
        }
        name if r.is_in_class()
            && matches!(r.at(ix + 1), ";" | "=" | "[" | ",")
            && ix > 0
            && (r.is_word(ix - 1) || matches!(r.before(ix), "*" | "&" | ">" | ","))
            && r.around() == Around::Class =>
        {
            let from = statement_begin(r, ix);
            let returns = r.type_in(from, ix);
            let field = r.define(name, Kind::Property, ix);
            r.out.definitions[field].returns = returns;
            None
        }
        name if r.around() == Around::Enum
            && r.is_direct()
            && matches!(r.before(ix), "{" | ",") =>
        {
            r.define(name, Kind::Constant, ix);
            None
        }
        _ => None,
    }
}
