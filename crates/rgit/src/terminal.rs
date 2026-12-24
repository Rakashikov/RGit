//! A place to type Git commands, below everything else. Each command and what it said is a block.

use std::{
    cell::Cell,
    collections::HashMap,
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, ClipboardItem, Context, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, HighlightStyle, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Render, SharedString,
    Styled as _, StyledText, Subscription, Task, UnderlineStyle, UniformListScrollHandle, Window,
    assets::IconName,
    canvas, combine_highlights,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div, fill, linear_color_stop, linear_gradient, point,
    prelude::FluentBuilder as _,
    size, uniform_list,
};
use rgit_core::{ObjectId, Stop, Typed};

use crate::{
    actions::{
        AcceptSuggestion, ClearTerminal, CompleteCommand, Dismiss, SelectNext, SelectPrevious,
        StopCommand, ToggleTerminal,
    },
    ansi::{Line, Printed, Style},
    command_history::took,
    commands,
    completion::{Names, complete},
    controls,
    files::header,
    motion,
    repository::{Ending, Repository, RepositoryEvent, Said},
    syntax::Token,
    theme,
};

/// So much of one command is kept, and so much of all together.
const LINES: usize = 5_000;
const ALL_LINES: usize = 20_000;
const BLOCKS: usize = 200;
/// Between two looks at what has come: the eye cannot follow more, and drawing costs time.
const BREATH: Duration = Duration::from_millis(15);
/// The light runs over the panel once in this time while a command runs.
const ROUND: Duration = Duration::from_millis(1600);
/// So many possibilities are shown at once.
const CHOICES: usize = 8;
const EXAMPLES: [&str; 4] = [
    "git status",
    "git log --oneline --graph --all -30",
    "git diff --stat",
    "git branch -vv",
];

pub enum TerminalEvent {
    /// Shows a commit in the graph.
    Reveal(ObjectId),
    /// The keyboard goes back to the page above.
    Leave,
}

struct Block {
    id: u64,
    command: SharedString,
    time: i64,
    began: Instant,
    printed: Printed,
    /// `None` while it runs.
    end: Option<(Ending, Duration)>,
}

