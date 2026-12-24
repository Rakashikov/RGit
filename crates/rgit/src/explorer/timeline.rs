//! The time machine: the graph lies down below the files, and the files follow the mouse along it.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    Bounds, Context, CursorStyle, DispatchPhase, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _, Window,
    assets::IconName,
    canvas,
    component::{ActiveTheme as _, Disableable as _, h_flex, v_flex},
    div, fill, point, size,
};
use rgit_core::{ObjectId, PAGE_ROWS, Page};
use rgit_graph::Side;

use super::{Explorer, ExplorerEvent, PATIENCE};
use crate::{controls, graph, motion, repository::Repository, session, theme, time};

/// Playing takes about this many steps, however long the history is.
const STEPS: usize = 240;
const WHOLE: Duration = Duration::from_secs(24);
const BEAT: std::ops::RangeInclusive<Duration> =
    Duration::from_millis(90)..=Duration::from_millis(420);
/// So many commits are read before they are played.
const AHEAD: usize = 24;
/// How long rows of the tree need to their new places.
const SHIFT: Duration = Duration::from_millis(280);
/// Rows that come from further away just appear.
const FARTHEST: usize = 30;

/// One commit of the branch, without those that were merged into it.
#[derive(Clone, Copy)]
struct Stop {
    row: usize,
    id: ObjectId,
    time: i64,
}

pub(super) struct Timeline {
    /// Newest first.
    line: Rc<Vec<Stop>>,
    /// The number of rows and the newest commit it was made for.
    made_for: Option<(usize, ObjectId)>,
    /// The chosen file, the end of the line, and the commits before that which have changed it.
    marks: Option<(String, ObjectId, Rc<HashSet<ObjectId>>)>,
    /// The rows of those, and the number of rows they were looked for in.
    marked: (usize, Rc<Vec<usize>>),
    marking: Option<Task<()>>,
    /// Where the light is, from 0 to 1. The right end is now.
    at: Option<f32>,
    place: Rc<Cell<Bounds<Pixels>>>,
    is_held: bool,
    playing: Option<Task<()>>,
    hovered: Option<usize>,
    drawn: Instant,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            line: Rc::default(),
            made_for: None,
            marks: None,
            marked: (0, Rc::default()),
            marking: None,
            at: None,
            place: Rc::default(),
            is_held: false,
            playing: None,
            hovered: None,
            drawn: Instant::now(),
        }
    }
}

impl Timeline {
    pub fn stop(&mut self) {
        self.is_held = false;
        self.playing = None;
        self.hovered = None;
    }

    fn ix_of(&self, id: Option<ObjectId>) -> Option<usize> {
        self.line.iter().position(|stop| Some(stop.id) == id)
    }

    /// The branch that `commit` is in: the current one, or else its own.
    fn follow(&mut self, repository: &Repository, commit: Option<ObjectId>) {
        let history = repository.history();
        let head = repository.refs().and_then(|refs| refs.head.id());
        let known = self.made_for;
        let is_known = |tip: Option<ObjectId>| {
            tip.is_some_and(|tip| known == Some((history.len(), tip)))
                && self.ix_of(commit).is_some()
        };
        let is_apart = commit.is_some_and(|id| known == Some((history.len(), id)));
        if is_apart || is_known(head) || is_known(known.map(|(_, tip)| tip)) {
            return;
        }
        for tip in [head, commit].into_iter().flatten() {
            if known == Some((history.len(), tip)) {
                continue;
            }
            self.line = Rc::new(line(repository, tip));
            self.made_for = Some((history.len(), tip));
            if self.ix_of(commit).is_some() {
                return;
            }
        }
    }
}

fn line(repository: &Repository, tip: ObjectId) -> Vec<Stop> {
    let mut next = Some(tip);
    let mut line = Vec::new();
    let commits = repository.history().pages().iter();
    // Parents always stand below their children, so once through is enough.
    for (row, commit) in commits.flat_map(|page| &page.commits).enumerate() {
        if Some(commit.id) == next {
            line.push(Stop {
                row,
                id: commit.id,
                time: commit.time,
            });
            next = commit.parents.first().copied();
        }
    }
    line
}

/// Rows of the tree on their way to where they are in another commit.
pub(super) struct Shift {
    before: HashMap<Box<str>, (usize, ObjectId)>,
    since: Instant,
}

/// How a row looks on its way.
pub(super) struct Moving {
    /// In rows. Above its place this is negative.
    pub offset: f32,
    pub presence: f32,
    /// New or changed.
    pub light: Option<Hsla>,
}

impl Shift {
    pub fn is_over(&self) -> bool {
        self.since.elapsed() >= SHIFT
    }
}

