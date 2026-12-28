//! The few controls everything is built from, in the sizes of the design.

use std::{cell::Cell, collections::HashMap, ops::Range, rc::Rc};

use gpui_kit::{
    App, AppContext as _, ClickEvent, ElementId, Entity, Global, IntoElement, ParentElement as _,
    Pixels, RenderOnce, SharedString, Styled as _, Window,
    component::{
        ActiveTheme as _, Disableable as _, StyledExt as _,
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex,
        resizable::{
            ResizablePanel, ResizablePanelEvent, ResizablePanelGroup, ResizableState, h_resizable,
            resizable_panel, v_resizable,
        },
    },
    div, fill,
    prelude::FluentBuilder as _,
};

use crate::{motion::Slider, session, theme};

/// How the room is divided between two panels. One of them has a size, the other one takes the rest.
struct Division {
    name: &'static str,
    /// Which of the two has the size.
    ix: usize,
    usual: Pixels,
    range: Range<Pixels>,
    /// What the other one needs. In a small window the size gives way.
    rest: Pixels,
    /// The room `usual` is meant for, when the size is a share of the window and grows with it.
    share_of: Option<Pixels>,
}

const fn division(name: &'static str, ix: usize, usual: Pixels, range: Range<Pixels>) -> Division {
    Division {
        name,
        ix,
        usual,
        range,
        rest: theme::PANEL_REST,
        share_of: None,
    }
}

const ANY: Range<Pixels> = theme::PANEL_LEAST..Pixels::MAX;

const DIVISIONS: [Division; 14] = [
    division("columns", 0, theme::SIDEBAR_WIDTH, theme::SIDEBAR_RANGE),
    division("changes", 0, theme::FILES_WIDTH, theme::FILES_RANGE),
    division("merging", 0, theme::FILES_WIDTH, theme::FILES_RANGE),
    Division {
        share_of: Some(theme::HISTORY_ROOM),
        ..division("rows", 0, theme::HISTORY_HEIGHT, ANY)
    },
    division("above", 1, theme::STAGE_WIDTH, theme::STAGE_RANGE),
    division("below", 0, theme::FILES_WIDTH, theme::FILES_RANGE),
    division("parts", 1, theme::STAGED_HEIGHT, theme::STAGED_RANGE),
    division("terminal", 1, theme::TERMINAL_HEIGHT, theme::TERMINAL_RANGE),
    division("explorer", 0, theme::FILES_WIDTH, theme::FILES_RANGE),
    division("runs", 0, theme::FILES_WIDTH, theme::FILES_RANGE),
    division("jobs", 0, theme::FILES_WIDTH, theme::FILES_RANGE),
    Division {
        rest: theme::STACK_WIDTH.start,
        ..division("stack", 1, theme::ADDED_WIDTH, theme::ADDED_RANGE)
    },
    division("stack files", 0, theme::ADDED_FILES_HEIGHT, ANY),
    division(
        "split",
        1,
        theme::SPLIT_PREVIEW_HEIGHT,
        theme::TERMINAL_RANGE,
    ),
];

impl Division {
    fn of(name: &str) -> Option<&'static Self> {
        DIVISIONS.iter().find(|division| division.name == name)
    }

    /// The name under which is kept how much room there was when a share was chosen.
    fn room_name(&self) -> String {
        format!("{} of", self.name)
    }

    /// How big the panel is in this much room. Without a room nothing was drawn yet.
    fn size(&self, room: Pixels, cx: &App) -> Pixels {
        let panels = &session::session(cx).panels;
        let chosen = panels.get(self.name).map(|size| Pixels::from(*size));
        let mut size = chosen.unwrap_or(self.usual);
        if room > Pixels::ZERO {
            if let Some(usual) = self.share_of {
                let known = panels
                    .get(&self.room_name())
                    .map(|size| Pixels::from(*size));
                let of = if chosen.is_some() { known } else { Some(usual) };
                size = of.map_or(size, |of| room * (size / of));
            }
            size = size.min(room - self.rest);
        }
        size.min(self.range.end).max(self.range.start)
    }
}

/// All repositories share the sizes: another tab finds every panel where the last one had it.
struct Divisions(HashMap<&'static str, Entity<ResizableState>>);

impl Global for Divisions {}

pub fn init(cx: &mut App) {
    let states = DIVISIONS.iter().map(|division| {
        let state = cx.new(|_| ResizableState::default());
        // Only what somebody has chosen is kept, never what a window has made of it.
        cx.subscribe(&state, |state, _: &ResizablePanelEvent, cx| {
            let state = state.read(cx);
            let (size, room) = (
                state.sizes().get(division.ix).copied(),
                state.container_size(),
            );
            session::note(cx, |session| {
                let panels = &mut session.panels;
                if let Some(size) = size.filter(|size| *size > Pixels::ZERO) {
                    panels.insert(division.name.to_owned(), size.as_f32());
                    if division.share_of.is_some() {
                        panels.insert(division.room_name(), room.as_f32());
                    }
                }
            });
        })
        .detach();
        let fitted = Rc::new(Cell::new(None));
        cx.observe(&state, move |state, cx| {
            // A size that was chosen just now is noted first.
            let fitted = fitted.clone();
            cx.defer(move |cx| fit(division, &state, &fitted, cx));
        })
        .detach();
        (division.name, state)
    });
    let states = states.collect();
    cx.set_global(Divisions(states));
}

/// The window has another size: the panel gets what it should have there.
fn fit(
    division: &Division,
    state: &Entity<ResizableState>,
    fitted: &Cell<Option<(Pixels, Pixels)>>,
    cx: &mut App,
) {
    let (room, is_resizing) = {
        let state = state.read(cx);
        (state.container_size(), state.is_resizing())
    };
    let size = state.read(cx).sizes().get(division.ix).copied();
    // Nothing for a panel that is hidden.
    let Some(size) = size.filter(|size| *size > Pixels::ZERO && room > Pixels::ZERO) else {
        return;
    };
    let wanted = division.size(room, cx);
    // Once for every room: what the layout does not allow cannot be had by asking again.
    if is_resizing
        || (size - wanted).abs() < theme::HAIRLINE
        || fitted.get() == Some((room, wanted))
    {
        return;
    }
    fitted.set(Some((room, wanted)));
    state.update(cx, |state, cx| {
        // The panels are measured again, beginning with the size they are given.
        state.clear();
        cx.notify();
    });
}

/// The panel of a group that has a size.
pub fn panel(name: &'static str, cx: &App) -> ResizablePanel {
    let Some(division) = Division::of(name) else {
        return resizable_panel();
    };
    let state = cx
        .try_global::<Divisions>()
        .and_then(|states| states.0.get(name));
    let room = state.map_or(Pixels::ZERO, |state| state.read(cx).container_size());
    let panel = resizable_panel()
        .size(division.size(room, cx))
        .size_range(division.range.clone());
    if division.share_of.is_some() {
        panel
    } else {
        panel.fixed()
    }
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
