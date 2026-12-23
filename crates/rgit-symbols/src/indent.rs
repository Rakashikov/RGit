//! Python and Ruby. In both a body is indented, which says where it ends.

use crate::{
    Family, Kind, Outline,
    reader::{Around, Frame, Reader},
};

pub fn read(mut r: Reader) -> Outline {
    let is_python = r.out.family == Family::Python;
    // The indentation of every open definition.
    let mut open: Vec<usize> = Vec::new();
    let mut ix = 0;
    while ix < r.words.len() {
        if r.begins_line(ix) && r.round == 0 {
            let indent = column(&r, ix);
            while open.last().is_some_and(|last| indent <= *last) {
                open.pop();
                if let Some(frame) = r.frames.pop() {
                    let line = if is_python {
                        r.line(ix.saturating_sub(1))
                    } else {
                        r.line(ix)
                    };
                    r.end(&frame, line);
                }
            }
        }
        let frame = if is_python {
            python(&mut r, ix)
        } else {
            ruby(&mut r, ix)
        };
        if let Some(frame) = frame {
            open.push(column(&r, first_of_line(&r, ix)));
            r.frames.push(frame);
        }
        match r.at(ix) {
            "(" | "[" | "{" => r.round += 1,
            ")" | "]" | "}" => r.round = r.round.saturating_sub(1),
            _ => {}
        }
        ix += 1;
    }
    let last = r.line(r.words.len());
    while let Some(frame) = r.frames.pop() {
        r.end(&frame, last);
    }
    r.out
}

fn first_of_line(r: &Reader, ix: usize) -> usize {
    let mut at = ix;
    while !r.begins_line(at) {
        at -= 1;
    }
    at
}

fn column(r: &Reader, ix: usize) -> usize {
    let start = r.words.get(ix).map_or(0, |word| word.start);
    let line = r.text[..start].rfind('\n').map_or(0, |end| end + 1);
    start - line
}

fn body(around: Around, owner: Option<&str>, definition: usize) -> Frame {
    Frame {
        owner: owner.map(Into::into),
        definition: Some(definition),
        ..Frame::new(around)
    }
}

fn python(r: &mut Reader, ix: usize) -> Option<Frame> {
    if !r.is_word(ix) || r.round > 0 || matches!(r.before(ix), ".") {
        return None;
    }
    let name = r.at(ix + 1);
    match r.at(ix) {
        "class" if r.is_word(ix + 1) => {
            let class = r.define(name, Kind::Class, ix + 1);
            r.out.definitions[class].owner = None;
            if r.at(ix + 2) == "(" {
                r.out.definitions[class].supers = r.types_in(ix + 3, r.close(ix + 2)).into();
            }
            Some(body(Around::Class, Some(name), class))
        }
        "def" if r.is_word(ix + 1) => {
            let is_method = r.around() == Around::Class;
            let kind = if is_method {
                Kind::Method
            } else {
                Kind::Function
            };
            let function = r.define(name, kind, ix + 1);
            let close = r.close(ix + 2);
            if r.at(close + 1) == "->" {
                let end = (close + 2..close + 40).find(|at| r.at(*at) == ":");
                let written = end.and_then(|end| r.type_in(close + 2, end));
                r.out.definitions[function].returns = written;
            }
            Some(body(Around::Function, None, function))
        }
        "import" if r.begins_line(ix) => {
            let line = r.line(ix);
            let mut at = ix + 1;
            while r.is_word(at) && r.line(at) == line {
                let first = at;
                let mut full = r.at(at).to_owned();
                while r.at(at + 1) == "." {
                    full = format!("{full}.{}", r.at(at + 2));
                    at += 2;
                }
                if r.at(at + 1) == "as" {
                    r.import(r.at(at + 2), &full, None);
                    at += 2;
                } else {
                    r.import(r.at(first), r.at(first), None);
                }
                at += 2;
            }
            None
        }
        "from" if r.begins_line(ix) => {
            let import = (ix + 1..ix + 40).find(|at| r.at(*at) == "import")?;
            let from: String = (ix + 1..import).map(|at| r.at(at)).collect();
            let mut at = import + 1;
            let line = r.line(import);
            let close = if r.at(at) == "(" { r.close(at) } else { 0 };
            while at < r.words.len() && (at < close || close == 0 && r.line(at) == line) {
                if r.at(at) == "*" {
                    r.import("*", &from, None);
                } else if r.is_word(at) {
                    let name = r.at(at);
                    if r.at(at + 1) == "as" {
                        at += 2;
                    }
                    r.import(r.at(at), &from, Some(name));
                }
                at += 1;
            }
            None
        }
        // `self.name = value` in a method.
        "self" if r.begins_line(ix) && r.at(ix + 1) == "." && r.is_word(ix + 2) => {
            if !matches!(r.at(ix + 3), "=" | ":") || r.at(ix + 4) == "=" {
                return None;
            }
            let name = r.at(ix + 2);
            let owner = r.owner();
            let mut known = r.out.definitions.iter();
            if known.any(|one| *one.name == *name && one.owner == owner) {
                return None;
            }
            let returns = value_type(r, ix + 3);
            let field = r.define(name, Kind::Property, ix + 2);
            r.out.definitions[field].returns = returns;
            None
        }
        name if r.begins_line(ix) && matches!(r.at(ix + 1), "=" | ":") && !r.is_hidden() => {
            if r.at(ix + 2) == "=" || matches!(name, "else" | "try" | "finally") {
                return None;
            }
            let kind = if r.around() == Around::Class {
                Kind::Property
            } else {
                Kind::Constant
            };
            let returns = value_type(r, ix + 1);
            let field = r.define(name, kind, ix);
            r.out.definitions[field].returns = returns;
            None
        }
        _ => None,
    }
}

