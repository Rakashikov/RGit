//! Under which name and address commits are made: one for work, one for everything else.

use std::path::Path;

use gpui_kit::{
    App, SharedString, Styled as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        menu::{DropdownMenu as _, PopupMenuItem},
    },
    prelude::FluentBuilder as _,
};
use rgit_core::{Identity, Operation};
use serde::{Deserialize, Serialize};

use crate::{
    actions::Perform,
    controls,
    dialogs::{self, Field, Questions},
    session, settings, theme,
};

/// A name to commit under, and the repositories it is for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    pub name: String,
    pub email: String,
    /// Beginnings of remote addresses like `github.com/work`, or folders.
    pub places: Vec<String>,
}

impl Person {
    pub fn set(&self) -> Operation {
        Operation::SetAuthor {
            name: self.name.clone(),
            email: self.email.clone(),
        }
    }

    /// Two addresses that differ in capitals reach the same mailbox.
    pub fn is(&self, identity: &Identity) -> bool {
        let email = identity.email.as_deref().unwrap_or_default();
        email.eq_ignore_ascii_case(&self.email)
    }
}

/// `https://ada@GitHub.com:443/Work/engine.git` and `git@github.com:work/engine` are one place.
fn place(address: &str) -> String {
    let address = address.trim().replace('\\', "/").to_lowercase();
    let (is_url, rest) = match address.split_once("://") {
        Some((_, rest)) => (true, rest),
        None => (false, &*address),
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let whole = match host.split_once(':') {
        // The drive of a folder.
        Some((drive, "")) if drive.len() == 1 => format!("{drive}:/{path}"),
        Some((host, _)) if is_url => format!("{host}/{path}"),
        // The way of SSH: what follows is already the path.
        Some((host, first)) => format!("{host}/{first}/{path}"),
        None => format!("{host}/{path}"),
    };
    let whole = whole.trim_end_matches('/');
    whole.strip_suffix(".git").unwrap_or(whole).to_owned()
}

/// Who is meant to commit in a repository. The most precise place wins.
pub fn fitting<'a>(
    people: &'a [Person],
    remotes: &[(String, String)],
    folder: &Path,
) -> Option<&'a Person> {
    let folder = folder.to_string_lossy();
    let mut here: Vec<_> = remotes.iter().map(|(_, address)| place(address)).collect();
    here.push(place(&folder));
    let fits = |wanted: &str| {
        here.iter().any(|here| {
            let rest = here.strip_prefix(wanted);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    };
    let places = people.iter().flat_map(|person| {
        let places = person.places.iter().map(|one| place(one));
        places.map(move |place| (place, person))
    });
    let fitting = places.filter(|(place, _)| !place.is_empty() && fits(place));
    // Of two that are equally precise the first one counts.
    let best = fitting.reduce(|best, one| {
        if one.0.len() > best.0.len() {
            one
        } else {
            best
        }
    });
    best.map(|(_, person)| person)
}

/// Whose place this is, when somebody else would commit here now.
pub fn expected(
    identity: &Identity,
    remotes: &[(String, String)],
    folder: &Path,
    cx: &App,
) -> Option<Person> {
    let person = fitting(&session::session(cx).people, remotes, folder)?;
    (!person.is(identity)).then(|| person.clone())
}

/// The author of the next commit, and a menu to choose another one.
pub fn chip(
    identity: &Identity,
    remotes: &[(String, String)],
    folder: &Path,
    is_busy: bool,
    cx: &App,
) -> impl gpui_kit::IntoElement + use<> {
    let expected = expected(identity, remotes, folder, cx);
    let label: SharedString = match (&identity.name, &identity.email) {
        (Some(name), Some(_)) => name.clone().into(),
        _ => "Who are you?".into(),
    };
    let email = identity.email.clone().unwrap_or_default();
    let hint = match &expected {
        Some(person) => format!(
            "Commits here usually come from {}, not {email}",
            person.email
        ),
        None if identity.email.is_none() => "Git needs a name and an address to commit".into(),
        None => format!("Commits here come from {email}"),
    };
    let is_wrong = expected.is_some() || identity.name.is_none() || identity.email.is_none();
    let colors = cx.theme();
    let color = if is_wrong {
        colors.warning
    } else {
        colors.muted_foreground
    };
    let people = session::session(cx).people.clone();
    // What to fill in for the next person: everything of the same owner.
    let owner = remotes.first().and_then(|(_, address)| {
        let place = place(address);
        place.rsplit_once('/').map(|(owner, _)| owner.to_owned())
    });
    let identity = identity.clone();
    controls::tool("author")
        .h(theme::FILTER_HEIGHT)
        .px_1p5()
        .max_w(theme::AUTHOR_CHIP_WIDTH)
        .small()
        .disabled(is_busy)
        .icon(if is_wrong {
            IconName::TriangleAlert
        } else {
            IconName::CircleUser
        })
        .label(label)
        .text_color(color)
        .tooltip(hint)
        .dropdown_menu(move |menu, _, _| {
            let mut menu = menu;
            for person in &people {
                let set = Perform(person.set());
                let text = format!("{}, {}", person.name, person.email);
                let item = PopupMenuItem::new(text).checked(person.is(&identity));
                menu = menu.item(item.on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(set.clone()), cx);
                }));
            }
            let usual = Perform(Operation::UnsetAuthor {
                name: identity.has_own_name,
                email: identity.has_own_email,
            });
            let (owner, now) = (owner.clone(), identity.clone());
            menu.when(!people.is_empty(), |menu| menu.separator())
                .when(identity.is_own(), |menu| {
                    let item = PopupMenuItem::new("As Everywhere on This Computer");
                    menu.item(item.on_click(move |_, window, cx| {
                        window.dispatch_action(Box::new(usual.clone()), cx);
                    }))
                })
                .item(
                    PopupMenuItem::new("Another Author…").on_click(move |_, window, cx| {
                        // The first one is most likely who commits already.
                        let is_first = session::session(cx).people.is_empty();
                        let known = Person {
                            name: now.name.clone().unwrap_or_default(),
                            email: is_first
                                .then(|| now.email.clone())
                                .flatten()
                                .unwrap_or_default(),
                            places: owner.clone().into_iter().collect(),
                        };
                        ask(known, None, true, window, cx);
                    }),
                )
                .item(
                    PopupMenuItem::new("Manage Authors…").on_click(|_, window, cx| {
                        settings::open_authors(window, cx);
                    }),
                )
        })
}

