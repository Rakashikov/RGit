//! The narrow bar at the left edge: which screen of the repository is shown.

use gpui_kit::{
    Action, App, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    assets::IconName,
    component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, tooltip::Tooltip, v_flex},
    div, fill,
    prelude::FluentBuilder as _,
};

use crate::{
    actions::{CONTEXT, ShowFiles, ShowGit, ShowRuns, ShowSummary},
    motion::Slider,
    theme,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Branches, graph, changes and commits.
    Git,
    /// All files of a commit.
    Files,
    Summary,
    /// What the service has built and tested.
    Runs,
}

impl Screen {
    const ALL: [Self; 4] = [Self::Git, Self::Files, Self::Summary, Self::Runs];

    fn look(self) -> (&'static str, IconName, Box<dyn Action>) {
        match self {
            Self::Git => ("Git", IconName::GitBranch, Box::new(ShowGit)),
            Self::Files => ("Files", IconName::Files, Box::new(ShowFiles)),
            Self::Summary => ("Summary", IconName::ChartColumn, Box::new(ShowSummary)),
            Self::Runs => ("Pipelines", IconName::Workflow, Box::new(ShowRuns)),
        }
    }
}

/// `changes` is the number of uncommitted files. `is_broken` when the checks of the current commit
/// have failed.
pub fn rail(
    shown: Screen,
    changes: usize,
    is_broken: bool,
    slider: &Slider,
    cx: &App,
) -> impl IntoElement + use<> {
    let colors = cx.theme();
    let accent = colors.link;
    let items = Screen::ALL.map(|screen| {
        let (name, icon, action) = screen.look();
        let (is_shown, words) = (screen == shown, colors.foreground);
        let shortcut = action.boxed_clone();
        div()
            .id(name)
            .test_support()
            .aria_label(name)
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(theme::RAIL_WIDTH)
            .text_color(if is_shown {
                words
            } else {
                colors.muted_foreground
            })
            .hover(|item| item.text_color(words))
            .when(is_shown, |item| item.child(slider.target()))
            .child(Icon::new(icon).large())
            .when(screen == Screen::Git && changes > 0, |item| {
                let count: SharedString = match changes {
                    100.. => "99+".into(),
                    few => few.to_string().into(),
                };
                item.child(
                    div()
                        .absolute()
                        .right(theme::BADGE_EDGE)
                        .bottom(theme::BADGE_EDGE)
                        .min_w(theme::BADGE_HEIGHT)
                        .h(theme::BADGE_HEIGHT)
                        .px_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(colors.primary)
                        .text_color(colors.primary_foreground)
                        .text_size(theme::BADGE_TEXT)
                        .font_semibold()
                        .child(count),
                )
            })
            .when(screen == Screen::Runs && is_broken, |item| {
                item.child(
                    div()
                        .absolute()
                        .right(theme::BADGE_EDGE * 1.5)
                        .bottom(theme::BADGE_EDGE * 1.5)
                        .size(theme::ALERT_SIZE)
                        .rounded_full()
                        .bg(colors.danger),
                )
            })
            .tooltip(move |window, cx| {
                Tooltip::new(name)
                    .action(shortcut.as_ref(), Some(CONTEXT))
                    .build(window, cx)
            })
            .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
    });
    v_flex()
        .flex_none()
        .relative()
        .h_full()
        .w(theme::RAIL_WIDTH)
        .border_r_1()
        .border_color(colors.border)
        .child(slider.mark(move |mut bounds, window| {
            bounds.size.width = theme::MARK_WIDTH;
            window.paint_quad(fill(bounds, accent));
        }))
        .children(items)
}
