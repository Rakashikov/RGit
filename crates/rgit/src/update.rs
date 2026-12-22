//! New versions of RGit: when to look for them, and how far they are.
//!
//! They load in the background and are put in place when RGit is closed, or at once if the user
//! asks for it. Nobody is interrupted.

use std::time::Duration;

use gpui_kit::{
    App, AppContext as _, BorrowAppContext as _, Global, IntoElement, ParentElement as _,
    SharedString, Styled as _, Task, Window,
    component::{ActiveTheme as _, h_flex},
    div,
    prelude::FluentBuilder as _,
};
use rgit_update::{Error, Ready, Updater, Version};

use crate::{actions::RestartToUpdate, controls, session, theme};

/// How often a window that stays open looks again.
const PAUSE: Duration = Duration::from_hours(6);

pub enum State {
    Idle,
    Looking,
    /// There is nothing newer.
    Current,
    Loading {
        version: Version,
        percent: u32,
    },
    /// It takes the place of the program when RGit is closed.
    Ready(Ready),
    Failed(SharedString),
}

pub struct Updates {
    /// `None` for a program that was built from source: Git brings its updates.
    updater: Option<Updater>,
    state: State,
    _looking: Task<()>,
    _watching: Task<()>,
}

impl Global for Updates {}

pub fn init(updater: Option<Updater>, cx: &mut App) {
    let watching = match updater.clone() {
        Some(updater) => cx.spawn(async move |cx| {
            cx.background_spawn(async move { updater.clean() }).await;
            loop {
                cx.update(|cx| {
                    if session::settings(cx).updates {
                        look(cx);
                    }
                });
                cx.background_executor().timer(PAUSE).await;
            }
        }),
        None => Task::ready(()),
    };
    cx.set_global(Updates {
        updater,
        state: State::Idle,
        _looking: Task::ready(()),
        _watching: watching,
    });
    cx.on_app_quit(|cx| {
        if let Some(ready) = take_ready(cx)
            && let Err(error) = ready.install()
        {
            tracing::warn!(%error, "the update was not installed");
        }
        async {}
    })
    .detach();
}

pub fn state(cx: &App) -> Option<&State> {
    cx.try_global::<Updates>().map(|updates| &updates.state)
}

/// Looks for a new version and loads it. Does nothing while that is going on, or done.
pub fn look(cx: &mut App) {
    let Some(updates) = cx.try_global::<Updates>() else {
        return;
    };
    let is_free = matches!(
        updates.state,
        State::Idle | State::Current | State::Failed(_)
    );
    let Some(updater) = updates.updater.clone().filter(|_| is_free) else {
        return;
    };
    set(State::Looking, cx);
    let looking = cx.spawn(async move |cx| {
        let state = match find(updater, cx).await {
            Ok(Some(ready)) => State::Ready(ready),
            Ok(None) => State::Current,
            Err(error) => {
                tracing::warn!(%error, "no update");
                State::Failed(error.to_string().into())
            }
        };
        cx.update(|cx| set(state, cx));
    });
    cx.update_global::<Updates, _>(|updates, _| updates._looking = looking);
}

async fn find(updater: Updater, cx: &mut gpui_kit::AsyncApp) -> Result<Option<Ready>, Error> {
    let check = updater.clone();
    let note = cx.background_spawn(async move { check.check() }).await?;
    let Some(note) = note else {
        return Ok(None);
    };
    let version = note.version.clone();
    let (sender, heard) = async_channel::unbounded();
    let loading = cx.background_spawn(async move {
        let mut last = None;
        updater.download(&note, |part| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "between 0 and 100"
            )]
            let percent = (part * 100.) as u32;
            if last.replace(percent) != Some(percent) {
                let _ = sender.try_send(percent);
            }
        })
    });
    // Ends with the download: that is where the sender lives.
    while let Ok(percent) = heard.recv().await {
        let version = version.clone();
        cx.update(|cx| set(State::Loading { version, percent }, cx));
    }
    loading.await.map(Some)
}

fn set(state: State, cx: &mut App) {
    cx.update_global::<Updates, _>(|updates, _| updates.state = state);
    cx.refresh_windows();
}

fn take_ready(cx: &mut App) -> Option<Ready> {
    cx.update_global::<Updates, _>(|updates, _| {
        match std::mem::replace(&mut updates.state, State::Idle) {
            State::Ready(ready) => Some(ready),
            other => {
                updates.state = other;
                None
            }
        }
    })
}

/// Puts the new version in place and starts it. Returns what went wrong, if it did.
pub fn restart(cx: &mut App) -> Option<SharedString> {
    let ready = take_ready(cx)?;
    match ready.install() {
        Ok(exe) => {
            cx.set_restart_path(exe);
            cx.restart();
            None
        }
        Err(error) => {
            let problem = SharedString::from(error.to_string());
            set(State::Failed(problem.clone()), cx);
            Some(problem)
        }
    }
}

/// The version that runs for the first time after an update, and the page about it.
pub fn news(cx: &mut App) -> Option<(&'static str, String)> {
    let now = env!("CARGO_PKG_VERSION");
    let updater = cx.try_global::<Updates>()?.updater.as_ref()?;
    let page = updater.page(&Version::parse(now).ok()?);
    let before = session::session(cx).version.clone();
    session::update(cx, |session| session.version = Some(now.to_owned()));
    before.filter(|before| before != now).map(|_| (now, page))
}

/// A small button for the status bar, when a new version waits.
pub fn button(cx: &App) -> Option<impl IntoElement + use<>> {
    let Some(State::Ready(ready)) = state(cx) else {
        return None;
    };
    let button = controls::lit(controls::text("restart to update", true, cx), cx)
        .h(theme::SEGMENT_HEIGHT)
        .label(format!("Restart to update to {}", ready.version()))
        .tooltip("Or go on: it is installed when you close RGit")
        .on_click(|_, window, cx| window.dispatch_action(Box::new(RestartToUpdate), cx));
    Some(button)
}

/// The line in "About": what is known, and what can be done about it.
pub fn line(_: &Window, cx: &App) -> impl IntoElement + use<> {
    let is_ours = cx
        .try_global::<Updates>()
        .is_some_and(|updates| updates.updater.is_some());
    let check = |label: &'static str| {
        controls::action("check for updates")
            .label(label)
            .on_click(|_, _, cx| look(cx))
    };
    let colors = cx.theme();
    let (text, button): (SharedString, _) = match state(cx).filter(|_| is_ours) {
        None => ("Built from source. Git brings its updates.".into(), None),
        Some(State::Idle) => (
            "Not looked for updates yet".into(),
            Some(check("Check now")),
        ),
        Some(State::Looking) => ("Looking for updates…".into(), None),
        Some(State::Current) => (
            "This is the newest version".into(),
            Some(check("Check again")),
        ),
        Some(State::Loading { version, percent }) => {
            (format!("Loading {version}, {percent}%").into(), None)
        }
        Some(State::Ready(ready)) => (
            format!("{} is ready", ready.version()).into(),
            Some(
                controls::main_action("restart now")
                    .label("Restart to update")
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(RestartToUpdate), cx);
                    }),
            ),
        ),
        Some(State::Failed(problem)) => (problem.clone(), Some(check("Try again"))),
    };
    let has_failed = matches!(state(cx), Some(State::Failed(_)));
    h_flex()
        .min_h(theme::CONTROL_HEIGHT)
        .gap_4()
        .text_sm()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(colors.muted_foreground)
                .when(has_failed, |text| text.text_color(colors.danger))
                .child(text),
        )
        .children(button)
}
