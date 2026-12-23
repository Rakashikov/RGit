//! Questions to the user: a name, a message, a plan, or just "are you sure".

use std::rc::Rc;

use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        menu::DropdownMenu as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rgit_core::{ObjectId, Operation, Planned, PlannedAction, Risk};

use crate::{controls, theme};

/// A form with a few text fields, and at most one choice and one option.
pub struct Form {
    fields: Vec<(SharedString, Entry)>,
    choices: Vec<SharedString>,
    chosen: usize,
    option: Option<(SharedString, bool)>,
    problem: Option<SharedString>,
    link: Option<(&'static str, Rc<Link>)>,
    submit: Rc<Submit>,
    _subscriptions: Vec<Subscription>,
}

/// Where an answer is typed.
enum Entry {
    Line(Entity<InputState>),
    Text(Entity<TextareaState>),
}

impl Entry {
    fn value(&self, cx: &App) -> SharedString {
        match self {
            Self::Line(input) => input.read(cx).value(),
            Self::Text(input) => input.read(cx).value(),
        }
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Line(input) => input.update(cx, |input, cx| input.focus(window, cx)),
            Self::Text(input) => input.update(cx, |input, cx| input.focus(window, cx)),
        }
    }
}

/// An error is shown, and the form stays open.
type Submit = dyn Fn(&Answers, &mut Window, &mut App) -> Result<(), SharedString>;

/// What a form asks for.
#[derive(Default)]
pub struct Questions {
    pub fields: Vec<Field>,
    /// One of these has to be chosen.
    pub choices: Vec<SharedString>,
    pub option: Option<(&'static str, bool)>,
    /// The choice at the start.
    pub chosen: usize,
    /// What went wrong the last time.
    pub problem: Option<SharedString>,
    /// Words below the fields that open a page, which may depend on the answers.
    pub link: Option<(&'static str, Rc<Link>)>,
}

/// `None` when there is no page for these answers.
type Link = dyn Fn(&Answers) -> Option<String>;

pub struct Answers {
    texts: Vec<String>,
    /// The number of the choice.
    pub choice: usize,
    pub option: bool,
}

impl Answers {
    /// The text of field `ix`, maybe empty.
    pub fn text(&self, ix: usize) -> &str {
        self.texts.get(ix).map_or("", String::as_str)
    }

    pub fn required(&self, ix: usize, problem: &'static str) -> Result<String, SharedString> {
        Some(self.text(ix))
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| problem.into())
    }
}

pub struct Field {
    pub label: SharedString,
    pub placeholder: SharedString,
    pub value: SharedString,
    is_secret: bool,
    is_long: bool,
}

impl Field {
    pub fn new(label: &str, placeholder: &str, value: impl Into<SharedString>) -> Self {
        Self {
            label: label.to_owned().into(),
            placeholder: placeholder.to_owned().into(),
            value: value.into(),
            is_secret: false,
            is_long: false,
        }
    }

    /// Has room for several lines. Enter begins a new one.
    #[must_use]
    pub fn long(mut self) -> Self {
        self.is_long = true;
        self
    }

