//! What a commit would take along by accident, before it is made. It never forbids anything.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rgit_core::{Finding, Operation, Trouble};

use crate::{authors::Person, controls, project::Project, theme};

/// So many are listed. Whoever has more has to look at the files anyway.
const LISTED: usize = 100;

/// A commit that waits for an answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Doubts {
    pub operation: Operation,
    /// Push when it is done.
    pub push: bool,
    pub found: Vec<Finding>,
    /// Who usually commits here, when `now` is somebody else.
    pub expected: Option<Person>,
    pub now: String,
}

struct View {
    doubts: Doubts,
    project: Entity<Project>,
}

pub fn open(doubts: Doubts, window: &mut Window, cx: &mut Context<Project>) {
    let project = cx.entity();
    let view = cx.new(|_| View { doubts, project });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Before you commit")
            .w(theme::WIDE_DIALOG_WIDTH)
            .child(view.clone())
    });
}

fn name(trouble: Trouble) -> &'static str {
    match trouble {
        Trouble::Secret => "Passwords and keys",
        Trouble::PrivateFile => "Private settings",
        Trouble::Conflict => "Conflict markers",
        Trouble::Debug => "Debugging",
        Trouble::BigFile => "Big files",
        Trouble::Todo => "To do",
    }
}

fn icon(trouble: Trouble) -> IconName {
    match trouble {
        Trouble::Secret => IconName::KeyRound,
        Trouble::PrivateFile => IconName::FileLock,
        Trouble::Conflict => IconName::GitMerge,
        Trouble::Debug => IconName::Bug,
        Trouble::BigFile => IconName::Weight,
        Trouble::Todo => IconName::ListTodo,
    }
}

impl View {
    fn render_head(trouble: Trouble, count: usize, cx: &App) -> AnyElement {
        let colors = cx.theme();
        let is_grave = matches!(trouble, Trouble::Secret | Trouble::PrivateFile);
        let color = if is_grave {
            colors.danger
        } else {
            colors.warning
        };
        h_flex()
            .flex_none()
            .h(theme::file_row_height())
            .mt_2()
            .px_2()
            .gap_2()
            .text_sm()
            .child(Icon::new(icon(trouble)).small().text_color(color))
            .child(div().font_semibold().child(name(trouble)))
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(count.to_string()),
            )
            .into_any_element()
    }

    fn render_author(&self, person: &Person, cx: &App) -> AnyElement {
        let colors = cx.theme();
        let line = |what: &'static str, email: &str, color| {
            h_flex()
                .gap_2()
                .child(
                    div()
                        .w(theme::CODE_SIZE_WIDTH)
                        .text_color(colors.muted_foreground)
                        .child(what),
                )
                .child(div().truncate().text_color(color).child(email.to_owned()))
        };
        let now = if self.doubts.now.is_empty() {
            "nobody"
        } else {
            &self.doubts.now
        };
        h_flex()
            .items_start()
            .p_3()
            .gap_3()
            .text_sm()
            .rounded(colors.radius)
            .border_1()
            .border_color(colors.warning.opacity(0.4))
            .child(
                Icon::new(IconName::UserPen)
                    .small()
                    .text_color(colors.warning),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(div().font_semibold().child("Not the usual author here"))
                    .child(line("Now", now, colors.foreground))
                    .child(line("Usual", &person.email, colors.foreground)),
            )
            .into_any_element()
    }

    /// It leads to the line.
    fn render_finding(&self, finding: &Finding, cx: &App) -> AnyElement {
        let colors = cx.theme();
        let (path, line) = (finding.path.clone(), finding.line);
        let place = match line {
            Some(line) => format!("{path}:{line}"),
            None => path.clone(),
        };
        let is_code = line.is_some() && finding.trouble != Trouble::PrivateFile;
        let project = self.project.clone();
        let id = format!("doubt {:?} {place}", finding.trouble);
        let text = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .child(finding.text.clone());
        h_flex()
            .id(SharedString::from(id))
            .test_support()
            .flex_none()
            .h(theme::file_row_height())
            .pl_8()
            .pr_2()
            .gap_3()
            .rounded(colors.radius)
            .cursor_pointer()
            .hover(|row| row.bg(colors.list_hover))
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                project.update(cx, |project, cx| project.show_change(&path, line, cx));
            })
            .child(if is_code {
                text.font_family(colors.mono_font_family.clone())
                    .font_features(theme::plain_letters())
                    .text_size(colors.mono_font_size)
            } else {
                text.text_sm()
            })
            .child(
                div()
                    .flex_none()
                    .max_w_1_2()
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(place),
            )
            .into_any_element()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let found = &self.doubts.found;
        let mut rows = Vec::new();
        let mut last = None;
        for finding in found.iter().take(LISTED) {
            if last != Some(finding.trouble) {
                last = Some(finding.trouble);
                let same = found.iter().filter(|one| one.trouble == finding.trouble);
                rows.push(Self::render_head(finding.trouble, same.count(), cx));
            }
            rows.push(self.render_finding(finding, cx));
        }
        let more = found.len().saturating_sub(LISTED);
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().text_sm().text_color(muted).child(text);
        let verb = if self.doubts.push {
            "Commit and push anyway"
        } else {
            "Commit anyway"
        };
        let (doubts, project) = (self.doubts.clone(), self.project.clone());
        let expected = self.doubts.expected.clone();
        let (back, use_it) = match &expected {
            // Without anything else the right author is the next step.
            Some(_) if found.is_empty() => (controls::action("back"), "use author"),
            _ => (controls::main_action("back"), "use author only"),
        };
        let author = expected
            .as_ref()
            .map(|person| self.render_author(person, cx));
        let as_expected = expected.map(|person| {
            let (doubts, project) = (doubts.clone(), project.clone());
            let button = if found.is_empty() {
                controls::main_action(use_it)
            } else {
                controls::action(use_it)
            };
            button
                .label(format!("Commit as {}", person.email))
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    let (operation, push) = (doubts.operation.clone(), doubts.push);
                    project.update(cx, |project, cx| {
                        let files = project.files().clone();
                        files.update(cx, |files, cx| files.send_as(&person, operation, push, cx));
                    });
                })
        });
        v_flex()
            .gap_2()
            .children(author)
            .when(!found.is_empty(), |view| {
                view.child(note(
                "These lines are new. Click one to go there. The settings, under Git, say what \
                 is looked for."
                    .to_owned(),
            ))
            })
            .child(
                v_flex()
                    .id("doubts")
                    .max_h(theme::LIST_HEIGHT)
                    .overflow_y_scroll()
                    .children(rows)
                    .children((more > 0).then(|| note(format!("and {more} more")).p_2())),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    // The first one has the focus: Enter must not commit.
                    .child(
                        back.label("Back")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(controls::action("commit anyway").label(verb).on_click(
                        move |_, window, cx| {
                            window.close_dialog(cx);
                            let (operation, push) = (doubts.operation.clone(), doubts.push);
                            project.update(cx, |project, cx| {
                                let files = project.files().clone();
                                files.update(cx, |files, cx| files.send(operation, push, cx));
                            });
                        },
                    ))
                    .children(as_expected),
            )
    }
}
