//! Help with the message of a commit: its length, the issue, those who have helped, templates.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Entity, IntoElement, ParentElement as _, SharedString, Styled as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{InputState, TextareaState},
        menu::{DropdownMenu as _, PopupMenuItem},
    },
    div,
    prelude::FluentBuilder as _,
};
use rgit_core::Colleague;
use serde::{Deserialize, Serialize};

use crate::{controls, session, theme};

/// Longer titles are cut in many lists.
const GOOD: usize = 50;
/// And longer ones than this in nearly all of them.
const LONG: usize = 72;
/// More people than this are not offered.
const PEOPLE: usize = 15;
/// More templates are not kept.
const TEMPLATES: usize = 20;

/// Where the issue goes that the branch is named after.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IssuePlace {
    #[default]
    Before,
    After,
    /// In a line of its own at the end of the description.
    Below,
    Nowhere,
}

/// The two fields of a message.
#[derive(Clone)]
pub struct Fields {
    pub subject: Entity<InputState>,
    pub body: Entity<TextareaState>,
}

impl Fields {
    fn texts(&self, cx: &App) -> (String, String) {
        let subject = self.subject.read(cx).value().to_string();
        (subject, self.body.read(cx).value().to_string())
    }

    fn write(&self, (subject, body): (String, String), window: &mut Window, cx: &mut App) {
        let (old_subject, old_body) = self.texts(cx);
        if subject != old_subject {
            self.subject
                .update(cx, |input, cx| input.set_value(subject, window, cx));
        }
        if body != old_body {
            self.body
                .update(cx, |input, cx| input.set_value(body, window, cx));
        }
    }
}

/// `Refs: ABC-1` and `Co-authored-by: Ada <ada@example.org>`.
fn is_trailer(line: &str) -> bool {
    line.split_once(": ").is_some_and(|(name, value)| {
        let is_letter = |letter: char| letter.is_ascii_alphanumeric() || letter == '-';
        !name.is_empty() && name.chars().all(is_letter) && !value.trim().is_empty()
    })
}

fn has_line(body: &str, line: &str) -> bool {
    body.lines()
        .any(|one| one.trim().eq_ignore_ascii_case(line))
}

/// Adds a line to the block that Git reads at the end of a message, or takes it out again.
fn toggle_trailer(body: &str, line: &str) -> String {
    if has_line(body, line) {
        let kept = body
            .lines()
            .filter(|one| !one.trim().eq_ignore_ascii_case(line));
        return kept.collect::<Vec<_>>().join("\n").trim_end().to_owned();
    }
    let body = body.trim_end();
    let last = body.rsplit("\n\n").next().unwrap_or_default();
    let gap = match body {
        "" => "",
        _ if last.lines().all(is_trailer) => "\n",
        _ => "\n\n",
    };
    format!("{body}{gap}{line}")
}

/// The issue as a word of its own: `ABC-1` is not in `ABC-12`.
fn names(text: &str, issue: &str) -> bool {
    text.match_indices(issue).any(|(at, _)| {
        let is_part = |letter: char| letter.is_alphanumeric();
        let before = text[..at].chars().next_back();
        let after = text[at + issue.len()..].chars().next();
        !before.is_some_and(is_part) && !after.is_some_and(is_part)
    })
}

/// Puts the issue into the message, or takes it out again when it stands where it was put.
fn toggle_issue(
    (subject, body): (String, String),
    issue: &str,
    place: IssuePlace,
) -> (String, String) {
    let line = format!("Refs: {issue}");
    let ending = format!(" ({issue})");
    if has_line(&body, &line) {
        return (subject, toggle_trailer(&body, &line));
    }
    if let Some(rest) = subject.strip_suffix(&ending) {
        return (rest.to_owned(), body);
    }
    if let Some(rest) = subject.strip_prefix(issue)
        && (rest.is_empty() || rest.starts_with([' ', ':']))
    {
        return (rest.trim_start_matches([' ', ':']).to_owned(), body);
    }
    if names(&subject, issue) || names(&body, issue) {
        return (subject, body);
    }
    match place {
        IssuePlace::Nowhere => (subject, body),
        IssuePlace::Below => (subject, toggle_trailer(&body, &line)),
        // Git takes a line that begins with # for a comment when the message is edited.
        IssuePlace::Before if !issue.starts_with('#') => (format!("{issue} {subject}"), body),
        _ => (format!("{}{ending}", subject.trim_end()), body),
    }
}

