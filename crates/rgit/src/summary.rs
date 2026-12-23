//! What the commits say about the project: how much, when, who and where, as a page of charts.
//!
//! Git is read once and counted in the background. Every chart shows the same slice: one period,
//! and everybody or one person.

use std::{cell::Cell, rc::Rc, sync::Arc, time::Instant};

use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, CursorStyle, Div, Entity,
    EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseMoveEvent,
    ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
    assets::IconName,
    canvas,
    component::{ActiveTheme as _, StyledExt as _, h_flex, scroll::ScrollableElement as _, v_flex},
    div, point,
    prelude::FluentBuilder as _,
};
use rgit_core::{Digest, ObjectId, Ranked, SIZES, Slice, Span, Statistics, TREND, WEEKS};
use serde::{Deserialize, Serialize};

use crate::{
    actions::{SelectNext, SelectPrevious},
    chart::{self, Calendar, Clock, Columns, Curve, Mirror, Series, float, large, round_up, short},
    controls::{self, OnPick},
    files::header,
    motion::{self, Motion},
    repository::{Repository, RepositoryEvent},
    session, theme, time,
};

/// Lines are counted for so many of the newest commits: Git has to compare every file of them.
const COUNTED: usize = 10_000;
/// The first charts with lines come soon, the rest follows.
const FIRST: usize = 200;
const TOGETHER: usize = 2_000;
/// People in the list, before and after "Show more".
const PEOPLE: usize = 8;
const MANY_PEOPLE: usize = 60;
/// How long the light needs for a way along the curve, in seconds.
const TRAVEL: f32 = 7.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Period {
    Month,
    Quarter,
    Year,
    #[default]
    All,
}

impl Period {
    const ALL: [Self; 4] = [Self::Month, Self::Quarter, Self::Year, Self::All];

    fn name(self) -> &'static str {
        match self {
            Self::Month => "30 days",
            Self::Quarter => "90 days",
            Self::Year => "Year",
            Self::All => "All time",
        }
    }

    fn days(self) -> Option<u32> {
        match self {
            Self::Month => Some(30),
            Self::Quarter => Some(90),
            Self::Year => Some(365),
            Self::All => None,
        }
    }

    /// What it is compared with.
    fn before(self) -> &'static str {
        match self {
            Self::Month => "30 days before",
            Self::Quarter => "90 days before",
            Self::Year => "the year before",
            Self::All => "",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chart {
    Commits,
    Lines,
    Growth,
    Calendar,
    Clock,
}

const CHARTS: usize = 5;

/// What the mouse is over. A point in time is the same one in all charts along the time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hovered {
    chart: Chart,
    ix: usize,
}

#[derive(Default)]
struct Drawn {
    tiles: Series,
    commits: Series,
    lines: Series,
    growth: Series,
    calendar: Series,
    clock: Series,
    sizes: Series,
    people: Series,
    trends: Series,
    files: Series,
    kinds: Series,
    words: Series,
}

impl Drawn {
    fn all(&self) -> [&Series; 12] {
        [
            &self.tiles,
            &self.commits,
            &self.lines,
            &self.growth,
            &self.calendar,
            &self.clock,
            &self.sizes,
            &self.people,
            &self.trends,
            &self.files,
            &self.kinds,
            &self.words,
        ]
    }
}

/// Everything of a chart that does not move: its scale and its words.
#[derive(Default)]
struct Scales {
    dates: Vec<String>,
    commits: Vec<(f32, String)>,
    lines: Vec<(f32, String)>,
    lines_zero: f32,
    lines_cut: Vec<bool>,
    growth: Vec<(f32, String)>,
    growth_zero: f32,
    net: Vec<i64>,
    months: Vec<(usize, String)>,
    outside: Vec<bool>,
}

pub struct Summary {
    repository: Entity<Repository>,
    statistics: Arc<Statistics>,
    digest: Digest,
    scales: Rc<Scales>,
    drawn: Drawn,
    /// The name, not the number: the numbers change when the commits are read again.
    person: Option<Arc<str>>,
    /// What the numbers are about. Another tab can choose another period.
    counted: Option<Period>,
    shows_more: bool,
    /// Something was read, even if it was nothing.
    is_read: bool,
    is_counting: bool,
    /// It is on the screen. Behind the graph it does not read.
    is_open: bool,
    is_outdated: bool,
    problem: Option<SharedString>,
    hovered: Option<Hovered>,
    places: [Rc<Cell<Bounds<Pixels>>>; CHARTS],
    width: Rc<Cell<Pixels>>,
    scroll: ScrollHandle,
    started: Instant,
    focus: FocusHandle,
    reading: Option<Task<()>>,
    counting: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

pub enum SummaryEvent {
    /// To this commit in the graph.
    Reveal(ObjectId),
    /// To the commits that have changed this file.
    Find(String),
    Close,
}

impl EventEmitter<SummaryEvent> for Summary {}

impl Summary {
    pub fn new(repository: Entity<Repository>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&repository, |this, _, event, cx| {
            if matches!(event, RepositoryEvent::HistoryReplaced) {
                this.is_outdated = true;
                this.read(cx);
            }
        });
        let settings = cx.observe_global::<session::Session>(|this, cx| {
            let period = session::settings(cx).summary_period;
            if this.is_open && this.counted.is_some_and(|counted| counted != period) {
                this.count(cx);
            }
        });
        Self {
            repository,
            statistics: Arc::default(),
            digest: Digest::default(),
            scales: Rc::default(),
            drawn: Drawn::default(),
            person: None,
            counted: None,
            shows_more: false,
            is_read: false,
            is_counting: false,
            is_open: false,
            is_outdated: true,
            problem: None,
            hovered: None,
            places: Default::default(),
            width: Rc::default(),
            scroll: ScrollHandle::new(),
            started: Instant::now(),
            focus: cx.focus_handle(),
            reading: None,
            counting: None,
            _subscriptions: [subscription, settings],
        }
    }