impl Explorer {
    /// Where the rows are now, before another commit takes their place.
    pub(super) fn begin_shift(&self) -> Shift {
        let rows = self.rows.iter().enumerate();
        let before = rows.filter_map(|(at, ix)| {
            let node = self.tree.nodes.get(*ix)?;
            Some((node.path.clone(), (at, node.id)))
        });
        Shift {
            before: before.collect(),
            since: Instant::now(),
        }
    }

    pub(super) fn moving(
        &self,
        at: usize,
        path: &str,
        id: ObjectId,
        cx: &gpui_kit::App,
    ) -> Option<Moving> {
        let shift = self.shift.as_ref()?;
        let left = 1. - motion::settle(motion::part(shift.since.elapsed(), SHIFT));
        let colors = cx.theme();
        Some(match shift.before.get(path) {
            None => Moving {
                offset: 0.,
                presence: 1. - left,
                light: Some(colors.success.opacity(0.22 * left)),
            },
            Some((before, was)) => {
                #[expect(clippy::cast_precision_loss, reason = "at most FARTHEST")]
                let offset = if before.abs_diff(at) > FARTHEST {
                    0.
                } else {
                    *before as f32 - at as f32
                };
                Moving {
                    offset: offset * left,
                    presence: 1.,
                    light: (*was != id).then(|| colors.link.opacity(0.22 * left)),
                }
            }
        })
    }

    /// Goes to a commit of the line. What is being read is still shown on the way.
    fn travel_to(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(stop) = self.timeline.line.get(ix).copied() else {
            return;
        };
        if self.commit != Some(stop.id) {
            self.commit = Some(stop.id);
            self.problem = None;
            self.read(cx);
            cx.notify();
        }
    }