    /// Shows dots instead of letters.
    #[must_use]
    pub fn secret(mut self) -> Self {
        self.is_secret = true;
        self
    }
}

/// Opens a form. `verb` is on its button.
pub fn ask(
    title: impl Into<SharedString>,
    verb: impl Into<SharedString>,
    questions: Questions,
    submit: impl Fn(&Answers, &mut Window, &mut App) -> Result<(), SharedString> + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let form = cx.new(|cx| {
        let fields: Vec<_> = questions
            .fields
            .into_iter()
            .map(|field| {
                if field.is_long {
                    let input = cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .placeholder(field.placeholder)
                            .default_value(field.value)
                    });
                    return (field.label, Entry::Text(input));
                }
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(field.placeholder)
                        .default_value(field.value)
                        .masked(field.is_secret)
                });
                (field.label, Entry::Line(input))
            })
            .collect();
        let subscriptions =
            fields
                .iter()
                .filter_map(|(_, entry)| match entry {
                    Entry::Line(input) => Some(input),
                    Entry::Text(_) => None,
                })
                .map(|input| {
                    cx.subscribe_in(input, window, |this: &mut Form, _, event, window, cx| {
                        match event {
                            InputEvent::PressEnter { .. } => {
                                if this.submit(window, cx) {
                                    window.close_dialog(cx);
                                }
                            }
                            InputEvent::Change => {
                                this.problem = None;
                                cx.notify();
                            }
                            _ => {}
                        }
                    })
                })
                .collect();
        Form {
            fields,
            choices: questions.choices,
            chosen: questions.chosen,
            link: questions.link,
            option: questions
                .option
                .map(|(label, value)| (label.to_owned().into(), value)),
            problem: questions.problem,
            submit: Rc::new(submit),
            _subscriptions: subscriptions,
        }
    });
    let (title, verb) = (title.into(), verb.into());
    let shown = form.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let (form, submitted) = (shown.clone(), shown.clone());
        dialog
            .title(title.clone())
            .w(theme::DIALOG_WIDTH)
            .child(form)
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
                            .on_click(move |_, window, cx| {
                                if submitted.update(cx, |form, cx| form.submit(window, cx)) {
                                    window.close_dialog(cx);
                                }
                            }),
                    ),
            )
    });
    form.update(cx, |form, cx| {
        if let Some((_, first)) = form.fields.first() {
            first.focus(window, cx);
        }
    });
}

impl Form {
    fn answers(&self, cx: &App) -> Answers {
        let texts: Vec<_> = self
            .fields
            .iter()
            .map(|(_, entry)| entry.value(cx).trim().to_owned())
            .collect();
        let option = self.option.as_ref().is_some_and(|(_, value)| *value);
        Answers {
            texts,
            choice: self.chosen,
            option,
        }
    }

    /// Whether everything was fine and the form can go.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let answers = self.answers(cx);
        let submit = self.submit.clone();
        self.problem = submit(&answers, window, cx).err();
        cx.notify();
        self.problem.is_none()
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choices = self.choices.iter().enumerate().map(|(ix, label)| {
            controls::action(SharedString::from(format!("choice {ix}")))
                .when(ix == self.chosen, |button| {
                    button.bg(cx.theme().list_active)
                })
                .label(label.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.chosen = ix;
                    this.problem = None;
                    cx.notify();
                }))
        });
        let choices: Vec<_> = choices.collect();
        v_flex()
            .gap_3()
            .when(!choices.is_empty(), |form| {
                form.child(h_flex().flex_wrap().gap_2().children(choices))
            })
            .children(self.fields.iter().map(|(label, entry)| {
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(label.clone()),
                    )
                    .child(match entry {
                        Entry::Line(input) => Input::new(input)
                            .h(theme::CONTROL_HEIGHT)
                            .into_any_element(),
                        Entry::Text(input) => Textarea::new(input)
                            .h(theme::DESCRIPTION_HEIGHT)
                            .into_any_element(),
                    })
            }))
            .children(self.link.clone().map(|(label, page)| {
                h_flex().child(
                    controls::text("link", true, cx)
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(page) = page(&this.answers(cx)) {
                                cx.open_url(&page);
                            }
                        })),
                )
            }))
            .children(self.option.clone().map(|(label, value)| {
                Checkbox::new("option")
                    .label(label)
                    .checked(value)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        if let Some((_, value)) = &mut this.option {
                            *value = *checked;
                        }
                        cx.notify();
                    }))
            }))
            .children(
                self.problem
                    .clone()
                    .map(|problem| div().text_sm().text_color(cx.theme().danger).child(problem)),
            )
    }
}

/// Asks before something is lost. Cancel has the focus.
pub fn confirm(
    operation: &Operation,
    risks: &[Risk],
    run: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let text: Vec<_> = risks.iter().map(Risk::to_string).collect();
    let is_risky = !risks.is_empty();
    confirm_text(operation.title(), text.join(" "), is_risky, run, window, cx);
}