    pub fn set_open(&mut self, is_open: bool, cx: &mut Context<Self>) {
        self.is_open = is_open;
        self.hovered = None;
        if is_open {
            for series in self.drawn.all() {
                series.restart();
            }
            self.scroll.set_offset(point(Pixels::ZERO, Pixels::ZERO));
            self.read(cx);
            // Another day may have begun, and the period may have been changed in another tab.
            if self.is_read {
                self.count(cx);
            }
        }
        cx.notify();
    }

    pub fn digest(&self) -> &Digest {
        &self.digest
    }

    pub fn is_counting(&self) -> bool {
        self.is_counting
    }

    /// Reads the commits, and then counts their lines, a part after the other.
    fn read(&mut self, cx: &mut Context<Self>) {
        if !self.is_open || !self.is_outdated {
            return;
        }
        let Some(refs) = self.repository.read(cx).refs().cloned() else {
            return;
        };
        self.is_outdated = false;
        self.is_counting = true;
        let known = self.statistics.clone();
        let repository = self.repository.clone();
        self.reading = Some(cx.spawn(async move |this, cx| {
            let commits = repository.read_with(cx, |repository, cx| {
                repository.read(move |repo| repo.statistics(&refs, &known), cx)
            });
            let mut statistics = match commits.await {
                Ok(statistics) => Arc::new(statistics),
                Err(error) => {
                    let _ = this.update(cx, |this, cx| this.failed(&error, cx));
                    return;
                }
            };
            let mut counted = 0;
            loop {
                let is_done = statistics.is_counted() || counted >= COUNTED;
                let shown = statistics.clone();
                let is_alive = this.update(cx, |this, cx| {
                    this.statistics = shown;
                    this.is_counting = !is_done;
                    this.problem = None;
                    this.count(cx);
                });
                if is_done || is_alive.is_err() {
                    return;
                }
                let next = if counted == 0 { FIRST } else { TOGETHER };
                counted += next;
                let lines = repository.read_with(cx, |repository, cx| {
                    let mut statistics = Statistics::clone(&statistics);
                    let job = move |repo: &rgit_core::Repo| {
                        repo.count_lines(&mut statistics, next)?;
                        Ok(statistics)
                    };
                    repository.read(job, cx)
                });
                match lines.await {
                    Ok(counted) => statistics = Arc::new(counted),
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| this.failed(&error, cx));
                        return;
                    }
                }
            }
        }));
    }

    fn failed(&mut self, error: &rgit_core::Error, cx: &mut Context<Self>) {
        self.problem = Some(error.to_string().into());
        self.is_counting = false;
        // The next change, or opening the page again, is another try.
        self.is_outdated = true;
        cx.notify();
    }

    /// Counts the chosen slice in the background. The old one stays until then.
    fn count(&mut self, cx: &mut Context<Self>) {
        let statistics = self.statistics.clone();
        let period = session::settings(cx).summary_period;
        self.counted = Some(period);
        let person = self.person.as_ref();
        let person = person.and_then(|name| statistics.people.iter().position(|one| one == name));
        if person.is_none() {
            // Their commits may be gone. Then it is about everybody, and has to say so.
            self.person = None;
        }
        let slice = Slice {
            days: period.days(),
            person,
        };
        let now = time::now();
        let digest = cx.background_spawn(async move { statistics.digest(slice, now) });
        self.counting = Some(cx.spawn(async move |this, cx| {
            let digest = digest.await;
            let _ = this.update(cx, |this, cx| this.show(digest, cx));
        }));
    }

    fn show(&mut self, digest: Digest, cx: &mut Context<Self>) {
        self.is_read = true;
        self.hovered = None;
        let totals = &digest.totals;
        let set = |series: &Series, values: Vec<f32>| series.set(values, cx);
        set(
            &self.drawn.tiles,
            vec![
                float(totals.commits),
                float(totals.people),
                float(totals.active_days),
                float(digest.streak),
                large(totals.added),
                large(totals.removed),
            ],
        );
        let mut scales = Scales {
            dates: (digest.buckets.iter())
                .map(|bucket| time::tick(bucket.day, digest.days.1 - digest.days.0 > 366))
                .collect(),
            ..Scales::default()
        };

        let commits = digest.buckets.iter().map(|bucket| bucket.commits);
        let most = round_up(largest(commits.clone().map(u64::from)));
        scales.commits = marks(&[0., most / 2., most], 0., most);
        set(
            &self.drawn.commits,
            commits.map(|count| large(count.into()) / most).collect(),
        );

        let added = digest.buckets.iter().map(|bucket| bucket.added);
        let removed = digest.buckets.iter().map(|bucket| bucket.removed);
        let end = scale_end(added.clone().chain(removed.clone()).collect());
        let above = round_up(largest(added.clone()).min(end));
        let below = round_up(largest(removed.clone()).min(end));
        let whole = above + below;
        scales.lines = marks(&[-below, 0., above], -below, above);
        scales.lines_zero = below / whole;
        let (up, down) = (added.map(large), removed.map(large));
        scales.lines_cut = (up.clone().map(|lines| lines > above))
            .chain(down.clone().map(|lines| lines > below))
            .collect();
        set(
            &self.drawn.lines,
            up.map(|lines| lines.min(above) / whole)
                .chain(down.map(|lines| lines.min(below) / whole))
                .collect(),
        );

        let mut sum = 0_i64;
        for bucket in &digest.buckets {
            sum = sum.saturating_add_unsigned(bucket.added);
            sum = sum.saturating_sub_unsigned(bucket.removed);
            scales.net.push(sum);
        }
        let most = scales.net.iter().copied().max().unwrap_or(0).max(0);
        let least = scales.net.iter().copied().min().unwrap_or(0).min(0);
        let most = round_up(large(most.unsigned_abs()));
        let least = if least < 0 {
            -round_up(large(least.unsigned_abs()))
        } else {
            0.
        };
        let whole = most - least;
        scales.growth = marks(&[least, 0., most / 2., most], least, most);
        scales.growth_zero = -least / whole;
        set(
            &self.drawn.growth,
            scales.net.iter().map(|sum| signed(*sum) / whole).collect(),
        );

        let days = digest.calendar.iter().map(|day| u64::from(day.commits));
        let most = largest(days.clone()).max(1.);
        set(
            &self.drawn.calendar,
            days.map(|count| match count {
                0 => 0.,
                // One commit can be seen, and a busy day does not hide all others.
                _ => 0.22 + 0.78 * (large(count) / most).sqrt(),
            })
            .collect(),
        );
        let day_of = |ix: usize| i64::try_from(ix).map_or(0, |ix| digest.calendar_start + ix);
        scales.outside = (0..WEEKS * 7)
            .map(|ix| !(digest.days.0..=digest.days.1).contains(&day_of(ix)))
            .collect();
        scales.months = (0..WEEKS - 1)
            .filter_map(|week| Some((week, time::new_month(day_of(week * 7))?)))
            .collect();

        let hours = digest.clock.iter().flatten().copied().map(u64::from);
        let most = largest(hours.clone()).max(1.);
        set(
            &self.drawn.clock,
            hours.map(|count| large(count) / most).collect(),
        );
        let sizes = digest.sizes.iter().copied().map(u64::from);
        set(&self.drawn.sizes, parts(sizes));

        let people = digest.people.iter().take(MANY_PEOPLE);
        set(
            &self.drawn.people,
            parts(people.clone().map(|person| person.commits as u64)),
        );
        set(
            &self.drawn.trends,
            people
                .flat_map(|person| parts(person.trend.iter().copied().map(u64::from)))
                .collect(),
        );
        let by_commits = |rows: &[Ranked]| parts(rows.iter().map(|row| row.commits as u64));
        set(&self.drawn.files, by_commits(&digest.files));
        set(&self.drawn.words, by_commits(&digest.words));
        set(
            &self.drawn.kinds,
            parts(digest.kinds.iter().map(|row| row.lines)),
        );
        self.scales = Rc::new(scales);
        self.digest = digest;
        cx.notify();
    }

    pub fn choose_period(&mut self, period: Period, cx: &mut Context<Self>) {
        session::update(cx, |session| session.settings.summary_period = period);
        self.count(cx);
        cx.notify();
    }

    /// Everything about one person. The same one again is everybody.
    pub fn choose_person(&mut self, name: Option<Arc<str>>, cx: &mut Context<Self>) {
        self.person = name.filter(|name| self.person.as_ref() != Some(name));
        self.count(cx);
        cx.notify();
    }

    fn scroll_by(&mut self, way: f32, cx: &mut Context<Self>) {
        let offset = self.scroll.offset();
        let most = self.scroll.max_offset().y;
        let y = (offset.y + theme::row_height() * way).clamp(-most, Pixels::ZERO);
        self.scroll.set_offset(point(offset.x, y));
        cx.notify();
    }

    fn name_of(&self, person: usize) -> SharedString {
        let name = self.statistics.people.get(person);
        name.map_or_else(SharedString::default, |name| name.clone().into())
    }

    /// The time a point of the curves stands for.
    fn when(&self, ix: usize) -> String {
        let Some(bucket) = self.digest.buckets.get(ix) else {
            return String::new();
        };
        match self.digest.span {
            Span::Day => time::full_day(bucket.day),
            Span::Week => format!("Week of {}", time::full_day(bucket.day)),
            Span::Month => time::tick(bucket.day, true),
        }
    }

    /// What the note at the mouse says: the number first, then what it is about.
    fn told(&self, hovered: Hovered) -> Option<(String, String)> {
        let Hovered { chart, ix } = hovered;
        Some(match chart {
            Chart::Commits => {
                let bucket = self.digest.buckets.get(ix)?;
                (commits(bucket.commits as usize), self.when(ix))
            }
            Chart::Lines => {
                let bucket = self.digest.buckets.get(ix)?;
                let lines = format!("+{} −{}", short(bucket.added), short(bucket.removed));
                (lines, self.when(ix))
            }
            Chart::Growth => {
                let net = *self.scales.net.get(ix)?;
                (format!("{} lines", with_sign(net)), self.when(ix))
            }
            Chart::Calendar => {
                let day = self.digest.calendar.get(ix)?;
                let date = self.digest.calendar_start + i64::try_from(ix).ok()?;
                (commits(day.commits as usize), time::full_day(date))
            }
            Chart::Clock => {
                let count = *self.digest.clock.get(ix / 24)?.get(ix % 24)?;
                let day = chart::DAYS.get(ix / 24)?;
                let hour = ix % 24;
                (
                    commits(count as usize),
                    format!("{day}, {hour:02}:00 to {:02}:00", hour + 1),
                )
            }
        })
    }

    fn find_at(&self, chart: Chart, at: Point<Pixels>) -> Option<usize> {
        let bounds = self.places[chart as usize].get();
        match chart {
            Chart::Commits | Chart::Lines | Chart::Growth => {
                chart::point_at(at, bounds, self.digest.buckets.len())
            }
            Chart::Calendar => {
                chart::day_at(at, bounds).filter(|ix| self.scales.outside.get(*ix) == Some(&false))
            }
            Chart::Clock => chart::hour_at(at, bounds),
        }
    }

    /// The point under the mouse, also for the other charts along the same time.
    fn hovered_in(&self, chart: Chart) -> Option<usize> {
        let along_time = |chart| matches!(chart, Chart::Commits | Chart::Lines | Chart::Growth);
        self.hovered
            .filter(|hovered| {
                hovered.chart == chart || (along_time(hovered.chart) && along_time(chart))
            })
            .map(|hovered| hovered.ix)
    }

    /// The place of a chart, with the note at the mouse.
    fn render_chart(
        &self,
        chart: Chart,
        height: Pixels,
        paint: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let place = self.places[chart as usize].clone();
        let bounds = place.get();
        let hovered = self.hovered.filter(|hovered| hovered.chart == chart);
        let opens = chart == Chart::Calendar
            && hovered.is_some_and(|hovered| self.day_opens(hovered.ix).is_some());
        let note = hovered.and_then(|hovered| self.told(hovered));
        let mouse = self.mouse_in(chart, hovered, bounds);
        let colors = cx.theme();
        div()
            .id(SharedString::from(format!("{chart:?}")))
            .relative()
            .w_full()
            .h(height)
            .when(opens, |place| place.cursor(CursorStyle::PointingHand))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let ix = this.find_at(chart, event.position);
                let hovered = ix.map(|ix| Hovered { chart, ix });
                if this.hovered != hovered {
                    this.hovered = hovered;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(move |this, is_over: &bool, _, cx| {
                if !is_over && this.hovered.is_some_and(|hovered| hovered.chart == chart) {
                    this.hovered = None;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(hovered) = this.hovered.filter(|_| chart == Chart::Calendar)
                    && let Some(id) = this.day_opens(hovered.ix)
                {
                    cx.emit(SummaryEvent::Reveal(id));
                }
            }))
            .child(
                canvas(
                    move |bounds, _, _| place.set(bounds),
                    move |bounds, (), window, cx| paint(bounds, window, cx),
                )
                .size_full(),
            )
            .children(note.zip(mouse).map(|((number, about), at)| {
                let is_right = at.x > bounds.size.width / 2.;
                let gap = theme::ENTRY;
                div()
                    .absolute()
                    .top(at.y)
                    .map(|note| {
                        if is_right {
                            note.right(bounds.size.width - at.x + gap)
                        } else {
                            note.left(at.x + gap)
                        }
                    })
                    .px_2p5()
                    .py_1p5()
                    .rounded(colors.radius)
                    .border_1()
                    .border_color(colors.input)
                    .bg(colors.popover)
                    .whitespace_nowrap()
                    .child(div().text_sm().font_semibold().child(number))
                    .child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(about),
                    )
            }))
    }

    /// Where the note stands. It goes with the point and not with the mouse, so it does not shake.
    fn mouse_in(
        &self,
        chart: Chart,
        hovered: Option<Hovered>,
        bounds: Bounds<Pixels>,
    ) -> Option<Point<Pixels>> {
        let ix = hovered?.ix;
        let (part, y) = match chart {
            Chart::Commits | Chart::Lines | Chart::Growth => {
                let count = float(self.digest.buckets.len().max(1));
                let room = bounds.size.width - theme::AXIS_WIDTH;
                let x = theme::AXIS_WIDTH + room * ((float(ix) + 0.5) / count);
                return Some(point(x, theme::SMALL_TEXT));
            }
            Chart::Calendar => {
                let room = bounds.size.width - theme::DAY_NAME_WIDTH;
                let step = (room / float(WEEKS)).min(theme::CELL_MOST);
                let y = theme::AXIS_HEIGHT + step * float(ix % 7);
                return Some(point(
                    theme::DAY_NAME_WIDTH + step * (float(ix / 7) + 0.5),
                    y,
                ));
            }
            Chart::Clock => {
                let height = bounds.size.height - theme::AXIS_HEIGHT;
                ((float(ix % 24) + 0.5) / 24., height * (float(ix / 24) / 7.))
            }
        };
        let room = bounds.size.width - theme::DAY_NAME_WIDTH;
        Some(point(theme::DAY_NAME_WIDTH + room * part, y))
    }

    fn day_opens(&self, ix: usize) -> Option<ObjectId> {
        self.digest.calendar.get(ix)?.newest
    }

    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let chosen = session::settings(cx).summary_period;
        let periods = Period::ALL.map(|period| -> (SharedString, bool, OnPick) {
            let pick = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.choose_period(period, cx);
            });
            (period.name().into(), period == chosen, Box::new(pick))
        });
        let about = match (&self.problem, self.is_counting) {
            (Some(_), _) => String::new(),
            (None, true) if self.is_read => "Counting lines…".into(),
            (None, true) => "Reading commits…".into(),
            (None, false) => {
                let (first, last) = self.digest.days;
                format!("{} to {}", time::full_day(first), time::full_day(last))
            }
        };
        let colors = cx.theme();
        header(cx)
            .child(div().flex_none().font_semibold().child("Summary"))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(about),
            )
            .child(div().flex_1())
            .children(self.person.clone().map(|name| {
                h_flex()
                    .flex_none()
                    .gap_1()
                    .pl_2()
                    .rounded(colors.radius)
                    .bg(colors.list_active)
                    .text_sm()
                    .child(SharedString::from(name))
                    .child(
                        controls::icon("everybody")
                            .size(theme::SEGMENT_HEIGHT)
                            .icon(IconName::X)
                            .tooltip("Show everybody")
                            .on_click(cx.listener(|this, _, _, cx| this.choose_person(None, cx))),
                    )
            }))
            .child(controls::segments(periods, cx))
    }

    fn render_tiles(&self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let shown = self.drawn.tiles.show(true, window, cx).values;
        let now = |ix: usize| short(rounded(shown.get(ix).copied().unwrap_or_default()));
        let totals = &self.digest.totals;
        let before = self.digest.before.as_ref();
        let period = session::settings(cx).summary_period;
        let compare = |now: usize, before: Option<usize>| -> String {
            match before {
                Some(before) if now == before => format!("as many as {}", period.before()),
                Some(before) if now > before => {
                    format!(
                        "{} more than {}",
                        short((now - before) as u64),
                        period.before()
                    )
                }
                Some(before) => {
                    format!(
                        "{} fewer than {}",
                        short((before - now) as u64),
                        period.before()
                    )
                }
                None => String::new(),
            }
        };
        let or = |text: String, other: String| if text.is_empty() { other } else { text };
        let days = usize::try_from(self.digest.days.1 - self.digest.days.0 + 1).unwrap_or(1);
        let share = totals.active_days * 100 / days.max(1);
        let average = (totals.added + totals.removed)
            / totals
                .commits
                .saturating_sub(totals.merges + self.digest.uncounted)
                .max(1) as u64;
        let colors = cx.theme();
        let plain = |value: String| div().child(value).into_any_element();
        let tiles = [
            (
                "Commits",
                plain(now(0)),
                or(
                    compare(totals.commits, before.map(|before| before.commits)),
                    match totals.merges {
                        0 => "no merges".into(),
                        merges => format!("{} of them merges", short(merges as u64)),
                    },
                ),
            ),
            (
                "People",
                plain(now(1)),
                or(
                    compare(totals.people, before.map(|before| before.people)),
                    format!(
                        "about {} each",
                        short((totals.commits / totals.people.max(1)) as u64)
                    ),
                ),
            ),
            (
                "Active days",
                plain(now(2)),
                or(
                    compare(totals.active_days, before.map(|before| before.active_days)),
                    format!("{share}% of all days"),
                ),
            ),
            (
                "Longest streak",
                plain(now(3)),
                if self.digest.streak == 1 {
                    "day with commits".into()
                } else {
                    "days in a row".into()
                },
            ),
            (
                "Lines",
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_color(colors.success)
                            .child(format!("+{}", now(4))),
                    )
                    .child(
                        div()
                            .text_color(colors.danger)
                            .child(format!("−{}", now(5))),
                    )
                    .into_any_element(),
                format!("{} per commit", short(average)),
            ),
        ];
        h_flex()
            .w_full()
            .flex_wrap()
            .items_start()
            .px_4()
            .py_4()
            .gap_y_4()
            .children(tiles.into_iter().map(|(name, value, about)| {
                v_flex()
                    .flex_1()
                    .pr_3()
                    .min_w(if name == "Lines" {
                        theme::LINES_TILE_WIDTH
                    } else {
                        theme::TILE_WIDTH
                    })
                    .child(
                        div()
                            .text_sm()
                            .text_color(colors.muted_foreground)
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(theme::FIGURE)
                            .font_semibold()
                            .whitespace_nowrap()
                            .child(value),
                    )
                    .child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(about),
                    )
            }))
    }

    fn render_commits(&self, window: &Window, cx: &Context<Self>) -> Div {
        let travels = motion::level(cx) == Motion::Wild && motion::is_awake(cx);
        if travels {
            window.request_animation_frame();
        }
        let light = travels.then(|| (self.started.elapsed().as_secs_f32() / TRAVEL).fract());
        let data = Curve {
            series: self.drawn.commits.clone(),
            zero: 0.,
            marks: self.scales.commits.clone(),
            dates: self.scales.dates.clone(),
            hovered: self.hovered_in(Chart::Commits),
            light,
        };
        let busiest = (self.digest.buckets.iter().enumerate())
            .max_by_key(|(ix, bucket)| (bucket.commits, *ix))
            .filter(|(_, bucket)| bucket.commits > 0)
            .map(|(ix, bucket)| {
                let count = commits(bucket.commits as usize);
                format!("Most at once: {count}, {}", lower_week(&self.when(ix)))
            });
        let name = match self.digest.span {
            Span::Day => "Commits per day",
            Span::Week => "Commits per week",
            Span::Month => "Commits per month",
        };
        let paint = move |bounds, window: &mut Window, cx: &mut App| {
            chart::curve(&data, bounds, window, cx);
        };
        section(name, busiest, cx).child(self.render_chart(
            Chart::Commits,
            theme::CHART_HEIGHT,
            paint,
            cx,
        ))
    }

    fn render_calendar(&self, cx: &Context<Self>) -> Div {
        let data = Calendar {
            series: self.drawn.calendar.clone(),
            outside: self.scales.outside.clone(),
            months: self.scales.months.clone(),
            hovered: self.hovered_in(Chart::Calendar),
        };
        let paint = move |bounds, window: &mut Window, cx: &mut App| {
            chart::calendar(&data, bounds, window, cx);
        };
        section("Last 12 months", Some("A click opens the day".into()), cx)
            .child(self.render_chart(Chart::Calendar, theme::SMALL_CHART_HEIGHT, paint, cx))
    }

    fn render_clock(&self, cx: &Context<Self>) -> Div {
        let data = Clock {
            series: self.drawn.clock.clone(),
            hovered: self.hovered_in(Chart::Clock),
        };
        let paint = move |bounds, window: &mut Window, cx: &mut App| {
            chart::clock(&data, bounds, window, cx);
        };
        section("Time of the week", self.usual_time(), cx).child(self.render_chart(
            Chart::Clock,
            theme::SMALL_CHART_HEIGHT,
            paint,
            cx,
        ))
    }

    /// The day and the hour with most commits, each for itself.
    fn usual_time(&self) -> Option<String> {
        let clock = &self.digest.clock;
        let first_most = |counts: Vec<u32>| {
            let most = counts.iter().copied().max().filter(|most| *most > 0)?;
            counts.iter().position(|count| *count == most)
        };
        let day = first_most(clock.iter().map(|hours| hours.iter().sum()).collect())?;
        let hour = first_most(
            (0..24)
                .map(|hour| clock.iter().map(|hours| hours[hour]).sum())
                .collect(),
        )?;
        Some(format!(
            "Mostly {}s, and around {hour:02}:00",
            chart::DAYS[day]
        ))
    }

    fn render_lines(&self, cx: &Context<Self>) -> Div {
        let data = Mirror {
            series: self.drawn.lines.clone(),
            zero: self.scales.lines_zero,
            marks: self.scales.lines.clone(),
            dates: self.scales.dates.clone(),
            cut: self.scales.lines_cut.clone(),
            hovered: self.hovered_in(Chart::Lines),
        };
        let note = if data.cut.contains(&true) {
            Some("A bar with a gap goes beyond the scale".into())
        } else {
            self.counted_note()
        };
        let paint = move |bounds, window: &mut Window, cx: &mut App| {
            chart::mirror(&data, bounds, window, cx);
        };
        section("Added and removed lines", note, cx).child(self.render_chart(
            Chart::Lines,
            theme::SMALL_CHART_HEIGHT,
            paint,
            cx,
        ))
    }

    fn render_growth(&self, cx: &Context<Self>) -> Div {
        let data = Curve {
            series: self.drawn.growth.clone(),
            zero: self.scales.growth_zero,
            marks: self.scales.growth.clone(),
            dates: self.scales.dates.clone(),
            hovered: self.hovered_in(Chart::Growth),
            light: None,
        };
        let net = self.scales.net.last().filter(|_| !self.is_counting);
        let note = net.map(|net| format!("{} lines in this time", with_sign(*net)));
        let paint = move |bounds, window: &mut Window, cx: &mut App| {
            chart::curve(&data, bounds, window, cx);
        };
        section("Growth", note, cx).child(self.render_chart(
            Chart::Growth,
            theme::SMALL_CHART_HEIGHT,
            paint,
            cx,
        ))
    }

    /// Says so when old commits are missing in the charts about lines.
    fn counted_note(&self) -> Option<String> {
        (self.digest.uncounted > 0 && !self.is_counting).then(|| {
            let counted = self.digest.totals.commits - self.digest.uncounted;
            format!("Newest {} only", commits(counted))
        })
    }

    /// Everybody with the number of their commits, and what else can be said about them.
    fn render_people(&self, has_all_columns: bool, cx: &Context<Self>) -> Div {
        let all = self.digest.people.len();
        let more = all.min(MANY_PEOPLE);
        // Nobody wants to press a button for one more name.
        let has_button = more > PEOPLE + 2;
        let shown = if has_button && !self.shows_more {
            PEOPLE
        } else {
            more
        };
        let whole: usize = self.digest.people.iter().map(|person| person.commits).sum();
        let colors = cx.theme();
        let cell = |width: Pixels| {
            div()
                .flex_none()
                .w(width)
                .text_right()
                .whitespace_nowrap()
                .text_color(colors.muted_foreground)
        };
        let heading = h_flex()
            .gap_3()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .child(div().w_1_5().flex_none().child("Name"))
            .child(div().w(theme::TREND_WIDTH).flex_none().child("Over time"))
            .child(div().flex_1())
            .child(cell(theme::AGE_WIDTH).child("Commits"))
            .child(cell(theme::RANK_WIDTH).child("Share"))
            .when(has_all_columns, |row| {
                row.child(cell(theme::PERSON_LINES_WIDTH).child("Lines"))
                    .child(cell(theme::AGE_WIDTH).child("Active days"))
                    .child(cell(theme::AGE_WIDTH).child("Last"))
            });
        let now = time::now();
        let rows = self.digest.people.iter().take(shown).enumerate();
        let rows = rows.map(|(ix, person)| {
            let name = self.statistics.people.get(person.ix).cloned();
            let is_chosen = name.is_some() && self.person == name;
            let is_dim = self.person.is_some() && !is_chosen;
            let (series, trends) = (self.drawn.people.clone(), self.drawn.trends.clone());
            let label = self.name_of(person.ix);
            row(SharedString::from(format!("person {label}")), cx)
                .when(is_chosen, |row| row.bg(colors.list_active))
                .when(is_dim, |row| row.opacity(0.5))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose_person(name.clone(), cx);
                }))
                .child(div().w_1_5().flex_none().truncate().child(label))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, cx| {
                            chart::trend(&trends, ix * TREND, TREND, bounds, window, cx);
                        },
                    )
                    .flex_none()
                    .w(theme::TREND_WIDTH)
                    .h(theme::SMALL_TEXT * 1.3),
                )
                .child(length(series, ix))
                .child(
                    cell(theme::AGE_WIDTH)
                        .font_semibold()
                        .text_color(colors.foreground)
                        .child(short(person.commits as u64)),
                )
                .child(cell(theme::RANK_WIDTH).child(share(person.commits, whole)))
                .when(has_all_columns, |row| {
                    row.child(
                        h_flex()
                            .flex_none()
                            .w(theme::PERSON_LINES_WIDTH)
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .text_color(colors.success)
                                    .child(format!("+{}", short(person.added))),
                            )
                            .child(
                                div()
                                    .text_color(colors.danger)
                                    .child(format!("−{}", short(person.removed))),
                            ),
                    )
                    .child(cell(theme::AGE_WIDTH).child(short(person.active_days as u64)))
                    .child(cell(theme::AGE_WIDTH).child(time::age(person.last, now)))
                })
        });
        let rows: Vec<_> = rows.collect();
        section(
            "Commits by person",
            Some("A click shows one of them in all charts".into()),
            cx,
        )
        .child(
            v_flex()
                .gap_1()
                .child(heading)
                .child(v_flex().children(rows)),
        )
        .when(has_button, |section| {
            let label = if self.shows_more {
                "Show fewer".to_owned()
            } else if all > more {
                format!("Show the first {more} of {all}")
            } else {
                format!("Show all {all}")
            };
            section.child(
                h_flex().child(
                    controls::text("more people", true, cx)
                        .label(label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.shows_more = !this.shows_more;
                            cx.notify();
                        })),
                ),
            )
        })
    }

    fn render_files(&self, cx: &Context<Self>) -> Div {
        let colors = cx.theme();
        let rows = self.digest.files.iter().take(PEOPLE).enumerate();
        let rows = rows.map(|(ix, file)| {
            let (folder, name) = match file.name.rsplit_once('/') {
                Some((folder, name)) => (Some(format!("{folder}/")), name.to_owned()),
                None => (None, file.name.to_string()),
            };
            let path = file.name.to_string();
            row(SharedString::from(format!("file {path}")), cx)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(SummaryEvent::Find(path.clone()));
                }))
                .child(
                    h_flex()
                        .w_1_2()
                        .flex_none()
                        .gap_2()
                        .child(div().flex_none().max_w_full().truncate().child(name))
                        .children(folder.map(|folder| {
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(colors.muted_foreground)
                                .child(folder)
                        })),
                )
                .child(length(self.drawn.files.clone(), ix))
                .child(number(file.commits as u64, cx))
        });
        let rows: Vec<_> = rows.collect();
        section("Files changed most often", Some("By commits".into()), cx)
            .child(self.or_nothing(rows, cx))
    }

    fn render_ranked(
        &self,
        name: &'static str,
        note: &str,
        rows: &[Ranked],
        series: &Series,
        value: impl Fn(&Ranked) -> u64,
        cx: &App,
    ) -> Div {
        let rows = rows.iter().take(7).enumerate().map(|(ix, one)| {
            h_flex()
                .h(theme::file_row_height())
                .gap_3()
                .text_sm()
                .child(
                    div()
                        .w_1_3()
                        .flex_none()
                        .truncate()
                        .child(one.name.to_string()),
                )
                .child(length(series.clone(), ix))
                .child(number(value(one), cx))
                .into_any_element()
        });
        let rows: Vec<_> = rows.collect();
        section(name, Some(note.to_owned()), cx).child(self.or_nothing(rows, cx))
    }

    fn or_nothing(&self, rows: Vec<impl IntoElement>, cx: &App) -> Div {
        let is_empty = rows.is_empty();
        v_flex().children(rows).when(is_empty, |list| {
            let text = if self.is_counting {
                "Counting lines…"
            } else {
                "Nothing in this time"
            };
            list.child(
                div()
                    .py_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(text),
            )
        })
    }

    fn render_sizes(&self, cx: &App) -> Div {
        const NAMES: [&str; SIZES.len() + 1] =
            ["to 10", "to 50", "to 200", "to 500", "to 1K", "more"];
        let data = Columns {
            series: self.drawn.sizes.clone(),
            numbers: (self.digest.sizes.iter())
                .map(|count| short(u64::from(*count)))
                .collect(),
            names: NAMES.to_vec(),
        };
        section("Size of commits", Some("Changed lines".into()), cx).child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, cx| chart::columns(&data, bounds, window, cx),
            )
            .w_full()
            .h(theme::file_row_height() * 7.),
        )
    }

    fn render_biggest(&self, cx: &Context<Self>) -> Div {
        let colors = cx.theme();
        let rows = self.digest.biggest.iter().map(|commit| {
            let id = commit.id;
            row(SharedString::from(format!("commit {id}")), cx)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(SummaryEvent::Reveal(id))))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(commit.summary.to_string()),
                )
                .child(
                    div()
                        .flex_none()
                        .w(theme::AUTHOR_WIDTH)
                        .truncate()
                        .text_color(colors.muted_foreground)
                        .child(self.name_of(commit.person)),
                )
                .child(
                    div()
                        .flex_none()
                        .w(theme::AGE_WIDTH)
                        .text_color(colors.muted_foreground)
                        .child(time::age(commit.time, time::now())),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .w(theme::AUTHOR_WIDTH)
                        .justify_end()
                        .gap_2()
                        .child(
                            div()
                                .text_color(colors.success)
                                .child(format!("+{}", short(commit.added))),
                        )
                        .child(
                            div()
                                .text_color(colors.danger)
                                .child(format!("−{}", short(commit.removed))),
                        ),
                )
        });
        let rows: Vec<_> = rows.collect();
        section(
            "Biggest commits",
            Some("A click opens the commit".into()),
            cx,
        )
        .child(self.or_nothing(rows, cx))
    }

    fn render_page(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let width = match self.width.get() {
            // The first frame does not know its room yet.
            Pixels::ZERO => window.viewport_size().width - theme::SIDEBAR_WIDTH,
            width => width,
        };
        let is_wide = width >= theme::TWO_CHARTS_FROM;
        let has_all_columns = width >= theme::ALL_COLUMNS_FROM;
        let border = cx.theme().border;
        // Charts that belong together stand side by side, and below each other in a narrow window.
        let beside = |charts: Vec<Div>, is_beside: bool| {
            div()
                .flex()
                .when(!is_beside, |line| line.flex_col())
                .border_t_1()
                .border_color(border)
                .children(charts.into_iter().enumerate().map(|(ix, chart)| {
                    chart.when(ix > 0, |chart| {
                        if is_beside {
                            chart.border_l_1().border_color(border)
                        } else {
                            chart.border_t_1().border_color(border)
                        }
                    })
                }))
        };
        let digest = &self.digest;
        v_flex()
            .w_full()
            .pb_6()
            .child(self.render_tiles(window, cx))
            .child(beside(vec![self.render_commits(window, cx)], true))
            .child(beside(vec![self.render_people(has_all_columns, cx)], true))
            .child(beside(
                vec![
                    self.render_calendar(cx)
                        .when(is_wide, |chart| chart.flex_grow(2.)),
                    self.render_clock(cx),
                ],
                is_wide,
            ))
            .child(beside(
                vec![self.render_lines(cx), self.render_growth(cx)],
                is_wide,
            ))
            .child(beside(
                vec![
                    self.render_files(cx),
                    self.render_ranked(
                        "Kinds of files",
                        "By changed lines",
                        &digest.kinds,
                        &self.drawn.kinds,
                        |kind| kind.lines,
                        cx,
                    ),
                ],
                is_wide,
            ))
            .child(beside(
                vec![
                    self.render_sizes(cx),
                    self.render_ranked(
                        "Messages begin with",
                        "By commits",
                        &digest.words,
                        &self.drawn.words,
                        |word| word.commits as u64,
                        cx,
                    ),
                ],
                is_wide,
            ))
            .child(beside(vec![self.render_biggest(cx)], true))
            .into_any_element()
    }

    /// Instead of the charts, when there is nothing to draw.
    fn render_message(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let (title, about): (SharedString, SharedString) = if let Some(problem) = &self.problem {
            ("The commits could not be read".into(), problem.clone())
        } else if !self.is_read {
            ("Reading commits…".into(), "".into())
        } else if self.statistics.commits.is_empty() {
            (
                "No commits yet".into(),
                "The first one starts the charts.".into(),
            )
        } else if self.digest.totals.commits == 0 {
            (
                "No commits in this time".into(),
                "Choose a longer one above.".into(),
            )
        } else {
            return None;
        };
        Some(
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_1()
                .child(div().font_medium().child(title))
                .child(div().text_sm().text_color(muted).child(about))
                .into_any_element(),
        )
    }
}

