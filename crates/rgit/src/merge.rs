//! A file in conflict: two versions above, the result below, and their lines that meet between.

use std::{
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, PathBuilder, Pixels,
    Point, Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _,
    Task, UniformListScrollHandle, Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        checkbox::Checkbox,
        h_flex,
        input::{Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div, point,
    prelude::FluentBuilder as _,
    relative, uniform_list,
};
use rgit_core::{Choice, Conflicts, Operation, Part, Progress, Side};

use crate::{
    actions::{
        LIST, NextChange, Perform, PreviousChange, SelectNext, SelectPrevious, TakeBoth, TakeOurs,
        TakeTheirs,
    },
    controls,
    diff::colored,
    files::header,
    graph, motion,
    repository::Repository,
    session,
    syntax::Language,
    theme,
};

/// How long a chosen version needs to reach the result.
const FLOW: Duration = Duration::from_millis(420);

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
    drafts: HashMap<String, (Rc<Conflicts>, Vec<Option<Choice>>)>,
    /// The conflict in the upper half.
    current: usize,
    result: Rc<Vec<Row>>,
    scroll: UniformListScrollHandle,
    /// The result of the current conflict, while it is written by hand.
    editor: Option<Entity<TextareaState>>,
    failure: Option<SharedString>,
    reading: Option<Task<()>>,
    is_wide: bool,
    /// How bright the lines of the two versions are, and the point where they meet.
    lights: [f32; 3],
    flow: Option<([bool; 2], Instant)>,
    drawn: Instant,
    focus: FocusHandle,
}

/// One line of the result.
struct Row {
    text: SharedString,
    /// Its number in the finished file.
    number: Option<usize>,
    /// The conflict it comes from.
    conflict: Option<usize>,
    from: Origin,
}

#[derive(Clone, Copy, PartialEq)]
enum Origin {
    Agreed,
    Side(Side),
    Written,
    /// Nobody has decided yet.
    Open,
    /// Decided: nothing goes here.
    Nothing,
}

/// The colour of a version: the same everywhere on this page.
fn color(side: Side) -> Hsla {
    theme::branch(usize::from(side == Side::Theirs))
}

/// The two versions of conflict `ix`.
type Lines = [Box<str>];

fn sides(found: &Conflicts, ix: usize) -> Option<(&Lines, &Lines)> {
    let conflicts = found.parts.iter().filter_map(|part| match part {
        Part::Conflict { ours, theirs } => Some((&**ours, &**theirs)),
        Part::Agreed(_) => None,
    });
    conflicts.into_iter().nth(ix)
}

/// The lines a choice stands for. `None` for a text that was written.
fn picked(choice: Option<&Choice>, ours: usize, theirs: usize) -> Option<Vec<(Side, usize)>> {
    let all = |side, count| (0..count).map(move |ix| (side, ix));
    Some(match choice {
        None => Vec::new(),
        Some(Choice::Take(Side::Ours)) => all(Side::Ours, ours).collect(),
        Some(Choice::Take(Side::Theirs)) => all(Side::Theirs, theirs).collect(),
        Some(Choice::Both) => all(Side::Ours, ours)
            .chain(all(Side::Theirs, theirs))
            .collect(),
        Some(Choice::Lines(lines)) => lines.clone(),
        Some(Choice::Text(_)) => return None,
    })
}

/// Adds a line to the picked ones or takes it out. Lines of one side keep their order, and the
/// side that was picked first stays above the other.
fn toggled(mut lines: Vec<(Side, usize)>, line: (Side, usize)) -> Option<Choice> {
    if let Some(at) = lines.iter().position(|other| *other == line) {
        lines.remove(at);
    } else {
        let same = |other: &(Side, usize)| other.0 == line.0;
        let next = lines
            .iter()
            .position(|other| same(other) && other.1 > line.1);
        let last = lines.iter().rposition(same).map(|at| at + 1);
        lines.insert(next.or(last).unwrap_or(lines.len()), line);
    }
    // Taking the last line out means "not decided". For "nothing" there is a button.
    (!lines.is_empty()).then_some(Choice::Lines(lines))
}