pub fn confirm_text(
    title: String,
    text: String,
    is_risky: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let run = Rc::new(run);
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let run = run.clone();
        dialog
            .confirm()
            .title(format!("{title}?"))
            .when(!text.is_empty(), |dialog| dialog.description(text.clone()))
            .when(is_risky, |dialog| dialog.ok_variant(ButtonVariant::Danger))
            .ok_text(title.clone())
            .on_ok(move |_, window, cx| {
                run(window, cx);
                true
            })
    });
}

/// Others may have seen what is on a server, so taking it back there is a decision of its own.
/// `answer` gets whether the servers stay as they are. Doing something again has no such choice.
pub fn confirm_on_server(
    title: String,
    text: String,
    can_leave: bool,
    answer: impl Fn(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let answer = Rc::new(answer);
    window.open_dialog(cx, move |dialog, _, cx| {
        let (leave, change) = (answer.clone(), answer.clone());
        dialog
            .title(title.clone())
            .w(theme::DIALOG_WIDTH)
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(text.clone()),
            )
            .footer(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        controls::action("cancel")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .when(can_leave, |footer| {
                        footer.child(
                            controls::action("leave")
                                .label("Leave the Server")
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    leave(true, window, cx);
                                }),
                        )
                    })
                    .child(
                        controls::action("change")
                            .danger()
                            .label("Change the Server")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                change(false, window, cx);
                            }),
                    ),
            )
    });
}

/// The plan of an interactive rebase, newest commit on top as in the history.
pub struct Plan {
    base: Option<ObjectId>,
    /// Newest first.
    steps: Vec<PlanStep>,
    /// The order the commits have now.
    order: Vec<ObjectId>,
}

struct PlanStep {
    commit: ObjectId,
    message: String,
    action: PlannedAction,
}

/// What can be done with a commit, and how it reads.
const ACTIONS: [(&str, PlannedAction); 4] = [
    ("Keep", PlannedAction::Keep),
    ("Squash into previous", PlannedAction::Squash),
    ("Fix up previous", PlannedAction::Fixup),
    ("Drop", PlannedAction::Drop),
];

/// Commit number so many, dragged to another place.
#[derive(Clone)]
struct DraggedStep(usize, SharedString);

impl Render for DraggedStep {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(theme::CHIP_RADIUS)
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().input)
            .text_sm()
            .child(self.1.clone())
    }
}

/// `line` is the commits from old to new, `base` what they stand on.
pub fn rearrange(
    base: Option<ObjectId>,
    line: Vec<(ObjectId, String)>,
    run: impl Fn(Operation, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let plan = cx.new(|_| Plan {
        base,
        order: line.iter().rev().map(|(commit, _)| *commit).collect(),
        steps: line
            .into_iter()
            .rev()
            .map(|(commit, message)| PlanStep {
                commit,
                message,
                action: PlannedAction::Keep,
            })
            .collect(),
    });
    let run = Rc::new(run);
    window.open_dialog(cx, move |dialog, _, cx| {
        let (run, planned) = (run.clone(), plan.clone());
        dialog
            .title("Rearrange commits")
            .w(theme::WIDE_DIALOG_WIDTH)
            .child(plan.clone())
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
                            .label("Rewrite history")
                            .disabled(!plan.read(cx).is_changed())
                            .on_click(move |_, window, cx| {
                                if let Some(operation) = planned.read(cx).operation() {
                                    window.close_dialog(cx);
                                    run(operation, window, cx);
                                }
                            }),
                    ),
            )
    });
}

impl Plan {
    fn is_changed(&self) -> bool {
        let order = self.steps.iter().map(|step| step.commit);
        !order.eq(self.order.iter().copied())
            || self
                .steps
                .iter()
                .any(|step| step.action != PlannedAction::Keep)
    }

