//! A pull request above its files: what it is, what can be done with it, and what is said.

use gpui_kit::{Styled as _, prelude::FluentBuilder as _, *};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        tooltip::Tooltip,
        v_flex,
    },
};
use rgit_hosting::{Checks, Client, Passage, Place, Request, Review, Runs, Thread, passages};

use super::{FilePanel, FilesEvent, News, Showing};
use crate::{
    actions::{OnRequest, OpenPage, Page, RequestStep, Say, Saying, ShowRunsOf},
    controls::{self, OnPick},
    discussion::Discussion,
    drafts, stacks, theme, time,
};

/// The part of the panel that remarks may take. The files need the rest.
const DISCUSSION: f32 = 0.4;
/// Lines of a remark that belongs to the code. The rest of it is there.
const LINES: usize = 2;

impl FilePanel {
    pub(super) fn render_request(
        &self,
        request: &Request,
        checks: Checks,
        (word, service): (&'static str, &'static str),
        cx: &Context<Self>,
    ) -> Div {
        let colors = cx.theme();
        let number = request.number;
        let step = |label: &'static str, step| {
            Button::new(label)
                .link()
                .small()
                .label(label)
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(OnRequest(number, step)), cx);
                })
        };
        let (note, color) = match checks {
            Checks::None => (None, colors.muted_foreground),
            Checks::Running => (Some(("Checks are running", IconName::Clock)), colors.link),
            Checks::Passed => (
                Some(("Checks passed", IconName::CircleCheck)),
                colors.success,
            ),
            Checks::Failed => (Some(("Checks failed", IconName::CircleX)), colors.danger),
        };
        let draft = if request.is_draft { "Draft " } else { "" };
        v_flex()
            .gap_1p5()
            .child(div().text_lg().font_medium().child(request.title.clone()))
            .child(
                div()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .child(format!(
                        "{draft}{word} #{number} by {}, {} into {}",
                        request.author, request.from, request.into
                    )),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_3()
                    .child(step("Check out", RequestStep::CheckOut))
                    .child(step("Merge", RequestStep::Merge))
                    .child(step("Close", RequestStep::Close))
                    .child(
                        Button::new("open online")
                            .link()
                            .small()
                            .label(format!("Open on {service}"))
                            .on_click(move |_, window, cx| {
                                let page = OpenPage(Page::Request(number));
                                window.dispatch_action(Box::new(page), cx);
                            }),
                    ),
            )
            .child(
                h_flex()
                    .pt_1()
                    .gap_3()
                    .children(self.render_answers(cx))
                    // One row, whatever is in it: the files below need the room.
                    .children(note.map(|(note, icon)| {
                        let which = Runs::Request(number, request.head.clone());
                        div()
                            .id("checks")
                            .test_support()
                            .text_color(color)
                            .cursor_pointer()
                            .child(Icon::new(icon).small())
                            .tooltip(move |window, cx| Tooltip::new(note).build(window, cx))
                            // To the job that failed, with what it has printed.
                            .on_click(move |_, window, cx| {
                                window.dispatch_action(Box::new(ShowRunsOf(which.clone())), cx);
                            })
                    })),
            )
    }

    /// What is new since the last look, and the way between that and everything.
    pub(super) fn render_news(
        &self,
        news: &News,
        into: &str,
        is_only_new: bool,
        cx: &Context<Self>,
    ) -> Div {
        let when = time::ago(news.seen_at);
        let row = h_flex()
            .pt_1()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .text_size(theme::SMALL_TEXT)
            .text_color(cx.theme().muted_foreground);
        let Some(since) = &news.since else {
            let text = format!(
                "New commits since you looked {when}. That version is not on this computer any \
                 more, so all changes are shown."
            );
            return row.child(text);
        };
        let what = match since.commits {
            None => "Written anew".to_owned(),
            Some(1) => "1 commit".to_owned(),
            Some(count) => format!("{count} commits"),
        };
        if since.is_empty {
            return row.child(format!(
                "{what} since you looked {when}, but no new changes"
            ));
        }
        let choice = |label: &'static str, only_new| -> (SharedString, bool, OnPick) {
            let pick = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.show_only_new(only_new, cx);
            });
            (label.into(), is_only_new == only_new, Box::new(pick))
        };
        row.child(controls::segments(
            [choice("All changes", false), choice("New", true)],
            cx,
        ))
        .child(
            div()
                .id("since when")
                .child(format!("{what} since {when}"))
                .tooltip(move |window, cx| {
                    Tooltip::new(format!("You looked at it {when}")).build(window, cx)
                }),
        )
        .when(since.is_mixed && is_only_new, |row| {
            let text = format!("Changes from {into} are among them: both changed the same lines");
            row.child(div().text_color(cx.theme().warning).child(text))
        })
    }

    /// Shows only what is new in the request, or everything. The file stays, if it is in both.
    fn show_only_new(&mut self, only_new: bool, cx: &mut Context<Self>) {
        let mut showing = self.showing.clone();
        let Showing::Request { is_only_new, .. } = &mut showing else {
            return;
        };
        *is_only_new = only_new;
        if let Some(path) = self.selected.clone() {
            self.restored = Some((showing.clone(), path));
        }
        self.show(showing, cx);
    }

    /// The buttons that answer the request. Only for somebody who has signed in.
    fn render_answers(&self, cx: &Context<Self>) -> Option<Div> {
        let discussion = self.discussion.read(cx);
        let comparison = self.showing.comparison();
        let about = discussion.about(comparison)?;
        let review = discussion.review(comparison);
        let me = &about.account.name;
        let has_approved = review.is_some_and(|review| review.approved_by.contains(me));
        let has_refused = review.is_some_and(|review| review.refused_by.contains(me));
        let can_refuse = Client::can_refuse(about.project.service);
        let is_sending = discussion.is_sending();
        let say = |button: Button, saying: Saying| {
            button.on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(Say(saying.clone())), cx);
            })
        };
        let waiting = discussion.draft().map(|draft| draft.remarks.len());
        if let Some(count) = waiting {
            let label = match count {
                0 => "Send review".to_owned(),
                count => format!("Send {}", stacks::counted(count, "remark")),
            };
            return Some(
                h_flex()
                    .gap_2()
                    .child(say(
                        controls::main_action("finish review")
                            .icon(IconName::Send)
                            .label(label)
                            .tooltip("With a verdict: comment, approve or request changes")
                            .disabled(is_sending),
                        Saying::Finish,
                    ))
                    .child(say(
                        controls::action("comment")
                            .icon(IconName::MessageSquare)
                            .label("Comment"),
                        Saying::Remark(None),
                    )),
            );
        }
        let buttons = h_flex()
            .gap_2()
            .child(say(
                controls::main_action("approve")
                    .icon(IconName::Check)
                    .label(if has_approved { "Approved" } else { "Approve" })
                    .disabled(has_approved || is_sending),
                Saying::Approve,
            ))
            .child(say(
                controls::action("comment")
                    .icon(IconName::MessageSquare)
                    .label("Comment"),
                Saying::Remark(None),
            ))
            .when(can_refuse, |buttons| {
                buttons.child(say(
                    controls::action("request changes")
                        .w(theme::CONTROL_HEIGHT)
                        .px_0()
                        .icon(IconName::MessageSquareWarning)
                        .accessibility_label("Request changes")
                        .tooltip(if has_refused {
                            "You have asked for changes"
                        } else {
                            "Request changes"
                        })
                        .disabled(has_refused || is_sending),
                    Saying::Refuse,
                ))
            });
        Some(buttons)
    }

    /// What is said about the request, below its files.
    pub(super) fn render_discussion(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let colors = cx.theme();
        let discussion = self.discussion.read(cx);
        let comparison = self.showing.comparison();
        discussion.about(comparison)?;
        let review = discussion.review(comparison);
        let line = |text: String, color| div().text_sm().text_color(color).child(text);
        let trouble = discussion.trouble().map(|problem| {
            let text = format!("The remarks could not be read: {problem}");
            line(text, colors.danger)
        });
        let review = review.cloned().unwrap_or_default();
        let Review {
            approved_by,
            refused_by,
            ..
        } = &review;
        let threads = discussion.threads(comparison);
        if trouble.is_none()
            && threads.is_empty()
            && approved_by.is_empty()
            && refused_by.is_empty()
        {
            return None;
        }
        Some(
            v_flex()
                .min_h_0()
                .max_h(relative(DISCUSSION))
                .px_3()
                .py_2()
                .gap_1p5()
                .border_t_1()
                .border_color(colors.border)
                .children(trouble)
                .when(!approved_by.is_empty(), |about| {
                    let text = format!("Approved by {}", approved_by.join(", "));
                    about.child(line(text, colors.success))
                })
                .when(!refused_by.is_empty(), |about| {
                    let text = format!("Changes wanted by {}", refused_by.join(", "));
                    about.child(line(text, colors.danger))
                })
                .when(!threads.is_empty(), |about| {
                    about.child(
                        v_flex()
                            .id("remarks")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .gap_2()
                            .pt_1()
                            .children(threads.iter().map(|thread| self.render_thread(thread, cx))),
                    )
                }),
        )
    }

    /// A remark about the whole request in full, one about a line as a way to that line.
    fn render_thread(&self, thread: &Thread, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let is_there = |place: &Place| {
            let has_line = place.old.is_some() || place.new.is_some();
            has_line && self.rows.iter().any(|row| row.path == place.path)
        };
        let there = thread.place.as_ref().filter(|place| is_there(place));
        let place = thread.place.as_ref().map(|place| {
            let name = place.path.rsplit('/').next().unwrap_or(&place.path);
            match place.new.or(place.old) {
                Some(line) => format!("{name}:{line}"),
                None => format!("{name}, older version"),
            }
        });
        let dim = |text: String| {
            div()
                .flex_none()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
                .child(text)
        };
        // The first one says what it is about. All of them are at the line.
        let shown = if there.is_some() { 1 } else { usize::MAX };
        let answers = thread.remarks.len() - thread.remarks.len().min(shown);
        let remarks = thread.remarks.iter().take(shown).enumerate();
        let remarks = remarks.map(|(ix, remark)| {
            v_flex()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_semibold()
                                .child(remark.author.clone()),
                        )
                        .when(remark.time > 0, |head| {
                            head.child(dim(time::ago(remark.time)))
                        })
                        .children(place.clone().filter(|_| ix == 0).map(|place| {
                            let is_link = there.is_some();
                            dim(place)
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_right()
                                .when(is_link, |place| place.text_color(colors.link))
                        })),
                )
                .child(
                    div()
                        .when(there.is_some(), |text| text.line_clamp(LINES))
                        .when(thread.is_resolved, |text| {
                            text.text_color(colors.muted_foreground)
                        })
                        .child(plain(&remark.text)),
                )
        });
        let more = match (answers, thread.is_resolved) {
            (0, false) => None,
            (0, true) => Some("Resolved".to_owned()),
            (1, false) => Some("1 answer".to_owned()),
            (1, true) => Some("1 answer, resolved".to_owned()),
            (count, false) => Some(format!("{count} answers")),
            (count, true) => Some(format!("{count} answers, resolved")),
        };
        let target = there.map(|place| (place.path.clone(), thread.id.clone()));
        let answer = Say(Saying::Answer(thread.id.clone()));
        let note = drafts::id_of(thread);
        let steps = note
            .filter(|_| there.is_none())
            .map(|id| draft_buttons(id, cx));
        let can_reply = thread.can_reply && there.is_none();
        let settle = thread.key.is_some() && there.is_none();
        let settle = settle.then(|| settle_button(thread, self.discussion.read(cx), cx));
        v_flex()
            .id(SharedString::from(format!("thread {}", thread.id)))
            .test_support()
            .flex_none()
            .pl_2()
            .gap_1()
            .text_sm()
            .border_l_2()
            .border_color(if note.is_some() {
                colors.warning
            } else {
                colors.border
            })
            .when_some(target, |row, (path, id)| {
                row.cursor_pointer()
                    .hover(|row| row.bg(colors.list_hover).border_color(colors.primary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_path(&path, cx);
                        cx.emit(FilesEvent::Discuss(id.clone()));
                    }))
            })
            .children(remarks)
            .children(more.map(dim))
            .children(steps)
            .when(can_reply, |row| {
                row.child(
                    h_flex()
                        .gap_3()
                        .child(
                            controls::text(
                                SharedString::from(format!("answer {}", thread.id)),
                                true,
                                cx,
                            )
                            .px_0()
                            .label("Reply")
                            .on_click(move |_, window, cx| {
                                window.dispatch_action(Box::new(answer.clone()), cx);
                            }),
                        )
                        .children(settle.map(|button| button.px_0())),
                )
            })
    }

    /// How much is said about a file.
    pub(super) fn render_remarks(&self, path: &str, cx: &Context<Self>) -> Option<Div> {
        let threads = self.discussion.read(cx).threads(self.showing.comparison());
        let threads = threads.iter().filter(|thread| {
            let place = thread.place.as_ref();
            !thread.is_resolved && place.is_some_and(|place| place.path == path)
        });
        let count: usize = threads.map(|thread| thread.remarks.len()).sum();
        (count > 0).then(|| {
            h_flex()
                .flex_none()
                .gap_1()
                .text_size(theme::SMALL_TEXT)
                .text_color(cx.theme().link)
                .child(Icon::new(IconName::MessageSquare).xsmall())
                .child(count.to_string())
        })
    }
}