fn result(found: &Conflicts, choices: &[Option<Choice>]) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut number = 0;
    let mut conflict = 0;
    for part in &found.parts {
        let (ours, theirs) = match part {
            Part::Agreed(lines) => {
                rows.extend(lines.iter().map(|line| {
                    number += 1;
                    Row {
                        text: line.to_string().into(),
                        number: Some(number),
                        conflict: None,
                        from: Origin::Agreed,
                    }
                }));
                continue;
            }
            Part::Conflict { ours, theirs } => (ours, theirs),
        };
        let choice = choices.get(conflict).and_then(Option::as_ref);
        let mut lines: Vec<(Origin, String)> = match picked(choice, ours.len(), theirs.len()) {
            None => match choice {
                Some(Choice::Text(text)) => text
                    .lines()
                    .map(|line| (Origin::Written, rgit_core::shown(line).into()))
                    .collect(),
                _ => Vec::new(),
            },
            Some(picked) => picked
                .into_iter()
                .filter_map(|(side, ix)| {
                    let lines = if side == Side::Ours { ours } else { theirs };
                    Some((Origin::Side(side), rgit_core::shown(lines.get(ix)?).into()))
                })
                .collect(),
        };
        let is_empty = lines.is_empty();
        if is_empty {
            lines.push(if choice.is_some() {
                (Origin::Nothing, "Nothing goes here".into())
            } else {
                (
                    Origin::Open,
                    format!("Conflict {}: choose above", conflict + 1),
                )
            });
        }
        rows.extend(lines.into_iter().map(|(from, text)| {
            number += usize::from(!is_empty);
            Row {
                text: text.into(),
                number: (!is_empty).then_some(number),
                conflict: Some(conflict),
                from,
            }
        }));
        conflict += 1;
    }
    rows
}

