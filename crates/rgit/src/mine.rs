//! The page with everything that waits for you, whichever project it is in.

use std::path::Path;

use gpui_kit::{
    AnyElement, App, Context, Div, Entity, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex,
        menu::ContextMenuExt as _, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rgit_hosting::{Checks, Matter, Role, Verdict};

use crate::{
    actions::{ConnectAccount, Copy, GoTo, OpenPath, OpenUrl},
    controls,
    files::files,
    inbox::{self, Inbox},
    motion,
    repository::{Left, folder_name},
    services,
    session::{self, Account},
    start::commits,
    theme, time,
};

pub struct Mine {
    inbox: Entity<Inbox>,
    /// The requests come from the services, the rest from this computer. Each has its own time.
    entrances: (motion::Entrance<bool>, motion::Entrance<bool>),
    _subscription: Subscription,
}

impl Mine {
    pub fn new(inbox: Entity<Inbox>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&inbox, |_, _, cx| cx.notify());
        Self {
            inbox,
            entrances: Default::default(),
            _subscription: subscription,
        }
    }

    fn render_head(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let inbox = self.inbox.read(cx);
        let is_reading = inbox.is_reading();
        let note = match inbox.read_at() {
            _ if is_reading => "Looking…".to_owned(),
            Some(time) => format!("Looked {}", time::ago(time)),
            None => String::new(),
        };
        let handle = self.inbox.clone();
        h_flex()
            .flex_none()
            .px_6()
            .py_4()
            .gap_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().text_xl().font_semibold().child("Mine"))
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Everything that waits for you, in all projects"),
            )
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(cx.theme().muted_foreground)
                    .child(note),
            )
            .child(
                controls::icon("look again")
                    .icon(IconName::RefreshCw)
                    .disabled(is_reading)
                    .tooltip("Look again")
                    .on_click(move |_, _, cx| handle.update(cx, Inbox::refresh)),
            )
    }

    fn render_requests(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let inbox = self.inbox.read(cx);
        let matters = inbox.matters();
        let (waiting, others): (Vec<_>, Vec<_>) =
            matters.into_iter().partition(|one| inbox::is_waiting(one));
        let (own, others): (Vec<_>, Vec<_>) =
            others.into_iter().partition(|one| one.role == Role::Author);
        let mut place = 0;
        let mut rows = |matters: Vec<&Matter>| {
            let rows = matters.into_iter().map(|matter| {
                let part = self.entrances.0.part(place);
                place += 1;
                enter(render_matter(matter, cx), part)
            });
            rows.collect::<Vec<_>>()
        };
        let (waiting, own, others) = (rows(waiting), rows(own), rows(others));
        let is_read = inbox.is_read();
        let is_empty = waiting.is_empty();
        let problems = inbox
            .problems()
            .map(|(account, problem)| render_problem(account, problem, cx));
        let accounts = &session::session(cx).accounts;
        let silent: Vec<_> = accounts
            .iter()
            .filter(|account| !account.service.has_mine())
            .map(|account| account.service.name())
            .collect();
        v_flex()
            .id("my requests")
            .flex_1()
            .min_w_0()
            .h_full()
            .pb_6()
            .overflow_y_scroll()
            .children(problems)
            .child(heading("Waiting for you", waiting.len(), cx))
            .children(waiting)
            .when(is_empty, |list| {
                list.child(if !inbox.has_sources() {
                    render_connect(!silent.is_empty(), cx)
                } else if is_read {
                    render_nothing("Nothing waits for you", cx)
                } else {
                    note("Asking your accounts…", cx).into_any_element()
                })
            })
            .when(!own.is_empty(), |list| {
                list.child(heading("Yours, on the way", own.len(), cx))
                    .children(own)
            })
            .when(!others.is_empty(), |list| {
                list.child(heading("Where you have a say", others.len(), cx))
                    .children(others)
            })
            .when(!silent.is_empty(), |list| {
                let names = silent.join(" and ");
                list.child(note(
                    format!("{names}: not asked yet, RGit cannot do that so far."),
                    cx,
                ))
            })
    }

    fn render_left(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let inbox = self.inbox.read(cx);
        let left = inbox.left();
        let rows = left.iter().enumerate().map(|(ix, left)| {
            let part = self.entrances.1.part(ix);
            enter(render_repository(left, cx), part)
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .id("only here")
            .flex_none()
            .w(theme::START_WIDTH)
            .h_full()
            .pb_6()
            .border_l_1()
            .border_color(cx.theme().border)
            .overflow_y_scroll()
            .child(heading("Only on this computer", rows.len(), cx))
            .when(rows.is_empty(), |list| {
                list.child(if inbox.is_left_read() {
                    render_nothing("Everything is committed and pushed", cx)
                } else {
                    note("Looking through your repositories…", cx).into_any_element()
                })
            })
            .children(rows)
    }
}

fn enter(row: impl IntoElement, part: f32) -> AnyElement {
    div()
        .relative()
        .flex_none()
        .left(theme::ENTRY * (1. - part))
        .opacity(part)
        .child(row)
        .into_any_element()
}

fn heading(text: &'static str, count: usize, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .px_6()
        .pt_5()
        .pb_1p5()
        .gap_2()
        .text_sm()
        .child(div().font_semibold().child(text))
        .when(count > 0, |head| {
            head.child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(count.to_string()),
            )
        })
}

fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .flex_none()
        .px_6()
        .py_2()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn render_nothing(text: &'static str, cx: &App) -> AnyElement {
    h_flex()
        .flex_none()
        .px_6()
        .py_2()
        .gap_2()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(
            Icon::new(IconName::CircleCheck)
                .small()
                .text_color(cx.theme().success),
        )
        .child(text)
        .into_any_element()
}

fn render_connect(has_others: bool, cx: &App) -> AnyElement {
    let text = if has_others {
        "Connect GitHub, GitLab, Gitea or Forgejo to see the requests that wait for you there."
    } else {
        "Connect an account to see the pull requests that wait for you, and how yours are doing."
    };
    v_flex()
        .flex_none()
        .items_start()
        .px_6()
        .py_2()
        .gap_3()
        .text_sm()
        .child(div().text_color(cx.theme().muted_foreground).child(text))
        .child(
            controls::main_action("connect")
                .label("Connect an account")
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(ConnectAccount), cx);
                }),
        )
        .into_any_element()
}

fn render_problem(account: &Account, problem: &SharedString, cx: &App) -> AnyElement {
    let colors = cx.theme();
    h_flex()
        .flex_none()
        .px_6()
        .py_2()
        .gap_2()
        .text_sm()
        .border_b_1()
        .border_color(colors.border)
        .child(
            Icon::new(IconName::TriangleAlert)
                .small()
                .text_color(colors.warning),
        )
        .child(div().flex_none().child(services::label(account)))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(colors.muted_foreground)
                .child(problem.clone()),
        )
        .into_any_element()
}

/// Why it is where it is, in two words.
fn standing(matter: &Matter, cx: &App) -> Option<(&'static str, Hsla)> {
    let colors = cx.theme();
    let is_mine = matter.role == Role::Author;
    Some(match (matter.role, matter.verdict, matter.checks) {
        (_, _, Checks::Failed) if is_mine => ("Checks failed", colors.danger),
        (_, Verdict::Refused, _) if is_mine => ("Changes wanted", colors.warning),
        _ if matter.request.is_draft => ("Draft", colors.muted_foreground),
        (Role::Reviewer, ..) => ("Review", colors.link),
        (_, _, Checks::Running) => ("Checks running", colors.link),
        (_, Verdict::Approved, _) => ("Approved", colors.success),
        (_, Verdict::Refused, _) => ("Changes wanted", colors.warning),
        (_, _, Checks::Passed) if is_mine => ("Checks passed", colors.success),
        _ => return None,
    })
}