/// What was written already stays.
fn with_template((subject, body): (String, String), template: &str) -> (String, String) {
    let (first, rest) = template.split_once('\n').unwrap_or((template, ""));
    let rest = rest.trim();
    let subject = if first.is_empty() || subject.starts_with(first) {
        subject
    } else {
        format!("{first}{subject}")
    };
    let body = match body.trim_end() {
        "" => rest.to_owned(),
        body if rest.is_empty() || body.contains(rest) => body.to_owned(),
        body => format!("{body}\n\n{rest}"),
    };
    (subject, body)
}

/// Stands at the end of the title: the issue to add, and how long the title is when that matters.
pub fn suffix(id: &str, fields: &Fields, branch: Option<&str>, cx: &App) -> AnyElement {
    let colors = cx.theme();
    let (subject, body) = fields.texts(cx);
    let count = subject.trim().chars().count();
    let place = session::settings(cx).issue_place;
    let issue = branch
        .filter(|_| place != IssuePlace::Nowhere)
        .and_then(rgit_core::issue_of);
    let color = if count > LONG {
        colors.warning
    } else {
        colors.muted_foreground
    };
    h_flex()
        .flex_none()
        .gap_1()
        .when(count > GOOD, |row| {
            let hint = if count > LONG {
                "Too long: many lists cut a title after 72 letters. The rest fits below"
            } else {
                "A good title has up to 50 letters"
            };
            row.child(
                Button::new(SharedString::from(format!("length {id}")))
                    .text()
                    .xsmall()
                    .tooltip(hint)
                    .child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(color)
                            .child(count.to_string()),
                    ),
            )
        })
        .children(issue.map(|issue| {
            let is_in = names(&subject, &issue) || names(&body, &issue);
            let fields = fields.clone();
            let label = SharedString::from(issue.clone());
            let hint = if is_in {
                format!("{issue} is in the message")
            } else {
                format!("Adds {issue}, from the name of the branch")
            };
            Button::new(SharedString::from(format!("issue {id}")))
                .ghost()
                .xsmall()
                .label(label)
                .tooltip(hint)
                .map(|button| {
                    if is_in {
                        button.text_color(colors.muted_foreground)
                    } else {
                        button.icon(IconName::Plus).text_color(colors.primary)
                    }
                })
                .on_click(move |_, window, cx| {
                    let texts = toggle_issue(fields.texts(cx), &issue, place);
                    fields.write(texts, window, cx);
                })
        }))
        .into_any_element()
}

/// What can be offered for a message, read from the repository.
#[derive(Clone, Default)]
pub struct Offers {
    pub people: Rc<[Colleague]>,
    /// The one in the settings of Git.
    pub template: Option<SharedString>,
}

fn title_of(template: &str) -> SharedString {
    let mut lines = template.lines().map(str::trim);
    let first = lines.find(|line| !line.is_empty()).unwrap_or_default();
    let short: String = first.chars().take(40).collect();
    if short.len() < first.len() {
        format!("{short}…").into()
    } else {
        short.into()
    }
}

