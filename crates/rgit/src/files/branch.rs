//! A branch of a stack above its files: only what it adds to the one below it.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{Styled as _, prelude::FluentBuilder as _, *};
use rgit_core::{ObjectId, Operation};

use super::{FilePanel, FilesEvent};
use crate::actions::{OnRequest, OpenPage, Page, Perform, RequestStep};

#[derive(Clone, Debug, PartialEq)]
pub struct Added {
    pub title: SharedString,
    pub branch: SharedString,
    pub into: SharedString,
    pub request: Option<u64>,
    /// What its service calls a request, and the service.
    pub words: Option<(&'static str, &'static str)>,
    pub is_current: bool,
    pub base: ObjectId,
    pub head: ObjectId,
    /// Newest first.
    pub commits: Vec<(ObjectId, SharedString)>,
}

impl FilePanel {
    pub(super) fn render_branch(&self, added: &Added, cx: &Context<Self>) -> Div {
        let colors = cx.theme();
        let link =
            |id: &'static str, label: SharedString| Button::new(id).link().small().label(label);
        let way = format!("{} into {}", added.branch, added.into);
        let about = match (added.request, added.words) {
            (Some(number), Some((word, _))) => format!("{word} #{number}, {way}"),
            _ => way,
        };
        let branch = added.branch.to_string();
        let commits = added.commits.iter().map(|(id, subject)| {
            let id = *id;
            h_flex()
                .id(SharedString::from(format!("own {id}")))
                .test_support()
                .gap_2()
                .text_sm()
                .cursor_pointer()
                .hover(|row| row.text_color(colors.link))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(FilesEvent::Reveal(id))))
                .child(
                    div()
                        .flex_none()
                        .text_color(colors.muted_foreground)
                        .font_family(colors.mono_font_family.clone())
                        .child(id.to_hex_with_len(7).to_string()),
                )
                .child(div().min_w_0().truncate().child(subject.clone()))
        });
        v_flex()
            .gap_1p5()
            .child(div().text_lg().font_medium().child(added.title.clone()))
            .child(
                div()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .child(about),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_3()
                    .child(if added.is_current {
                        div()
                            .text_sm()
                            .text_color(colors.muted_foreground)
                            .child("You are here")
                            .into_any_element()
                    } else {
                        link("switch to branch", "Switch to it".into())
                            .on_click(move |_, window, cx| {
                                let switch = Operation::Switch {
                                    branch: branch.clone(),
                                };
                                window.dispatch_action(Box::new(Perform(switch)), cx);
                            })
                            .into_any_element()
                    })
                    .when_some(added.request.zip(added.words), |row, (number, words)| {
                        row.child(link("review", "Show the review".into()).on_click(
                            move |_, window, cx| {
                                let show = OnRequest(number, RequestStep::Show);
                                window.dispatch_action(Box::new(show), cx);
                            },
                        ))
                        .child(
                            link("branch online", format!("Open on {}", words.1).into()).on_click(
                                move |_, window, cx| {
                                    let page = OpenPage(Page::Request(number));
                                    window.dispatch_action(Box::new(page), cx);
                                },
                            ),
                        )
                    }),
            )
            .child(
                v_flex()
                    .pt_1()
                    .gap_0p5()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child("Only what this branch adds"),
                    )
                    .child(
                        div()
                            .id("own commits")
                            .max_h_24()
                            .overflow_y_scroll()
                            .children(commits),
                    ),
            )
    }
}