/// A remark without the signs that a service needs for a proposal.
fn plain(text: &str) -> SharedString {
    let parts = passages(text).into_iter().map(|part| match part {
        Passage::Text(text) => text.trim().to_owned(),
        Passage::Proposal(proposal) => match proposal.text {
            Some(text) => format!("Suggests: {}", text.trim()),
            None => "Suggests to remove this".to_owned(),
        },
    });
    let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
    parts.join("\n").into()
}

/// What can be done with a remark that was not sent yet.
pub fn draft_buttons(id: u64, cx: &App) -> Div {
    let step = |name: &str, label: &'static str, saying: Saying| {
        controls::text(SharedString::from(format!("{name} draft {id}")), true, cx)
            .h_full()
            .label(label)
            .on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(Say(saying.clone())), cx);
            })
    };
    h_flex()
        .child(step("edit", "Edit", Saying::Edit(id)))
        .child(step("discard", "Discard", Saying::Discard(id)))
}

/// Resolves a thread, or opens it again.
pub fn settle_button(thread: &Thread, discussion: &Discussion, cx: &App) -> Button {
    let settle = Say(Saying::Settle(thread.id.clone(), !thread.is_resolved));
    controls::text(
        SharedString::from(format!("settle {}", thread.id)),
        true,
        cx,
    )
    .label(if thread.is_resolved {
        "Open Again"
    } else {
        "Resolve"
    })
    .disabled(discussion.is_sending())
    .on_click(move |_, window, cx| {
        window.dispatch_action(Box::new(settle.clone()), cx);
    })
}