/// A title, what is worth knowing about the chart, and the chart itself.
fn section(name: &'static str, note: Option<String>, cx: &App) -> Div {
    v_flex()
        .flex_1()
        .flex_basis(Pixels::ZERO)
        .min_w_0()
        .p_4()
        .gap_3()
        .child(
            h_flex()
                .gap_3()
                .justify_between()
                .child(div().flex_none().font_medium().child(name))
                .children(note.map(|note| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(cx.theme().muted_foreground)
                        .child(note)
                })),
        )
}

/// A row that does something when it is clicked.
fn row(id: SharedString, cx: &App) -> gpui_kit::Stateful<Div> {
    let colors = cx.theme();
    let hover = colors.list_hover;
    h_flex()
        .id(id)
        .h(theme::file_row_height())
        // The light behind the row is a little wider than its text.
        .mx_neg_2()
        .px_2()
        .gap_3()
        .rounded(theme::CHIP_RADIUS)
        .text_sm()
        .cursor(CursorStyle::PointingHand)
        .hover(move |row| row.bg(hover))
}

fn length(series: Series, ix: usize) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| chart::bar(&series, ix, bounds, window, cx),
    )
    .flex_1()
    .min_w_0()
    .h_full()
}

fn number(value: u64, cx: &App) -> Div {
    div()
        .flex_none()
        .w(theme::RANK_WIDTH)
        .text_right()
        .text_color(cx.theme().muted_foreground)
        .child(short(value))
}