fn render_matter(matter: &Matter, cx: &App) -> AnyElement {
    let colors = cx.theme();
    let request = &matter.request;
    let target = GoTo(inbox::target(matter));
    let same = target.clone();
    let page = request.page.clone();
    let about = format!(
        "{} {} by {}, {} into {}",
        matter.project,
        inbox::number(matter),
        request.author,
        request.from,
        request.into
    );
    let small = |text: String| {
        div()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .child(text)
    };
    let standing = standing(matter, cx);
    let color = standing.map_or(colors.muted_foreground, |(_, color)| color);
    let said = matter.last.as_ref().map(|last| {
        let text = format!("{}: {}", last.author, inbox::excerpt(&last.text));
        h_flex()
            .gap_1p5()
            .child(
                Icon::new(IconName::MessageSquare)
                    .xsmall()
                    .text_color(colors.muted_foreground),
            )
            .child(small(text).min_w_0().truncate())
    });
    h_flex()
        .id(SharedString::from(format!("matter {}", request.page)))
        .test_support()
        .min_h(theme::RECENT_HEIGHT)
        .items_start()
        .px_6()
        .py_2()
        .gap_3()
        .cursor_pointer()
        .hover(|row| row.bg(colors.list_hover))
        .on_click(move |_, window, cx| window.dispatch_action(Box::new(target.clone()), cx))
        .child(div().flex_none().pt_0p5().child(services::sign(
            Some(matter.project.service),
            &matter.project.host,
            theme::SMALL_SIGN,
            colors.muted_foreground,
        )))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(div().truncate().font_medium().child(request.title.clone()))
                .child(small(about).truncate())
                .children(said),
        )
        .child(
            v_flex()
                .flex_none()
                .items_end()
                .gap_0p5()
                .text_sm()
                .children(standing.map(|(text, _)| div().text_color(color).child(text)))
                .child(small(time::age(matter.updated, time::now()))),
        )
        .context_menu(move |menu, _, _| {
            menu.menu("Open", Box::new(same.clone()))
                .menu("Open in Browser", Box::new(OpenUrl(page.clone().into())))
                .separator()
                .menu("Copy Address", Box::new(Copy::new(page.clone())))
        })
        .into_any_element()
}

fn render_repository(left: &Left, cx: &App) -> AnyElement {
    let colors = cx.theme();
    let now = time::now();
    let line = |icon: IconName, color: Hsla, text: String, age: String| {
        h_flex()
            .gap_1p5()
            .text_sm()
            .child(Icon::new(icon).xsmall().text_color(color))
            .child(div().flex_1().min_w_0().truncate().child(text))
            .child(
                div()
                    .flex_none()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(age),
            )
    };
    let unsent = left.unsent.iter().map(|unsent| {
        let age = time::age(unsent.since, now);
        let count = commits(unsent.count);
        let text = if unsent.is_gone {
            format!(
                "{}: {count}, its branch on the server is gone",
                unsent.branch
            )
        } else {
            format!("{}: {count} to push", unsent.branch)
        };
        let color = if unsent.is_gone {
            colors.muted_foreground
        } else {
            colors.link
        };
        line(IconName::ArrowUp, color, text, age)
    });
    let path = left.path.clone();
    h_flex()
        .id(SharedString::from(format!("left {}", path.display())))
        .test_support()
        .px_6()
        .py_2()
        .cursor_pointer()
        .hover(|row| row.bg(colors.list_hover))
        .on_click(move |_, window, cx| {
            window.dispatch_action(Box::new(OpenPath(path.clone())), cx);
        })
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .font_medium()
                                .child(folder_name(&left.path)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(colors.muted_foreground)
                                .child(parent(&left.path)),
                        ),
                )
                .children(unsent)
                .when(left.changes > 0, |list| {
                    let text = format!("{} not committed", files(left.changes));
                    list.child(line(
                        IconName::CircleDashed,
                        colors.warning,
                        text,
                        String::new(),
                    ))
                })
                .when(left.stashes > 0, |list| {
                    let text = match left.stashes {
                        1 => "1 stash".to_owned(),
                        count => format!("{count} stashes"),
                    };
                    list.child(line(
                        IconName::Archive,
                        colors.muted_foreground,
                        text,
                        String::new(),
                    ))
                }),
        )
        .into_any_element()
}

fn parent(path: &Path) -> String {
    let parent = path.parent();
    parent.map_or_else(String::new, |parent| parent.display().to_string())
}

impl Render for Mine {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let inbox = self.inbox.read(cx);
        let (is_read, is_left_read) = (inbox.is_read(), inbox.is_left_read());
        self.entrances.0.update(is_read, window, cx);
        self.entrances.1.update(is_left_read, window, cx);
        v_flex().size_full().child(self.render_head(cx)).child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_start()
                .child(self.render_requests(cx))
                .child(self.render_left(cx)),
        )
    }
}
