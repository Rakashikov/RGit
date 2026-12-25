//! The page of a stack: branches lie on each other as plates, and one that stands on an old version
//! sticks out. What comes next is always one button.

use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle,
    Focusable, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, Disableable as _, StyledExt as _,
        button::Button,
        h_flex,
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rgit_core::{Floor, ObjectId, Operation, Outlook, Progress, Sent, Stack};
use rgit_hosting::Request;

use crate::{
    actions::{
        Ask, Dismiss, FloorDown, FloorUp, OnRequest, OpenSelected, Perform, Question, RequestStep,
        SelectNext, SelectPrevious,
    },
    controls,
    files::{Added, Showing, selected},
    graph,
    hosting::Requests,
    motion,
    repository::Repository,
    runs::{self, watch::Watch},
    theme,
};

mod plate;
pub mod send;

use plate::{Look, Plate};

/// Its keys work here.
pub const KEYS: &str = "Stack";
/// Branches settle one after the other, from the bottom to the top.
const STEP: Duration = Duration::from_millis(170);
/// A plate that has just found its place shines so long.
const SHINE: Duration = Duration::from_millis(700);

pub enum StackEvent {
    /// Beside the stack stands what this branch adds.
    Selected(Showing),
    /// To the conflicts, and back here when they are settled.
    Resolve,
    /// Asks what goes to the server.
    Send,
    Close,
}

impl EventEmitter<StackEvent> for StackView {}

/// What the stack needs next. There is never more than one.
#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    /// A branch stands still in the middle of the move, with so many files to decide.
    Resolve {
        branch: Option<String>,
        files: usize,
    },
    /// Git is busy with something else.
    Unfinished,
    Tidy(Operation),
    /// The lowest branches are merged, but one of them cannot be removed now.
    Merged(usize),
    Restack {
        operation: Operation,
        /// Where it will stop, and in how many files.
        clash: Option<(String, usize)>,
    },
    /// Something is in the way of the move.
    Stuck(SharedString),
    /// So many branches have something the server does not know.
    Send(usize),
    /// The request at the bottom.
    Merge(u64),
    Nothing,
}

/// A branch on its way to another place in the stack.
#[derive(Clone)]
struct Dragged(SharedString);

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme();
        div()
            .px_2()
            .py_1()
            .rounded(theme::CHIP_RADIUS)
            .border_1()
            .border_color(colors.input)
            .bg(colors.popover)
            .text_sm()
            .child(self.0.clone())
    }
}

/// Where a plate is on the screen, on its way to where it belongs.
#[derive(Clone, Copy, Debug)]
struct Place {
    top: f32,
    shift: f32,
    /// Before that it waits for the ones below it.
    from: Option<Instant>,
}

