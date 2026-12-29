//! AI assistants that want to change something. What they only read never comes here: that is a
//! program of its own, `rgit --mcp`.
//!
//! One wish after the other. Each is checked, the user is asked when it matters, and then it runs
//! like everything else here, so it stands in the command history and can be undone.

use std::{path::PathBuf, time::Duration};

use async_channel::{Receiver, Sender, TryRecvError};
use gpui_kit::{
    App, AppContext as _, AsyncWindowContext, ClipboardItem, Context, Entity, IntoElement,
    ParentElement as _, SharedString, Styled as _, SystemNotification, Task, WeakEntity, Window,
    component::{
        ActiveTheme as _, StyledExt as _, WindowExt as _, button::ButtonVariants as _, h_flex,
        notification::Notification, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rgit_core::{Risk, Rules, Step};
use rgit_mcp::{
    Allowed, Edits, Plan,
    door::{Door, Knock, Wish},
    plan,
};

use crate::{
    authors, controls,
    repository::{Repository, folder_name},
    session, theme,
    workspace::Workspace,
};

/// How often is looked whether the door has to be opened or shut.
const LOOK: Duration = Duration::from_secs(2);
/// How often is looked whether the assistant still waits for an answer.
const WATCH: Duration = Duration::from_millis(100);
/// How long is waited until what runs has ended, in steps of [`WATCH`].
const TURNS: usize = 200;
/// The notification of the system about a question. A click only brings the window back.
pub const TAG: &str = "assistant";

type Reply = Result<String, String>;

/// Lets assistants in for as long as the user wants it.
pub fn listen(window: &Window, cx: &Context<Workspace>) -> [Task<()>; 2] {
    let (sender, knocks) = async_channel::unbounded();
    let tending = cx.spawn(async move |this, cx| {
        loop {
            let looked = this.update(cx, |this, cx| {
                let session = session::session(cx);
                let is_on = session.assistants.is_on;
                let wanted = session.file().filter(|_| is_on).cloned();
                (this.door.take(), wanted)
            });
            let Ok((door, wanted)) = looked else {
                return;
            };
            let sender = sender.clone();
            let door = cx
                .background_spawn(async move { tend(door, wanted, sender) })
                .await;
            // The window keeps it: a task that is dropped at the end may leave it open.
            if this.update(cx, |this, _| this.door = door).is_err() {
                return;
            }
            cx.background_executor().timer(LOOK).await;
        }
    });
    let answering = cx.spawn_in(window, async move |this, cx| {
        while let Ok(knock) = knocks.recv().await {
            let reply = answer(&this, &knock, cx).await;
            knock.answer.say(reply);
        }
    });
    [tending, answering]
}

fn tend(door: Option<Door>, wanted: Option<PathBuf>, sender: Sender<Knock>) -> Option<Door> {
    let session = wanted?;
    if door.as_ref().is_some_and(Door::is_open) {
        return door;
    }
    drop(door);
    let knocked = move |knock| {
        let _ = sender.send_blocking(knock);
    };
    Door::open(&session, knocked)
        .inspect_err(|error| tracing::warn!(%error, "assistants cannot come in"))
        .ok()
}

/// Everything that has to be known to work out a wish.
struct Ready {
    repository: Entity<Repository>,
    edits: Edits,
    rules: Option<Rules>,
}

/// Whether the wish may be fulfilled now. It is looked at again after every wait.
fn prepare(
    this: &Workspace,
    knock: &Knock,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Result<Ready, String> {
    let assistants = &session::session(cx).assistants;
    let mut projects = assistants.projects.iter();
    let allowed = projects.find(|one| assistants.is_on && one.path == knock.project);
    let edits = match allowed {
        Some(allowed) if allowed.edits != Edits::Never => allowed.edits,
        _ => return Err("The user does not let you change this project.".into()),
    };
    let repository = this
        .projects()
        .map(|project| project.read(cx).repository().clone())
        .find(|repository| repository.read(cx).is_in(&knock.project))
        .ok_or("The project is not open in RGit. Ask the user to open it there.")?;
    if window.has_active_dialog(cx) {
        return Err("The user is busy with a dialog in RGit. Try again later.".into());
    }
    let here = repository.read(cx);
    let expected = authors::expected(here.identity(), here.remotes(), here.path(), cx);
    if let (Some(person), Wish::Commit { .. }) = (expected, &knock.wish) {
        return Err(format!(
            "Commits in this project usually come from {}, and Git would use another address. \
             Only the user can decide that, in RGit.",
            person.email
        ));
    }
    let settings = session::settings(cx);
    Ok(Ready {
        edits,
        rules: settings.inspects.then_some(settings.rules),
        repository,
    })
}

/// The wish in the words of the engine.
async fn work_out(
    ready: &Ready,
    wish: &Wish,
    cx: &mut AsyncWindowContext,
) -> Result<(Plan, Option<Step>), String> {
    let (wish, rules) = (wish.clone(), ready.rules);
    let read = ready.repository.update(cx, |repository, cx| {
        repository.read(move |repo| Ok(plan(repo, &wish, rules)), cx)
    });
    let mut plan = read.await.map_err(|error| error.to_string())??;
    if plan.operation.is_some() {
        return Ok((plan, None));
    }
    let (step, on_server) = ready.repository.read_with(cx, |repository, _| {
        let step = repository.journal().next_undo().cloned();
        (step, repository.undo_on_server(1))
    });
    let step = step.ok_or("There is nothing to undo.")?;
    plan.title = format!("Undo “{}”", step.title());
    plan.details = on_server.join("\n");
    Ok((plan, Some(step)))
}

async fn answer(this: &WeakEntity<Workspace>, knock: &Knock, cx: &mut AsyncWindowContext) -> Reply {
    let mut ready = wait_for_turn(this, knock, cx).await?;
    let (mut plan, step) = work_out(&ready, &knock.wish, cx).await?;
    let has_to_ask = plan.is_delicate
        || !plan.risks.is_empty()
        // It only looks at what is new.
        || (ready.edits == Edits::AskAlways && knock.wish != Wish::Fetch {});
    if has_to_ask {
        if !ask(this, knock, &plan, cx).await? {
            return Err("The user said no.".into());
        }
        // Meanwhile the files or the settings may have changed. A yes counts for what was shown.
        ready = wait_for_turn(this, knock, cx).await?;
        let (now, step_now) = work_out(&ready, &knock.wish, cx).await?;
        let shown = |plan: &Plan| {
            let risks: Vec<_> = plan.risks.iter().map(Risk::to_string).collect();
            (plan.title.clone(), plan.details.clone(), risks)
        };
        if shown(&now) != shown(&plan) || now.operation != plan.operation || step_now != step {
            return Err(
                "The project has changed since the user was asked. Look again, and ask \
                        again if it is still wanted."
                    .into(),
            );
        }
        plan = now;
    }
    if !knock.answer.begin() {
        return Err("Nobody waits for it any more.".into());
    }
    let who = SharedString::from(knock.who.clone());
    let end = ready
        .repository
        .update(cx, |repository, cx| match plan.operation {
            Some(operation) => repository.perform_for(who.clone(), operation, cx),
            None => repository.undo_for(who.clone(), cx),
        })
        .ok_or("Something else has just begun in RGit. Try again.")?;
    let end = end.recv().await.unwrap_or_else(|_| {
        Err("The project was closed in RGit meanwhile. Look at the status.".into())
    });
    if end.is_ok() && !has_to_ask && knock.wish != (Wish::Fetch {}) {
        let _ = this.update_in(cx, |_, window, cx| {
            let note = Notification::info(plan.title.clone()).title(who);
            window.push_notification(note, cx);
        });
    }
    end.map(|said| format!("{}: {said}", plan.title))
}

/// Waits until nothing else runs in the project.
async fn wait_for_turn(
    this: &WeakEntity<Workspace>,
    knock: &Knock,
    cx: &mut AsyncWindowContext,
) -> Result<Ready, String> {
    for _ in 0..TURNS {
        if knock.answer.is_gone() {
            break;
        }
        let ready = this
            .update_in(cx, |this, window, cx| prepare(this, knock, window, cx))
            .map_err(|_| "RGit was closed.")??;
        let is_free = ready
            .repository
            .read_with(cx, |repository, _| repository.running().is_none());
        if is_free {
            return Ok(ready);
        }
        cx.background_executor().timer(WATCH).await;
    }
    Err("Something else runs in RGit in this project. Try again later.".into())
}

/// Shows the question, and waits as long as the assistant does. Closing it is a no.
async fn ask(
    this: &WeakEntity<Workspace>,
    knock: &Knock,
    plan: &Plan,
    cx: &mut AsyncWindowContext,
) -> Result<bool, String> {
    let (sender, answers) = async_channel::bounded(1);
    let question = Question {
        who: knock.who.clone().into(),
        project: folder_name(&knock.project),
        title: plan.title.clone().into(),
        details: plan.details.clone().into(),
        risks: plan
            .risks
            .iter()
            .map(|risk| risk.to_string().into())
            .collect(),
    };
    this.update_in(cx, |_, window, cx| {
        if window.has_active_dialog(cx) {
            return Err("The user is busy with a dialog in RGit. Try again later.".to_owned());
        }
        question.open(sender, window, cx);
        Ok(())
    })
    .map_err(|_| "RGit was closed.")??;
    let is_yes = wait(this, knock, &answers, cx).await;
    if knock.answer.is_gone() {
        // Nobody would hear the answer.
        let _ = this.update_in(cx, |_, window, cx| window.close_dialog(cx));
        return Err("Nobody waits for it any more.".into());
    }
    // The dialog has to be gone before the project is looked at again.
    for _ in 0..TURNS {
        let is_open = this.update_in(cx, |_, window, cx| window.has_active_dialog(cx));
        if !is_open.unwrap_or(false) {
            break;
        }
        cx.background_executor().timer(WATCH).await;
    }
    Ok(is_yes)
}

async fn wait(
    this: &WeakEntity<Workspace>,
    knock: &Knock,
    answers: &Receiver<bool>,
    cx: &mut AsyncWindowContext,
) -> bool {
    loop {
        match answers.try_recv() {
            Ok(is_yes) => return is_yes,
            Err(TryRecvError::Closed) => return false,
            Err(TryRecvError::Empty) if knock.answer.is_gone() => return false,
            Err(TryRecvError::Empty) => cx.background_executor().timer(WATCH).await,
        }
        // Something else may have closed it.
        let is_open = this.update_in(cx, |_, window, cx| window.has_active_dialog(cx));
        if !is_open.unwrap_or(false) {
            return answers.try_recv().unwrap_or(false);
        }
    }
}

#[derive(Clone)]
struct Question {
    who: SharedString,
    project: SharedString,
    title: SharedString,
    details: SharedString,
    risks: Vec<SharedString>,
}

impl Question {
    /// Not one of the usual questions: those say yes to the Enter key, and this one comes while
    /// somebody may be typing.
    fn open(self, sender: Sender<bool>, window: &mut Window, cx: &mut App) {
        if !window.is_window_active() {
            cx.show_system_notification(SystemNotification {
                tag: TAG.into(),
                title: format!("{} asks", self.who).into(),
                body: format!("{} in {}", self.title, self.project).into(),
                actions: Vec::new(),
            });
        }
        window.open_dialog(cx, move |dialog, _, cx| {
            let (yes, no, closed) = (sender.clone(), sender.clone(), sender.clone());
            dialog
                .title(format!("{} asks", self.who))
                .w(theme::DIALOG_WIDTH)
                .overlay_closable(false)
                .on_close(move |_, _, _| {
                    let _ = closed.try_send(false);
                })
                .child(self.render(cx))
                .footer(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(controls::action("refuse").label("Don't Allow").on_click(
                            move |_, window, cx| {
                                let _ = no.try_send(false);
                                window.close_dialog(cx);
                            },
                        ))
                        .child(
                            controls::main_action("allow")
                                .when(!self.risks.is_empty(), |button| button.danger())
                                .label("Allow")
                                .on_click(move |_, window, cx| {
                                    let _ = yes.try_send(true);
                                    window.close_dialog(cx);
                                }),
                        ),
                )
        });
    }

    fn render(&self, cx: &App) -> impl IntoElement + use<> {
        let colors = cx.theme();
        v_flex()
            .gap_2()
            .text_sm()
            .child(div().font_medium().child(self.title.clone()))
            .child(
                div()
                    .text_color(colors.muted_foreground)
                    .child(format!("In {}", self.project)),
            )
            .when(!self.details.is_empty(), |body| {
                let lines = self.details.lines().map(|line| {
                    let line = if line.is_empty() { " " } else { line };
                    div().child(line.to_owned())
                });
                body.child(
                    v_flex()
                        .p_2()
                        .rounded(theme::CHIP_RADIUS)
                        .bg(colors.secondary)
                        .text_size(theme::SMALL_TEXT)
                        .children(lines.collect::<Vec<_>>()),
                )
            })
            .children(
                self.risks
                    .iter()
                    .map(|risk| div().text_color(colors.warning).child(risk.clone())),
            )
    }
}

/// How this program is started for an assistant.
fn program() -> String {
    std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "rgit".into())
}

pub fn copy_command(cx: &mut App) {
    let command = format!(
        "claude mcp add --scope user rgit -- \"{}\" --mcp",
        program()
    );
    cx.write_to_clipboard(ClipboardItem::new_string(command));
}

pub fn copy_settings(cx: &mut App) {
    let settings = serde_json::json!({
        "mcpServers": { "rgit": { "command": program(), "args": ["--mcp"] } }
    });
    cx.write_to_clipboard(ClipboardItem::new_string(format!("{settings:#}")));
}

/// Opens a project to assistants. The user is asked about every change until they say otherwise.
pub fn allow(path: PathBuf, cx: &mut App) {
    session::update(cx, |session| {
        let projects = &mut session.assistants.projects;
        if !projects.iter().any(|one| one.path == path) {
            projects.push(Allowed {
                path,
                edits: Edits::AskAlways,
            });
        }
    });
}

pub fn set_edits(path: &std::path::Path, edits: Edits, cx: &mut App) {
    session::update(cx, |session| {
        let mut projects = session.assistants.projects.iter_mut();
        if let Some(project) = projects.find(|one| one.path == path) {
            project.edits = edits;
        }
    });
}

pub fn forbid(path: &std::path::Path, cx: &mut App) {
    session::update(cx, |session| {
        session.assistants.projects.retain(|one| one.path != path);
    });
}
