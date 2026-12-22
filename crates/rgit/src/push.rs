//! Everything about a push that is not the usual one.

use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window,
    component::{
        ActiveTheme as _, WindowExt as _,
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rgit_core::Operation;

use crate::{actions::Perform, controls, theme};

/// A branch that can be pushed, and where it went the last time.
#[derive(Clone)]
pub struct Source {
    pub branch: String,
    pub remote: String,
    pub to: String,
}

pub struct PushForm {
    sources: Vec<Source>,
    remotes: Vec<String>,
    chosen: usize,
    remote: String,
    to: Entity<InputState>,
    tags: bool,
    force: bool,
    problem: Option<SharedString>,
}

/// Opens the form with branch number `chosen`.
pub fn open(
    sources: Vec<Source>,
    remotes: Vec<String>,
    chosen: usize,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(source) = sources.get(chosen).cloned() else {
        return;
    };
    let form = cx.new(|cx| PushForm {
        sources,
        remotes,
        chosen,
        remote: source.remote,
        to: cx.new(|cx| InputState::new(window, cx).default_value(source.to)),
        tags: false,
        force: false,
        problem: None,
    });
    window.open_dialog(cx, move |dialog, _, cx| {
        let submitted = form.clone();
        let verb = if form.read(cx).force {
            "Force push"
        } else {
            "Push"
        };
        dialog
            .title("Push")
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
                    .child(controls::main_action("submit").label(verb).on_click(
                        move |_, window, cx| {
                            let operation = submitted.update(cx, |form, cx| form.operation(cx));
                            if let Some(operation) = operation {
                                window.close_dialog(cx);
                                window.dispatch_action(Box::new(Perform(operation)), cx);
                            }
                        },
                    )),
            )
    });
}

impl PushForm {
    fn operation(&mut self, cx: &mut Context<Self>) -> Option<Operation> {
        // Spaces become dashes, as everywhere.
        let to = self.to.read(cx).value().trim().replace(' ', "-");
        if to.is_empty() {
            self.problem = Some("Enter a name for the branch on the server.".into());
            cx.notify();
            return None;
        }
        Some(Operation::Push {
            remote: self.remote.clone(),
            branch: self.sources.get(self.chosen)?.branch.clone(),
            to,
            force: self.force,
            tags: self.tags,
        })
    }

    fn choose(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(source) = self.sources.get(ix).cloned() {
            self.chosen = ix;
            self.remote = source.remote;
            self.to
                .update(cx, |input, cx| input.set_value(source.to, window, cx));
            self.problem = None;
            cx.notify();
        }
    }
}

impl Render for PushForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let row = |label: &'static str| {
            h_flex().gap_3().child(
                div()
                    .flex_none()
                    .w(theme::LABEL_WIDTH)
                    .text_sm()
                    .text_color(muted)
                    .child(label),
            )
        };
        let view = cx.entity();
        let names: Vec<_> = self.sources.iter().map(|s| s.branch.clone()).collect();
        let (chosen, remote) = (self.chosen, self.remote.clone());
        let branch = names.get(chosen).cloned().unwrap_or_default();
        let branches = controls::action("branch to push")
            .label(branch)
            .dropdown_caret(true)
            .dropdown_menu({
                let view = view.clone();
                move |menu, _, _| {
                    let names = names.iter().cloned().enumerate();
                    names.fold(menu.scrollable(true), |menu, (ix, name)| {
                        let view = view.clone();
                        menu.item(PopupMenuItem::new(name).checked(ix == chosen).on_click(
                            move |_, window, cx| {
                                view.update(cx, |this, cx| this.choose(ix, window, cx));
                            },
                        ))
                    })
                }
            });
        let remotes = self.remotes.clone();
        let servers = controls::action("remote")
            .label(remote.clone())
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                remotes.iter().cloned().fold(menu, |menu, name| {
                    let (view, is_chosen) = (view.clone(), name == remote);
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(is_chosen)
                            .on_click(move |_, _, cx| {
                                view.update(cx, |this, cx| {
                                    this.remote.clone_from(&name);
                                    cx.notify();
                                });
                            }),
                    )
                })
            });
        v_flex()
            .gap_3()
            .child(row("Branch").child(branches))
            .child(
                row("To")
                    .child(div().flex_none().child(servers))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.to).h(theme::CONTROL_HEIGHT)),
                    ),
            )
            .child(
                row("").child(
                    Checkbox::new("tags")
                        .label("Push all tags")
                        .checked(self.tags)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.tags = *checked;
                            cx.notify();
                        })),
                ),
            )
            .child(
                row("").child(
                    Checkbox::new("force")
                        .label("Force push")
                        .checked(self.force)
                        .on_click(cx.listener(|this, checked: &bool, window, cx| {
                            this.force = *checked;
                            // The name of the button is outside of this view.
                            window.refresh();
                            cx.notify();
                        })),
                ),
            )
            .when(self.force, |form| {
                form.child(
                    row("").child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(muted)
                            .child("Replaces the branch on the server. Stops if somebody has pushed something you have not fetched yet."),
                    ),
                )
            })
            .children(
                self.problem
                    .clone()
                    .map(|problem| div().text_sm().text_color(cx.theme().danger).child(problem)),
            )
    }
}
