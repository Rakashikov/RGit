//! A list at the mouse: where a name is defined, or everything that uses it.

use std::{ops::Range, rc::Rc, time::Instant};

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, UniformListScrollHandle,
    Window,
    component::{
        ActiveTheme as _, StyledExt as _, ThemeStyled as _, h_flex, scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use rgit_core::{Kind, Target};

use crate::{
    actions::{Dismiss, OpenSelected, SelectNext, SelectPrevious},
    diff::colored,
    motion,
    syntax::Language,
    theme,
};

pub const KEYS: &str = "Choices";
/// Rows without scrolling.
const VISIBLE: usize = 12;

pub struct Choices {
    title: SharedString,
    /// `None` while they are looked for.
    targets: Option<Rc<Vec<Target>>>,
    chosen: usize,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    appeared: Instant,
}

pub enum ChoiceEvent {
    Pick(Target),
    Close,
}

impl EventEmitter<ChoiceEvent> for Choices {}

impl Choices {
    pub fn new(title: SharedString, targets: Option<Vec<Target>>, cx: &mut Context<Self>) -> Self {
        Self {
            title,
            targets: targets.map(Rc::new),
            chosen: 0,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            appeared: Instant::now(),
        }
    }

    pub fn found(&mut self, title: SharedString, targets: Vec<Target>, cx: &mut Context<Self>) {
        self.title = title;
        self.targets = Some(Rc::new(targets));
        cx.notify();
    }

    pub fn targets(&self) -> &[Target] {
        self.targets.as_ref().map_or(&[], |targets| targets)
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.targets().len();
        if count == 0 {
            return;
        }
        // Around the end, as in a menu.
        self.chosen = (self.chosen + if forward { 1 } else { count - 1 }) % count;
        self.scroll
            .scroll_to_item(self.chosen, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn pick(&self, ix: usize, cx: &mut Context<Self>) {
        if let Some(target) = self.targets().get(ix) {
            cx.emit(ChoiceEvent::Pick(target.clone()));
        }
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme();
        range
            .filter_map(|ix| {
                let target = self.targets().get(ix)?;
                let (folder, name) = target.path.rsplit_once('/').unwrap_or(("", &target.path));
                let row = h_flex()
                    .id(SharedString::from(format!(
                        "choice {}:{}",
                        target.path, target.line
                    )))
                    .test_support()
                    .w_full()
                    .h(theme::choice_height())
                    .px_3()
                    .gap_2()
                    .cursor_pointer()
                    .when(ix == self.chosen, |row| row.bg(colors.list_active))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.chosen != ix {
                            this.chosen = ix;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick(ix, cx)))
                    .child(sign(target.kind, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_family(colors.mono_font_family.clone())
                                    .text_size(colors.mono_font_size)
                                    .child(colored(&target.text, Language::of(&target.path), None)),
                            )
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .text_size(theme::SMALL_TEXT)
                                    .text_color(colors.muted_foreground)
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(colors.foreground)
                                            .child(format!("{name}:{}", target.line)),
                                    )
                                    .child(div().min_w_0().truncate().child(folder.to_owned())),
                            ),
                    )
                    .children(target.owner.as_ref().map(|owner| {
                        div()
                            .flex_none()
                            .max_w(theme::BLAME_WIDTH / 2.)
                            .truncate()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(owner.to_string())
                    }));
                Some(row.into_any_element())
            })
            .collect()
    }
}

/// The kind of a definition as one letter, always in the same place.
pub fn sign(kind: Kind, cx: &App) -> impl IntoElement {
    let letter = match kind {
        Kind::Class => "C",
        Kind::Interface => "I",
        Kind::Trait => "T",
        Kind::Enum => "E",
        Kind::Type => "Y",
        Kind::Component => "V",
        Kind::Module => "F",
        Kind::Function => "f",
        Kind::Method => "m",
        Kind::Constant => "c",
        Kind::Property => "p",
        Kind::Local => "v",
    };
    let color = if kind.is_type() {
        cx.theme().link
    } else {
        cx.theme().muted_foreground
    };
    h_flex()
        .flex_none()
        .size(theme::SIGN_WIDTH)
        .justify_center()
        .rounded(cx.theme().radius)
        .bg(color.opacity(0.14))
        .text_color(color)
        .text_size(theme::SMALL_TEXT)
        .font_semibold()
        .child(letter)
}

impl Focusable for Choices {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Choices {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let part = if motion::is_on(cx) {
            motion::part(self.appeared.elapsed(), motion::LINE_ENTRY)
        } else {
            1.
        };
        if part < 1. {
            window.request_animation_frame();
        }
        let light = motion::settle(part);
        let colors = cx.theme();
        let count = self.targets().len();
        let note = match &self.targets {
            None => Some("Reading the code…"),
            Some(targets) if targets.is_empty() => Some("Nothing in this commit uses it"),
            Some(_) => None,
        };
        v_flex()
            .id("choices")
            .test_support()
            .key_context(KEYS)
            .track_focus(&self.focus)
            .occlude()
            .relative()
            .top(theme::ENTRY * (light - 1.))
            .opacity(light)
            .w(theme::CHOICES_WIDTH)
            .popover_style(cx)
            .overflow_hidden()
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &OpenSelected, _, cx| this.pick(this.chosen, cx)))
            .on_action(cx.listener(|_, _: &Dismiss, _, cx| cx.emit(ChoiceEvent::Close)))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(ChoiceEvent::Close)))
            .child(
                h_flex()
                    .flex_none()
                    .h(theme::file_row_height())
                    .px_3()
                    .border_b_1()
                    .border_color(colors.border)
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(self.title.clone()),
            )
            .children(note.map(|note| {
                div()
                    .px_3()
                    .py_3()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .child(note)
            }))
            .when(count > 0, |list| {
                #[expect(clippy::cast_precision_loss, reason = "at most VISIBLE")]
                let rows = count.min(VISIBLE) as f32;
                list.child(
                    div()
                        .relative()
                        .h(theme::choice_height() * rows)
                        .child(
                            uniform_list(
                                "rows",
                                count,
                                cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
                            )
                            .track_scroll(&self.scroll)
                            .size_full(),
                        )
                        .vertical_scrollbar(&self.scroll),
                )
            })
    }
}