    /// `None` while the plan cannot work: the oldest commit has nothing to join.
    fn operation(&self) -> Option<Operation> {
        self.problem().is_none().then(|| Operation::Rearrange {
            base: self.base,
            plan: self
                .steps
                .iter()
                .rev()
                .map(|step| Planned {
                    commit: step.commit,
                    action: step.action.clone(),
                })
                .collect(),
        })
    }

    fn problem(&self) -> Option<&'static str> {
        let mut kept = self
            .steps
            .iter()
            .rev()
            .filter(|step| step.action != PlannedAction::Drop);
        match kept.next().map(|step| &step.action) {
            None => Some("At least one commit has to stay."),
            Some(PlannedAction::Squash | PlannedAction::Fixup) => {
                Some("The oldest commit has no previous one to join.")
            }
            _ => None,
        }
    }

    fn move_step(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from < self.steps.len() && to < self.steps.len() {
            let step = self.steps.remove(from);
            self.steps.insert(to, step);
            cx.notify();
        }
    }
}

impl Render for Plan {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        let last = self.steps.len().saturating_sub(1);
        let rows = self.steps.iter().enumerate().map(|(ix, step)| {
            let subject =
                SharedString::from(step.message.lines().next().unwrap_or_default().to_owned());
            let label = ACTIONS
                .iter()
                .find(|(_, action)| *action == step.action)
                .map_or("Keep", |(label, _)| label);
            let is_dropped = step.action == PlannedAction::Drop;
            let joins = matches!(step.action, PlannedAction::Squash | PlannedAction::Fixup);
            let view = cx.entity();
            let highlight = colors.list_active;
            h_flex()
                .id(SharedString::from(step.commit.to_string()))
                .h(theme::sidebar_row_height() * 1.25)
                .px_2()
                .gap_2()
                .text_sm()
                .hover(|row| row.bg(colors.list_hover))
                .on_drag(DraggedStep(ix, subject.clone()), |dragged, _, _, cx| {
                    cx.new(|_| dragged.clone())
                })
                .drag_over::<DraggedStep>(move |row, _, _, _| row.bg(highlight))
                .on_drop(cx.listener(move |this, dragged: &DraggedStep, _, cx| {
                    this.move_step(dragged.0, ix, cx);
                }))
                .child(
                    Button::new(SharedString::from(format!("action {ix}")))
                        .outline()
                        .xsmall()
                        .label(label)
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, _, _| {
                            ACTIONS.iter().fold(menu, |menu, (label, action)| {
                                let (view, action) = (view.clone(), action.clone());
                                menu.item(
                                    gpui_kit::component::menu::PopupMenuItem::new(*label).on_click(
                                        move |_, _, cx| {
                                            view.update(cx, |this, cx| {
                                                if let Some(step) = this.steps.get_mut(ix) {
                                                    step.action = action.clone();
                                                }
                                                cx.notify();
                                            });
                                        },
                                    ),
                                )
                            })
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(colors.mono_font_family.clone())
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(step.commit.to_hex_with_len(7).to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(joins, |text| text.pl_4())
                        .when(is_dropped, |text| {
                            text.line_through().text_color(colors.muted_foreground)
                        })
                        .child(subject),
                )
                .child(
                    Button::new(SharedString::from(format!("up {ix}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::ArrowUp)
                        .tooltip("Move up")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.move_step(ix, ix.saturating_sub(1), cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("down {ix}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::ArrowDown)
                        .tooltip("Move down")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.move_step(ix, (ix + 1).min(last), cx);
                        })),
                )
        });
        let note = self
            .problem()
            .unwrap_or("Newest on top. Drag a commit to move it. Undo brings everything back.");
        v_flex()
            .gap_2()
            .child(
                v_flex()
                    .id("plan")
                    .max_h(theme::LIST_HEIGHT)
                    .overflow_y_scroll()
                    .rounded(colors.radius)
                    .border_1()
                    .border_color(colors.border)
                    .children(rows),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(if self.problem().is_some() {
                        colors.danger
                    } else {
                        colors.muted_foreground
                    })
                    .child(note),
            )
    }
}