fn commits(count: usize) -> String {
    let word = if count == 1 { "commit" } else { "commits" };
    format!("{} {word}", short(count as u64))
}

/// `33%`, and `<1%` for somebody who was there.
fn share(part: usize, whole: usize) -> String {
    match (part * 100 + whole / 2) / whole.max(1) {
        0 if part > 0 => "<1%".into(),
        share => format!("{share}%"),
    }
}

/// Inside a sentence: `week of Oct 5, 2026`.
fn lower_week(when: &str) -> String {
    when.replacen("Week", "week", 1)
}

fn with_sign(number: i64) -> String {
    let sign = if number < 0 { "−" } else { "+" };
    format!("{sign}{}", short(number.unsigned_abs()))
}

fn signed(number: i64) -> f32 {
    let size = large(number.unsigned_abs());
    if number < 0 { -size } else { size }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a number that was counted"
)]
fn rounded(number: f32) -> u64 {
    number.max(0.).round() as u64
}

fn largest(numbers: impl Iterator<Item = u64>) -> f32 {
    large(numbers.max().unwrap_or_default())
}

/// Each as a part of the largest.
fn parts(numbers: impl Iterator<Item = u64> + Clone) -> Vec<f32> {
    let most = largest(numbers.clone()).max(1.);
    numbers.map(|number| large(number) / most).collect()
}

