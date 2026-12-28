//! What is being done right now: the button that was pressed, the line below the bar, and the
//! words beside it.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, Bounds, Context, Entity, Hsla, IntoElement, ParentElement as _, Pixels, SharedString,
    Styled as _, Task, Window,
    assets::IconName,
    canvas,
    component::{ActiveTheme as _, Disableable as _, Icon, button::Button, h_flex},
    div, fill, point,
    prelude::FluentBuilder as _,
    size,
};
use rgit_core::{Headway, News, Operation, Stage, Watch};

use crate::{controls, motion, repository::Repository, stacks::counted, theme};

/// How often a running command is looked at.
const LOOK: Duration = Duration::from_millis(90);
/// The button shows how it went for so long.
const ECHO: Duration = Duration::from_millis(1600);
/// The line goes out when everything is done.
const FADE: Duration = Duration::from_millis(700);
/// Only who waits longer than this wants to know how long, or to stop it.
const LONG: Duration = Duration::from_secs(2);

/// The button in the bar it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Fetch,
    Pull,
    Push,
    /// The repository is read for the first time.
    Open,
    Other,
}

impl Kind {
    pub fn of(operation: &Operation) -> Self {
        match operation {
            Operation::Fetch => Self::Fetch,
            Operation::Pull { .. } => Self::Pull,
            operation if operation.is_push() => Self::Push,
            _ => Self::Other,
        }
    }
}

/// What the user reads while it runs.
pub fn words(operation: &Operation) -> SharedString {
    match operation {
        Operation::Fetch => "Fetching".into(),
        Operation::Pull { .. } => "Pulling".into(),
        Operation::Push { branch, .. } => format!("Pushing {branch}").into(),
        Operation::PushTag { name, .. } => format!("Pushing tag {name}").into(),
        Operation::SendStack { branches, .. } => {
            format!("Pushing {}", counted(branches.len(), "branch")).into()
        }
        operation => operation.title().into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Done,
    Failed,
    /// It goes on in another way: conflicts have their own page, and who stops it knows.
    Quiet,
}

pub struct Doing {
    pub kind: Kind,
    pub words: SharedString,
    pub watch: Watch,
    pub asks_server: bool,
    /// Something else has to be done first.
    pub waits: bool,
    pub is_shown: bool,
}

#[derive(Default)]
pub struct Activity {
    doing: Option<Doing>,
    since: Option<Instant>,
    headway: Option<Headway>,
    /// How much is done. It never goes back, also when Git begins with the next server.
    whole: f32,
    ended: Option<(Instant, End)>,
    looking: Option<Task<()>>,
    /// Where the line is drawn, and when.
    drawn: Rc<Cell<(f32, Option<Instant>)>>,
}

/// How a button looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Usual,
    Running,
    Done,
    Failed,
}