    /// The commit under the mouse.
    fn stop_at(&self, x: Pixels, cx: &gpui_kit::App) -> Option<usize> {
        let place = self.timeline.place.get();
        let count = self.repository.read(cx).history().len();
        let last = self.timeline.line.len().checked_sub(1)?;
        let part = ((place.right() - x) / place.size.width.max(theme::HAIRLINE)).clamp(0., 1.);
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a part of the number of rows"
        )]
        let row = (part * count as f32) as usize;
        let after = self.timeline.line.partition_point(|stop| stop.row < row);
        let before = after.saturating_sub(1);
        let distance = |ix: usize| self.timeline.line[ix].row.abs_diff(row);
        let after = after.min(last);
        Some(if distance(before) < distance(after) {
            before
        } else {
            after
        })
    }

    fn hold(&mut self, x: Pixels, cx: &mut Context<Self>) {
        self.timeline.playing = None;
        self.timeline.is_held = true;
        if let Some(ix) = self.stop_at(x, cx) {
            self.travel_to(ix, cx);
        }
        cx.notify();
    }

    /// The journey is over: the graph on the other page goes to this commit, too.
    fn arrive(&mut self, cx: &mut Context<Self>) {
        self.timeline.is_held = false;
        self.timeline.playing = None;
        if let Some(id) = self.commit {
            cx.emit(ExplorerEvent::Reveal(id));
        }
        cx.notify();
    }

    /// Runs through the history up to now, or stops.
    pub fn play(&mut self, cx: &mut Context<Self>) {
        if self.timeline.playing.is_some() {
            return self.arrive(cx);
        }
        let line = self.timeline.line.clone();
        let Some(last) = line.len().checked_sub(1).filter(|last| *last > 0) else {
            return;
        };
        let from = match self.timeline.ix_of(self.commit) {
            Some(ix) if ix > 0 => ix,
            _ => last,
        };
        let stride = from.div_ceil(STEPS).max(1);
        let steps = u32::try_from(from.div_ceil(stride)).unwrap_or(u32::MAX);
        let beat = (WHOLE / steps.max(1)).clamp(*BEAT.start(), *BEAT.end());
        self.travel_to(from, cx);
        let mut at = from;
        self.timeline.playing = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(beat).await;
                let goes_on = this.update(cx, |this, cx| {
                    // A slow disk makes it slower. Nothing is left out.
                    if this.reading.is_some() {
                        return true;
                    }
                    if at == 0 {
                        this.arrive(cx);
                        return false;
                    }
                    at = at.saturating_sub(stride);
                    let near = (0..AHEAD).filter_map(|step| {
                        let ix = at.checked_sub(step * stride)?;
                        Some(line.get(ix)?.id)
                    });
                    let near = near.collect();
                    this.repository.update(cx, |repository, cx| {
                        repository.read_ahead(near, false, cx);
                    });
                    this.travel_to(at, cx);
                    true
                });
                if !matches!(goes_on, Ok(true)) {
                    break;
                }
            }
        }));
        cx.notify();
    }

    pub fn is_playing(&self) -> bool {
        self.timeline.playing.is_some()
    }

    /// Finds the commits that have changed the chosen file.
    pub(super) fn mark_file(&mut self, cx: &mut Context<Self>) {
        let tip = self.timeline.line.first().map(|stop| stop.id);
        let wanted = (!self.is_folder).then(|| self.path.clone()).zip(tip);
        let known = self.timeline.marks.as_ref();
        let known = known.map(|(path, tip, _)| (path.clone(), *tip));
        if known == wanted || !session::settings(cx).shows_timeline {
            return;
        }
        let before = self.timeline.marks.take();
        self.timeline.marked = (0, Rc::default());
        self.timeline.marking = None;
        let Some((path, tip)) = wanted else {
            return;
        };
        // After a commit nearly all marks of the same file stay.
        let before = before.filter(|(known, ..)| *known == path);
        let before = before.map(|(.., ids)| ids).unwrap_or_default();
        self.timeline.marks = Some((path.clone(), tip, before));
        let repository = self.repository.clone();
        self.timeline.marking = Some(cx.spawn(async move |this, cx| {
            // Whoever goes through the files with the arrow keys does not wait for this.
            cx.background_executor().timer(PATIENCE).await;
            let wanted = path.clone();
            let read = repository.read_with(cx, |repository, cx| {
                repository.read(move |repo| repo.file_history(&wanted, Some(tip)), cx)
            });
            let versions = read.await.unwrap_or_default();
            let ids = versions.into_iter().map(|version| version.id).collect();
            let _ = this.update(cx, |this, cx| {
                this.timeline.marks = Some((path, tip, Rc::new(ids)));
                this.timeline.marked = (0, Rc::default());
                cx.notify();
            });
        }));
    }

    pub(super) fn render_timeline(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let passed = self.timeline.drawn.elapsed().as_secs_f32().min(0.05);
        self.timeline.drawn = Instant::now();
        if !session::settings(cx).shows_timeline {
            return None;
        }
        let commit = self.commit;
        self.timeline.follow(self.repository.read(cx), commit);
        self.mark_file(cx);
        let count = self.repository.read(cx).history().len();
        let pages = self.repository.read(cx).history().pages().to_vec();
        let here = self.timeline.ix_of(commit);
        let line = self.timeline.line.clone();
        let place_of = |row: usize| {
            #[expect(clippy::cast_precision_loss, reason = "only a place on the screen")]
            let part = (row as f32 + 0.5) / count.max(1) as f32;
            1. - part
        };
        if let Some(stop) = here.and_then(|ix| line.get(ix)) {
            let wanted = place_of(stop.row);
            let at = self.timeline.at.get_or_insert(wanted);
            if motion::approach(at, wanted, passed, 14., cx) {
                window.request_animation_frame();
            }
        }
        let (at, is_held) = (self.timeline.at, self.timeline.is_held);
        if let Some((.., ids)) = &self.timeline.marks
            && !ids.is_empty()
            && self.timeline.marked.0 != count
        {
            let rows = pages.iter().flat_map(|page| &page.commits).enumerate();
            let rows = rows.filter(|(_, commit)| ids.contains(&commit.id));
            let rows = rows.map(|(row, _)| row).collect();
            self.timeline.marked = (count, Rc::new(rows));
        }
        let marks = self.timeline.marked.1.iter();
        let marks: Vec<f32> = marks.map(|row| place_of(*row)).collect();
        let place = self.timeline.place.clone();
        let view = cx.entity();
        let picture = canvas(
            move |bounds, _, _| place.set(bounds),
            move |bounds, (), window, cx| {
                paint(&pages, count, at.unwrap_or(1.), &marks, bounds, window, cx);
                if !is_held {
                    return;
                }
                // The mouse may leave the strip on the way.
                let moved = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        moved.update(cx, |this, cx| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                this.hold(event.position.x, cx);
                            } else {
                                this.arrive(cx);
                            }
                        });
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        view.update(cx, Self::arrive);
                    }
                });
            },
        );
        let shown = self.timeline.hovered.or(here);
        let about = shown.and_then(|ix| {
            let stop = line.get(ix)?;
            let day = time::day(stop.time, time::now());
            Some((day, format!("{} of {}", line.len() - ix, line.len())))
        });
        let (day, number) = about.unwrap_or_default();
        let is_playing = self.is_playing();
        let colors = cx.theme();
        Some(
            h_flex()
                .flex_none()
                .h(theme::STRIP_HEIGHT)
                .px_2p5()
                .gap_2p5()
                .border_t_1()
                .border_color(colors.border)
                .child(
                    controls::icon("play history")
                        .icon(if is_playing {
                            IconName::Pause
                        } else {
                            IconName::Play
                        })
                        .disabled(line.len() < 2)
                        .accessibility_label("Play the history")
                        .tooltip(if is_playing {
                            "Stop here"
                        } else {
                            "Play the history up to now"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.play(cx))),
                )
                .child(
                    div()
                        .id("timeline")
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .cursor(CursorStyle::PointingHand)
                        .child(picture.size_full())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                this.hold(event.position.x, cx);
                            }),
                        )
                        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                            let hovered = this.stop_at(event.position.x, cx);
                            if this.timeline.hovered != hovered {
                                this.timeline.hovered = hovered;
                                cx.notify();
                            }
                        }))
                        .on_hover(cx.listener(|this, is_over: &bool, _, cx| {
                            if !is_over {
                                this.timeline.hovered = None;
                                cx.notify();
                            }
                        })),
                )
                .child(
                    v_flex()
                        .flex_none()
                        .w(theme::TIMELINE_LABEL)
                        .items_end()
                        .text_size(theme::SMALL_TEXT)
                        .child(SharedString::from(day))
                        .child(
                            div()
                                .text_color(colors.muted_foreground)
                                .child(SharedString::from(number)),
                        ),
                ),
        )
    }
}