pub struct StackView {
    repository: Entity<Repository>,
    requests: Entity<Requests>,
    watch: Entity<Watch>,
    /// The chosen branch. It names the stack, too.
    branch: Option<String>,
    /// The stack as it was drawn last.
    stack: Option<Stack>,
    showing: Option<Showing>,
    places: HashMap<String, Place>,
    is_open: bool,
    /// How wide the page was the last time.
    width: Rc<Cell<Pixels>>,
    drawn: Instant,
    entrance: motion::Entrance<String>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl Focusable for StackView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl StackView {
    pub fn new(
        repository: Entity<Repository>,
        requests: Entity<Requests>,
        watch: Entity<Watch>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.observe(&repository, |this, _, cx| this.follow(cx)),
            cx.observe(&requests, |this, _, cx| this.follow(cx)),
            cx.observe(&watch, |_, _, cx| cx.notify()),
        ];
        Self {
            repository,
            requests,
            watch,
            branch: None,
            stack: None,
            showing: None,
            places: HashMap::new(),
            is_open: false,
            width: Rc::new(Cell::new(theme::PLATES_FROM)),
            drawn: Instant::now(),
            entrance: motion::Entrance::default(),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }

    pub fn stack(&self) -> Option<&Stack> {
        self.stack.as_ref()
    }

    /// Shows the stack of this branch, with the branch chosen. `false` when it is in none.
    pub fn open(&mut self, branch: &str, cx: &mut Context<Self>) -> bool {
        let stacks = self.repository.read(cx).stacks();
        let Some(stack) = stacks.iter().find(|one| one.position(branch).is_some()) else {
            return false;
        };
        let is_other = self.stack.as_ref().is_none_or(|shown| {
            let mut floors = shown.floors.iter();
            !floors.any(|floor| stack.position(&floor.branch).is_some())
        });
        if is_other || !self.is_open {
            self.places.clear();
        }
        self.stack = Some(stack.clone());
        self.branch = Some(branch.to_owned());
        self.is_open = true;
        self.showing = None;
        self.announce(cx);
        cx.notify();
        true
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.showing = None;
    }

    /// The repository or the requests have changed.
    fn follow(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if !self.is_open {
            return;
        }
        let repository = self.repository.read(cx);
        if !repository.has_side() {
            return;
        }
        let Some(before) = self.stack.take() else {
            return;
        };
        // The chosen branch may have gone or have another name: then it is the stack with most of
        // the others.
        let known = |stack: &&Stack| {
            let floors = stack.floors.iter();
            floors
                .filter(|floor| before.position(&floor.branch).is_some())
                .count()
        };
        let stacks = repository.stacks();
        let branch = self.branch.clone().unwrap_or_default();
        let now = stacks.iter().find(|one| one.position(&branch).is_some());
        let now = now.or_else(|| stacks.iter().filter(|one| known(one) > 0).max_by_key(known));
        let Some(now) = now.cloned() else {
            self.is_open = false;
            cx.emit(StackEvent::Close);
            return;
        };
        if now.position(&branch).is_none() {
            let ix = before.position(&branch).unwrap_or_default();
            let last = now.floors.len().saturating_sub(1);
            let next = now.floors.get(ix.min(last));
            self.branch = next.map(|floor| floor.branch.clone());
        }
        self.settle(&before, &now, cx);
        self.stack = Some(now);
        self.announce(cx);
    }

    /// Branches that have found their place get there one after the other.
    fn settle(&mut self, before: &Stack, now: &Stack, cx: &App) {
        if !motion::is_on(cx) {
            return;
        }
        let mut late = Duration::ZERO;
        for (ix, floor) in now.floors.iter().enumerate() {
            let was_off = before
                .position(&floor.branch)
                .is_some_and(|ix| before.first_off().is_some_and(|off| ix >= off));
            let is_off = now.first_off().is_some_and(|off| ix >= off);
            if was_off
                && !is_off
                && let Some(place) = self.places.get_mut(&floor.branch)
            {
                place.from = Some(Instant::now() + late);
                late += STEP;
            }
        }
    }

    fn announce(&mut self, cx: &mut Context<Self>) {
        let Some(showing) = self.what_it_adds(cx) else {
            return;
        };
        if self.showing.as_ref() != Some(&showing) {
            self.showing = Some(showing.clone());
            cx.emit(StackEvent::Selected(showing));
        }
    }

    fn chosen(&self) -> Option<(&Stack, usize)> {
        let stack = self.stack.as_ref()?;
        Some((stack, stack.position(self.branch.as_deref()?)?))
    }

    fn request<'a>(&self, branch: &str, cx: &'a App) -> Option<&'a Request> {
        self.requests.read(cx).of_branch(branch)
    }

    /// What stands beside the stack.
    fn what_it_adds(&self, cx: &App) -> Option<Showing> {
        let (stack, ix) = self.chosen()?;
        let floor = stack.floors.get(ix)?;
        let request = self.request(&floor.branch, cx);
        let current = self.repository.read(cx).refs()?.head.branch();
        let project = self.requests.read(cx).project();
        Some(Showing::Branch(Box::new(Added {
            title: title(floor, request),
            branch: floor.branch.clone().into(),
            into: stack.below(ix).to_owned().into(),
            request: request.map(|request| request.number),
            words: project.map(|one| (one.service.request(), one.service.name())),
            is_current: current == Some(&floor.branch),
            base: floor.base,
            head: floor.id,
            commits: floor
                .own
                .iter()
                .map(|own| (own.id, own.subject.clone().into()))
                .collect(),
        })))
    }

    fn select(&mut self, branch: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.branch = Some(branch.to_owned());
        self.focus.focus(window, cx);
        self.announce(cx);
        cx.notify();
    }

    fn step(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((stack, ix)) = self.chosen() else {
            return;
        };
        let next = if up { Some(ix + 1) } else { ix.checked_sub(1) };
        let next = next.and_then(|ix| stack.floors.get(ix));
        let Some((branch, count)) = next.map(|floor| (floor.branch.clone(), stack.floors.len()))
        else {
            return;
        };
        if let Some(ix) = stack.position(&branch) {
            // Of the rows, not of the floors: the highest comes first.
            self.scroll.scroll_to_item(count - 1 - ix);
        }
        self.select(&branch, window, cx);
    }

    /// Whether branches can change places now.
    fn can_move(&self, cx: &App) -> bool {
        let repository = self.repository.read(cx);
        let is_free = repository.progress().is_none() && repository.running().is_none();
        let stack = self.stack.as_ref();
        is_free
            && stack.is_some_and(|stack| {
                let mut floors = stack.floors.iter();
                !floors.any(|floor| floor.has_merges || floor.elsewhere.is_some())
            })
    }

    /// Puts a branch where another one is now.
    fn put(&mut self, branch: &str, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stack) = self.stack.as_ref().filter(|_| self.can_move(cx)) else {
            return;
        };
        let mut order: Vec<_> = stack.floors.iter().map(|one| one.branch.clone()).collect();
        let Some(from) = stack.position(branch).filter(|_| to < order.len()) else {
            return;
        };
        let moved = order.remove(from);
        order.insert(to, moved);
        if let Some((onto, floors, links)) = stack.rearranged(&order) {
            let operation = Operation::Restack {
                onto,
                floors,
                links,
            };
            window.dispatch_action(Box::new(Perform(operation)), cx);
        }
    }

    fn put_chosen(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((stack, ix)) = self.chosen() else {
            return;
        };
        let branch = stack.floors[ix].branch.clone();
        let to = if up { Some(ix + 1) } else { ix.checked_sub(1) };
        if let Some(to) = to {
            self.put(&branch, to, window, cx);
        }
    }

    /// What comes next, and there is only one of it.
    pub fn next(&self, cx: &App) -> Next {
        let Some(stack) = &self.stack else {
            return Next::Nothing;
        };
        let repository = self.repository.read(cx);
        match repository.progress() {
            Some(Progress::Rebase) => {
                let files = repository.status().files.iter();
                return Next::Resolve {
                    branch: repository
                        .stopped_at()
                        .and_then(|at| {
                            let mut floors = stack.floors.iter();
                            floors.find(|floor| floor.own.iter().any(|own| own.id == at))
                        })
                        .map(|floor| floor.branch.clone()),
                    files: files.filter(|file| file.is_conflicted()).count(),
                };
            }
            Some(_) => return Next::Unfinished,
            None => {}
        }
        let has_account = self.requests.read(cx).account(cx).is_some();
        next(
            stack,
            repository.outlook_of(stack),
            !repository.remotes().is_empty(),
            |floor| {
                let request = self.request(&floor.branch, cx);
                has_account.then(|| request.map(|request| (request.number, request.into.clone())))
            },
        )
    }

    // What is on the screen

    fn render_head(&self, cx: &Context<Self>) -> AnyElement {
        let Some(stack) = &self.stack else {
            return div().into_any_element();
        };
        let colors = cx.theme();
        let repository = self.repository.read(cx);
        let is_busy = repository.running().is_some();
        let next = self.next(cx);
        let service = self.requests.read(cx).project();
        let service = service.map_or("The server", |project| project.service.name());
        let (text, warning) = said(&next, stack, service);
        let main = |id: &'static str, label: String| {
            controls::main_action(id).label(label).disabled(is_busy)
        };
        let perform = |button: Button, operation: Operation| {
            button.on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(Perform(operation.clone())), cx);
            })
        };
        let buttons: Vec<Button> = match next {
            Next::Resolve { files: 0, .. } => vec![perform(
                main("go on", "Continue".into()),
                Operation::Continue(Progress::Rebase),
            )],
            Next::Resolve { files, .. } => vec![
                main("resolve", format!("Resolve {}", counted(files, "file")))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StackEvent::Resolve))),
            ],
            Next::Tidy(operation) => {
                let label = match &operation {
                    Operation::Tidy { gone, .. } if gone.is_empty() => "Take over",
                    _ => "Tidy up",
                };
                vec![perform(main("tidy", label.into()), operation)]
            }
            Next::Restack { operation, .. } => {
                let count = match &operation {
                    Operation::Restack { floors, .. } => floors.len(),
                    _ => 0,
                };
                let label = format!("Restack {}", counted(count, "branch"));
                vec![perform(main("restack", label), operation)]
            }
            Next::Send(count) => vec![
                main("send", format!("Send {}…", counted(count, "branch")))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(StackEvent::Send))),
            ],
            Next::Merge(number) => vec![
                controls::action("merge")
                    .label(format!("Merge #{number}…"))
                    .disabled(is_busy)
                    .on_click(move |_, window, cx| {
                        let step = OnRequest(number, RequestStep::Merge);
                        window.dispatch_action(Box::new(step), cx);
                    }),
            ],
            Next::Unfinished | Next::Merged(_) | Next::Stuck(_) | Next::Nothing => Vec::new(),
        };
        let is_paused = repository.progress() == Some(Progress::Rebase);
        let top = stack.floors.last().map(|floor| floor.branch.clone());
        v_flex()
            .flex_none()
            .px_5()
            .pt_3()
            .pb_3()
            .gap_2()
            .border_b_1()
            .border_color(colors.border)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        controls::icon("leave stack")
                            .icon(IconName::ArrowLeft)
                            .tooltip("Back to the graph")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(StackEvent::Close))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_lg()
                            .font_semibold()
                            .child(name(stack)),
                    ),
            )
            .child(
                // Two lines, whatever is in them: the button below does not move.
                div()
                    .id("stack state")
                    .test_support()
                    .h(if self.scale() < 1. {
                        theme::STACK_NOTE_HEIGHT * 1.5
                    } else {
                        theme::STACK_NOTE_HEIGHT
                    })
                    .overflow_hidden()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .child(text)
                    .children(warning.map(|text| div().text_color(colors.warning).child(text))),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(buttons)
                    .when(is_paused, |row| {
                        row.child(perform(
                            controls::action("abort").label("Abort"),
                            Operation::Abort(Progress::Rebase),
                        ))
                    })
                    .children(top.map(|on| {
                        controls::tool("new on top")
                            .icon(IconName::Plus)
                            .label("New branch on top")
                            .disabled(is_paused || is_busy)
                            .on_click(move |_, window, cx| {
                                let ask = Ask(Question::NewFloor { on: on.clone() });
                                window.dispatch_action(Box::new(ask), cx);
                            })
                    })),
            )
            .into_any_element()
    }

    /// Moves the plates a little. Says whether they have to go on.
    fn animate(&mut self, cx: &App) -> bool {
        let passed = self.drawn.elapsed().as_secs_f32().min(0.05);
        self.drawn = Instant::now();
        let Some(stack) = &self.stack else {
            return false;
        };
        let count = stack.floors.len();
        let is_paused = self.repository.read(cx).progress().is_some();
        let mut goes_on = false;
        let mut shift = 0.;
        let now = Instant::now();
        let mut places = HashMap::new();
        for (ix, floor) in stack.floors.iter().enumerate() {
            if !floor.stands {
                // While it is moved it is half-way there.
                shift += f32::from(theme::PLATE_SHIFT) / if is_paused { 2. } else { 1. };
            }
            let top = rows(count - 1 - ix) * f32::from(theme::FLOOR_HEIGHT);
            let mut place = self.places.remove(&floor.branch).unwrap_or(Place {
                // A new one comes down onto the others.
                top: if self.places.is_empty() && places.is_empty() {
                    top
                } else {
                    top - f32::from(theme::ENTRY)
                },
                shift,
                from: None,
            });
            let waits = place.from.is_some_and(|from| from > now);
            goes_on |= motion::approach(&mut place.top, top, passed, 13., cx);
            if waits {
                goes_on = true;
            } else {
                goes_on |= motion::approach(&mut place.shift, shift, passed, 13., cx);
            }
            if place.from.is_some_and(|from| now > from + SHINE) {
                place.from = None;
            }
            goes_on |= place.from.is_some();
            places.insert(floor.branch.clone(), place);
        }
        self.places = places;
        goes_on
    }

    fn scale(&self) -> f32 {
        if self.width.get() < theme::PLATES_FROM {
            theme::SMALL_PLATE
        } else {
            1.
        }
    }

    fn render_pile(&self, cx: &Context<Self>) -> AnyElement {
        let Some(stack) = &self.stack else {
            return div().into_any_element();
        };
        let colors = cx.theme();
        let repository = self.repository.read(cx);
        let refs = repository.refs();
        let current = refs.and_then(|refs| refs.head.branch());
        let count = stack.floors.len();
        let scale = self.scale();
        let first_off = stack.first_off();
        let outlook = repository.outlook_of(stack);
        let merged = outlook.map_or(0, |outlook| outlook.merged);
        let stopped = match self.next(cx) {
            Next::Resolve { branch, .. } => branch,
            _ => None,
        };
        let now = Instant::now();
        let floors = stack.floors.iter().enumerate();
        let mut plates: Vec<Plate> = Vec::new();
        for (ix, floor) in floors.clone() {
            let Some(place) = self.places.get(&floor.branch) else {
                continue;
            };
            let is_off = first_off.is_some_and(|off| ix >= off);
            let waits = place.from.is_some_and(|from| from > now);
            let look = if stopped.as_ref() == Some(&floor.branch) {
                Look::Conflict
            } else if ix < merged || floor.is_merged {
                Look::Merged
            } else if is_off || waits {
                Look::Off
            } else {
                Look::Stands
            };
            plates.push(Plate {
                top: place.top.into(),
                shift: place.shift.into(),
                commits: floor.own.len(),
                look,
                is_hollow: floor.sent == Sent::Never,
                has_posts: floor.stands && !waits,
                scale,
                shine: place.from.filter(|_| !waits).map_or(0., |from| {
                    1. - motion::part(now.saturating_duration_since(from), SHINE)
                }),
            });
        }
        let ground = theme::FLOOR_HEIGHT * rows(count);
        plates.insert(0, Plate::ground(ground, scale));
        let height = ground + theme::FLOOR_HEIGHT;
        let rows = floors
            .rev()
            .map(|(ix, floor)| {
                let place = self.places.get(&floor.branch);
                let top = place.map_or(0., |place| place.top);
                let is_current = current == Some(&floor.branch);
                let is_merged = ix < merged || floor.is_merged;
                self.render_floor(
                    stack,
                    ix,
                    floor,
                    is_current,
                    is_merged,
                    stopped.as_ref(),
                    cx,
                )
                .absolute()
                .top(Pixels::from(top))
                .into_any_element()
            })
            .collect::<Vec<_>>();
        let trunk = v_flex()
            .absolute()
            .top(ground)
            .left(theme::FLOOR_TEXT * scale)
            .right_4()
            // As the rows above have it for the mark of the chosen one.
            .border_l_2()
            .border_color(colors.transparent)
            .pt(theme::FLOOR_TEXT_TOP)
            .text_sm()
            .child(div().font_semibold().child(stack.trunk.clone()))
            .child(
                div()
                    .text_color(colors.muted_foreground)
                    .child("The stack goes into this branch"),
            );
        div()
            .relative()
            .flex_none()
            .w_full()
            .h(height)
            .my_3()
            .children(rows)
            .child(trunk)
            .child(
                // From the lowest to the highest: the upper ones cover the lower ones.
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        for plate in &plates {
                            plate.paint(bounds.origin, window, cx);
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .into_any_element()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "one row, and what is known about it"
    )]
    fn render_floor(
        &self,
        stack: &Stack,
        ix: usize,
        floor: &Floor,
        is_current: bool,
        is_merged: bool,
        stopped: Option<&String>,
        cx: &Context<Self>,
    ) -> Div {
        let colors = cx.theme();
        let request = self.request(&floor.branch, cx);
        let is_off = stack.first_off().is_some_and(|off| ix >= off);
        let (color, state) = if stopped == Some(&floor.branch) {
            (colors.danger, "Waits for you".into())
        } else {
            state(stack, ix, is_merged, is_off, cx)
        };
        let branch = floor.branch.clone();
        let menu = FloorMenu {
            branch: branch.clone(),
            ix,
            count: stack.floors.len(),
            is_current,
            can_move: self.can_move(cx),
            is_free: self.repository.read(cx).progress().is_none(),
            links: stack.without(&branch),
            request: request.map(|request| request.number),
            view: cx.entity(),
        };
        let clicked = branch.clone();
        let dragged = Dragged(branch.clone().into());
        let can_move = menu.can_move;
        let line = || h_flex().w_full().gap_2().text_sm();
        let title = title(floor, request);
        let title = match request {
            Some(request) => format!("#{} {title}", request.number),
            None => title.to_string(),
        };
        let is_shown = self.branch.as_ref() == Some(&branch);
        let on_drop = cx.listener(move |this, dragged: &Dragged, window, cx| {
            this.put(&dragged.0, ix, window, cx);
        });
        let row = h_flex()
            .id(SharedString::from(format!("floor {branch}")))
            .test_support()
            .size_full()
            .items_start()
            .border_l_2()
            .border_color(colors.transparent)
            .map(|row| selected(row, is_shown, cx))
            .pt(theme::FLOOR_TEXT_TOP)
            .pl(theme::FLOOR_TEXT * self.scale())
            .pr_12()
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.select(&clicked, window, cx);
                if event.click_count() == 2 {
                    this.switch(window, cx);
                }
            }))
            .when(can_move, |row| {
                row.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    .drag_over::<Dragged>({
                        let color = colors.list_active;
                        move |row, _, _, _| row.bg(color)
                    })
                    .on_drop(on_drop)
            })
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        line()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_semibold()
                                    .child(branch.clone()),
                            )
                            .when(is_current, |line| {
                                line.child(
                                    div()
                                        .flex_none()
                                        .px_1p5()
                                        .rounded(theme::CHIP_RADIUS)
                                        .bg(colors.primary)
                                        .text_color(colors.primary_foreground)
                                        .text_size(theme::SMALL_TEXT)
                                        .child("you are here"),
                                )
                            }),
                    )
                    .child(
                        line()
                            .text_color(colors.muted_foreground)
                            .child(div().min_w_0().truncate().child(title)),
                    )
                    .child(
                        line()
                            .child(div().min_w_0().truncate().text_color(color).child(state))
                            .when(request.is_some_and(|request| request.is_draft), |line| {
                                line.child(
                                    div()
                                        .flex_none()
                                        .text_color(colors.muted_foreground)
                                        .child("Draft"),
                                )
                            })
                            .child(runs::mark(
                                floor.id,
                                self.watch.read(cx),
                                &format!("floor {branch}"),
                                cx,
                            )),
                    ),
            );
        let context = menu.clone();
        div()
            .left_0()
            .w_full()
            .h(theme::FLOOR_HEIGHT)
            .child(row.context_menu(move |menu, _, _| context.build(menu)))
            .child(
                div().absolute().top_3().right_3().child(
                    controls::icon(SharedString::from(format!("more {branch}")))
                        .icon(IconName::Ellipsis)
                        .tooltip("More")
                        .dropdown_menu(move |list, _, _| menu.build(list)),
                ),
            )
    }

    fn switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(branch) = self.branch.clone() else {
            return;
        };
        let refs = self.repository.read(cx).refs();
        if refs.is_some_and(|refs| refs.head.branch() != Some(&branch)) {
            window.dispatch_action(Box::new(Perform(Operation::Switch { branch })), cx);
        }
    }
}