/// What the list shows. All rows have the same height.
#[derive(Clone)]
enum Row {
    Command(usize),
    Text {
        block: usize,
        line: usize,
        range: Range<usize>,
        /// The line was too long and goes on in the next row.
        goes_on: bool,
    },
    Note(usize, &'static str),
    Gap,
}

/// Going through what a word could be, with Tab.
struct Choosing {
    /// Before the word.
    line: String,
    words: Vec<String>,
    at: usize,
}

/// A row and a column.
type Place = (usize, usize);

pub struct Terminal {
    repository: Entity<Repository>,
    input: Entity<InputState>,
    blocks: Vec<Block>,
    rows: Vec<Row>,
    next_id: u64,
    /// Where the rows are on the screen, and how many letters fit into one.
    place: Rc<Cell<Bounds<Pixels>>>,
    columns: usize,
    scroll: UniformListScrollHandle,
    /// Set while a command runs.
    stop: Option<Stop>,
    /// It runs as soon as the repository has finished something else.
    waiting: Option<Typed>,
    /// Enter was pressed once on a command that loses something.
    is_armed: bool,
    refusal: Option<SharedString>,
    choosing: Option<Choosing>,
    /// How far back in the history the line is, and what was typed before that.
    recalled: Option<(usize, String)>,
    /// From where to where text is marked.
    marked: Option<(Place, Place)>,
    is_marking: bool,
    /// Which of the words that look like a commit are one.
    commits: HashMap<String, Option<ObjectId>>,
    entrance: motion::Entrance<u64>,
    _subscriptions: Vec<Subscription>,
    _receiving: Option<Task<()>>,
    _ticking: Option<Task<()>>,
}

impl EventEmitter<TerminalEvent> for Terminal {}

impl Terminal {
    pub fn new(
        repository: Entity<Repository>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Type a Git command"));
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.is_armed = false;
                    this.refusal = None;
                    this.choosing = None;
                    this.recalled = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.enter(window, cx),
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
            }),
            cx.observe(&repository, |this, repository, cx| {
                if repository.read(cx).running().is_none()
                    && let Some(typed) = this.waiting.take()
                {
                    this.start(typed, cx);
                }
                cx.notify();
            }),
            cx.subscribe(&repository, |this, _, event, _| {
                if matches!(event, RepositoryEvent::HistoryReplaced) {
                    this.commits.clear();
                }
            }),
        ];
        Self {
            repository,
            input,
            blocks: Vec::new(),
            rows: Vec::new(),
            next_id: 0,
            place: Rc::default(),
            columns: 100,
            scroll: UniformListScrollHandle::new(),
            stop: None,
            waiting: None,
            is_armed: false,
            refusal: None,
            choosing: None,
            recalled: None,
            marked: None,
            is_marking: false,
            commits: HashMap::new(),
            entrance: motion::Entrance::default(),
            _subscriptions: subscriptions,
            _receiving: None,
            _ticking: None,
        }
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    /// Everything that was printed, without colours. For tests.
    pub fn text(&self) -> String {
        let lines = self.blocks.iter().flat_map(|block| block.printed.lines());
        let lines: Vec<_> = lines.map(|line| &*line.text).collect();
        lines.join("\n")
    }

    pub fn line(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn set_line(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value(line.to_owned(), window, cx);
        });
        self.is_armed = false;
        self.refusal = None;
        cx.notify();
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.line(cx);
        self.choosing = None;
        self.recalled = None;
        match line.trim() {
            "" => return,
            "clear" | "cls" => {
                self.set_line("", window, cx);
                return self.clear(cx);
            }
            "exit" => {
                self.set_line("", window, cx);
                return window.dispatch_action(Box::new(ToggleTerminal), cx);
            }
            _ => {}
        }
        let typed = match Typed::parse(&line) {
            Ok(typed) => typed,
            Err(refusal) => {
                self.refusal = Some(refusal.to_string().into());
                return cx.notify();
            }
        };
        if self.stop.is_some() || self.waiting.is_some() {
            self.refusal = Some("Another command is not finished yet. Ctrl+C stops it.".into());
            return cx.notify();
        }
        // The question before something is lost: the same key once more is the answer.
        if typed.loss().is_some() && !self.is_armed {
            self.is_armed = true;
            return cx.notify();
        }
        self.set_line("", window, cx);
        if self.repository.read(cx).running().is_some() {
            self.waiting = Some(typed);
        } else {
            self.start(typed, cx);
        }
        cx.notify();
    }

    fn start(&mut self, typed: Typed, cx: &mut Context<Self>) {
        let stop = Stop::default();
        self.stop = Some(stop.clone());
        self.next_id += 1;
        self.blocks.push(Block {
            id: self.next_id,
            command: typed.to_string().into(),
            time: crate::time::now(),
            began: Instant::now(),
            printed: Printed::default(),
            end: None,
        });
        self.marked = None;
        self.lay_out(true);
        let (say, said) = async_channel::bounded(64);
        let columns = self.columns;
        self.repository.update(cx, |repository, cx| {
            repository.type_in(typed, columns, stop, say, cx);
        });
        self._receiving = Some(cx.spawn(async move |this, cx| {
            while let Ok(first) = said.recv().await {
                let mut all = vec![first];
                while let Ok(next) = said.try_recv() {
                    all.push(next);
                }
                if this.update(cx, |this, cx| this.take(all, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(BREATH).await;
            }
            // Without an end it did not even begin. The window has said why.
            let _ = this.update(cx, |this, cx| {
                if this.stop.is_some() {
                    this.take(vec![Said::End(Ending::default())], cx);
                }
            });
        }));
        // The clock of the running command.
        self._ticking = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let runs = this.update(cx, |this, cx| {
                    cx.notify();
                    this.stop.is_some()
                });
                if !matches!(runs, Ok(true)) {
                    return;
                }
            }
        }));
    }

    fn take(&mut self, all: Vec<Said>, cx: &mut Context<Self>) {
        let Some(block) = self.blocks.last_mut() else {
            return;
        };
        for said in all {
            match said {
                Said::Text(text) => block.printed.push(&text, LINES),
                Said::End(ending) => {
                    block.end = Some((ending, block.began.elapsed()));
                    self.stop = None;
                }
            }
        }
        let is_at_end = self.scroll.is_scrolled_to_end().unwrap_or(true);
        self.lay_out(is_at_end);
        cx.notify();
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        // What runs stays: its output is still coming.
        self.blocks.retain(|block| block.end.is_none());
        self.marked = None;
        self.lay_out(true);
        cx.notify();
    }

    /// Breaks everything into rows as wide as the panel.
    fn lay_out(&mut self, goes_to_end: bool) {
        let count = |blocks: &[Block]| {
            let lines = blocks.iter().map(|block| block.printed.lines().len());
            lines.sum::<usize>()
        };
        while self.blocks.len() > 1
            && (self.blocks.len() > BLOCKS || count(&self.blocks) > ALL_LINES)
        {
            self.blocks.remove(0);
            self.marked = None;
        }
        self.rows.clear();
        for (ix, block) in self.blocks.iter().enumerate() {
            if ix > 0 {
                self.rows.push(Row::Gap);
            }
            self.rows.push(Row::Command(ix));
            for (line, printed) in block.printed.lines().iter().enumerate() {
                let parts = wrapped(&printed.text, self.columns);
                let last = parts.len() - 1;
                for (part, range) in parts.into_iter().enumerate() {
                    self.rows.push(Row::Text {
                        block: ix,
                        line,
                        range,
                        goes_on: part < last,
                    });
                }
            }
            if let Some((ending, _)) = &block.end {
                if ending.was_cut || block.printed.is_full() {
                    self.rows
                        .push(Row::Note(ix, "Only the beginning is shown."));
                } else if ending.was_stopped {
                    self.rows.push(Row::Note(ix, "Stopped."));
                } else if block.printed.lines().is_empty() {
                    let is_success = ending.code == Some(0);
                    let note = if is_success {
                        "Done, Git had nothing to say."
                    } else {
                        "It failed without a word."
                    };
                    self.rows.push(Row::Note(ix, note));
                }
            }
        }
        if goes_to_end {
            self.scroll.scroll_to_bottom();
        }
    }

    fn set_columns(&mut self, columns: usize, cx: &mut Context<Self>) {
        if self.columns != columns {
            self.columns = columns;
            self.marked = None;
            // Whoever reads further up stays there.
            let is_at_end = self.scroll.is_scrolled_to_end().unwrap_or(true);
            self.lay_out(is_at_end);
            cx.notify();
        }
    }

    // The line

    /// The rest of the command that is probably meant.
    fn suggestion(&self, line: &str, cx: &App) -> Option<String> {
        if line.trim().is_empty() || self.choosing.is_some() || self.recalled.is_some() {
            return None;
        }
        let path = self.repository.read(cx).path();
        let typed = commands::typed(path, cx).find_map(|command| {
            // The word `git` may be missing in what is typed.
            let command = command.strip_prefix(line).or_else(|| {
                let command = command.strip_prefix("git ")?;
                command.strip_prefix(line)
            })?;
            (!command.is_empty()).then(|| command.to_owned())
        });
        typed.or_else(|| {
            let (start, words) = complete(line, &self.names(cx));
            let word = line.get(start..).filter(|word| !word.is_empty())?;
            Some(words.first()?.strip_prefix(word)?.to_owned())
        })
    }

    fn names(&self, cx: &App) -> Names {
        let repository = self.repository.read(cx);
        let files = repository.status().files.iter();
        let mut names = Names {
            remotes: repository
                .remotes()
                .iter()
                .map(|(name, _)| name.clone())
                .collect(),
            files: files.map(|file| file.path.to_string()).collect(),
            ..Names::default()
        };
        if let Some(refs) = repository.refs() {
            names.branches = refs.branches.iter().map(|it| it.name.clone()).collect();
            names.remote_branches = refs.remotes.iter().map(|it| it.name.clone()).collect();
            names.tags = refs.tags.iter().map(|it| it.name.clone()).collect();
        }
        names
    }

    fn is_at_line_end(&self, cx: &App) -> bool {
        let input = self.input.read(cx);
        input.selected_range().is_empty() && input.cursor() == input.value().len()
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.line(cx);
        let rest = self
            .suggestion(&line, cx)
            .filter(|_| self.is_at_line_end(cx));
        match rest {
            Some(rest) => self.set_line(&format!("{line}{rest}"), window, cx),
            // The key moves the cursor, as everywhere.
            None => cx.propagate(),
        }
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(choosing) = &mut self.choosing {
            choosing.at = (choosing.at + 1) % choosing.words.len();
        } else {
            let line = self.line(cx);
            let (start, words) = complete(&line, &self.names(cx));
            match &words[..] {
                [] => {
                    if let Some(rest) = self.suggestion(&line, cx) {
                        self.set_line(&format!("{line}{rest}"), window, cx);
                    }
                    return;
                }
                [only] => {
                    let line = format!("{}{only} ", &line[..start]);
                    return self.set_line(&line, window, cx);
                }
                _ => {}
            }
            self.choosing = Some(Choosing {
                line: line[..start].to_owned(),
                words,
                at: 0,
            });
        }
        if let Some(choosing) = &self.choosing {
            let line = format!("{}{}", choosing.line, choosing.words[choosing.at]);
            self.set_line(&line, window, cx);
        }
    }

    /// Goes through what was typed before, also before the last start.
    fn recall(&mut self, is_back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (at, draft) = match &self.recalled {
            Some((at, draft)) => (Some(*at), draft.clone()),
            None => (None, self.line(cx)),
        };
        let next = match (at, is_back) {
            (None, true) => 0,
            (Some(at), true) => at + 1,
            (Some(0), false) => {
                self.recalled = None;
                return self.set_line(&draft, window, cx);
            }
            (Some(at), false) => at - 1,
            (None, false) => return,
        };
        let path = self.repository.read(cx).path();
        let Some(command) = commands::typed(path, cx).nth(next).map(str::to_owned) else {
            return;
        };
        self.choosing = None;
        self.recalled = Some((next, draft));
        self.set_line(&command, window, cx);
    }

    /// Ctrl+C copies what is marked, stops what runs, or empties the line, in this order.
    fn interrupt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.marked_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.marked = None;
            return cx.notify();
        }
        if !self.input.read(cx).selected_range().is_empty() {
            return cx.propagate();
        }
        if self.waiting.take().is_some() {
            return cx.notify();
        }
        match &self.stop {
            Some(stop) => {
                let stop = stop.clone();
                cx.background_spawn(async move { stop.stop() }).detach();
            }
            None => {
                self.recalled = None;
                self.choosing = None;
                self.set_line("", window, cx);
            }
        }
    }

    // Marking text

    /// The column under the mouse.
    fn column(&self, x: Pixels, window: &Window, cx: &App) -> usize {
        let from = self.place.get().left() + theme::TERMINAL_INDENT;
        let column = (x - from) / letter_width(window, cx);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "it is not negative and small"
        )]
        let column = column.max(0.).round() as usize;
        column
    }

    fn marked_range(&self, ix: usize) -> Option<Range<usize>> {
        let (from, to) = self.marked?;
        let (from, to) = (from.min(to), from.max(to));
        if from == to || !(from.0..=to.0).contains(&ix) {
            return None;
        }
        let start = if ix == from.0 { from.1 } else { 0 };
        let end = if ix == to.0 { to.1 } else { usize::MAX };
        Some(start..end)
    }

    fn marked_text(&self) -> Option<String> {
        let (from, to) = self.marked?;
        let mut text = String::new();
        for ix in from.0.min(to.0)..=from.0.max(to.0) {
            let Some(columns) = self.marked_range(ix) else {
                continue;
            };
            match self.rows.get(ix)? {
                Row::Text {
                    block,
                    line,
                    range,
                    goes_on,
                } => {
                    let row = self.text_of(*block, *line)?.text.get(range.clone())?;
                    text.push_str(&row[letters(row, &columns)]);
                    if !goes_on {
                        text.push('\n');
                    }
                }
                Row::Command(block) => {
                    text.push_str("$ ");
                    text.push_str(&self.blocks.get(*block)?.command);
                    text.push('\n');
                }
                Row::Note(..) => {}
                Row::Gap => text.push('\n'),
            }
        }
        let text = text.trim_end_matches('\n').to_owned();
        (!text.is_empty()).then_some(text)
    }

    fn text_of(&self, block: usize, line: usize) -> Option<&Line> {
        self.blocks.get(block)?.printed.lines().get(line)
    }

    /// The commit that a word means, if it is in the graph.
    fn commit(&mut self, word: &str, cx: &App) -> Option<ObjectId> {
        if let Some(known) = self.commits.get(word) {
            return *known;
        }
        let history = self.repository.read(cx).history();
        let commit = history.find_id(word);
        self.commits.insert(word.to_owned(), commit);
        commit
    }

    fn release(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.is_marking) {
            return;
        }
        if self.marked.is_some_and(|(from, to)| from == to) {
            let place = self.marked.take().map(|(from, _)| from);
            // Not dragged: a click, perhaps on a commit.
            if let Some((ix, _)) = place
                && let Some(Row::Text {
                    block, line, range, ..
                }) = self.rows.get(ix).cloned()
                && let Some(text) = self
                    .text_of(block, line)
                    .and_then(|line| line.text.get(range).map(str::to_owned))
            {
                let from = self.place.get().left() + theme::TERMINAL_INDENT;
                let column = (event.position.x - from) / letter_width(window, cx);
                for word in hashes(&text) {
                    let before = width(&text[..word.start]) as f32;
                    let after = width(&text[..word.end]) as f32;
                    if (before..after).contains(&column)
                        && let Some(id) = self.commit(&text[word], cx)
                    {
                        cx.emit(TerminalEvent::Reveal(id));
                    }
                }
            }
        }
        // Typing goes on at once.
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    // Drawing

    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        header(cx)
            .child(
                Icon::new(IconName::SquareTerminal)
                    .small()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(div().font_medium().child("Terminal"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(cx.theme().muted_foreground)
                    .child("Tab completes, ↑ goes back, Ctrl+C stops"),
            )
            .child(
                controls::icon("clear terminal")
                    .icon(IconName::Eraser)
                    .disabled(self.blocks.is_empty())
                    .accessibility_label("Clear the terminal")
                    .tooltip_with_action("Clear", &ClearTerminal, Some("Terminal"))
                    .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
            )
            .child(
                controls::icon("close terminal")
                    .icon(IconName::X)
                    .accessibility_label("Close the terminal")
                    .tooltip_with_action("Close", &ToggleTerminal, None)
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(ToggleTerminal), cx);
                    }),
            )
    }

    fn render_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let newest = self.blocks.len().saturating_sub(1);
        let newest_row = self
            .rows
            .iter()
            .rposition(|row| matches!(row, Row::Command(_)));
        range
            .filter_map(|ix| {
                let row = self.rows.get(ix).cloned()?;
                let height = theme::terminal_row_height();
                let (block, content) = match row {
                    Row::Gap => return Some(div().h(height).into_any_element()),
                    Row::Command(block) => (block, self.render_command(block, cx)?),
                    Row::Note(block, note) => (
                        block,
                        div()
                            .italic()
                            .text_color(cx.theme().muted_foreground)
                            .child(note)
                            .into_any_element(),
                    ),
                    Row::Text {
                        block, line, range, ..
                    } => (block, self.render_text(ix, block, line, range, cx)?),
                };
                let part = match newest_row {
                    Some(first) if block == newest => self.entrance.part(ix.saturating_sub(first)),
                    _ => 1.,
                };
                let is_smooth = motion::is_smooth(cx);
                let color = self.blocks.get(block)?.color(cx);
                let is_first = matches!(self.rows.get(ix), Some(Row::Command(_)));
                let is_last = matches!(self.rows.get(ix + 1), None | Some(Row::Gap));
                let id = self.blocks.get(block)?.id;
                let element = div()
                    .id(SharedString::from(format!("row {id} {ix}")))
                    .group(SharedString::from(format!("block {id}")))
                    .relative()
                    .h(height)
                    .w_full()
                    .pl(theme::TERMINAL_INDENT)
                    .pr_5()
                    .flex()
                    .items_center()
                    .bg(cx.theme().muted.opacity(0.7))
                    .when(is_first, |row| row.rounded_tr(cx.theme().radius))
                    .when(is_last, |row| row.rounded_br(cx.theme().radius))
                    .opacity(part)
                    .when(is_smooth, |row| row.left(theme::ENTRY * (1. - part)))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .h_full()
                            .w(theme::MARK_WIDTH)
                            .bg(color),
                    )
                    .child(content)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
                            let at = (ix, this.column(event.position.x, window, cx));
                            let from = match this.marked {
                                Some((from, _)) if event.modifiers.shift => from,
                                _ => at,
                            };
                            this.marked = Some((from, at));
                            this.is_marking = true;
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(
                        cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                            if this.is_marking && event.pressed_button == Some(MouseButton::Left) {
                                let at = (ix, this.column(event.position.x, window, cx));
                                if let Some((_, to)) = &mut this.marked
                                    && *to != at
                                {
                                    *to = at;
                                    cx.notify();
                                }
                            }
                        }),
                    );
                Some(element.into_any_element())
            })
            .collect()
    }

    fn render_text(
        &mut self,
        ix: usize,
        block: usize,
        line: usize,
        range: Range<usize>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let line = self.text_of(block, line)?;
        let text = line.text.get(range.clone())?.to_owned();
        let mut looks = Vec::new();
        for (span, style) in &line.spans {
            let start = span.start.max(range.start);
            let end = span.end.min(range.end);
            if start < end && *style != Style::default() {
                looks.push((start - range.start..end - range.start, look(*style, cx)));
            }
        }
        let mut links = Vec::new();
        for word in hashes(&text) {
            if self.commit(&text[word.clone()], cx).is_some() {
                let underline = UnderlineStyle {
                    thickness: theme::HAIRLINE,
                    color: Some(cx.theme().muted_foreground.opacity(0.7)),
                    wavy: false,
                };
                let style = HighlightStyle {
                    underline: Some(underline),
                    ..HighlightStyle::default()
                };
                links.push((word, style));
            }
        }
        let has_links = !links.is_empty();
        let marked = self.marked_range(ix).map(|columns| {
            let style = HighlightStyle {
                background_color: Some(theme::branch(0).opacity(0.25)),
                ..HighlightStyle::default()
            };
            (letters(&text, &columns), style)
        });
        let marked = marked.filter(|(range, _)| !range.is_empty());
        let looks = combine_highlights(looks, links).collect::<Vec<_>>();
        let looks = combine_highlights(looks, marked);
        Some(
            div()
                .flex_none()
                .whitespace_nowrap()
                .when(has_links, |text| text.cursor_pointer())
                .child(StyledText::new(text).with_highlights(looks))
                .into_any_element(),
        )
    }

    fn render_command(&self, ix: usize, cx: &Context<Self>) -> Option<AnyElement> {
        let block = self.blocks.get(ix)?;
        let colors = cx.theme();
        let (id, group) = (block.id, SharedString::from(format!("block {}", block.id)));
        let command = block.command.clone();
        let output = SharedString::from(format!("copy output {id}"));
        let end = match &block.end {
            None => running(block.began.elapsed()),
            Some((ending, passed)) => match ending.code {
                Some(0) => took(*passed),
                Some(code) => format!("exit {code}, {}", took(*passed)),
                None => took(*passed),
            },
        };
        let again = command.clone();
        Some(
            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(
                            StyledText::new(command.clone()).with_highlights(painted(&command, cx)),
                        ),
                )
                .child(
                    // Always there, so nothing moves when they appear.
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .invisible()
                        .group_hover(group, |buttons| buttons.visible())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            controls::icon(SharedString::from(format!("again {id}")))
                                .xsmall()
                                .icon(IconName::CornerDownLeft)
                                .tooltip("Put it into the line again")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.set_line(&again, window, cx);
                                    this.focus_handle(cx).focus(window, cx);
                                })),
                        )
                        .child(
                            controls::icon(output)
                                .xsmall()
                                .icon(IconName::Copy)
                                .tooltip("Copy the output")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let block = this.blocks.iter().find(|block| block.id == id);
                                    if let Some(block) = block {
                                        let lines = block.printed.lines().iter();
                                        let lines: Vec<_> = lines.map(|line| &*line.text).collect();
                                        let text = lines.join("\n");
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    }
                                })),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(if block.has_failed() {
                            colors.danger
                        } else {
                            colors.muted_foreground
                        })
                        .child(end),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(colors.muted_foreground.opacity(0.7))
                        .child(crate::time::clock(block.time, rgit_core::local_offset())),
                )
                .into_any_element(),
        )
    }

    fn render_empty(cx: &Context<Self>) -> impl IntoElement + use<> {
        let examples = EXAMPLES.iter().map(|example| {
            controls::action(*example)
                .label(*example)
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(theme::SMALL_TEXT)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_line(example, window, cx);
                    this.enter(window, cx);
                    this.focus_handle(cx).focus(window, cx);
                }))
        });
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("Whatever has no button. Undo works for it, too."),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_2()
                    .children(examples),
            )
    }

    /// Lies over the end of the output, so the line stays where it is.
    fn render_hint(&self, line: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let colors = cx.theme();
        let card = h_flex()
            .absolute()
            .left_3()
            .bottom_full()
            .mb_1()
            .max_w(theme::HISTORY_DIALOG_WIDTH)
            .px_3()
            .py_1p5()
            .gap_2()
            .text_sm()
            .rounded(colors.radius)
            .border_1()
            .border_color(colors.input)
            .bg(colors.popover)
            .occlude();
        if let Some(refusal) = &self.refusal {
            return Some(
                card.child(
                    Icon::new(IconName::CircleAlert)
                        .small()
                        .text_color(colors.danger),
                )
                .child(refusal.clone())
                .into_any_element(),
            );
        }
        if self.waiting.is_some() {
            let running = self.repository.read(cx).running().cloned();
            let running = running.unwrap_or_default();
            return Some(
                card.child(format!("Runs as soon as this has ended: {running}"))
                    .into_any_element(),
            );
        }
        if let Some(choosing) = &self.choosing {
            let from = choosing.at / CHOICES * CHOICES;
            let words = choosing.words.iter().enumerate().skip(from).take(CHOICES);
            let words = words.map(|(ix, word)| {
                div()
                    .px_1p5()
                    .rounded(colors.radius)
                    .when(ix == choosing.at, |word| {
                        word.bg(colors.list_active).text_color(colors.link)
                    })
                    .child(word.clone())
            });
            let rest = choosing.words.len().saturating_sub(from + CHOICES);
            return Some(
                card.flex_wrap()
                    .gap_1()
                    .font_family(colors.mono_font_family.clone())
                    .text_size(theme::SMALL_TEXT)
                    .children(words)
                    .when(rest > 0, |card| {
                        card.child(
                            div()
                                .px_1p5()
                                .text_color(colors.muted_foreground)
                                .child(format!("{rest} more")),
                        )
                    })
                    .into_any_element(),
            );
        }
        let loss = Typed::parse(line).ok()?.loss()?;
        let color = theme::warning();
        Some(
            card.border_color(color.opacity(if self.is_armed { 0.9 } else { 0.4 }))
                .child(Icon::new(IconName::TriangleAlert).small().text_color(color))
                .child(loss)
                .when(self.is_armed, |card| {
                    card.child(
                        div()
                            .font_medium()
                            .text_color(color)
                            .child("Press Enter again to run it."),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_line(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let line = self.line(cx);
        let repository = self.repository.read(cx);
        let branch = repository.refs().and_then(|refs| refs.head.branch());
        let branch = branch.unwrap_or("detached").to_owned();
        let is_running = self.stop.is_some();
        let is_focused = self.is_focused(window, cx);
        let accent = theme::branch(0);
        let rest = self
            .suggestion(&line, cx)
            .filter(|_| is_focused && self.is_at_line_end(cx))
            .unwrap_or_default();
        // The field scrolls a long line. Then it shows its own letters.
        let is_painted = width(&line) + 30 < self.columns;
        let shown = format!("{line}{rest}");
        let mut looks = painted(&line, cx);
        looks.push((
            line.len()..shown.len(),
            HighlightStyle {
                color: Some(colors.muted_foreground.opacity(0.55)),
                ..HighlightStyle::default()
            },
        ));
        looks.retain(|(range, _)| !range.is_empty());
        let has_rest = !rest.is_empty();
        h_flex()
            .relative()
            .flex_none()
            .h(theme::TERMINAL_LINE_HEIGHT)
            .px_3()
            .gap_2()
            .border_t_1()
            .border_color(colors.border)
            .when(is_running, |bar| bar.child(light()))
            .children(self.render_hint(&line, cx))
            .child(
                h_flex()
                    .flex_none()
                    .max_w(theme::STATUS_NOTE_WIDTH)
                    .h(theme::CHIP_HEIGHT)
                    .px_2()
                    .gap_1()
                    .rounded(colors.radius)
                    .bg(accent.opacity(0.14))
                    .text_color(accent)
                    .text_size(theme::SMALL_TEXT)
                    .child(Icon::new(IconName::GitBranch).xsmall())
                    .child(div().truncate().child(branch)),
            )
            .child(
                Icon::new(IconName::ChevronRight)
                    .small()
                    .flex_none()
                    .text_color(if is_focused {
                        accent
                    } else {
                        colors.muted_foreground
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .font_family(colors.mono_font_family.clone())
                    .text_size(colors.mono_font_size)
                    .child(
                        Input::new(&self.input)
                            .aria_label("Git command")
                            .appearance(false)
                            .px_0()
                            .text_size(colors.mono_font_size)
                            .when(is_painted && !line.is_empty(), |input| {
                                input.text_color(gpui_kit::transparent_black())
                            }),
                    )
                    .when(is_painted && !line.is_empty(), |field| {
                        field.child(
                            h_flex()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(StyledText::new(shown).with_highlights(looks)),
                        )
                    }),
            )
            .when(has_rest && !is_running, |bar| {
                bar.child(
                    div()
                        .flex_none()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child("→ takes it"),
                )
            })
            .when(is_running, |bar| {
                bar.child(
                    controls::action("stop command")
                        .icon(IconName::CircleStop)
                        .label("Stop")
                        .tooltip_with_action(
                            "Stop the command",
                            &StopCommand,
                            Some("Terminal > Input"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(stop) = this.stop.clone() {
                                cx.background_spawn(async move { stop.stop() }).detach();
                            }
                        })),
                )
            })
    }
}

impl Block {
    fn has_failed(&self) -> bool {
        self.end.as_ref().is_some_and(|(ending, _)| {
            !ending.was_stopped && !ending.was_cut && ending.code != Some(0)
        })
    }

    fn color(&self, cx: &App) -> Hsla {
        let colors = cx.theme();
        match &self.end {
            None => theme::branch(0),
            Some(_) if self.has_failed() => colors.danger,
            Some((ending, _)) if ending.was_stopped => colors.muted_foreground,
            Some(_) => colors.success.opacity(0.7),
        }
    }
}

/// The light over a running command.
fn light() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let line = |left: Pixels, width: Pixels| {
                Bounds::new(point(left, bounds.top()), size(width, theme::MARK_WIDTH))
            };
            if !motion::is_smooth(cx) {
                window.paint_quad(fill(
                    line(bounds.left(), bounds.size.width),
                    theme::branch(0),
                ));
                return;
            }
            let round = ROUND.as_secs_f32();
            let part = motion::clock().as_secs_f32() % round / round;
            let length = bounds.size.width * 0.35;
            let from = bounds.left() - length + (bounds.size.width + length) * part;
            let color = theme::light(part);
            let glow = linear_gradient(
                90.,
                linear_color_stop(color.opacity(0.), 0.),
                linear_color_stop(color, 1.),
            );
            window.with_content_mask(Some(gpui_kit::ContentMask { bounds }), |window| {
                window.paint_quad(fill(line(from, length), glow))
            });
            if motion::is_awake(cx) {
                window.request_animation_frame();
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// How wide one letter of the output is.
pub fn letter_width(window: &Window, cx: &App) -> Pixels {
    let theme = cx.theme();
    let font = gpui_kit::font(theme.mono_font_family.clone());
    let text = window.text_system();
    let id = text.resolve_font(&font);
    let width = text.ch_advance(id, theme.mono_font_size);
    width.unwrap_or(theme.mono_font_size * 0.6)
}

pub fn look(style: Style, cx: &App) -> HighlightStyle {
    let colors = cx.theme();
    let mut color = style.ink.map(theme::ink);
    if style.is_dim {
        color = Some(color.unwrap_or(colors.foreground).opacity(0.6));
    }
    let mut look = HighlightStyle {
        color,
        font_weight: style.is_bold.then_some(FontWeight::SEMIBOLD),
        underline: style.is_underlined.then(|| UnderlineStyle {
            thickness: theme::HAIRLINE,
            ..UnderlineStyle::default()
        }),
        ..HighlightStyle::default()
    };
    if style.is_reversed {
        look.background_color = Some(color.unwrap_or(colors.foreground));
        look.color = Some(colors.background);
    }
    look
}

/// The colours of a command: what Git is told to do stands out.
fn painted(line: &str, cx: &App) -> Vec<(Range<usize>, HighlightStyle)> {
    let colors = cx.theme();
    let mut looks = Vec::new();
    let (mut expects_name, mut start) = (true, 0);
    let mut quote = None;
    let ends = line.char_indices().filter(|(_, c)| {
        match (quote, *c) {
            (Some(open), c) if c == open => quote = None,
            (None, '"' | '\'') => quote = Some(*c),
            _ => {}
        }
        quote.is_none() && c.is_whitespace()
    });
    let ends: Vec<_> = ends.map(|(ix, _)| ix).chain([line.len()]).collect();
    for end in ends {
        let word = &line[start..end];
        let color = match word {
            "" => None,
            "&&" => {
                expects_name = true;
                Some(colors.muted_foreground)
            }
            "git" if expects_name => Some(colors.muted_foreground),
            word if word.starts_with('-') => Some(theme::code(Token::Keyword)),
            _ if expects_name => {
                expects_name = false;
                Some(theme::branch(0))
            }
            word if word.contains(['"', '\'']) => Some(theme::code(Token::Text)),
            _ => Some(colors.foreground),
        };
        if let Some(color) = color {
            looks.push((start..end, HighlightStyle::color(color)));
        }
        // The next word begins after the space, which has one byte or is in no word anyway.
        start = line[end..]
            .chars()
            .next()
            .map_or(end, |c| end + c.len_utf8());
    }
    looks
}

/// How long it runs already.
fn running(passed: Duration) -> String {
    match passed.as_secs() {
        0 => "running".into(),
        seconds => format!("running for {seconds} s"),
    }
}

/// How many columns a character needs.
fn cells(c: char) -> usize {
    match u32::from(c) {
        0x300..=0x36f | 0x200b..=0x200f | 0xfe00..=0xfe0f => 0,
        0x1100..=0x115f
        | 0x2e80..=0xa4cf
        | 0xac00..=0xd7a3
        | 0xf900..=0xfaff
        | 0xfe30..=0xfe6f
        | 0xff00..=0xff60
        | 0x1f300..=0x1faff => 2,
        _ => 1,
    }
}

fn width(text: &str) -> usize {
    text.chars().map(cells).sum()
}

/// The parts of a line that fit into so many columns. At least one, which may be empty.
pub fn wrapped(text: &str, columns: usize) -> Vec<Range<usize>> {
    let mut parts = Vec::new();
    let (mut start, mut used) = (0, 0);
    for (ix, c) in text.char_indices() {
        let cells = cells(c);
        if used + cells > columns && ix > start {
            parts.push(start..ix);
            (start, used) = (ix, 0);
        }
        used += cells;
    }
    parts.push(start..text.len());
    parts
}

/// The bytes that stand in these columns.
fn letters(text: &str, columns: &Range<usize>) -> Range<usize> {
    let mut at = 0;
    let (mut start, mut end) = (text.len(), text.len());
    for (ix, c) in text.char_indices() {
        if at >= columns.start {
            start = start.min(ix);
        }
        if at >= columns.end {
            end = ix;
            break;
        }
        at += cells(c);
    }
    start.min(end)..end
}

/// Words that could be the name of a commit.
fn hashes(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut start = None;
    let ends = text.char_indices().map(|(ix, c)| (ix, Some(c)));
    for (ix, c) in ends.chain([(text.len(), None)]) {
        if c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-') {
            start.get_or_insert(ix);
        } else if let Some(start) = start.take() {
            let word = &text[start..ix];
            let is_hash = (7..=40).contains(&word.len())
                && word.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
            if is_hash {
                found.push(start..ix);
            }
        }
    }
    found
}

impl Focusable for Terminal {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Render for Terminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.entrance.update(self.next_id, window, cx);
        let letter = letter_width(window, cx);
        let (place, view) = (self.place.clone(), cx.entity().downgrade());
        let measure = canvas(
            move |bounds, _, cx| {
                place.set(bounds);
                let room = bounds.size.width - theme::TERMINAL_INDENT - theme::TERMINAL_EDGE;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "it is not negative and small"
                )]
                let columns = (room / letter).floor().max(20.) as usize;
                let view = view.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |this, cx| this.set_columns(columns, cx));
                });
            },
            |_, (), _, _| (),
        )
        .absolute()
        .size_full();
        #[expect(clippy::cast_precision_loss, reason = "a limited number of rows")]
        let height = theme::terminal_row_height() * self.rows.len() as f32;
        let colors = cx.theme();
        v_flex()
            .id("terminal")
            .key_context("Terminal")
            .size_full()
            .bg(colors.background)
            .on_action(cx.listener(|this, _: &SelectPrevious, window, cx| {
                this.recall(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| {
                this.recall(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CompleteCommand, window, cx| {
                this.choose(window, cx);
            }))
            .on_action(cx.listener(|this, _: &AcceptSuggestion, window, cx| {
                this.accept(window, cx);
            }))
            .on_action(cx.listener(|this, _: &StopCommand, window, cx| {
                this.interrupt(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ClearTerminal, _, cx| this.clear(cx)))
            .on_action(cx.listener(|this, _: &Dismiss, _, cx| {
                let had_hint = this.choosing.take().is_some()
                    | this.refusal.take().is_some()
                    | std::mem::take(&mut this.is_armed);
                if !had_hint {
                    cx.emit(TerminalEvent::Leave);
                }
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .child(self.render_header(cx))
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .mx_3()
                    .my_2()
                    .justify_end()
                    .child(measure)
                    .when(self.rows.is_empty(), |page| {
                        page.child(Self::render_empty(cx))
                    })
                    .when(!self.rows.is_empty(), |page| {
                        page.font_family(colors.mono_font_family.clone())
                            .font_features(theme::plain_letters())
                            .text_size(colors.mono_font_size)
                            .child(
                                // A few rows stand at the line, like in every terminal.
                                uniform_list(
                                    "terminal rows",
                                    self.rows.len(),
                                    cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
                                )
                                .track_scroll(&self.scroll)
                                .w_full()
                                .h(height)
                                .max_h_full(),
                            )
                            .vertical_scrollbar(&self.scroll)
                    }),
            )
            .child(self.render_line(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_go_on_in_the_next_row() {
        assert_eq!(wrapped("abcdef", 4), [0..4, 4..6]);
        assert_eq!(wrapped("abcd", 4).len(), 1);
        assert_eq!(wrapped("", 4).len(), 1);
        // Two columns each, three bytes each.
        assert_eq!(wrapped("日本語", 4), [0..6, 6..9]);
    }

    #[test]
    fn columns_become_letters() {
        assert_eq!(letters("abc", &(1..2)), 1..2);
        assert_eq!(letters("abc", &(1..usize::MAX)), 1..3);
        assert_eq!(letters("abc", &(7..9)), 3..3);
        assert_eq!(letters("да", &(1..2)), 2..4);
    }

    #[test]
    fn only_what_looks_like_a_commit_is_one() {
        let text = "* a1b2c3d (main) deadbeefs 1234567, abc-1234567";
        let found: Vec<_> = hashes(text).into_iter().map(|word| &text[word]).collect();
        assert_eq!(found, ["a1b2c3d", "1234567"]);
    }
}