/// From `: Type` or `= Type(…)`.
fn value_type(r: &Reader, ix: usize) -> Option<Box<str>> {
    let line = r.line(ix);
    let end = (ix..r.words.len()).find(|at| r.line(*at) != line);
    let end = end.unwrap_or(r.words.len());
    if r.at(ix) == ":" {
        let end = (ix..end).find(|at| r.at(*at) == "=").unwrap_or(end);
        return r.type_in(ix + 1, end);
    }
    let found = r.type_in(ix + 1, end)?;
    let last = found.rsplit('.').next().unwrap_or(&found);
    (r.is_word(ix + 1) && last.starts_with(char::is_uppercase)).then_some(found)
}

fn ruby(r: &mut Reader, ix: usize) -> Option<Frame> {
    if !r.is_word(ix) || matches!(r.before(ix), "." | "::") {
        return None;
    }
    // `App::Models::User` counts by its last name.
    let last_of = |r: &Reader, mut at: usize| {
        while r.at(at + 1) == "::" {
            at += 2;
        }
        at
    };
    match r.at(ix) {
        word @ ("class" | "module") if r.begins_line(ix) && r.is_word(ix + 1) => {
            let at = last_of(r, ix + 1);
            let name = r.at(at);
            let kind = if word == "class" {
                Kind::Class
            } else {
                Kind::Module
            };
            let class = r.define(name, kind, at);
            r.out.definitions[class].owner = None;
            if r.at(at + 1) == "<" {
                let to = last_of(r, at + 2) + 1;
                r.out.definitions[class].supers = r.types_in(at + 2, to).into();
            }
            Some(body(Around::Class, Some(name), class))
        }
        "def" => {
            let at = if r.at(ix + 1) == "self" {
                ix + 3
            } else {
                ix + 1
            };
            let is_method = r.owner().is_some();
            let kind = if is_method {
                Kind::Method
            } else {
                Kind::Function
            };
            let function = r.define(r.at(at), kind, at);
            r.out.definitions[function].is_hidden = false;
            Some(body(Around::Function, None, function))
        }
        "attr_accessor" | "attr_reader" | "attr_writer" => {
            let line = r.line(ix);
            for at in ix + 1..r.words.len() {
                if r.line(at) != line {
                    break;
                }
                if r.is_word(at) {
                    r.define(r.at(at), Kind::Property, at);
                }
            }
            None
        }
        "include" | "extend" | "prepend" if r.begins_line(ix) && r.is_word(ix + 1) => {
            let name = r.at(last_of(r, ix + 1)).into();
            let class = r.top().and_then(|frame| frame.definition);
            if let Some(class) = class.and_then(|ix| r.out.definitions.get_mut(ix)) {
                let all = class.supers.iter().cloned().chain([name]);
                class.supers = all.collect();
            }
            None
        }
        name if r.begins_line(ix)
            && r.at(ix + 1) == "="
            && r.at(ix + 2) != "="
            && name.starts_with(char::is_uppercase) =>
        {
            r.define(name, Kind::Constant, ix);
            None
        }
        _ => None,
    }
}
