use crate::{
    Kind, Outline,
    lexer::Token,
    reader::{Around, Reader, named_type},
};

pub fn read(mut r: Reader) -> Outline {
    let mut ix = 0;
    while ix < r.words.len() {
        ix = match statement(&mut r, ix) {
            Some(next) => next.max(ix + 1),
            None => {
                r.step(ix);
                ix + 1
            }
        };
    }
    r.out
}

fn statement(r: &mut Reader, ix: usize) -> Option<usize> {
    if r.is(ix, Token::Variable) {
        // A property: `private ?User $user = null;`
        if r.is_in_class() {
            let mut from = ix;
            while from > 0 && !matches!(r.at(from - 1), ";" | "{" | "}" | "]") {
                from -= 1;
            }
            let returns = r.type_in(from, ix);
            property(r, ix, returns);
        }
        return None;
    }
    if !r.is_word(ix) || matches!(r.before(ix), "->" | "?->" | "::") {
        return None;
    }
    match r.at(ix) {
        "namespace" if r.is_word(ix + 1) => {
            r.out.namespace = r.at(ix + 1).trim_matches('\\').into();
            Some(ix + 2)
        }
        "use" if r.at(ix + 1) != "(" => {
            if r.is_in_class() {
                let end = (ix..r.words.len()).find(|at| matches!(r.at(*at), ";" | "{"))?;
                let traits = r.types_in(ix + 1, end);
                let class = r.top().and_then(|frame| frame.definition);
                if let Some(class) = class.and_then(|ix| r.out.definitions.get_mut(ix)) {
                    let all = class.supers.iter().cloned().chain(traits);
                    class.supers = all.collect();
                }
                // `{ a as b; }` after it is no code.
                Some(if r.at(end) == "{" {
                    r.close(end) + 1
                } else {
                    end
                })
            } else {
                imports(r, ix + 1)
            }
        }
        word @ ("class" | "interface" | "trait" | "enum") => {
            if r.before(ix) == "new" {
                r.expect_body(Around::Class, None, None);
                return None;
            }
            if !r.is_word(ix + 1) || r.at(ix + 1).contains('\\') {
                return None;
            }
            let name = r.at(ix + 1);
            let kind = match word {
                "interface" => Kind::Interface,
                "trait" => Kind::Trait,
                "enum" => Kind::Enum,
                _ => Kind::Class,
            };
            let body = (ix..r.words.len()).find(|at| r.at(*at) == "{")?;
            let class = r.define(name, kind, ix + 1);
            // `enum Suit: string` names no class.
            let first = (ix + 2..body).find(|at| matches!(r.at(*at), "extends" | "implements"));
            r.out.definitions[class].supers = first
                .map(|first| r.types_in(first, body).into())
                .unwrap_or_default();
            r.out.definitions[class].owner = None;
            let around = if kind == Kind::Enum {
                Around::Enum
            } else {
                Around::Class
            };
            r.expect_body(around, Some(name), Some(class));
            documented_members(r, ix, name);
            Some(body)
        }
        "function" => {
            let at = if r.at(ix + 1) == "&" { ix + 2 } else { ix + 1 };
            if !r.is_word(at) || r.at(at + 1) != "(" {
                r.expect_body(Around::Function, None, None);
                return None;
            }
            let name = r.at(at);
            let is_method = r.is_in_class();
            let kind = if is_method {
                Kind::Method
            } else {
                Kind::Function
            };
            let function = r.define(name, kind, at);
            let close = r.close(at + 1);
            if is_method && name == "__construct" {
                promoted(r, at + 2, close);
            }
            let line = r.line(ix);
            let end = (close..r.words.len()).find(|at| matches!(r.at(*at), "{" | ";"));
            let returns = r
                .type_in(close + 1, end.unwrap_or(close))
                .or_else(|| r.documented(line, "@return"));
            r.out.definitions[function].returns = returns;
            r.expect_body(Around::Function, None, Some(function));
            Some(close + 1)
        }
        "const" => {
            // `const string A = 1, B = 2;`
            let end = (ix..r.words.len()).find(|at| r.at(*at) == ";")?;
            let mut at = ix + 1;
            while at < end {
                if r.is_word(at) && r.at(at + 1) == "=" {
                    r.define(r.at(at), Kind::Constant, at);
                    while at < end && r.at(at) != "," {
                        at = if matches!(r.at(at), "(" | "[") {
                            r.close(at)
                        } else {
                            at + 1
                        };
                    }
                }
                at += 1;
            }
            Some(end)
        }
        "case" if r.around() == Around::Enum && r.is_direct() && r.is_word(ix + 1) => {
            r.define(r.at(ix + 1), Kind::Constant, ix + 1);
            Some(ix + 2)
        }
        "define" if r.at(ix + 1) == "(" && r.is(ix + 2, Token::Text) => {
            let name = r.at(ix + 2).trim_matches(['"', '\'']);
            let constant = r.define(name, Kind::Constant, ix + 2);
            r.out.definitions[constant].is_hidden = false;
            None
        }
        _ => None,
    }
}