/// A form for a person. `at` is its place in the list, for one that is there already.
pub fn ask(person: Person, at: Option<usize>, uses_it: bool, window: &mut Window, cx: &mut App) {
    let fields = vec![
        Field::new("Name", "Ada Lovelace", person.name),
        Field::new("Email", "ada@example.com", person.email),
        Field::new(
            "Used for",
            "Optional: github.com/work, git.example.com, C:/work",
            person.places.join(", "),
        ),
    ];
    let (title, verb) = match (at, uses_it) {
        (Some(_), _) => ("Edit author", "Save"),
        (None, true) => ("Another author", "Use for this repository"),
        (None, false) => ("Another author", "Add"),
    };
    let questions = Questions {
        fields,
        ..Questions::default()
    };
    let submit = move |answers: &dialogs::Answers, window: &mut Window, cx: &mut App| {
        let person = Person {
            name: answers.required(0, "Enter a name.")?,
            email: answers.required(1, "Enter an email address.")?,
            places: answers
                .text(2)
                .split(',')
                .map(|place| place.trim().to_owned())
                .filter(|place| !place.is_empty())
                .collect(),
        };
        if person.name.starts_with('-') || person.name.contains(['<', '>']) {
            return Err("A name has no < or >, and does not begin with a dash.".into());
        }
        let email = &person.email;
        if !email.contains('@') || email.contains(['<', '>', ' ']) || email.starts_with('-') {
            return Err("This is not an email address.".into());
        }
        let set = person.set();
        session::update(cx, |session| {
            let same = |one: &Person| one.email.eq_ignore_ascii_case(&person.email);
            let at = at.or_else(|| session.people.iter().position(same));
            match at.and_then(|at| session.people.get_mut(at)) {
                Some(old) => *old = person,
                None => session.people.push(person),
            }
        });
        if uses_it {
            window.dispatch_action(Box::new(Perform(set)), cx);
        }
        Ok(())
    };
    dialogs::ask(title, verb, questions, submit, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(email: &str, places: &[&str]) -> Person {
        Person {
            name: "Ada".into(),
            email: email.into(),
            places: places.iter().map(|&place| place.into()).collect(),
        }
    }

    #[test]
    fn one_place_has_many_spellings() {
        for address in [
            "https://github.com/Work/engine.git",
            "https://ada:x@github.com:443/work/engine/",
            "git@github.com:work/engine.git",
            "ssh://git@github.com:22/work/engine",
            "github.com/work/engine",
        ] {
            assert_eq!(place(address), "github.com/work/engine", "{address}");
        }
        assert_eq!(place(r"C:\Work\engine"), "c:/work/engine");
        assert_eq!(place("/home/ada"), "/home/ada");
    }

    #[test]
    fn the_most_precise_place_wins() {
        let people = [
            person("home", &["github.com"]),
            person("work", &["github.com/work", "C:\\work"]),
        ];
        let who = |address: &str, folder: &str| {
            let remotes = [("origin".to_owned(), address.to_owned())];
            fitting(&people, &remotes, Path::new(folder)).map(|person| person.email.clone())
        };
        assert_eq!(who("git@github.com:work/a", "/x").as_deref(), Some("work"));
        assert_eq!(
            who("git@github.com:workshop/a", "/x").as_deref(),
            Some("home")
        );
        assert_eq!(
            who("https://gitlab.com/a/b", "C:/Work/b").as_deref(),
            Some("work")
        );
        assert_eq!(who("https://gitlab.com/a/b", "/x"), None);
    }
}