/// The graph from left to right. What lies in the future of `at` is only a shadow.
fn paint(
    pages: &[Arc<Page>],
    count: usize,
    at: f32,
    marks: &[f32],
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &gpui_kit::App,
) {
    if count == 0 {
        return;
    }
    let width = bounds.size.width;
    let line = theme::MAP_LINE;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a number of columns"
    )]
    let columns = (((width / line).max(1.)) as usize).min(count);
    #[expect(clippy::cast_precision_loss, reason = "a number of columns")]
    let cell = width / columns as f32;
    let now = bounds.left() + width * at;
    let base = bounds.bottom() - theme::TIMELINE_BASE;
    let y_of = |lane: u16| base - theme::TIMELINE_LANE * f32::from(lane);
    let has_dots = cell >= theme::TIMELINE_LANE;
    let mut dots = Vec::new();
    for column in 0..columns {
        let row = column * count / columns;
        let Some(graph) = pages
            .get(row / PAGE_ROWS)
            .and_then(|page| page.graph.get(row % PAGE_ROWS))
        else {
            continue;
        };
        #[expect(clippy::cast_precision_loss, reason = "a number of columns")]
        let left = bounds.right() - cell * (column + 1) as f32;
        let middle = left + cell / 2.;
        let strength = if middle <= now + cell / 2. { 0.85 } else { 0.2 };
        let mut bar = |from, to, lane: u16, color: Hsla| {
            let origin = point(from, y_of(lane) - line / 2.);
            let bar = Bounds::new(origin, size(to - from, line));
            window.paint_quad(fill(bar, color));
        };
        let mut climbs = Vec::new();
        for edge in graph.edges {
            if edge.lane >= theme::TIMELINE_LANES {
                continue;
            }
            let color = theme::branch(edge.color.index()).opacity(strength);
            match edge.side {
                Side::Through => bar(left, left + cell, edge.lane, color),
                // Newer ones are on the right.
                Side::In => bar(middle, left + cell, edge.lane, color),
                Side::Out => bar(left, middle, edge.lane, color),
            }
            if edge.lane != graph.lane && has_dots && edge.side != Side::Through {
                climbs.push((edge.lane, color));
            }
        }
        for (lane, color) in climbs {
            let to = graph.lane.min(theme::TIMELINE_LANES);
            let (top, bottom) = (y_of(lane.max(to)), y_of(lane.min(to)));
            let climb = Bounds::new(point(middle - line / 2., top), size(line, bottom - top));
            window.paint_quad(fill(climb, color));
        }
        if has_dots && graph.lane < theme::TIMELINE_LANES {
            let color = theme::branch(graph.color.index()).opacity(strength.max(0.35));
            dots.push((point(middle, y_of(graph.lane)), color));
        }
    }
    for (center, color) in dots {
        graph::circle(window, center, theme::TIMELINE_DOT, color);
    }
    // Where the file was changed.
    let color = cx.theme().warning;
    let mut last = None;
    for part in marks {
        let x = (bounds.left() + width * *part).floor();
        if last == Some(x) {
            continue;
        }
        last = Some(x);
        let mark = Bounds::new(
            point(x - line / 2., bounds.bottom() - theme::TIMELINE_MARK),
            size(line, theme::TIMELINE_MARK - line),
        );
        window.paint_quad(fill(mark, color));
    }
    let light = theme::ring();
    let beam = Bounds::new(
        point(now - theme::HAIRLINE / 2., bounds.top()),
        size(theme::HAIRLINE, bounds.size.height),
    );
    window.paint_quad(fill(beam, light.opacity(0.7)));
    graph::halo(window, point(now, base), theme::TIMELINE_DOT * 5., light);
    graph::circle(window, point(now, base), theme::TIMELINE_DOT * 1.5, light);
}
