//! What goes to the server: every branch of a stack, and what happens to its request.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, StyledExt as _, WindowExt as _, h_flex,
        input::{Input, InputState},
        v_flex,
    },
    div,
};
use rgit_core::{ObjectId, Sending, Sent, Stack};
use rgit_hosting::Stacked;

use super::{counted, goes_into, on_server};
use crate::{controls, theme};

/// One branch, as the server will have it.
#[derive(Clone, Debug)]
pub struct Row {
    pub branch: String,
    pub into: String,
    /// What there is to push. `None` when the server has it all, or must not be touched.
    pub sending: Option<Sending>,
    pub request: Option<(u64, String)>,
    /// What its request would be called.
    title: SharedString,
    text: SharedString,
    /// The branch has another version there, which is not ours to replace.
    is_foreign: bool,
}

/// Everything that was agreed to.
#[derive(Clone, Debug)]
pub struct Agreed {
    pub branches: Vec<Sending>,
    pub floors: Vec<Stacked>,
}

/// From the bottom to the top. Nothing is sent above a branch that has something of others.
pub fn rows(
    stack: &Stack,
    word: &str,
    request: impl Fn(&str) -> Option<(u64, String)>,
    there: impl Fn(&str) -> Option<ObjectId>,
) -> Vec<Row> {
    let mut is_blocked = false;
    let mut rows = Vec::new();
    for (ix, floor) in stack.floors.iter().enumerate() {
        if floor.own.is_empty() {
            continue;
        }
        let is_foreign = matches!(floor.sent, Sent::Foreign { .. });
        is_blocked |= is_foreign;
        let request = request(&floor.branch);
        let into = goes_into(stack, ix).to_owned();
        let there_is = match &request {
            Some((number, _)) => format!("#{number}"),
            None => "the server".to_owned(),
        };
        let mut text = match floor.sent {
            Sent::Foreign { count } => format!(
                "The server has {} that you do not have. Fetch them first.",
                counted(count, "commit")
            ),
            _ if is_blocked => "Waits for the branch below it.".to_owned(),
            Sent::All => "The server has all its commits.".to_owned(),
            Sent::Never | Sent::Gone => {
                format!("New branch with {}.", counted(floor.own.len(), "commit"))
            }
            Sent::Adds(count) => format!("Adds {} to {there_is}.", counted(count, "commit")),
            Sent::Replaces { .. } => format!(
                "Replaces what {there_is} has: its {} moved.",
                match floor.own.len() {
                    1 => "commit has".to_owned(),
                    many => format!("{many} commits have"),
                }
            ),
        };
        if let Some((number, before)) = &request
            && *before != into
            && !is_blocked
        {
            text.push_str(&format!(
                " The {word} #{number} goes into {into} instead of {before}."
            ));
        }
        rows.push(Row {
            branch: floor.branch.clone(),
            into,
            sending: (!is_blocked && floor.sent != Sent::All).then(|| Sending {
                branch: floor.branch.clone(),
                replaces: there(&floor.branch).filter(|_| floor.sent != Sent::Gone),
            }),
            request,
            title: super::title(floor, None),
            text: text.into(),
            is_foreign: is_blocked,
        });
    }
    rows
}

struct SendForm {
    /// The rows, and the field for the title of a request that is not there yet.
    rows: Vec<(Row, Option<Entity<InputState>>)>,
    trunk: SharedString,
    word: &'static str,
    has_account: bool,
}

impl SendForm {
    fn agreed(&self, cx: &App) -> Agreed {
        let open = self.rows.iter().filter(|(row, _)| !row.is_foreign);
        Agreed {
            branches: open
                .clone()
                .filter_map(|(row, _)| row.sending.clone())
                .collect(),
            floors: open
                .map(|(row, field)| Stacked {
                    branch: row.branch.clone(),
                    into: row.into.clone(),
                    request: row.request.clone(),
                    title: field.as_ref().and_then(|field| {
                        let title = field.read(cx).value().trim().to_owned();
                        (!title.is_empty()).then_some(title)
                    }),
                })
                .collect(),
        }
    }
}

/// Asks before anything leaves this computer.
pub fn open(
    stack: &Stack,
    rows: Vec<Row>,
    word: &'static str,
    has_account: bool,
    send: impl Fn(Agreed, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let count = rows.iter().filter(|row| row.sending.is_some()).count();
    let can_send = rows.iter().any(|row| !row.is_foreign);
    let trunk = SharedString::from(on_server(&stack.trunk, stack).to_owned());
    let form = cx.new(|cx| SendForm {
        rows: rows
            .into_iter()
            .map(|row| {
                let is_new = has_account && row.request.is_none() && !row.is_foreign;
                let field = is_new.then(|| {
                    cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(format!("Without a title there is no {word}"))
                            .default_value(row.title.clone())
                    })
                });
                (row, field)
            })
            .collect(),
        trunk,
        word,
        has_account,
    });
    let send = std::rc::Rc::new(send);
    let verb = if count > 0 {
        format!("Send {}", counted(count, "branch"))
    } else {
        "Send".to_owned()
    };
    window.open_dialog(cx, move |dialog, _, _| {
        let (submitted, send) = (form.clone(), send.clone());
        dialog
            .title("Send the stack")
            .w(theme::DIALOG_WIDTH)
            .child(form.clone())
            .footer(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        controls::action("cancel")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        controls::main_action("submit")
                            .label(verb.clone())
                            .disabled(!can_send)
                            .on_click(move |_, window, cx| {
                                let agreed = submitted.read(cx).agreed(cx);
                                window.close_dialog(cx);
                                send(agreed, window, cx);
                            }),
                    ),
            )
    });
}

impl Render for SendForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        // The way they lie on each other: the highest first.
        let rows = self.rows.iter().rev().map(|(row, field)| -> AnyElement {
            v_flex()
                .py_2()
                .gap_1()
                .border_b_1()
                .border_color(colors.border)
                .child(div().font_semibold().truncate().child(row.branch.clone()))
                .child(
                    div()
                        .text_sm()
                        .text_color(if row.is_foreign {
                            colors.warning
                        } else {
                            colors.muted_foreground
                        })
                        .child(row.text.clone()),
                )
                .children(field.as_ref().map(|field| {
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .text_color(colors.muted_foreground)
                                .child(format!("New {} into {}", self.word, row.into)),
                        )
                        .child(Input::new(field).h(theme::CONTROL_HEIGHT))
                }))
                .into_any_element()
        });
        let note = if self.has_account {
            "All branches arrive together or not at all."
        } else {
            "All branches arrive together or not at all. Connect an account to create the requests, \
             too."
        };
        v_flex()
            .gap_2()
            .child(
                div()
                    .id("sent branches")
                    .test_support()
                    .max_h(theme::STEPS_HEIGHT)
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .child(format!("{note} {} stays as it is.", self.trunk)),
            )
    }
}
