//! The few controls everything is built from, in the sizes of the design.

use gpui_kit::{
    App, ClickEvent, ElementId, ParentElement as _, SharedString, Styled as _, Window,
    component::{
        ActiveTheme as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
    },
    prelude::FluentBuilder as _,
};

use crate::theme;

/// A quiet button in a bar: only its icon and word, until the mouse is over it.
pub fn tool(id: impl Into<ElementId>) -> Button {
    Button::new(id).ghost().h(theme::CONTROL_HEIGHT).px_2p5()
}

/// A button that does something, but is not what most people want next.
pub fn action(id: impl Into<ElementId>) -> Button {
    Button::new(id).secondary().h(theme::CONTROL_HEIGHT).px_3()
}

/// The next step. One at a time on the screen.
pub fn main_action(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .primary()
        .h(theme::CONTROL_HEIGHT)
        .px_3()
        .font_semibold()
}

/// A square button with an icon. Give it a tooltip: that is its name.
pub fn icon(id: impl Into<ElementId>) -> Button {
    Button::new(id).ghost().size(theme::ICON_BUTTON)
}

pub type OnPick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// One of several: the choices stand in one field.
pub fn segments(
    choices: impl IntoIterator<Item = (SharedString, bool, OnPick)>,
    cx: &App,
) -> gpui_kit::Div {
    let colors = cx.theme();
    let choices = choices.into_iter().map(|(label, is_chosen, pick)| {
        Button::new(label.clone())
            .ghost()
            .h(theme::SEGMENT_HEIGHT)
            .px_2()
            .rounded(theme::CHIP_RADIUS)
            .text_color(colors.muted_foreground)
            .when(is_chosen, |choice| {
                choice.bg(colors.secondary).text_color(colors.foreground)
            })
            // The same weight for all: a bold word is wider and would push its neighbours.
            .font_medium()
            .label(label)
            .on_click(pick)
    });
    let choices: Vec<_> = choices.collect();
    h_flex()
        .flex_none()
        .p_0p5()
        .text_sm()
        .rounded(colors.radius)
        .border_1()
        .border_color(colors.input)
        .bg(colors.muted)
        .children(choices)
}
