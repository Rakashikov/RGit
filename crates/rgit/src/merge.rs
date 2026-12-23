//! A file in conflict: both versions as whole files side by side, and the result below. All of them
//! show the same place of the file.

use std::{
    collections::HashMap,
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Entity, EventEmitter,
    FocusHandle, Focusable, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, Render, ScrollEvent, SharedString,
    StatefulInteractiveElement as _, Styled, Task, TestSupportExt as _, UniformListScrollHandle,
    Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _,
        checkbox::Checkbox,
        h_flex,
        input::{Textarea, TextareaState},
        scroll::{ScrollableElement as _, ScrollbarHandle as _},
        v_flex,
    },
    div, fill, point,
    prelude::FluentBuilder as _,
    relative, size, uniform_list,
};
use rgit_core::{Choice, Conflicts, Operation, Part, Progress, Seen, Side};

use crate::{
    actions::{
        LIST, NextChange, Perform, PreviousChange, SelectNext, SelectPrevious, TakeBoth, TakeOurs,
        TakeTheirs,
    },
    conflict::{
        self, Fate, Kind, Origin, Place, Row, Versions, as_f32, fate, picked, sides, switched,
        takes, toggled,
    },
    controls,
    diff::{Aside, colored, side_bar},
    files::header,
    motion,
    repository::Repository,
    state::{Decisions, ProjectState},
    syntax::Language,
    theme,
};

/// How long lines that were chosen glow in the result.
const ARRIVAL: Duration = Duration::from_millis(900);
/// How long all rows of a file need to come in.
const OPENING: Duration = Duration::from_millis(400);

pub enum MergeEvent {
    /// Bigger or smaller: the panels around it have to know.
    Resized,
}

impl EventEmitter<MergeEvent> for MergeView {}

pub struct MergeView {
    repository: Entity<Repository>,
    path: Option<String>,
    found: Rc<Conflicts>,
    choices: Vec<Option<Choice>>,
    /// What was decided in other files, for as long as those stay as they are.
    drafts: HashMap<String, (Seen, Vec<Option<Choice>>)>,
    /// The conflict in the upper half.
    current: usize,
    versions: Versions,
    result: Vec<Row>,
    upper: UniformListScrollHandle,
    lower: UniformListScrollHandle,
    aside: Aside,
    /// Where the two halves were in the last frame.
    seen: [Pixels; 2],
    /// A row of the upper half that has to come into view.
    reveal: Option<usize>,
    /// Where the upper half is on its way to.
    glide: Option<Pixels>,
    /// Another file: there is nothing to scroll from.
    is_new: bool,
    /// The result has other rows than in the last frame.
    is_changed: bool,
    /// The result of the current conflict, while it is written by hand.
    editor: Option<Entity<TextareaState>>,
    /// The text it began with.
    unedited: String,
    failure: Option<SharedString>,
    reading: Option<Task<()>>,
    is_wide: bool,
    is_alone: bool,
    /// The conflict that was answered last, and when.
    arrived: Option<(usize, Instant)>,
    /// When the file came in.
    opened: Option<Instant>,
    drawn: Instant,
    focus: FocusHandle,
}

/// The colour of a version: the same everywhere on this page.
fn color(side: Side) -> Hsla {
    theme::branch(usize::from(side == Side::Theirs))
}