impl MergeView {
    pub fn new(repository: Entity<Repository>, cx: &mut Context<Self>) -> Self {
        Self {
            repository,
            path: None,
            found: Rc::default(),
            choices: Vec::new(),
            drafts: HashMap::new(),
            current: 0,
            result: Rc::default(),
            scroll: UniformListScrollHandle::new(),
            editor: None,
            failure: None,
            reading: None,
            is_wide: true,
            lights: [0.; 3],
            flow: None,
            drawn: Instant::now(),
            focus: cx.focus_handle(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.path.is_some()
    }

    /// Whether it takes the whole page.
    pub fn is_wide(&self) -> bool {
        self.is_active() && self.is_wide
    }

    pub fn choices(&self) -> &[Option<Choice>] {
        &self.choices
    }

    pub fn show(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let is_same = self.path == path;
        if let Some(before) = self.path.take_if(|_| !is_same) {
            // Decisions wait here while another file is on the screen.
            let decided = (self.found.clone(), std::mem::take(&mut self.choices));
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
                        let draft = this.drafts.remove(&path);
                        this.choices = match draft {
                            Some((before, choices)) if *before == found => choices,
                            _ => vec![None; conflicts.count()],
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
        self.result = Rc::new(result(&self.found, &self.choices));
        cx.notify();
    }

    fn go(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.current = ix.min(self.choices.len().saturating_sub(1));
        self.editor = None;
        let mut rows = self.result.iter();
        if let Some(row) = rows.position(|row| row.conflict == Some(self.current)) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        cx.notify();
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
        let Some((ours, theirs)) = sides(&self.found, self.current) else {
            return;
        };
        let lines = picked(choice.as_ref(), ours.len(), theirs.len()).unwrap_or_default();
        let is_in = |side| lines.iter().any(|(from, _)| *from == side);
        let flows = [is_in(Side::Ours), is_in(Side::Theirs)];
        if session::settings(cx).motion && flows != [false; 2] {
            self.flow = Some((flows, Instant::now()));
        }
        if let Some(slot) = self.choices.get_mut(self.current) {
            *slot = choice;
        }
        self.editor = None;
        self.update_result(cx);
    }

    fn choose_everywhere(&mut self, side: Side, cx: &mut Context<Self>) {
        self.choices.fill(Some(Choice::Take(side)));
        self.choose(Some(Choice::Take(side)), cx);
    }

    fn start_over(&mut self, cx: &mut Context<Self>) {
        self.choices.fill(None);
        self.update_result(cx);
        self.go(0, cx);
    }

    fn toggle(&mut self, line: (Side, usize), cx: &mut Context<Self>) {
        let Some((ours, theirs)) = sides(&self.found, self.current) else {
            return;
        };
        let choice = self.choices.get(self.current).and_then(Option::as_ref);
        let lines = picked(choice, ours.len(), theirs.len()).unwrap_or_default();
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

    fn animate(&mut self, window: &Window, cx: &App) {
        let passed = self.drawn.elapsed().as_secs_f32().min(0.05);
        self.drawn = Instant::now();
        let choice = self.choices.get(self.current).and_then(Option::as_ref);
        let (ours, theirs) = sides(&self.found, self.current).unwrap_or_default();
        let lines = picked(choice, ours.len(), theirs.len()).unwrap_or_default();
        let is_in = |side| lines.iter().any(|(from, _)| *from == side);
        let wanted = [is_in(Side::Ours), is_in(Side::Theirs), choice.is_some()];
        let mut goes_on = false;
        for (light, is_on) in self.lights.iter_mut().zip(wanted) {
            goes_on |= motion::approach(light, if is_on { 1. } else { 0. }, passed, 9., cx);
        }
        if self.flow.is_some_and(|(_, since)| since.elapsed() >= FLOW) {
            self.flow = None;
        }
        if goes_on || self.flow.is_some() {
            window.request_animation_frame();
        }
    }

    fn render_header(&self, path: &str, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let (count, left) = (self.choices.len(), self.left());
        let is_busy = self.repository.read(cx).busy().is_some();
        let [ours, theirs] = self.names(cx);
        let view = cx.entity();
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
            .when(count > 0, |header| {
                header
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
                    .child(
                        controls::tool("whole file")
                            .label("Whole file")
                            .dropdown_caret(true)
                            .dropdown_menu(move |menu, _, _| {
                                let item =
                                    |label: String, change: fn(&mut Self, &mut Context<Self>)| {
                                        let view = view.clone();
                                        PopupMenuItem::new(label)
                                            .on_click(move |_, _, cx| view.update(cx, change))
                                    };
                                menu.item(item(format!("Use {ours} everywhere"), |this, cx| {
                                    this.choose_everywhere(Side::Ours, cx);
                                }))
                                .item(item(format!("Use {theirs} everywhere"), |this, cx| {
                                    this.choose_everywhere(Side::Theirs, cx);
                                }))
                                .separator()
                                .item(item("Start over".into(), Self::start_over))
                            }),
                    )
                    // One button in one place leads through the file.
                    .child(if left > 0 {
                        controls::action("next open")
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
            .child(
                controls::icon("merge size")
                    .icon(if self.is_wide {
                        IconName::Minimize2
                    } else {
                        IconName::Maximize2
                    })
                    .tooltip(if self.is_wide {
                        "Show the history"
                    } else {
                        "Use the whole window"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.is_wide = !this.is_wide;
                        cx.emit(MergeEvent::Resized);
                        cx.notify();
                    })),
            )
    }

    fn render_side(
        &self,
        side: Side,
        name: SharedString,
        lines: &[Box<str>],
        other: &[Box<str>],
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let color = color(side);
        let choice = self.choices.get(self.current).and_then(Option::as_ref);
        let (ours, theirs) = match side {
            Side::Ours => (lines.len(), other.len()),
            Side::Theirs => (other.len(), lines.len()),
        };
        let taken = picked(choice, ours, theirs).unwrap_or_default();
        let is_taken = choice == Some(&Choice::Take(side));
        let language = self.path.as_deref().and_then(Language::of);
        let id = if side == Side::Ours { "ours" } else { "theirs" };
        let is_edited = lines.len() == other.len();
        let rows = lines.iter().enumerate().map(|(ix, line)| {
            let is_in = taken.contains(&(side, ix));
            // Line against line only where the two versions have the same shape.
            let marked = other.get(ix).filter(|_| is_edited).and_then(|other| {
                crate::syntax::difference(&rgit_core::shown(line), &rgit_core::shown(other))
            });
            h_flex()
                .id(ix)
                .w_full()
                .flex_none()
                .h(theme::CODE_ROW_HEIGHT)
                .px_3()
                .gap_2()
                .when(is_in, |row| row.bg(color.opacity(0.14)))
                .hover(|row| row.bg(color.opacity(if is_in { 0.2 } else { 0.07 })))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.toggle((side, ix), cx);
                }))
                .child(
                    Checkbox::new("line")
                        .small()
                        .checked(is_in)
                        .accessibility_label(format!("Line {} of {id}", ix + 1))
                        .on_click(cx.listener(move |this, _: &bool, _, cx| {
                            cx.stop_propagation();
                            this.toggle((side, ix), cx);
                        })),
                )
                .child(
                    div()
                        .font_family(colors.mono_font_family.clone())
                        .text_size(colors.mono_font_size)
                        .whitespace_nowrap()
                        .child(colored(
                            &rgit_core::shown(line),
                            language,
                            marked.map(|(range, _)| range),
                            side == Side::Theirs,
                        )),
                )
        });
        let rows: Vec<_> = rows.collect();
        let keys = if side == Side::Ours { "1" } else { "2" };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                header(cx)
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
                        controls::tool(id)
                            .h(theme::FILTER_HEIGHT)
                            .label("Use this version")
                            .tooltip(format!("Key {keys}"))
                            .when(is_taken, |button| {
                                button.bg(color.opacity(0.18)).text_color(color)
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus.focus(window, cx);
                                this.choose(Some(Choice::Take(side)), cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{id} lines")))
                    .flex_1()
                    .min_h_0()
                    .py_1()
                    .overflow_scroll()
                    .when(rows.is_empty(), |place| {
                        place.child(
                            div()
                                .px_3()
                                .py_1()
                                .text_sm()
                                .text_color(colors.muted_foreground)
                                .child("These lines were removed here"),
                        )
                    })
                    .child(v_flex().min_w_full().children(rows)),
            )
    }

    /// The lines of both branches run down and meet, as they do in the graph.
    fn render_meeting(&self, cx: &App) -> impl IntoElement + use<> {
        let lights = self.lights;
        let flow = self.flow;
        let background = cx.theme().background;
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let end = point(bounds.center().x, bounds.bottom() - theme::NODE_RADIUS * 2.);
                for (ix, side) in [Side::Ours, Side::Theirs].into_iter().enumerate() {
                    let part = if side == Side::Ours { 0.25 } else { 0.75 };
                    let start = point(bounds.left() + bounds.size.width * part, bounds.top());
                    let light = lights[ix];
                    for (width, strength) in [
                        (theme::GLOW_WIDTH, theme::GLOW * light),
                        (theme::LINE_WIDTH, 0.3 + 0.7 * light),
                    ] {
                        let mut path = PathBuilder::stroke(width);
                        path.move_to(start);
                        for step in 1..=24_u8 {
                            path.line_to(along(start, end, f32::from(step) / 24.));
                        }
                        graph::paint(window, path, color(side).opacity(strength));
                    }
                    if let Some((flows, since)) = flow
                        && flows[ix]
                    {
                        let part = motion::part(since.elapsed(), FLOW);
                        let head = crate::panorama::ease(part);
                        for late in 0..18_u8 {
                            let late = f32::from(late);
                            let at = along(start, end, (head - late * 0.012).max(0.));
                            let radius = theme::CHARGE_RADIUS * (1. - late * 0.03);
                            let light = (1. - late / 18.) * (1. - part * 0.3);
                            graph::circle(window, at, radius, theme::ring().opacity(light));
                        }
                    }
                }
                let ring = theme::ring().opacity(0.4 + 0.6 * lights[2]);
                graph::halo(
                    window,
                    end,
                    theme::NODE_RADIUS * 4.,
                    ring.opacity(lights[2]),
                );
                graph::circle(window, end, theme::NODE_RADIUS * 1.5, ring);
                let core = theme::NODE_RADIUS * (1.5 - theme::HAIRLINE / theme::NODE_RADIUS * 1.5);
                graph::circle(window, end, core * (1. - lights[2]), background);
            },
        )
        .flex_none()
        .w_full()
        .h(theme::MEETING_HEIGHT)
    }

    fn render_result_header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let choice = self.choices.get(self.current).and_then(Option::as_ref);
        let [ours, theirs] = self.names(cx);
        let state: SharedString = match choice {
            None => "not decided yet".into(),
            Some(Choice::Take(Side::Ours)) => ours,
            Some(Choice::Take(Side::Theirs)) => theirs,
            Some(Choice::Both) => "both versions".into(),
            Some(Choice::Lines(lines)) if lines.is_empty() => "neither version".into(),
            Some(Choice::Lines(_)) => "picked lines".into(),
            Some(Choice::Text(_)) => "written by hand".into(),
        };
        let pick = |id: &'static str, label: &'static str, choice: Choice, is_on: bool| {
            controls::tool(id)
                .h(theme::FILTER_HEIGHT)
                .label(label)
                .when(is_on, |button| button.bg(colors.secondary))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.choose(Some(choice.clone()), cx);
                }))
        };
        let neither = Choice::Lines(Vec::new());
        let is_writing = self.editor.is_some();
        header(cx)
            .border_t_1()
            .child(div().flex_none().font_semibold().child("Result"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if choice.is_none() {
                        colors.danger
                    } else {
                        colors.muted_foreground
                    })
                    .child(state),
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
                        controls::tool("edit")
                            .h(theme::FILTER_HEIGHT)
                            .icon(IconName::Pencil)
                            .label("Edit")
                            .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
                    )
            })
            .when(is_writing, |header| {
                header
                    .child(
                        controls::tool("cancel edit")
                            .h(theme::FILTER_HEIGHT)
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

    fn render_rows(&self, range: std::ops::Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme();
        let language = self.path.as_deref().and_then(Language::of);
        let rows = range.filter_map(|ix| {
            let row = self.result.get(ix)?;
            let tint = match row.from {
                Origin::Agreed => None,
                Origin::Side(side) => Some(color(side)),
                Origin::Written => Some(theme::ring()),
                Origin::Nothing => Some(colors.muted_foreground),
                Origin::Open => Some(colors.danger),
            };
            let is_current = row.conflict == Some(self.current);
            let is_code = !matches!(row.from, Origin::Open | Origin::Nothing);
            let conflict = row.conflict;
            Some(
                h_flex()
                    .id(ix)
                    .w_full()
                    .h(theme::CODE_ROW_HEIGHT)
                    .pr_4()
                    .border_l_2()
                    .border_color(tint.unwrap_or(colors.transparent))
                    .when_some(tint, |row, tint| {
                        row.bg(tint.opacity(if is_current { 0.14 } else { 0.06 }))
                    })
                    .when_some(conflict, |row, conflict| {
                        row.cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focus.focus(window, cx);
                                this.go(conflict, cx);
                            }))
                    })
                    .child(
                        div()
                            .flex_none()
                            .w(theme::LINE_NUMBER_WIDTH)
                            .pr_3()
                            .text_right()
                            .font_family(colors.mono_font_family.clone())
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .children(row.number.map(|number| number.to_string())),
                    )
                    .child(if is_code {
                        div()
                            .font_family(colors.mono_font_family.clone())
                            .text_size(colors.mono_font_size)
                            .whitespace_nowrap()
                            .child(colored(&row.text, language, None, false))
                    } else {
                        div()
                            .text_sm()
                            .text_color(tint.unwrap_or(colors.foreground))
                            .child(row.text.clone())
                    })
                    .into_any_element(),
            )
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
        let found = self.found.clone();
        let Some((ours, theirs)) = sides(&found, self.current) else {
            return if self.reading.is_some() {
                div().into_any_element()
            } else {
                self.render_whole(path, cx)
            };
        };
        let [our_name, their_name] = self.names(cx);
        let view = cx.entity();
        let count = self.result.len();
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .items_start()
                    .w_full()
                    .h(relative(0.4))
                    .child(self.render_side(Side::Ours, our_name, ours, theirs, cx))
                    .child(div().w(theme::HAIRLINE).h_full().bg(cx.theme().border))
                    .child(self.render_side(Side::Theirs, their_name, theirs, ours, cx)),
            )
            .child(self.render_meeting(cx))
            .child(self.render_result_header(cx))
            .child(div().relative().flex_1().min_h_0().map(|place| {
                match &self.editor {
                    Some(editor) => place.p_2().child(
                        div()
                            .size_full()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(cx.theme().mono_font_size)
                            .child(Textarea::new(editor).h(relative(1.))),
                    ),
                    None => place
                        .child(
                            uniform_list("result", count, move |range, _, cx| {
                                view.update(cx, |this, cx| this.render_rows(range, cx))
                            })
                            .track_scroll(&self.scroll)
                            .size_full(),
                        )
                        .vertical_scrollbar(&self.scroll),
                }
            }))
            .into_any_element()
    }
}

/// A place on the way from `start` to `end`: down, across, and down again.
fn along(start: Point<Pixels>, end: Point<Pixels>, part: f32) -> Point<Pixels> {
    let rest = 1. - part;
    let middle = start.y + (end.y - start.y) * 0.5;
    let weights = [
        rest.powi(3),
        3. * rest.powi(2) * part,
        3. * rest * part.powi(2),
        part.powi(3),
    ];
    let points = [start, point(start.x, middle), point(end.x, middle), end];
    let mut at = Point::default();
    for (weight, corner) in weights.into_iter().zip(points) {
        at = point(at.x + corner.x * weight, at.y + corner.y * weight);
    }
    at
}

impl Focusable for MergeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for MergeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picked_lines_keep_the_order_of_their_side() {
        let (ours, theirs) = (Side::Ours, Side::Theirs);
        let pick = |lines: &[(Side, usize)], line| toggled(lines.to_vec(), line);
        assert_eq!(
            pick(&[(theirs, 1), (ours, 2)], (ours, 0)),
            Some(Choice::Lines(vec![(theirs, 1), (ours, 0), (ours, 2)]))
        );
        assert_eq!(
            pick(&[(theirs, 1), (ours, 2)], (theirs, 3)),
            Some(Choice::Lines(vec![(theirs, 1), (theirs, 3), (ours, 2)]))
        );
        assert_eq!(pick(&[(ours, 2)], (ours, 2)), None);
    }

    #[test]
    fn the_result_has_a_place_for_what_is_open() {
        let found = Conflicts {
            parts: vec![
                Part::Agreed(vec!["1".into()]),
                Part::Conflict {
                    ours: vec!["a".into(), "b".into()],
                    theirs: vec!["c".into()],
                },
                Part::Agreed(vec!["2".into()]),
            ],
            ..Conflicts::default()
        };
        let numbers = |choice| {
            let rows = result(&found, &[choice]);
            rows.iter().map(|row| row.number).collect::<Vec<_>>()
        };
        assert_eq!(numbers(None), [Some(1), None, Some(2)]);
        assert_eq!(numbers(Some(Choice::Both)).last(), Some(&Some(5)));
    }
}