/// Numbers beside a scale from `low` to `high`. One too close to the last says nothing more.
fn marks(values: &[f32], low: f32, high: f32) -> Vec<(f32, String)> {
    let mut marks: Vec<(f32, String)> = Vec::new();
    for value in values {
        let part = (value - low) / (high - low);
        if marks.last().is_none_or(|(last, _)| part - last > 0.12) {
            let sign = if *value < 0. { "−" } else { "" };
            marks.push((part, format!("{sign}{}", short(rounded(value.abs())))));
        }
    }
    marks
}

/// One import of a library must not flatten a whole year: the scale ends where nearly all fit.
fn scale_end(mut lines: Vec<u64>) -> f32 {
    lines.retain(|lines| *lines > 0);
    lines.sort_unstable();
    let most = lines.last().copied().unwrap_or_default();
    let usual = lines.get(lines.len() * 19 / 20).copied().unwrap_or(most);
    if most > usual.saturating_mul(4) {
        large(usual) * 1.5
    } else {
        large(most)
    }
}

impl Focusable for Summary {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Summary {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.render_message(cx) {
            Some(message) => message,
            None => self.render_page(window, cx),
        };
        let has_page = self.is_read && self.digest.totals.commits > 0 && self.problem.is_none();
        let width = self.width.clone();
        v_flex()
            .size_full()
            .key_context("Summary")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.scroll_by(-3., cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.scroll_by(3., cx)))
            .child(self.render_header(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        canvas(
                            move |bounds, window, _| {
                                // Another number of columns needs another frame.
                                if width.replace(bounds.size.width) != bounds.size.width {
                                    window.request_animation_frame();
                                }
                            },
                            |_, (), _, _| (),
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        div()
                            .id("summary scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(content),
                    )
                    .when(has_page, |page| page.vertical_scrollbar(&self.scroll)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_huge_commit_does_not_flatten_the_others() {
        let mut lines = vec![100; 50];
        assert_eq!(scale_end(lines.clone()), 100.);
        lines.push(100_000);
        assert_eq!(scale_end(lines), 150.);
        assert_eq!(scale_end(vec![0, 0]), 0.);
    }

    #[test]
    fn a_small_share_is_not_nothing() {
        assert_eq!(
            [share(1, 3), share(1, 900), share(0, 0)],
            ["33%", "<1%", "0%"]
        );
    }

    #[test]
    fn numbers_beside_a_scale_keep_their_distance() {
        let names = |marks: Vec<(f32, String)>| -> Vec<_> {
            marks.into_iter().map(|(_, name)| name).collect()
        };
        assert_eq!(
            names(marks(&[-50., 0., 100.], -50., 100.)),
            ["−50", "0", "100"]
        );
        assert_eq!(names(marks(&[-2., 0., 100.], -2., 100.)), ["−2", "100"]);
    }
}