/// What can be done with a branch of the stack.
#[derive(Clone)]
struct FloorMenu {
    branch: String,
    ix: usize,
    count: usize,
    is_current: bool,
    can_move: bool,
    is_free: bool,
    links: Vec<rgit_core::Link>,
    request: Option<u64>,
    view: Entity<StackView>,
}

impl FloorMenu {
    fn build(&self, menu: PopupMenu) -> PopupMenu {
        use gpui_kit::component::menu::PopupMenuItem;
        let put = |label: &'static str, to: Option<usize>| {
            let (view, branch) = (self.view.clone(), self.branch.clone());
            let to = to.filter(|to| *to < self.count && self.can_move);
            PopupMenuItem::new(label)
                .disabled(to.is_none())
                .on_click(move |_, window, cx| {
                    if let Some(to) = to {
                        view.update(cx, |view, cx| view.put(&branch, to, window, cx));
                    }
                })
        };
        let branch = self.branch.clone();
        let menu = menu
            .menu_with_enable(
                "Switch to It",
                Box::new(Perform(Operation::Switch {
                    branch: branch.clone(),
                })),
                !self.is_current && self.is_free,
            )
            .separator()
            .item(put("Move Up", Some(self.ix + 1)))
            .item(put("Move Down", self.ix.checked_sub(1)))
            .menu_with_enable(
                "Take Out of the Stack",
                Box::new(Perform(Operation::Link {
                    links: self.links.clone(),
                })),
                self.is_free,
            )
            .separator();
        let menu = match self.request {
            Some(number) => menu
                .menu(
                    "Show the Review",
                    Box::new(OnRequest(number, RequestStep::Show)),
                )
                .menu("Merge…", Box::new(OnRequest(number, RequestStep::Merge)))
                .separator(),
            None => menu,
        };
        menu.menu(
            "Rename…",
            Box::new(Ask(Question::RenameBranch {
                name: branch.clone(),
            })),
        )
        .menu_with_enable(
            "Delete…",
            Box::new(Perform(Operation::DeleteBranch { name: branch })),
            !self.is_current && self.is_free,
        )
    }
}

