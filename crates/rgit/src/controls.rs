//! The few controls everything is built from, in the sizes of the design.

use std::collections::{BTreeMap, HashMap};

use gpui_kit::{
    App, AppContext as _, ClickEvent, ElementId, Entity, Global, IntoElement, ParentElement as _,
    Pixels, RenderOnce, SharedString, Styled as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, StyledExt as _,
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex,
        resizable::{ResizablePanelGroup, ResizableState, h_resizable, v_resizable},
    },
    div, fill,
    prelude::FluentBuilder as _,
};

use crate::{motion::Slider, session, theme};

/// How the room is divided between panels, by the name of the group.
struct Divisions(HashMap<&'static str, Entity<ResizableState>>);

impl Global for Divisions {}

/// The groups, and which of their two panels has a size. The other one takes what is left.
const GROUPS: [(&str, usize); 14] = [
    ("columns", 0),
    ("changes", 0),
    ("merging", 0),
    ("rows", 0),
    ("above", 1),
    ("below", 0),
    ("parts", 1),
    ("terminal", 1),
    ("explorer", 0),
    ("runs", 0),
    ("jobs", 0),
    ("stack", 1),
    ("stack files", 0),
    ("split", 1),
];

/// All repositories share the sizes: another tab finds every panel where the last one had it.
pub fn init(cx: &mut App) {
    let divisions = GROUPS.map(|(name, _)| (name, cx.new(|_| ResizableState::default())));
    cx.set_global(Divisions(divisions.into()));
}

/// The sizes to remember. A panel that is not on the screen has none.
pub fn sizes(cx: &App) -> BTreeMap<String, f32> {
    let Some(divisions) = cx.try_global::<Divisions>() else {
        return BTreeMap::new();
    };
    let sizes = GROUPS.iter().filter_map(|(name, ix)| {
        let size = divisions.0.get(name)?.read(cx).sizes().get(*ix)?.as_f32();
        (size > 0.).then(|| ((*name).to_owned(), size))
    });
    sizes.collect()
}

/// How big the panel of a group begins: as it was the last time.
pub fn size(name: &str, usual: Pixels, cx: &App) -> Pixels {
    let known = session::session(cx).panels.get(name);
    known.map_or(usual, |size| Pixels::from(*size))
}

fn divided(group: ResizablePanelGroup, name: &str, cx: &App) -> ResizablePanelGroup {
    let divisions = cx.try_global::<Divisions>();
    match divisions.and_then(|divisions| divisions.0.get(name)) {
        Some(state) => group.with_state(state),
        None => group,
    }
}

/// Panels side by side, with borders to drag.
pub fn columns(name: &'static str, cx: &App) -> ResizablePanelGroup {
    divided(h_resizable(name), name, cx)
}

/// Panels one above the other, with borders to drag.
pub fn rows(name: &'static str, cx: &App) -> ResizablePanelGroup {
    divided(v_resizable(name), name, cx)
}

/// A quiet button in a bar: only its icon and word, until the mouse is over it.
pub fn tool(id: impl Into<ElementId>) -> Button {
    Button::new(id).ghost().h(theme::CONTROL_HEIGHT).px_2p5()
}

/// Shift is held: buttons offer their bigger step, such as "Stage all" instead of "Stage".
/// Capital letters in a commit message do not count, until the mouse moves.
pub fn has_shift(window: &Window) -> bool {
    window.modifiers().shift && !window.last_input_was_keyboard()
}

/// The word on a button, and another one that stands in its place for as long as Shift is held. The
/// first one keeps its room, so the button has one width.
pub fn word(word: String, instead: Option<&'static str>) -> impl IntoElement {
    div()
        .relative()
        .flex_none()
        .whitespace_nowrap()
        .child(
            div()
                .when(instead.is_some(), |word| word.opacity(0.))
                .child(word),
        )
        .children(instead.map(|instead| div().absolute().top_0().left_0().child(instead)))
}

/// Words in the accent that do something where they stand.
pub fn text(id: impl Into<ElementId>, is_enabled: bool, cx: &App) -> Button {
    tool(id)
        .h(theme::FILTER_HEIGHT)
        .px_2()
        .disabled(!is_enabled)
        .when(is_enabled, |button| button.text_color(cx.theme().link))
}

/// Lights a button up: it is switched on, or there is something for it to do.
pub fn lit(button: Button, cx: &App) -> Button {
    // A variant of its own: the mouse makes it brighter, and does not turn it grey.
    let (color, words) = (cx.theme().primary, cx.theme().link);
    let look = ButtonCustomVariant::new(cx)
        // The variant shows a fifth of this one, and the other two as they are.
        .color(color)
        .hover(color.opacity(0.28))
        .active(color.opacity(0.32))
        .foreground(words);
    button.custom(look)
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

/// One of several: the choices stand in one field, and the mark slides between them.
pub fn segments(
    choices: impl IntoIterator<Item = (SharedString, bool, OnPick)>,
    _: &App,
) -> Segments {
    Segments(choices.into_iter().collect())
}

#[derive(IntoElement)]
pub struct Segments(Vec<(SharedString, bool, OnPick)>);

impl RenderOnce for Segments {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let first = self.0.first().map(|(label, ..)| label.clone());
        let id = SharedString::from(format!("choices {}", first.unwrap_or_default()));
        let slider = window.use_keyed_state(id, cx, |_, _| Slider::default());
        let slider = slider.read(cx).clone();
        let colors = cx.theme();
        let color = colors.secondary;
        let choices = self.0.into_iter().map(|(label, is_chosen, pick)| {
            let button = Button::new(label.clone())
                .ghost()
                .h(theme::SEGMENT_HEIGHT)
                .px_2()
                .rounded(theme::CHIP_RADIUS)
                .text_color(if is_chosen {
                    colors.foreground
                } else {
                    colors.muted_foreground
                })
                // The same weight for all: a bold word is wider and would push its neighbours.
                .font_medium()
                .label(label)
                .on_click(pick);
            div()
                .relative()
                .flex_none()
                .when(is_chosen, |place| place.child(slider.target()))
                .child(button)
        });
        let choices: Vec<_> = choices.collect();
        h_flex()
            .relative()
            .flex_none()
            .p_0p5()
            .text_sm()
            .rounded(colors.radius)
            .border_1()
            .border_color(colors.input)
            .bg(colors.muted)
            .child(slider.mark(move |bounds, window| {
                window.paint_quad(fill(bounds, color).corner_radii(theme::CHIP_RADIUS));
            }))
            .children(choices)
    }
}