/// People and templates for the message.
pub fn menu(fields: &Fields, offers: &Offers, cx: &App) -> impl IntoElement + use<> {
    let (fields, offers) = (fields.clone(), offers.clone());
    let own = session::settings(cx).templates.clone();
    controls::tool("message help")
        .h(theme::FILTER_HEIGHT)
        .px_1p5()
        .icon(IconName::UserPlus)
        .tooltip("Co-authors and templates for the message")
        .dropdown_menu(move |menu, window, cx| {
            let (subject, body) = fields.texts(cx);
            let mut menu = menu.scrollable(true).label("Written together with");
            if offers.people.is_empty() {
                menu =
                    menu.item(PopupMenuItem::new("Nobody else has committed here").disabled(true));
            }
            // Those who are in the message come first, wherever they are in the list.
            let is_in = |one: &&Colleague| has_line(&body, &one.trailer());
            let (inside, others): (Vec<_>, Vec<_>) = offers.people.iter().partition(is_in);
            for one in inside.into_iter().chain(others).take(PEOPLE) {
                let (fields, line) = (fields.clone(), one.trailer());
                let label = format!("{}, {}", one.name, one.email);
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(has_line(&body, &line))
                        .on_click(move |_, window, cx| {
                            let (subject, body) = fields.texts(cx);
                            fields.write((subject, toggle_trailer(&body, &line)), window, cx);
                        }),
                );
            }
            menu = menu.separator().label("Templates");
            let git = offers.template.iter().map(|text| {
                let title = format!("{} (from Git)", title_of(text));
                (SharedString::from(title), text.to_string())
            });
            let own_ones = own.iter().map(|text| (title_of(text), text.clone()));
            for (title, text) in git.chain(own_ones) {
                let fields = fields.clone();
                menu = menu.item(PopupMenuItem::new(title).on_click(move |_, window, cx| {
                    let texts = with_template(fields.texts(cx), &text);
                    fields.write(texts, window, cx);
                }));
            }
            let message = format!("{}\n\n{}", subject.trim_start(), body.trim());
            let is_new = !message.trim().is_empty() && !own.contains(&message);
            let menu = menu.item(
                PopupMenuItem::new("Save This Message as a Template")
                    .disabled(!is_new)
                    .on_click(move |_, _, cx| {
                        let message = message.clone();
                        session::update(cx, |session| {
                            session.settings.templates.insert(0, message);
                            session.settings.templates.truncate(TEMPLATES);
                        });
                    }),
            );
            if own.is_empty() {
                return menu;
            }
            let own = own.clone();
            menu.submenu("Forget a Template", window, cx, move |menu, _, _| {
                own.iter().fold(menu, |menu, text| {
                    let gone = text.clone();
                    menu.item(
                        PopupMenuItem::new(title_of(text)).on_click(move |_, _, cx| {
                            let gone = gone.clone();
                            session::update(cx, |session| {
                                session.settings.templates.retain(|one| *one != gone);
                            });
                        }),
                    )
                })
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(subject: &str, body: &str) -> (String, String) {
        (subject.to_owned(), body.to_owned())
    }

    #[test]
    fn lines_for_git_stand_together_at_the_end() {
        let ada = "Co-authored-by: Ada <ada@example.org>";
        let one = toggle_trailer("", ada);
        assert_eq!(one, ada);
        let two = toggle_trailer("Why it is so.", ada);
        assert_eq!(two, format!("Why it is so.\n\n{ada}"));
        let three = toggle_trailer(&two, "Refs: ABC-1");
        assert_eq!(three, format!("Why it is so.\n\n{ada}\nRefs: ABC-1"));
        assert_eq!(toggle_trailer(&three, ada), "Why it is so.\n\nRefs: ABC-1");
        assert_eq!(toggle_trailer(&two, ada), "Why it is so.");
    }

    #[test]
    fn an_issue_comes_and_goes() {
        let places = [
            (IssuePlace::Before, texts("ABC-1 Fix it", "")),
            (IssuePlace::After, texts("Fix it (ABC-1)", "")),
            (IssuePlace::Below, texts("Fix it", "Refs: ABC-1")),
        ];
        for (place, wanted) in places {
            let with = toggle_issue(texts("Fix it", ""), "ABC-1", place);
            assert_eq!(with, wanted);
            assert_eq!(toggle_issue(with, "ABC-1", place), texts("Fix it", ""));
        }
        // It would be a comment for Git.
        let number = toggle_issue(texts("Fix it", ""), "#12", IssuePlace::Before);
        assert_eq!(number, texts("Fix it (#12)", ""));
        // Where the user has put it, it stays.
        let own = texts("Fix ABC-1 again", "");
        assert_eq!(toggle_issue(own.clone(), "ABC-1", IssuePlace::Before), own);
        assert!(!names("ABC-12 Fix it", "ABC-1"));
    }

    #[test]
    fn a_template_keeps_what_was_written() {
        let template = "fix: \n\nWhy:\nHow:";
        assert_eq!(
            with_template(texts("", ""), template),
            texts("fix: ", "Why:\nHow:")
        );
        let both = with_template(texts("the login", "Told by Ada."), template);
        assert_eq!(both, texts("fix: the login", "Told by Ada.\n\nWhy:\nHow:"));
        assert_eq!(with_template(both.clone(), template), both);
    }
}
