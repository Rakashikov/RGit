//! Finds definitions by a part of their name, the way people type it.

use std::ops::Range;

use crate::{
    Hit, Symbols,
    symbols::{Id, WHOLE},
};

/// How well a name fits. Less is better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    Same,
    SameLetters,
    Begins,
    /// `UC` and `UserCon` in `UserController`.
    Humps,
    /// `uc` for `UC`: somebody who types capital letters means them.
    OtherCase,
    /// At the beginning of a word in the name.
    Word,
    Inside,
}

/// Whether `ix` begins a word in a name: `User|Card`, `user|_card`, `HTTP|Server`.
fn begins_word(name: &[char], ix: usize) -> bool {
    let Some(before) = ix.checked_sub(1).and_then(|ix| name.get(ix)) else {
        return true;
    };
    let (Some(one), next) = (name.get(ix), name.get(ix + 1)) else {
        return false;
    };
    one.is_alphanumeric() && !before.is_alphanumeric()
        || one.is_uppercase()
            && (!before.is_uppercase() || next.is_some_and(|next| next.is_lowercase()))
}

fn is_same(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// The letters of `name` that `wanted` is made of, when it goes on in a word or begins the next
/// one with every letter.
fn humps(name: &[char], wanted: &[char]) -> Option<Vec<usize>> {
    // For every letter of `wanted` the places where it can stand, given the letters before it.
    let mut places: Vec<Vec<usize>> = Vec::with_capacity(wanted.len());
    for (step, letter) in wanted.iter().enumerate() {
        let before = step.checked_sub(1).and_then(|step| places.get(step));
        let can_stand = |ix: &usize| {
            is_same(name[*ix], *letter)
                && match before {
                    None => begins_word(name, *ix),
                    Some(before) => {
                        ix.checked_sub(1).is_some_and(|ix| before.contains(&ix))
                            || begins_word(name, *ix) && before.iter().any(|one| one < ix)
                    }
                }
        };
        let found: Vec<_> = (0..name.len()).filter(can_stand).collect();
        if found.is_empty() {
            return None;
        }
        places.push(found);
    }
    // Back from the end, with as few gaps as there can be.
    let mut path = vec![*places.last()?.first()?];
    for before in places.iter().rev().skip(1) {
        let next = *path.last()?;
        let beside = next.checked_sub(1).filter(|ix| before.contains(ix));
        let other = || before.iter().rev().find(|ix| **ix < next).copied();
        path.push(match beside {
            Some(ix) => ix,
            None => other()?,
        });
    }
    path.reverse();
    Some(path)
}

/// How `wanted` fits a name, and which letters it is.
fn fit(name: &str, wanted: &[char]) -> Option<(Fit, Vec<Range<usize>>)> {
    let letters: Vec<_> = name.chars().collect();
    let has_case = wanted.iter().any(|letter| letter.is_uppercase());
    let at = |from: usize| {
        let part = letters.get(from..from + wanted.len())?;
        let mut pairs = part.iter().zip(wanted);
        pairs.all(|(a, b)| is_same(*a, *b)).then_some(from)
    };
    let places = || (0..=letters.len().saturating_sub(wanted.len())).filter_map(at);
    let row = |from: usize| (from..from + wanted.len()).collect::<Vec<_>>();
    let is_meant = !has_case || letters.starts_with(wanted);
    let (fit, places) = if at(0).is_some() && is_meant {
        let fit = match letters == wanted {
            true => Fit::Same,
            false if letters.len() == wanted.len() => Fit::SameLetters,
            false => Fit::Begins,
        };
        (fit, row(0))
    } else if let Some(places) = humps(&letters, wanted).filter(|places| {
        // `UC` is `ucfirst` as well, but only by its letters.
        has_case
            && places
                .iter()
                .zip(wanted)
                .all(|(ix, letter)| letters.get(*ix) == Some(letter))
    }) {
        (Fit::Humps, places)
    } else if at(0).is_some() {
        (Fit::OtherCase, row(0))
    } else if let Some(from) = places().find(|from| begins_word(&letters, *from)) {
        (Fit::Word, row(from))
    } else if let Some(places) = humps(&letters, wanted) {
        (Fit::Humps, places)
    } else {
        // One or two letters are somewhere in every name.
        let from = places().next().filter(|_| wanted.len() > 2)?;
        (Fit::Inside, row(from))
    };
    let starts: Vec<_> = name.char_indices().map(|(at, _)| at).collect();
    let mut marks: Vec<Range<usize>> = Vec::new();
    for ix in places {
        let from = *starts.get(ix)?;
        let to = starts.get(ix + 1).copied().unwrap_or(name.len());
        match marks.last_mut().filter(|last| last.end == from) {
            Some(last) => last.end = to,
            None => marks.push(from..to),
        }
    }
    Some((fit, marks))
}

impl Symbols {
    /// The definitions whose name fits `text`, the best ones first, and which letters of the name
    /// that are. What stands before a `.`, `::` or `\` is the class or a part of the path.
    pub fn search(&self, text: &str, limit: usize) -> Vec<(Hit, Vec<Range<usize>>)> {
        let mut parts = text.split(['.', ':', '\\', '/', '#']).map(str::trim);
        let wanted = parts.next_back().unwrap_or_default();
        let wanted: Vec<_> = wanted.trim_start_matches('$').chars().collect();
        let owner = parts.rfind(|part| !part.is_empty()).map(str::to_lowercase);
        if wanted.is_empty() || wanted.iter().any(|letter| letter.is_whitespace()) {
            return Vec::new();
        }
        let mut found = Vec::new();
        for id in self.ids() {
            let Some((path, _)) = self.file(id.file) else {
                continue;
            };
            let one = self.definition(id);
            let whole;
            let name = if let Some(one) = one {
                &*one.name
            } else {
                whole = Self::whole(path);
                &*whole.name
            };
            let Some((fit, marks)) = fit(name.trim_start_matches('$'), &wanted) else {
                continue;
            };
            if let Some(owner) = &owner {
                let has = |text: &str| text.to_lowercase().contains(owner);
                let of = one.and_then(|one| one.owner.as_deref());
                if !of.is_some_and(has) && !has(path) {
                    continue;
                }
            }
            let is_type = one.is_none_or(|one| one.kind.is_type());
            let rank = (fit, !is_type, name.len(), path.len());
            found.push((rank, id, marks));
        }
        // Thousands of names begin with `get`. Only the first ones have to be in order.
        found.sort_unstable_by_key(|one| (one.0, one.1));
        found.truncate(limit);
        let hits = found.into_iter().filter_map(|(_, id, marks)| {
            let hit = self.hit(id)?;
            // Variables of PHP have a sign that nobody types.
            let sign = usize::from(hit.name.starts_with('$'));
            let marks = marks.into_iter();
            let marks = marks.map(|mark| mark.start + sign..mark.end + sign);
            Some((hit, marks.collect()))
        });
        hits.collect()
    }

    fn hit(&self, id: Id) -> Option<Hit> {
        let (path, _) = self.file(id.file)?;
        if id.place == WHOLE {
            return Some(Self::whole(path));
        }
        let one = self.definition(id)?;
        Some(Hit {
            path: path.clone(),
            line: one.line,
            name: one.name.clone(),
            kind: one.kind,
            owner: one.owner.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name with its marked letters in brackets.
    fn shown(name: &str, wanted: &str) -> Option<(Fit, String)> {
        let wanted: Vec<_> = wanted.chars().collect();
        let (fit, marks) = fit(name, &wanted)?;
        let mut text = name.to_owned();
        for mark in marks.iter().rev() {
            text.insert(mark.end, ']');
            text.insert(mark.start, '[');
        }
        Some((fit, text))
    }

    #[test]
    fn names_are_found_the_way_they_are_typed() {
        for (name, wanted, fit, text) in [
            ("User", "User", Fit::Same, "[User]"),
            ("User", "user", Fit::SameLetters, "[User]"),
            ("UserController", "user", Fit::Begins, "[User]Controller"),
            ("UserController", "UC", Fit::Humps, "[U]ser[C]ontroller"),
            ("ucfirst", "UC", Fit::OtherCase, "[uc]first"),
            ("UserController", "uscon", Fit::Humps, "[Us]er[Con]troller"),
            ("UserController", "contr", Fit::Word, "User[Contr]oller"),
            ("HTTPServer", "server", Fit::Word, "HTTP[Server]"),
            ("read_ahead", "ra", Fit::Humps, "[r]ead_[a]head"),
            ("UserController", "troll", Fit::Inside, "UserCon[troll]er"),
            ("ПутьФайла", "ПФ", Fit::Humps, "[П]уть[Ф]айла"),
        ] {
            let expected = Some((fit, text.to_owned()));
            assert_eq!(shown(name, wanted), expected, "{wanted} in {name}");
        }
        assert_eq!(shown("UserController", "xy"), None);
        assert_eq!(shown("UserController", "se"), None, "two letters inside");
        assert_eq!(shown("User", "UserController"), None);
    }
}