impl MergeView {
    pub fn new(repository: Entity<Repository>, cx: &mut Context<Self>) -> Self {
        let upper = UniformListScrollHandle::new();
        Self {
            repository,
            path: None,
            found: Rc::default(),
            choices: Vec::new(),
            drafts: HashMap::new(),
            current: 0,
            versions: Versions::default(),
            result: Vec::new(),
            aside: Aside::new(upper.clone()),
            upper,
            lower: UniformListScrollHandle::new(),
            seen: [Pixels::ZERO; 2],
            reveal: None,
            glide: None,
            is_new: true,
            is_changed: false,
            editor: None,
            unedited: String::new(),
            failure: None,
            reading: None,
            is_wide: true,
            is_alone: false,
            arrived: None,
            opened: None,
            drawn: Instant::now(),
            focus: cx.focus_handle(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.path.is_some()
    }

    /// Whether conflicts may take the page from the history.
    pub fn is_wide(&self) -> bool {
        self.is_wide
    }

    pub fn set_wide(&mut self, is_wide: bool, cx: &mut Context<Self>) {
        self.is_wide = is_wide;
        cx.emit(MergeEvent::Resized);
        cx.notify();
    }

    /// On a page without the history there is nothing to make room for.
    pub fn set_alone(&mut self, is_alone: bool) {
        self.is_alone = is_alone;
    }

    /// Notes the answers that are not in any file yet, here or in a file seen before.
    pub fn keep_in(&self, state: &mut ProjectState, cx: &App) {
        state.has_narrow_conflicts = !self.is_wide;
        let mut choices = self.choices.clone();
        if let Some(editor) = &self.editor
            && let text = editor.read(cx).value()
            && *text != *self.unedited
            && let Some(slot) = choices.get_mut(self.current)
        {
            *slot = Some(Choice::Text(text.to_string()));
        }
        let repository = self.repository.read(cx);
        let is_open = |path: &String| {
            let mut files = repository.status().files.iter();
            repository.refs().is_none()
                || files.any(|file| file.is_conflicted() && file.name() == *path)
        };
        let here = self
            .path
            .iter()
            .map(|path| (path, self.found.seen, choices.clone()));
        let before = self.drafts.iter();
        let before = before.map(|(path, (seen, choices))| (path, *seen, choices.clone()));
        let decided = here
            .chain(before)
            .filter(|(path, _, choices)| choices.iter().any(Option::is_some) && is_open(path));
        state.decisions = decided
            .map(|(path, seen, choices)| Decisions {
                file: path.clone(),
                seen,
                choices,
            })
            .collect();
        state.decisions.sort_by(|a, b| a.file.cmp(&b.file));
    }

    pub fn restore(&mut self, state: ProjectState) {
        self.is_wide = !state.has_narrow_conflicts;
        let decisions = state.decisions.into_iter();
        self.drafts = decisions
            .map(|decided| (decided.file, (decided.seen, decided.choices)))
            .collect();
    }

    pub fn choices(&self) -> &[Option<Choice>] {
        &self.choices
    }

    /// The first rows on the screen in the upper and in the lower half.
    pub fn positions(&self) -> (f32, f32) {
        let at = |handle: &UniformListScrollHandle| -(handle.offset().y / theme::code_row_height());
        (at(&self.upper), at(&self.lower))
    }

    pub fn show(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let is_same = self.path == path;
        if !is_same {
            self.keep_text(cx);
        }
        if let Some(before) = self.path.take_if(|_| !is_same) {
            // Decisions wait here while another file is on the screen.
            let decided = (self.found.seen, std::mem::take(&mut self.choices));
            if decided.1.iter().any(Option::is_some) {
                self.drafts.insert(before, decided);
            } else {
                self.drafts.remove(&before);
            }
        }
        self.path.clone_from(&path);
        let Some(path) = path else {
            self.reading = None;
            self.editor = None;
            self.choices.clear();
            self.found = Rc::default();
            cx.notify();
            return;
        };
        let wanted = path.clone();
        let read = self
            .repository
            .read(cx)
            .read(move |repo| repo.conflicts(&wanted), cx);
        self.reading = Some(cx.spawn(async move |this, cx| {
            let found = read.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match found {
                    // Nothing new on the disk: what was decided stays decided.
                    Ok(found) if is_same && found == *this.found => return,
                    Ok(found) => {
                        let parts = found.parts.iter();
                        let conflicts = parts.filter(|part| matches!(part, Part::Conflict { .. }));
                        let count = conflicts.count();
                        let draft = this.drafts.remove(&path);
                        this.choices = match draft {
                            Some((seen, choices))
                                if seen == found.seen && choices.len() == count =>
                            {
                                choices
                            }
                            _ => vec![None; count],
                        };
                        this.found = Rc::new(found);
                        this.failure = None;
                    }
                    Err(error) => {
                        this.choices.clear();
                        this.found = Rc::default();
                        this.failure = Some(error.to_string().into());
                    }
                }
                this.editor = None;
                this.versions = Versions::new(&this.found);
                this.is_new = !is_same;
                this.arrived = None;
                if this.is_new {
                    let has_motion = motion::is_on(cx);
                    this.opened = has_motion.then(Instant::now);
                    let at = this.aside.offset();
                    this.aside.set_offset(point(Pixels::ZERO, at.y));
                }
                this.update_result(cx);
                let first = this.choices.iter().position(Option::is_none);
                this.go(first.unwrap_or(0), cx);
            });
        }));
        cx.notify();
    }