fn property(r: &mut Reader, ix: usize, returns: Option<Box<str>>) {
    let returns = returns.or_else(|| r.documented(r.line(ix), "@var"));
    let name = r.at(ix).trim_start_matches('$');
    let property = r.define(name, Kind::Property, ix);
    r.out.definitions[property].returns = returns;
}

/// `__construct(private User $user)` also makes a property.
fn promoted(r: &mut Reader, from: usize, to: usize) {
    let mut begin = from;
    for ix in from..to {
        if r.at(ix) == "," {
            begin = ix + 1;
        }
        let is_promoted = (begin..ix)
            .any(|at| matches!(r.at(at), "private" | "protected" | "public" | "readonly"));
        if r.is(ix, Token::Variable) && is_promoted && r.at(ix + 1) != "->" {
            let returns = r.type_in(begin, ix);
            property(r, ix, returns);
        }
    }
}

/// `use A\B, C\D as E;`, `use A\{B, C as D};` and `use function A\b;`
fn imports(r: &mut Reader, from: usize) -> Option<usize> {
    let end = (from..r.words.len()).find(|at| r.at(*at) == ";")?;
    let mut at = from;
    let mut group = String::new();
    while at < end {
        let word = r.at(at);
        if matches!(word, "function" | "const") || !r.is_word(at) {
            if word == "}" {
                group.clear();
            }
            at += 1;
            continue;
        }
        if r.at(at + 1) == "{" {
            word.trim_matches('\\').clone_into(&mut group);
            at += 2;
            continue;
        }
        let full = if group.is_empty() {
            word.trim_matches('\\').to_owned()
        } else {
            format!("{group}\\{}", word.trim_matches('\\'))
        };
        let last = full.rsplit('\\').next().unwrap_or(&full);
        let alias = if r.at(at + 1) == "as" {
            at += 2;
            r.at(at)
        } else {
            last
        };
        r.import(alias, &full, None);
        at += 1;
    }
    Some(end)
}

/// `@property User $owner` and `@method static User find()` above a class.
fn documented_members(r: &mut Reader, class: usize, owner: &str) {
    let line = r.line(class);
    let next = r.comments.partition_point(|one| one.line < line);
    let Some(comment) = next
        .checked_sub(1)
        .and_then(|ix| r.comments.get(ix))
        .copied()
    else {
        return;
    };
    let Some(text) = r.comment_above(line) else {
        return;
    };
    for (line, text) in (comment.line..).zip(text.lines()) {
        let text = text.trim_start_matches([' ', '*', '\t', '/']);
        let (kind, about) = if let Some(about) = text.strip_prefix("@property") {
            (Kind::Property, about)
        } else if let Some(about) = text.strip_prefix("@method") {
            (Kind::Method, about)
        } else {
            continue;
        };
        // `@property-read` is a property, too.
        let about = about
            .trim_start_matches("-read")
            .trim_start_matches("-write");
        let name = if kind == Kind::Method {
            about
                .split('(')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .last()
        } else {
            about.split_whitespace().find(|word| word.starts_with('$'))
        };
        let Some(name) = name.map(|name| name.trim_start_matches('$')) else {
            continue;
        };
        let returns = about
            .split_whitespace()
            .find(|word| *word != "static" && !word.starts_with('$') && !word.starts_with(name))
            .and_then(named_type);
        let member = r.define(name, kind, class);
        let member = &mut r.out.definitions[member];
        (member.line, member.end) = (line, line);
        member.owner = Some(owner.into());
        member.returns = returns;
    }
}