impl Activity {
    pub fn begin(&mut self, doing: Doing, cx: &mut Context<Self>) {
        // It has waited for its turn, or gets its name only now: for the user it began with the
        // click.
        let before = self.doing.as_ref().filter(|_| self.ended.is_none());
        let has_waited = before.is_some_and(|before| before.waits || !before.is_shown);
        if !has_waited || self.since.is_none() {
            self.since = Some(Instant::now());
        }
        self.doing = Some(doing);
        self.headway = None;
        self.whole = 0.;
        self.ended = None;
        self.drawn.set((0., None));
        self.looking = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let goes_on = this.update(cx, Self::look);
                if !goes_on.unwrap_or_default() {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn look(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(doing) = self.doing.as_ref().filter(|_| self.ended.is_none()) else {
            return false;
        };
        let headway = doing.watch.headway();
        let is_long = self.is_long();
        if headway != self.headway || is_long {
            let whole = headway.as_ref().map_or(0., Headway::whole);
            self.whole = self.whole.max(whole);
            self.headway = headway;
            if doing.is_shown {
                cx.notify();
            }
        }
        true
    }

    /// It takes long enough to be worth a look.
    pub fn show(&mut self, cx: &mut Context<Self>) {
        if let Some(doing) = &mut self.doing {
            doing.is_shown = true;
            cx.notify();
        }
    }

    /// The repository is there. Whatever has begun meanwhile goes on.
    pub fn opened(&mut self, cx: &mut Context<Self>) {
        if self.is_opening() {
            self.end(End::Quiet, cx);
        }
    }

    pub fn is_opening(&self) -> bool {
        self.doing
            .as_ref()
            .is_some_and(|doing| doing.kind == Kind::Open)
    }

    pub fn end(&mut self, end: End, cx: &mut Context<Self>) {
        if self.ended.is_some() || self.doing.is_none() {
            return;
        }
        let was_shown = self.doing.as_ref().is_some_and(|doing| doing.is_shown);
        if !was_shown || end == End::Quiet {
            self.doing = None;
            self.looking = None;
            return cx.notify();
        }
        self.ended = Some((Instant::now(), end));
        self.looking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ECHO).await;
            let _ = this.update(cx, |this, cx| {
                this.doing = None;
                this.ended = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn shown(&self) -> Option<&Doing> {
        self.doing.as_ref().filter(|doing| doing.is_shown)
    }

    fn is_long(&self) -> bool {
        self.since.is_some_and(|since| since.elapsed() >= LONG)
    }

    pub fn mark(&self, kind: Kind) -> Mark {
        if self.shown().is_none_or(|doing| doing.kind != kind) {
            return Mark::Usual;
        }
        match self.ended {
            None => Mark::Running,
            Some((_, End::Done)) => Mark::Done,
            Some(_) => Mark::Failed,
        }
    }

    /// One line about what goes on. `None` when nothing does.
    pub fn line(&self) -> Option<SharedString> {
        let doing = self.shown().filter(|_| self.ended.is_none())?;
        let seconds = self.since.filter(|_| self.is_long());
        let seconds = seconds.map(|since| since.elapsed().as_secs());
        Some(line(doing, self.headway.as_ref(), seconds).into())
    }

    /// Only what can be ended without leaving a half behind.
    fn can_stop(&self) -> bool {
        let doing = self.shown().filter(|_| self.ended.is_none());
        doing.is_some_and(|doing| {
            !doing.waits && matches!(doing.kind, Kind::Fetch | Kind::Push) && self.is_long()
        })
    }
}

fn line(doing: &Doing, headway: Option<&Headway>, seconds: Option<u64>) -> String {
    let mut parts = vec![doing.words.to_string()];
    if doing.waits {
        parts.push("waiting for its turn".into());
    } else if let Some(headway) = headway {
        let stage = match headway.stage {
            Stage::Preparing => "preparing",
            Stage::Sending => "sending",
            Stage::Receiving => "receiving",
            Stage::Unpacking => "unpacking",
            Stage::Updating => "updating files",
            Stage::Moving => "moving commits",
        };
        parts.push(match headway.part {
            Some(part) => format!("{stage} {:.0}%", part * 100.),
            None => stage.into(),
        });
        // `1.20 MiB | 300.00 KiB/s`
        parts.extend(
            headway
                .amount
                .as_ref()
                .map(|all| all.replace(" | ", " at ")),
        );
    } else if doing.asks_server {
        parts.push("asking the server".into());
    }
    if let Some(seconds) = seconds {
        parts.push(format!("{seconds} s"));
    }
    parts.join(", ")
}

/// What a fetch has brought, in one sentence.
pub fn told(news: &News) -> String {
    let listed = |names: &[String]| {
        let shown = names.iter().take(3).map(String::as_str);
        let shown = shown.collect::<Vec<_>>().join(", ");
        match names.len().saturating_sub(3) {
            0 => shown,
            more => format!("{shown} and {more} more"),
        }
    };
    match (&news.changed[..], &news.gone[..]) {
        ([], []) => "Fetched. Nothing new".into(),
        ([], gone) => format!("Gone from the server: {}", listed(gone)),
        (changed, []) => format!("New commits in {}", listed(changed)),
        (changed, gone) => format!("New commits in {}. Gone: {}", listed(changed), listed(gone)),
    }
}

/// The button says itself what became of the click. Its size stays.
pub fn dressed(button: Button, usual: IconName, mark: Mark, cx: &App) -> Button {
    let colors = cx.theme();
    match mark {
        Mark::Usual => button.icon(usual),
        Mark::Running if motion::is_on(cx) => {
            let turning = if usual == IconName::RefreshCw {
                usual
            } else {
                IconName::LoaderCircle
            };
            controls::lit(button.icon(usual), cx)
                .disabled(false)
                .loading_icon(turning)
                .loading(true)
        }
        Mark::Running => controls::lit(button.icon(IconName::Ellipsis), cx).disabled(false),
        Mark::Done => button.icon(Icon::new(IconName::Check).text_color(colors.success)),
        Mark::Failed => button.icon(Icon::new(IconName::X).text_color(colors.danger)),
    }
}

/// The words beside the buttons, with a way out.
pub fn note(
    activity: &Entity<Activity>,
    repository: Entity<Repository>,
    cx: &App,
) -> impl IntoElement + use<> {
    let this = activity.read(cx);
    let can_stop = this.can_stop();
    h_flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .px_2()
        .gap_2()
        .when_some(this.line(), |row, line| {
            row.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(cx.theme().muted_foreground)
                    .child(line),
            )
        })
        .when(can_stop, |row| {
            row.child(
                controls::text("stop it", true, cx)
                    .flex_none()
                    .label("Stop")
                    .on_click(move |_, _, cx| repository.read(cx).stop(cx)),
            )
        })
}

/// A thin line below the bar: how much is done, or a light that runs while nobody knows.
pub fn rail(activity: &Entity<Activity>, cx: &App) -> Option<impl IntoElement + use<>> {
    let this = activity.read(cx);
    this.shown()?;
    let (whole, ended, drawn) = (this.whole, this.ended, this.drawn.clone());
    let colors = cx.theme();
    let color = match ended {
        Some((_, End::Failed)) => colors.danger,
        Some(_) => colors.success,
        None => colors.primary,
    };
    Some(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                paint(
                    bounds,
                    whole,
                    ended.map(|(at, _)| at),
                    color,
                    &drawn,
                    window,
                    cx,
                );
            },
        )
        .absolute()
        .left_0()
        .right_0()
        .h(theme::MARK_WIDTH),
    )
}

fn paint(
    bounds: Bounds<Pixels>,
    whole: f32,
    ended: Option<Instant>,
    color: Hsla,
    drawn: &Cell<(f32, Option<Instant>)>,
    window: &mut Window,
    cx: &App,
) {
    let light = ended.map_or(1., |at| 1. - motion::part(at.elapsed(), FADE));
    if light <= 0. {
        return;
    }
    let moves = motion::is_on(cx);
    let mut piece = |from: f32, to: f32, strength: f32| {
        let (from, to) = (from.clamp(0., 1.), to.clamp(0., 1.));
        let origin = bounds.origin + point(bounds.size.width * from, Pixels::ZERO);
        let part = size(bounds.size.width * (to - from), bounds.size.height);
        let color = color.opacity(strength * light);
        window.paint_quad(fill(Bounds::new(origin, part), color));
    };
    piece(0., 1., 0.18);
    let (mut at, before) = drawn.get();
    let target = if ended.is_some() { 1. } else { whole };
    let passed = before.map_or(0., |before| before.elapsed().as_secs_f32().min(0.05));
    motion::approach(&mut at, target, passed, 9., cx);
    drawn.set((at, Some(Instant::now())));
    piece(0., at, 0.95);
    if moves && ended.is_none() {
        // The light runs through what is still open, so it is seen that it lives.
        let round = (motion::clock().as_secs_f32() / 1.3).fract();
        let head = at + (1. - at) * round * 1.25;
        for ix in 0..12_u8 {
            let late = f32::from(ix) / 12.;
            let from = (head - 0.018 * f32::from(ix + 1)).max(at);
            let to = (head - 0.018 * f32::from(ix)).max(at);
            piece(from, to, 0.85 * (1. - late));
        }
    }
    if moves || ended.is_some() {
        window.request_animation_frame();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doing(words: &'static str, waits: bool) -> Doing {
        Doing {
            kind: Kind::Push,
            words: words.into(),
            watch: Watch::default(),
            asks_server: true,
            waits,
            is_shown: true,
        }
    }

    #[test]
    fn the_line_says_what_goes_on() {
        let push = doing("Pushing main", false);
        assert_eq!(line(&push, None, None), "Pushing main, asking the server");
        let headway = Headway {
            stage: Stage::Sending,
            part: Some(0.45),
            amount: Some("1.20 MiB | 300.00 KiB/s".into()),
        };
        assert_eq!(
            line(&push, Some(&headway), Some(7)),
            "Pushing main, sending 45%, 1.20 MiB at 300.00 KiB/s, 7 s"
        );
        assert_eq!(
            line(&doing("Pushing main", true), None, None),
            "Pushing main, waiting for its turn"
        );
    }

    #[test]
    fn a_fetch_tells_what_has_come() {
        let news = |changed: &[&str], gone: &[&str]| {
            let all = |names: &[&str]| names.iter().map(ToString::to_string).collect();
            told(&News {
                changed: all(changed),
                gone: all(gone),
            })
        };
        assert_eq!(news(&[], &[]), "Fetched. Nothing new");
        assert_eq!(news(&["o/a"], &[]), "New commits in o/a");
        assert_eq!(
            news(&["a", "b", "c", "d", "e"], &["x"]),
            "New commits in a, b, c and 2 more. Gone: x"
        );
    }
}