impl Render for StackView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.animate(cx) {
            window.request_animation_frame();
        }
        let bottom = self.stack.as_ref().and_then(|stack| stack.floors.first());
        let bottom = bottom.map(|floor| floor.branch.clone());
        self.entrance.update(bottom.unwrap_or_default(), window, cx);
        let width = self.width.clone();
        v_flex()
            .id("stack")
            .test_support()
            .key_context(KEYS)
            .track_focus(&self.focus)
            .size_full()
            .min_w_0()
            .on_action(cx.listener(|this, _: &SelectPrevious, window, cx| {
                this.step(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| {
                this.step(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FloorUp, window, cx| {
                this.put_chosen(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FloorDown, window, cx| {
                this.put_chosen(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSelected, window, cx| this.switch(window, cx)))
            .on_action(cx.listener(|_, _: &Dismiss, _, cx| cx.emit(StackEvent::Close)))
            .relative()
            .child(
                canvas(
                    move |at, window, _| {
                        let is_small = |width: Pixels| width < theme::PLATES_FROM;
                        let before = width.replace(at.size.width);
                        if is_small(before) != is_small(at.size.width) {
                            window.request_animation_frame();
                        }
                    },
                    |_, (), _, _| (),
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(self.render_head(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(graph::backdrop())
                    .child(
                        div()
                            .id("pile")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                self.entrance
                                    .page(div().w_full())
                                    .child(self.render_pile(cx)),
                            ),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
    }
}

/// `request` tells the number of the request of a branch and where it goes; `None` when no account
/// is connected.
fn next(
    stack: &Stack,
    outlook: Option<&Outlook>,
    has_remote: bool,
    request: impl Fn(&Floor) -> Option<Option<(u64, String)>>,
) -> Next {
    if let Some(outlook) = outlook {
        if let Some(tidy) = &outlook.tidy {
            return Next::Tidy(tidy.clone());
        }
        if outlook.merged > 0 {
            return Next::Merged(outlook.merged);
        }
    }
    if let Some((onto, floors)) = stack.moving() {
        let off = stack.floors.len() - floors.len();
        for floor in &stack.floors[off..] {
            if let Some(path) = &floor.elsewhere {
                return Next::Stuck(
                    format!(
                        "{} is open in {}. Git does not move it from here.",
                        floor.branch,
                        path.display()
                    )
                    .into(),
                );
            }
            if floor.has_merges {
                return Next::Stuck(
                    format!(
                        "{} contains a merge, so its commits cannot be moved one by one.",
                        floor.branch
                    )
                    .into(),
                );
            }
        }
        let clashes = outlook.map(|outlook| &outlook.clashes[..]);
        let clash = clashes.unwrap_or_default().iter();
        let clash = clash.clone().find(|(_, files)| !files.is_empty());
        return Next::Restack {
            operation: Operation::Restack {
                onto,
                floors,
                links: Vec::new(),
            },
            clash: clash.map(|(branch, files)| (branch.clone(), files.len())),
        };
    }
    if !has_remote {
        return Next::Nothing;
    }
    let count = (0..stack.floors.len())
        .filter(|ix| needs_sending(stack, *ix, &request))
        .count();
    if count > 0 {
        return Next::Send(count);
    }
    let bottom = stack.floors.first().and_then(|floor| request(floor)?);
    bottom.map_or(Next::Nothing, |(number, _)| Next::Merge(number))
}

/// Whether the server lacks commits of the branch, or its request, or knows it in another place.
fn needs_sending(
    stack: &Stack,
    ix: usize,
    request: impl Fn(&Floor) -> Option<Option<(u64, String)>>,
) -> bool {
    let Some(floor) = stack.floors.get(ix).filter(|floor| !floor.own.is_empty()) else {
        return false;
    };
    floor.sent != Sent::All
        || match request(floor) {
            Some(Some((_, into))) => into != goes_into(stack, ix),
            _ => false,
        }
}

/// The name a branch has on the server. Only the trunk can be known by the one with the remote.
pub fn on_server<'a>(branch: &'a str, stack: &Stack) -> &'a str {
    if branch == stack.trunk && branch.starts_with("origin/") {
        return branch.trim_start_matches("origin/");
    }
    branch
}

/// The branch on the server a request of this one goes into. One without commits is not there.
pub fn goes_into(stack: &Stack, ix: usize) -> &str {
    let below = stack.floors[..ix].iter().rev();
    let below = below.clone().find(|floor| !floor.own.is_empty());
    below.map_or_else(|| on_server(&stack.trunk, stack), |floor| &floor.branch)
}

/// One sentence about the stack, and another one that warns.
fn said(next: &Next, stack: &Stack, service: &str) -> (String, Option<String>) {
    let count = stack.floors.len();
    let below = |ix: usize| stack.below(ix).to_owned();
    match next {
        Next::Resolve { branch, files } => {
            let branch = branch.as_deref().unwrap_or("A branch");
            let text = if *files > 0 {
                format!(
                    "{branch} and what is below it have changed the same lines. Decide once, the \
                     branches above follow by themselves."
                )
            } else {
                format!("{branch} has no conflicts any more. The branches above follow now.")
            };
            (text, None)
        }
        Next::Unfinished => (
            "Git has begun something else. Finish that first, on the page with the changes.".into(),
            None,
        ),
        Next::Tidy(Operation::Tidy { gone, floors, .. }) => {
            let has_own = floors.iter().any(|floor| !floor.commits.is_empty());
            let own = has_own.then(|| "Commits that are only here go on top.".to_owned());
            let text = match (gone.as_slice(), floors.len()) {
                ([], many) => format!(
                    "{service} has another version of {}. Your work is in it, so your copies can \
                     follow.",
                    counted(many, "branch")
                ),
                (gone, 0) => format!(
                    "{} in {}. The branch goes, and what stood on it stands on {} then.",
                    merged(gone),
                    stack.trunk,
                    stack.trunk
                ),
                (gone, many) => format!(
                    "{} in {}, and {service} has moved {} itself. Your copies can follow.",
                    merged(gone),
                    stack.trunk,
                    counted(many, "other branch")
                ),
            };
            (text, own)
        }
        Next::Tidy(_) => (String::new(), None),
        Next::Merged(_) => (
            "The lowest branch is merged, but it is still open somewhere. Switch to another branch \
             to tidy up."
                .into(),
            None,
        ),
        Next::Restack { clash, .. } => {
            let first = stack.first_off().unwrap_or_default();
            let many = counted(count - first, "branch");
            let verb = if count - first == 1 { "stands" } else { "stand" };
            let text = format!(
                "{} has changed, and {many} still {verb} on its old version.",
                below(first)
            );
            match clash {
                Some((branch, files)) => (
                    text,
                    Some(format!("{branch} will clash in {}.", counted(*files, "file"))),
                ),
                None => (text, None),
            }
        }
        Next::Stuck(why) => (
            format!("Some branches stand on an old version of what is below. {why}"),
            None,
        ),
        Next::Send(many) => (
            format!(
                "Every branch stands on the one below. {service} does not have {} as they are here.",
                if *many == count {
                    "them".to_owned()
                } else {
                    format!("{many} of {count}")
                }
            ),
            None,
        ),
        Next::Merge(_) => (
            format!("Every branch stands on the one below, and {service} has them all."),
            None,
        ),
        Next::Nothing => ("Every branch stands on the one below.".into(), None),
    }
}

fn merged(gone: &[String]) -> String {
    match gone {
        [one] => format!("{one} is"),
        all => format!("{} are", counted(all.len(), "branch")),
    }
}

fn state(
    stack: &Stack,
    ix: usize,
    is_merged: bool,
    is_off: bool,
    cx: &App,
) -> (Hsla, SharedString) {
    let colors = cx.theme();
    let floor = &stack.floors[ix];
    if is_merged {
        return (
            colors.success,
            format!("Merged into {}", stack.trunk).into(),
        );
    }
    if !floor.stands {
        let below = stack.below(ix);
        return (
            colors.warning,
            format!("Stands on an old version of {below}").into(),
        );
    }
    if is_off {
        return (colors.warning, "Moves along".into());
    }
    if floor.own.is_empty() {
        return (colors.muted_foreground, "Nothing in it yet".into());
    }
    match floor.sent {
        Sent::All => (colors.muted_foreground, "On the server".into()),
        Sent::Never => (colors.link, "Only on this computer".into()),
        Sent::Gone => (colors.link, "Deleted on the server".into()),
        Sent::Adds(count) => (
            colors.link,
            format!("{} to send", counted(count, "commit")).into(),
        ),
        Sent::Replaces { .. } => (colors.link, "Moved, to be sent".into()),
        Sent::Foreign { .. } => (colors.warning, "The server has another version".into()),
    }
}

/// What a branch is about: its request, or else its first commit.
pub fn title(floor: &Floor, request: Option<&Request>) -> SharedString {
    if let Some(request) = request {
        return request.title.clone().into();
    }
    let first = floor.own.last().map(|own| own.subject.clone());
    first.unwrap_or_else(|| "Nothing in it yet".into()).into()
}

/// What the names of the branches have in common, or else the lowest one.
pub fn name(stack: &Stack) -> SharedString {
    let mut names = stack.floors.iter().map(|floor| floor.branch.as_str());
    let Some(first) = names.next() else {
        return SharedString::default();
    };
    let common = names.fold(first, |common, name| {
        let same = common.char_indices().zip(name.chars());
        let end = same
            .take_while(|((_, one), other)| one == other)
            .last()
            .map_or(0, |((ix, letter), _)| ix + letter.len_utf8());
        &common[..end]
    });
    if stack.floors.len() < 2 {
        return first.to_owned().into();
    }
    // Only whole words: `search-page` and `search-path` have `search` in common.
    let is_whole = |end: usize| {
        let mut names = stack.floors.iter().map(|floor| &floor.branch[end..]);
        names.all(|rest| rest.is_empty() || rest.starts_with(['-', '_', '/', '.']))
    };
    let mut ends = common
        .char_indices()
        .map(|(ix, _)| ix)
        .chain([common.len()]);
    let end = ends.by_ref().filter(|end| is_whole(*end)).last();
    match end {
        Some(end) if end > 1 => common[..end].to_owned().into(),
        _ => first.to_owned().into(),
    }
}

/// `1 branch`, `2 branches`.
pub fn counted(count: usize, word: &str) -> String {
    let end = match word {
        _ if count == 1 => "",
        word if word.ends_with("ch") => "es",
        _ => "s",
    };
    format!("{count} {word}{end}")
}

#[expect(clippy::cast_precision_loss, reason = "a number of branches")]
fn rows(count: usize) -> f32 {
    count as f32
}

/// The place of a branch in its stack, from 1, and how many there are.
pub fn place(stacks: &[Stack], branch: &str) -> Option<(usize, usize)> {
    let mut stacks = stacks.iter();
    stacks.find_map(|stack| Some((stack.position(branch)? + 1, stack.floors.len())))
}

/// The commit the server should still have of a branch, if it has one.
pub fn known_there(repository: &Repository, branch: &str) -> Option<ObjectId> {
    let branch = repository.refs()?.branch(branch)?;
    branch.upstream.as_ref()?.id
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]
mod tests {
    use super::*;

    fn stack(names: &[&str]) -> Stack {
        let id: ObjectId = "0123456789abcdef0123456789abcdef01234567".parse().unwrap();
        let floors = names.iter().map(|name| Floor {
            branch: (*name).to_owned(),
            id,
            base: id,
            own: vec![rgit_core::Own {
                id,
                subject: "one".into(),
            }],
            has_merges: false,
            stands: true,
            is_merged: false,
            sent: Sent::All,
            elsewhere: None,
        });
        Stack {
            trunk: "origin/main".into(),
            trunk_id: id,
            floors: floors.collect(),
        }
    }

    #[test]
    fn a_stack_is_called_what_its_branches_have_in_common() {
        for (names, expected) in [
            (&["search-index", "search-page"][..], "search"),
            (&["search", "search-page"], "search"),
            (&["feature/a", "feature/b"], "feature"),
            (&["page", "part"], "page"),
            (&["поиск-один", "поиск-два"], "поиск"),
            (&["alone-here"], "alone-here"),
        ] {
            assert_eq!(name(&stack(names)), expected);
        }
    }

    #[test]
    fn there_is_one_next_step() {
        let mut two = stack(&["a", "b"]);
        let requests = |floor: &Floor| {
            Some(match &*floor.branch {
                "a" => Some((1, "main".to_owned())),
                _ => Some((2, "a".to_owned())),
            })
        };
        assert_eq!(next(&two, None, true, requests), Next::Merge(1));
        // Without an account nobody misses the requests.
        assert_eq!(next(&two, None, true, |_| None), Next::Nothing);
        // The second one still goes into the main branch.
        let wrong = |_: &Floor| Some(Some((1, "main".to_owned())));
        assert_eq!(next(&two, None, true, wrong), Next::Send(1));
        two.floors[1].sent = Sent::Adds(1);
        assert_eq!(next(&two, None, true, requests), Next::Send(1));
        assert_eq!(next(&two, None, false, requests), Next::Nothing);
        two.floors[1].stands = false;
        assert!(matches!(
            next(&two, None, true, requests),
            Next::Restack { clash: None, .. }
        ));
        two.floors[1].has_merges = true;
        assert!(matches!(next(&two, None, true, requests), Next::Stuck(_)));
    }

    #[test]
    fn what_is_sent_is_told_before() {
        let mut all = stack(&["a", "empty", "b", "c"]);
        all.floors[1].own.clear();
        all.floors[2].sent = Sent::Replaces { count: 3 };
        all.floors[3].sent = Sent::Never;
        let there: ObjectId = "89abcdef0123456789abcdef0123456789abcdef".parse().unwrap();
        let request = |branch: &str| match branch {
            "a" => Some((1, "main".to_owned())),
            "b" => Some((2, "main".to_owned())),
            _ => None,
        };
        let known = |branch: &str| (branch != "c").then_some(there);
        let rows = send::rows(&all, "pull request", request, known);
        let of = |ix: usize| (rows[ix].branch.as_str(), rows[ix].into.as_str());
        // The server does not know a branch without commits, so nothing can go into it.
        assert_eq!(
            [of(0), of(1), of(2)],
            [("a", "main"), ("b", "a"), ("c", "b")]
        );
        assert_eq!(rows[0].sending, None);
        // Exactly what was seen there may be replaced, and a new branch must not be there yet.
        let replaced = |ix: usize| rows[ix].sending.as_ref().map(|one| one.replaces);
        assert_eq!(replaced(1), Some(Some(there)));
        assert_eq!(replaced(2), Some(None));

        // Commits of others are never replaced, and what is above them waits.
        all.floors[2].sent = Sent::Foreign { count: 1 };
        let rows = send::rows(&all, "pull request", request, known);
        assert!(rows.iter().all(|row| row.sending.is_none()));
    }
}