    /// Another program may have written the file.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // Text being written by hand is worth more than news from the disk.
        if self.path.is_some() && self.editor.is_none() {
            self.show(self.path.clone(), cx);
        }
    }

    fn update_result(&mut self, cx: &mut Context<Self>) {
        self.result = conflict::result(&self.found, &self.choices);
        self.is_changed = true;
        cx.notify();
    }

    /// Going on takes what was written by hand along. Only Cancel throws it away.
    fn keep_text(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.take() else {
            return;
        };
        let text = editor.read(cx).value().to_string();
        if text != self.unedited
            && let Some(slot) = self.choices.get_mut(self.current)
        {
            *slot = Some(Choice::Text(text));
            self.update_result(cx);
        }
    }

    fn go(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.keep_text(cx);
        self.current = ix.min(self.choices.len().saturating_sub(1));
        self.reveal = self.versions.heads.get(self.current).copied();
        cx.notify();
    }

    /// Makes a conflict the current one without moving anything.
    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.current != ix {
            self.keep_text(cx);
            self.current = ix;
            cx.notify();
        }
    }

    fn language(&self) -> Option<Language> {
        self.path.as_deref().and_then(Language::of)
    }

    /// How many lines the two versions of a conflict have.
    fn counts(&self, ix: usize) -> (usize, usize) {
        let (ours, theirs) = sides(&self.found, ix).unwrap_or_default();
        (ours.len(), theirs.len())
    }

    fn is_taken(&self, ix: usize, side: Side) -> bool {
        let (ours, theirs) = self.counts(ix);
        let count = if side == Side::Ours { ours } else { theirs };
        takes(self.choices.get(ix).and_then(Option::as_ref), side, count)
    }

    fn is_picked(&self, ix: usize, side: Side, line: usize) -> bool {
        match self.choices.get(ix).and_then(Option::as_ref) {
            Some(Choice::Lines(lines)) => lines.contains(&(side, line)),
            _ => self.is_taken(ix, side),
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let next = if forward {
            self.current + 1
        } else {
            self.current.saturating_sub(1)
        };
        self.go(next, cx);
    }

    fn left(&self) -> usize {
        self.choices
            .iter()
            .filter(|choice| choice.is_none())
            .count()
    }

    /// The next conflict without a decision, also one further up.
    fn next_open(&self) -> Option<usize> {
        let count = self.choices.len();
        (1..=count)
            .map(|step| (self.current + step) % count)
            .find(|ix| self.choices.get(*ix).is_some_and(Option::is_none))
    }

    pub fn choose(&mut self, choice: Option<Choice>, cx: &mut Context<Self>) {
        if motion::is_on(cx) && choice.is_some() {
            self.arrived = Some((self.current, Instant::now()));
        }
        if let Some(slot) = self.choices.get_mut(self.current) {
            *slot = choice;
        }
        self.editor = None;
        self.update_result(cx);
    }

    /// Answers with the whole of one version, or takes it out of the answer.
    fn switch(&mut self, conflict: usize, side: Side, cx: &mut Context<Self>) {
        self.select(conflict, cx);
        let (ours, theirs) = self.counts(conflict);
        let choice = self.choices.get(conflict).and_then(Option::as_ref);
        self.choose(switched(choice, side, ours, theirs), cx);
    }

    fn take_everywhere(&mut self, side: Side, is_on: bool, cx: &mut Context<Self>) {
        for ix in 0..self.choices.len() {
            if self.is_taken(ix, side) != is_on {
                let (ours, theirs) = self.counts(ix);
                self.choices[ix] = switched(self.choices[ix].as_ref(), side, ours, theirs);
            }
        }
        self.editor = None;
        self.update_result(cx);
    }

    fn start_over(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.choices.fill(None);
        self.update_result(cx);
        self.go(0, cx);
    }

    fn toggle(&mut self, conflict: usize, line: (Side, usize), cx: &mut Context<Self>) {
        self.select(conflict, cx);
        let (ours, theirs) = self.counts(conflict);
        let choice = self.choices.get(conflict).and_then(Option::as_ref);
        let lines = picked(choice, ours, theirs).unwrap_or_default();
        self.choose(toggled(lines, line), cx);
    }

    /// Writes the current conflict by hand, starting from what is chosen, or from both versions.
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((ours, theirs)) = sides(&self.found, self.current) else {
            return;
        };
        let choice = self.choices.get(self.current).and_then(Option::as_ref);
        let text = match choice {
            Some(Choice::Text(text)) => text.clone(),
            choice => {
                let choice = choice.unwrap_or(&Choice::Both);
                let lines = picked(Some(choice), ours.len(), theirs.len()).unwrap_or_default();
                let lines = lines.into_iter().filter_map(|(side, ix)| {
                    let lines = if side == Side::Ours { ours } else { theirs };
                    lines.get(ix).map(|line| &**line)
                });
                lines.collect::<Vec<_>>().join("\n")
            }
        };
        self.unedited.clone_from(&text);
        let editor = cx.new(|cx| TextareaState::new(window, cx).default_value(text));
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        self.editor = Some(editor);
        cx.notify();
    }

    fn finish_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.take() {
            let text = editor.read(cx).value().to_string();
            self.choose(Some(Choice::Text(text)), cx);
            self.focus.focus(window, cx);
        }
    }

    /// Writes the file. Only possible when everything is decided.
    fn resolve(&self, window: &mut Window, cx: &mut App) {
        let choices = self.choices.iter().cloned().collect::<Option<Vec<_>>>();
        if let (Some(choices), Some(path)) = (choices, self.path.clone()) {
            let settle = Perform(Operation::Settle {
                path,
                seen: self.found.seen,
                choices,
            });
            window.dispatch_action(Box::new(settle), cx);
        }
    }

    /// What the two versions are called: by branch, if Git or the repository knows.
    fn names(&self, cx: &App) -> [SharedString; 2] {
        let repository = self.repository.read(cx);
        let head = repository.refs().and_then(|refs| refs.head.branch());
        let ours = match (repository.progress(), head) {
            // In a rebase the own commits come in, onto what is there already.
            (Some(Progress::Rebase), _) => "Already there".to_owned(),
            (_, Some(branch)) => branch.to_owned(),
            _ if self.found.ours.is_empty() => "Current version".into(),
            _ => self.found.ours.clone(),
        };
        let theirs = if self.found.theirs.is_empty() {
            "Incoming version".to_owned()
        } else {
            self.found.theirs.clone()
        };
        [ours.into(), theirs.into()]
    }

    /// Keeps the two halves at the same place of the file, whichever of them was scrolled.
    fn follow(&mut self, passed: f32, cx: &App) -> bool {
        let row = theme::code_row_height();
        let height = self.upper.viewport_bounds().size.height;
        if height <= Pixels::ZERO {
            // Not on the screen yet: the first frame tells how high it is.
            return self.reveal.is_some();
        }
        let lowest = |handle: &UniformListScrollHandle, count: usize| {
            let hidden = row * as_f32(count) - handle.viewport_bounds().size.height;
            -hidden.max(Pixels::ZERO)
        };
        let limits = [
            lowest(&self.upper, self.versions.places.len()),
            lowest(&self.lower, self.result.len()),
        ];
        let set = |handle: &UniformListScrollHandle, y: Pixels| {
            handle.set_offset(point(handle.offset().x, y));
        };
        let mut goes_on = false;
        let mut leads_above = std::mem::take(&mut self.is_changed);
        if let Some(place) = self.reveal.take() {
            // A third of the page stays above it, to show where it is.
            let to = height * 0.3 - row * as_f32(place);
            let to = to.clamp(limits[0], Pixels::ZERO);
            if self.is_new {
                set(&self.upper, to);
                leads_above = true;
            } else {
                self.glide = Some(to);
            }
            self.is_new = false;
        }
        let now = [self.upper.offset().y, self.lower.offset().y];
        let was_moved = |ix: usize| {
            let seen = self.seen[ix].clamp(limits[ix], Pixels::ZERO);
            (now[ix].clamp(limits[ix], Pixels::ZERO) - seen).abs() > theme::HAIRLINE / 4.
        };
        if let Some(to) = self.glide {
            // Whoever turns the wheel on the way goes where they want.
            if !leads_above && (was_moved(0) || was_moved(1)) {
                self.glide = None;
            } else {
                let mut at = f32::from(now[0]);
                goes_on = motion::approach(&mut at, f32::from(to), passed, 13., cx);
                set(&self.upper, at.into());
                leads_above = true;
                if !goes_on {
                    self.glide = None;
                }
            }
        }
        // The halves differ in height. At the top of the file they agree in their first row, at its
        // end in the last one, and in between somewhere in the middle.
        let heights = [&self.upper, &self.lower].map(|list| list.viewport_bounds().size.height);
        let held = |handle: &UniformListScrollHandle, ix: usize| {
            let at = handle.offset().y.clamp(limits[ix], Pixels::ZERO);
            let part = if limits[ix] < Pixels::ZERO {
                at / limits[ix]
            } else {
                0.
            };
            ((heights[ix] * part - at) / row, part)
        };
        if leads_above || was_moved(0) {
            let place = held(&self.upper, 0);
            let to = -(row * conflict::below(&self.result, place.0));
            set(
                &self.lower,
                (to + place.1 * heights[1]).clamp(limits[1], Pixels::ZERO),
            );
        } else if was_moved(1) {
            let place = held(&self.lower, 1);
            let to = -(row * conflict::above(&self.result, place.0));
            set(
                &self.upper,
                (to + place.1 * heights[0]).clamp(limits[0], Pixels::ZERO),
            );
        }
        self.seen = [self.upper.offset().y, self.lower.offset().y];
        goes_on
    }

    fn animate(&mut self, window: &Window, cx: &App) {
        let passed = self.drawn.elapsed().as_secs_f32().min(0.05);
        self.drawn = Instant::now();
        let mut goes_on = self.follow(passed, cx);
        if self
            .arrived
            .is_some_and(|(_, since)| since.elapsed() >= ARRIVAL)
        {
            self.arrived = None;
        }
        if self.opened.is_some_and(|since| since.elapsed() >= OPENING) {
            self.opened = None;
        }
        goes_on |= self.arrived.is_some() || self.opened.is_some();
        if goes_on {
            window.request_animation_frame();
        }
    }

    fn render_header(&self, path: &str, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let (count, left) = (self.choices.len(), self.left());
        let is_busy = self.repository.read(cx).busy().is_some();
        header(cx)
            .h(theme::MERGE_HEADER)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .child(div().flex_none().font_semibold().child(name.to_owned()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(colors.muted_foreground)
                            .child(folder.to_owned()),
                    ),
            )
            // After a stash there is nothing to abort. This is the way out of the conflict.
            .when(self.repository.read(cx).progress().is_none(), |header| {
                let paths = vec![path.to_owned()];
                header.child(
                    controls::text("discard file", !is_busy, cx)
                        .label("Discard…")
                        .tooltip("Bring the file back to the last commit")
                        .on_click(move |_, window, cx| {
                            let paths = paths.clone();
                            let discard = Perform(Operation::Discard { paths });
                            window.dispatch_action(Box::new(discard), cx);
                        }),
                )
            })
            .when(count > 0, |header| {
                header
                    .child(
                        controls::text("start over", left < count, cx)
                            .label("Start over")
                            .on_click(cx.listener(|this, _, _, cx| this.start_over(cx))),
                    )
                    .child(
                        controls::icon("previous conflict")
                            .icon(IconName::ArrowUp)
                            .disabled(self.current == 0)
                            .tooltip_with_action("Previous conflict", &PreviousChange, Some(LIST))
                            .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(colors.muted_foreground)
                            .child(format!("Conflict {} of {count}", self.current + 1)),
                    )
                    .child(
                        controls::icon("next conflict")
                            .icon(IconName::ArrowDown)
                            .disabled(self.current + 1 >= count)
                            .tooltip_with_action("Next conflict", &NextChange, Some(LIST))
                            .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
                    )
                    // One button in one place leads through the file.
                    .child(if left > 0 {
                        controls::lit(controls::action("next open"), cx)
                            .font_semibold()
                            .min_w(theme::RESOLVE_WIDTH)
                            .label(format!("Next ({left} left)"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(next) = this.next_open() {
                                    this.go(next, cx);
                                }
                            }))
                    } else {
                        controls::main_action("resolve")
                            .min_w(theme::RESOLVE_WIDTH)
                            .label("Resolve file")
                            .disabled(is_busy)
                            .on_click(cx.listener(|this, _, window, cx| this.resolve(window, cx)))
                    })
            })
            .when(!self.is_alone, |header| {
                header.child(
                    controls::tool("merge size")
                        .icon(if self.is_wide {
                            IconName::Waypoints
                        } else {
                            IconName::Maximize2
                        })
                        .label(if self.is_wide {
                            "Back to graph"
                        } else {
                            "Full window"
                        })
                        .when(self.is_wide, |button| button.tooltip("Or press Escape"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_wide(!this.is_wide, cx);
                        })),
                )
            })
    }

    /// The name of a version. Its checkbox answers every conflict at once.
    fn render_name(
        &self,
        side: Side,
        name: SharedString,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let color = color(side);
        let taken = (0..self.choices.len())
            .filter(|ix| self.is_taken(*ix, side))
            .count();
        let count = self.choices.len();
        let (id, key) = names_of(side);
        header(cx)
            .flex_1()
            .min_w_0()
            .child(
                Checkbox::new(SharedString::from(format!("all {id}")))
                    .small()
                    .checked(taken == count)
                    .accessibility_label(format!("Use {name} in every conflict"))
                    .tooltip(format!("Use {name} in every conflict"))
                    .on_click(cx.listener(move |this, is_on: &bool, window, cx| {
                        this.focus.focus(window, cx);
                        this.take_everywhere(side, *is_on, cx);
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .size(theme::NODE_RADIUS * 2.)
                    .rounded_full()
                    .bg(color),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .text_color(color)
                    .child(name),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(theme::SMALL_TEXT)
                    // As bright as the version is present in the result.
                    .text_color(if taken > 0 {
                        color
                    } else {
                        colors.muted_foreground
                    })
                    .child(format!("{taken} of {count} taken, key {key}")),
            )
    }

    /// One version in one row of the upper half.
    fn render_half(
        &self,
        side: Side,
        place: Place,
        names: &[SharedString; 2],
        cx: &Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme();
        let half = || h_flex().flex_none().w_1_2().h_full().overflow_hidden();
        let half = || {
            half().when(side == Side::Theirs, |half| {
                half.border_l_1().border_color(colors.border)
            })
        };
        let color = color(side);
        let (id, _) = names_of(side);
        let (ix, step) = match place {
            Place::Head(conflict) => {
                let (ours, theirs) = sides(&self.found, conflict).unwrap_or_default();
                let count = if side == Side::Ours { ours } else { theirs }.len();
                let is_in = self.is_taken(conflict, side);
                let strength = if conflict == self.current { 0.26 } else { 0.14 };
                let name = &names[usize::from(side == Side::Theirs)];
                let lines = match count {
                    0 => format!("no lines here in {name}"),
                    1 => format!("1 line from {name}"),
                    count => format!("{count} lines from {name}"),
                };
                return half()
                    .id(SharedString::from(format!("{id} conflict {conflict}")))
                    .test_support()
                    .cursor_pointer()
                    .bg(color.opacity(strength))
                    .hover(|half| half.bg(color.opacity(strength + 0.08)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.switch(conflict, side, cx);
                    }))
                    .child(
                        h_flex()
                            .flex_none()
                            .w(theme::LINE_NUMBER_WIDTH + theme::SIGN_WIDTH)
                            .pr_1()
                            .justify_end()
                            .child(
                                Checkbox::new("whole")
                                    .small()
                                    .checked(is_in)
                                    .accessibility_label(format!(
                                        "Use {id} in conflict {}",
                                        conflict + 1
                                    ))
                                    .on_click(cx.listener(move |this, _: &bool, _, cx| {
                                        cx.stop_propagation();
                                        this.switch(conflict, side, cx);
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .text_size(theme::SMALL_TEXT)
                            .child(
                                div()
                                    .flex_none()
                                    .font_semibold()
                                    .child(format!("Conflict {}", conflict + 1)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(colors.muted_foreground)
                                    .child(lines),
                            ),
                    )
                    .into_any_element();
            }
            Place::Line(ix, step) => (ix, step),
        };
        let Some(row) = self.found.rows.get(ix) else {
            return half().into_any_element();
        };
        let (line, other) = match side {
            Side::Ours => (&row.ours, &row.theirs),
            Side::Theirs => (&row.theirs, &row.ours),
        };
        let Some(line) = line else {
            let tint = row.conflict.map(|_| color);
            return half().child(gap(tint, cx)).into_any_element();
        };
        let change = fate(row, side);
        let conflict = row.conflict;
        let choice = conflict.and_then(|ix| self.choices.get(ix)?.as_ref());
        let is_in = conflict.is_some_and(|ix| self.is_picked(ix, side, step));
        // What was left out steps back, but only once there is an answer.
        let is_out = choice.is_some() && !is_in && !matches!(choice, Some(Choice::Text(_)));
        let behind = match change {
            _ if conflict.is_some() => Some(color.opacity(if is_in { 0.2 } else { 0.09 })),
            Fate::Added => Some(theme::changed(true, false)),
            Fate::Removed => Some(theme::changed(false, false)),
            Fate::Same => None,
        };
        let strong = match change {
            _ if conflict.is_some() => color.opacity(0.32),
            change => theme::changed(change == Fate::Added, true),
        };
        // Line against line only where both versions of a conflict have the same shape.
        let is_even = conflict
            .and_then(|ix| sides(&self.found, ix))
            .is_none_or(|(ours, theirs)| ours.len() == theirs.len());
        let marked = other
            .as_ref()
            .filter(|_| is_even)
            .and_then(|other| crate::syntax::difference(&line.text, &other.text))
            .map(|(range, _)| (range, strong));
        let sign = match change {
            Fate::Same => ("", colors.muted_foreground),
            Fate::Added => ("+", colors.success),
            Fate::Removed => ("−", colors.danger),
        };
        let edge = match conflict {
            Some(_) => {
                let label = format!("Line {} of {id}", step + 1);
                Checkbox::new("line")
                    .small()
                    .checked(is_in)
                    .accessibility_label(label)
                    .on_click(cx.listener(move |this, _: &bool, _, cx| {
                        cx.stop_propagation();
                        if let Some(conflict) = conflict {
                            this.toggle(conflict, (side, step), cx);
                        }
                    }))
                    .into_any_element()
            }
            None => div().text_color(sign.1).child(sign.0).into_any_element(),
        };
        let text = colored(&line.text, self.language(), marked);
        half()
            .id(SharedString::from(format!("{id} {ix}")))
            .test_support()
            .when_some(behind, Styled::bg)
            .when_some(conflict, |half, conflict| {
                half.cursor_pointer()
                    .hover(|half| half.bg(color.opacity(if is_in { 0.26 } else { 0.16 })))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.toggle(conflict, (side, step), cx);
                    }))
            })
            .child(number(line.number.map(|number| number as usize), cx))
            .child(h_flex().flex_none().w(theme::SIGN_WIDTH).child(edge))
            .child(
                self.render_text(text, cx)
                    .when(is_out, |text| text.opacity(0.42)),
            )
            .into_any_element()
    }

    fn render_text(&self, text: gpui_kit::StyledText, cx: &App) -> gpui_kit::Div {
        let colors = cx.theme();
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .font_family(colors.mono_font_family.clone())
            .text_size(colors.mono_font_size)
            .whitespace_nowrap()
            .child(div().relative().left(self.aside.at()).child(text))
    }

    fn render_versions(&self, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let names = self.names(cx);
        let first = range.start;
        let rows = range.filter_map(|ix| {
            let place = *self.versions.places.get(ix)?;
            let (light, aside) = self.entry(ix - first);
            Some(
                h_flex()
                    .id(ix)
                    .relative()
                    .left(aside)
                    .opacity(light)
                    .w_full()
                    .h(theme::code_row_height())
                    .child(self.render_half(Side::Ours, place, &names, cx))
                    .child(self.render_half(Side::Theirs, place, &names, cx))
                    .into_any_element(),
            )
        });
        rows.collect()
    }

    /// How visible the row is while a file comes in, and how far it still has to move.
    fn entry(&self, from_top: usize) -> (f32, Pixels) {
        let Some(opened) = self.opened else {
            return (1., Pixels::ZERO);
        };
        let late = motion::LINE_DELAY * u32::try_from(from_top.min(40)).unwrap_or_default();
        let part = motion::part(opened.elapsed().saturating_sub(late), motion::LINE_ENTRY);
        let part = motion::settle(part);
        (part, theme::ENTRY * (1. - part))
    }

    /// The whole file at a glance: where the conflicts are, and what has changed.
    fn render_strip(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let count = as_f32(self.versions.places.len().max(1));
        let marks = self.versions.marks.iter().map(|mark| {
            let color = match mark.kind {
                Kind::Added => cx.theme().success.opacity(0.45),
                Kind::Removed => cx.theme().danger.opacity(0.35),
                Kind::Conflict(ix) if self.choices.get(ix).is_some_and(Option::is_none) => {
                    cx.theme().danger
                }
                Kind::Conflict(_) => theme::ring().opacity(0.35),
            };
            let is_conflict = matches!(mark.kind, Kind::Conflict(_));
            let part = |row: usize| as_f32(row) / count;
            (
                part(mark.rows.start),
                part(mark.rows.end),
                color,
                is_conflict,
            )
        });
        let marks: Vec<_> = marks.collect();
        div()
            .id("marks")
            .flex_none()
            .w(theme::STRIP_WIDTH)
            .h_full()
            .border_l_1()
            .border_color(cx.theme().border)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let bounds = this.upper.viewport_bounds();
                    let count = as_f32(this.versions.places.len());
                    let height = bounds.size.height.min(theme::code_row_height() * count);
                    let part = (event.position.y - bounds.top()) / height.max(theme::HAIRLINE);
                    let row = count * part.clamp(0., 1.);
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "a row of the file"
                    )]
                    let row = row as usize;
                    this.reveal = Some(row);
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        // A short file does not fill it: its marks stand beside their lines.
                        let whole = bounds.size.height.min(theme::code_row_height() * count);
                        for (from, to, color, is_conflict) in &marks {
                            let top = bounds.top() + whole * *from;
                            let height = (whole * (to - from)).max(theme::MAP_LINE);
                            // Conflicts take the whole width, the rest is thinner.
                            let width = bounds.size.width * if *is_conflict { 1. } else { 0.5 };
                            let area = Bounds::new(point(bounds.left(), top), size(width, height));
                            window.paint_quad(fill(area, *color));
                        }
                    },
                )
                .size_full(),
            )
    }

    fn state(&self, conflict: usize, names: &[SharedString; 2]) -> SharedString {
        let choice = self.choices.get(conflict).and_then(Option::as_ref);
        match choice {
            None => "not decided: take a version or single lines above".into(),
            Some(Choice::Take(side)) => {
                let (ours, theirs) = sides(&self.found, conflict).unwrap_or_default();
                let lines = if *side == Side::Ours { ours } else { theirs };
                let name = &names[usize::from(*side == Side::Theirs)];
                if lines.is_empty() {
                    format!("{name}, so nothing goes here").into()
                } else {
                    name.clone()
                }
            }
            Some(Choice::Both) => "both versions".into(),
            Some(Choice::Lines(lines)) if lines.is_empty() => {
                "neither version, nothing goes here".into()
            }
            Some(Choice::Lines(_)) => "picked lines".into(),
            Some(Choice::Text(_)) => "written by hand".into(),
        }
    }

    fn render_result_header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let choice = self.choices.get(self.current).and_then(Option::as_ref);
        let pick = |id: &'static str, label: &'static str, choice: Choice, is_on: bool| {
            controls::text(id, true, cx)
                .label(label)
                .when(is_on, |button| controls::lit(button, cx))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.choose(Some(choice.clone()), cx);
                }))
        };
        let neither = Choice::Lines(Vec::new());
        let is_writing = self.editor.is_some();
        header(cx)
            .border_t_1()
            .child(div().flex_1().min_w_0().font_semibold().child("Result"))
            .child(
                div()
                    .flex_none()
                    .text_color(colors.muted_foreground)
                    .child(format!("Conflict {}:", self.current + 1)),
            )
            .when(!is_writing, |header| {
                header
                    .child(pick(
                        "both",
                        "Use both",
                        Choice::Both,
                        choice == Some(&Choice::Both),
                    ))
                    .child(pick(
                        "neither",
                        "Use neither",
                        neither.clone(),
                        choice == Some(&neither),
                    ))
                    .child(
                        controls::text("edit", true, cx)
                            .icon(IconName::Pencil)
                            .label("Edit")
                            .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
                    )
            })
            .when(is_writing, |header| {
                header
                    .child(
                        controls::text("cancel edit", true, cx)
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.editor = None;
                                this.focus.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        controls::main_action("apply edit")
                            .h(theme::FILTER_HEIGHT)
                            .label("Use this text")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.finish_edit(window, cx);
                            })),
                    )
            })
    }

    fn render_result(&self, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme();
        let names = self.names(cx);
        let first = range.start;
        let rows = range.filter_map(|ix| {
            let row = self.result.get(ix)?;
            let is_open = row
                .conflict
                .is_some_and(|ix| self.choices.get(ix).is_some_and(Option::is_none));
            let tint = match row.from {
                Origin::Side(side) => color(side),
                Origin::Written => theme::ring(),
                _ if is_open => colors.danger,
                _ => colors.muted_foreground,
            };
            let (mut light, mut aside) = self.entry(ix - first);
            let mut glow = 0.;
            if let Some((conflict, since)) = self.arrived
                && row.conflict == Some(conflict)
                && matches!(row.from, Origin::Side(_) | Origin::Written)
            {
                // The new lines come in one after another, and cool down.
                let head = self.result[..ix]
                    .iter()
                    .rposition(|row| row.from == Origin::Head)
                    .unwrap_or(ix);
                let late =
                    motion::LINE_DELAY * u32::try_from((ix - head).min(24)).unwrap_or(24) * 2;
                let passed = since.elapsed().saturating_sub(late);
                let part = motion::settle(motion::part(passed, motion::LINE_ENTRY));
                light = part;
                aside = theme::ENTRY * (1. - part);
                glow = 0.35 * (1. - motion::settle(motion::part(passed, ARRIVAL)));
            }
            let is_current = row.conflict == Some(self.current);
            let base = h_flex()
                .id(ix)
                .w_full()
                .h(theme::code_row_height())
                .when_some(row.conflict, |row, conflict| {
                    row.cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus.focus(window, cx);
                            this.select(conflict, cx);
                        }))
                });
            let strength = if is_current { 0.2 } else { 0.1 };
            let element = match row.from {
                Origin::Head => {
                    let conflict = row.conflict.unwrap_or_default();
                    base.bg(tint.opacity(strength))
                        .text_size(theme::SMALL_TEXT)
                        .child(
                            h_flex()
                                .flex_none()
                                .w(theme::LINE_NUMBER_WIDTH + theme::SIGN_WIDTH)
                                .pr_1()
                                .justify_end()
                                .child(
                                    Icon::new(if is_open {
                                        IconName::TriangleAlert
                                    } else {
                                        IconName::Check
                                    })
                                    .xsmall()
                                    .text_color(tint),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_none()
                                        .font_semibold()
                                        .child(format!("Conflict {}", conflict + 1)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(if is_open {
                                            colors.danger
                                        } else {
                                            colors.muted_foreground
                                        })
                                        .child(self.state(conflict, &names)),
                                ),
                        )
                }
                Origin::Gap => base.child(gap(
                    is_open.then_some(tint).filter(|_| row.conflict.is_some()),
                    cx,
                )),
                from => {
                    let behind = match from {
                        Origin::Agreed => None,
                        Origin::Added => Some(theme::changed(true, false)),
                        _ => Some(tint.opacity(0.14 + glow)),
                    };
                    let sign = if from == Origin::Added { "+" } else { "" };
                    let text = colored(&row.text, self.language(), None);
                    base.when_some(behind, Styled::bg)
                        .child(number(row.number, cx))
                        .child(
                            div()
                                .flex_none()
                                .w(theme::SIGN_WIDTH)
                                .text_color(colors.success)
                                .child(sign),
                        )
                        .child(
                            self.render_text(text, cx)
                                .relative()
                                .left(aside)
                                .opacity(light),
                        )
                }
            };
            Some(element.into_any_element())
        });
        rows.collect()
    }

    /// Git had no lines to compare: a side has deleted the file, or it is no text.
    fn render_whole(&self, path: &str, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let names = self.names(cx);
        let found = &self.found;
        // The second click of a pair would ask for a file that is gone.
        let is_running = self.repository.read(cx).running().is_some();
        let is_deleted = !(found.has_ours && found.has_theirs);
        let sides = [
            (Side::Ours, found.has_ours, "keep ours"),
            (Side::Theirs, found.has_theirs, "keep theirs"),
        ];
        let buttons = sides.into_iter().zip(names).map(|((side, has, id), name)| {
            let operation = Operation::TakeSide {
                path: path.to_owned(),
                side,
                is_deleted: !has,
            };
            controls::action(id)
                .label(if has {
                    format!("Keep the file from {name}")
                } else {
                    format!("Delete it, like {name}")
                })
                .disabled(is_running)
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(Perform(operation.clone())), cx);
                })
        });
        let buttons: Vec<_> = buttons.collect();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_4()
            .child(div().text_lg().font_medium().child(if is_deleted {
                "Changed on one side, deleted on the other"
            } else {
                "This file cannot be put together line by line"
            }))
            .children(self.failure.clone().map(|failure| {
                div()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .child(failure)
            }))
            .child(h_flex().gap_2().children(buttons))
            .into_any_element()
    }

    fn render_page(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        if self.choices.is_empty() {
            return if self.reading.is_some() {
                div().into_any_element()
            } else {
                self.render_whole(path, cx)
            };
        }
        let [our_name, their_name] = self.names(cx);
        // Sideways all three texts are moved by hand, and alike.
        let list = |mut list: gpui_kit::UniformList, handle: &UniformListScrollHandle| {
            list.style().restrict_scroll_to_axis = Some(true);
            list.track_scroll(handle).size_full()
        };
        let upper = uniform_list(
            "versions",
            self.versions.places.len(),
            cx.processor(|this, range, _, cx| this.render_versions(range, cx)),
        );
        let lower = uniform_list(
            "result",
            self.result.len(),
            cx.processor(|this, range, _, cx| this.render_result(range, cx)),
        );
        let place = |id: &'static str| {
            div()
                .id(id)
                .test_support()
                .relative()
                .min_w_0()
                .min_h_0()
                .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                    if this.aside.scroll(event, window) {
                        cx.notify();
                    }
                }))
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .child(self.render_name(Side::Ours, our_name, cx))
                    .child(
                        div()
                            .flex_none()
                            .w(theme::HAIRLINE)
                            .h(theme::HEADER_HEIGHT)
                            .bg(cx.theme().border),
                    )
                    .child(self.render_name(Side::Theirs, their_name, cx))
                    .child(div().flex_none().w(theme::STRIP_WIDTH)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_start()
                    .w_full()
                    .h(relative(theme::VERSIONS_PART))
                    .child(
                        place("two versions")
                            .flex_1()
                            .h_full()
                            .child(list(upper, &self.upper))
                            .vertical_scrollbar(&self.upper),
                    )
                    .child(self.render_strip(cx)),
            )
            .child(self.render_result_header(cx))
            .child(match &self.editor {
                Some(editor) => div()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .child(
                        div()
                            .size_full()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(cx.theme().mono_font_size)
                            .child(Textarea::new(editor).h(relative(1.))),
                    )
                    .into_any_element(),
                None => place("the result")
                    .flex_1()
                    .child(list(lower, &self.lower))
                    .vertical_scrollbar(&self.lower)
                    .into_any_element(),
            })
            .child(side_bar(&self.aside))
            .into_any_element()
    }
}

/// What the parts of a version are called, and its key.
fn names_of(side: Side) -> (&'static str, &'static str) {
    match side {
        Side::Ours => ("ours", "1"),
        Side::Theirs => ("theirs", "2"),
    }
}

fn number(number: Option<usize>, cx: &App) -> gpui_kit::Div {
    div()
        .flex_none()
        .w(theme::LINE_NUMBER_WIDTH)
        .pr_2()
        .text_right()
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(theme::SMALL_TEXT)
        .text_color(cx.theme().muted_foreground)
        .children(number.map(|number| number.to_string()))
}

/// Hatched: the other text has lines here, and this one has not.
fn gap(tint: Option<Hsla>, cx: &App) -> gpui_kit::Div {
    let color = tint.map_or(cx.theme().foreground.opacity(0.09), |tint| {
        tint.opacity(0.22)
    });
    div().size_full().bg(theme::hatching(color))
}

impl Focusable for MergeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for MergeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let length = theme::code_width(&self.versions.widest, window, cx);
        self.aside.set_text(length);
        self.animate(window, cx);
        let path = self.path.clone().unwrap_or_default();
        v_flex()
            .size_full()
            .min_w_0()
            .key_context("Merge List")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextChange, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousChange, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &TakeOurs, _, cx| {
                this.choose(Some(Choice::Take(Side::Ours)), cx);
            }))
            .on_action(cx.listener(|this, _: &TakeTheirs, _, cx| {
                this.choose(Some(Choice::Take(Side::Theirs)), cx);
            }))
            .on_action(cx.listener(|this, _: &TakeBoth, _, cx| {
                this.choose(Some(Choice::Both), cx);
            }))
            .child(self.render_header(&path, cx))
            .child(div().flex_1().min_h_0().child(self.render_page(&path, cx)))
    }
}
