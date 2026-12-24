//! Any name, file or text of a commit, one search away.

use std::{ops::Range, rc::Rc, sync::Arc, time::Duration};

use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _,
    UniformListScrollHandle, WeakEntity, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _, WindowExt as _, h_flex,
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, PopupMenuItem},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    uniform_list,
};
use rgit_core::{FileBody, Found, ObjectId, Search as Results, Sought, Tree};

use crate::{
    actions::{
        NextMode, OpenFile, OpenHow, OpenInEditor, OpenSelected, PreviousMode, SearchFiles,
        SearchNames, SearchText, SelectNext, SelectPrevious, ToggleCase, TogglePattern, ToggleWord,
    },
    choices::sign,
    controls::{self, OnPick},
    diff::colored_all,
    explorer::file_icon,
    files::selected,
    project::Project,
    repository::Repository,
    syntax::Language,
    theme,
};

pub const KEYS: &str = "Search";
/// More than that is not a find, but a list.
const MOST_NAMES: usize = 200;
const MOST_FILES: usize = 500;
const MOST_LINES: usize = 2000;
/// Text is looked for in all files. That begins when the typing stops.
const PAUSE: Duration = Duration::from_millis(150);
/// Lines of the file around the chosen place.
const AROUND: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Names,
    Files,
    Text,
}

impl Mode {
    const ALL: [Self; 3] = [Self::Names, Self::Files, Self::Text];

    fn title(self) -> &'static str {
        match self {
            Self::Names => "Names",
            Self::Files => "Files",
            Self::Text => "Text",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Names => "A class, a function or a method. UC finds UserController",
            Self::Files => "Parts of a path",
            Self::Text => "Text in all files",
        }
    }
}

type Lines = Rc<Vec<Box<str>>>;

pub struct Search {
    repository: Entity<Repository>,
    project: WeakEntity<Project>,
    commit: ObjectId,
    mode: Mode,
    input: Entity<InputState>,
    /// The switches for text. The text itself is in the input.
    how: Sought,
    tree: Option<Arc<Tree>>,
    results: Rc<Results>,
    /// What the results belong to.
    found_for: (Mode, String),
    problem: Option<SharedString>,
    chosen: usize,
    scroll: UniformListScrollHandle,
    searching: Option<Task<()>>,
    /// Enter came before the results: the first of them is meant.
    opens_first: bool,
    /// The file of the chosen place.
    preview: Option<(Box<str>, Lines)>,
    previewing: Option<Task<()>>,
    _subscription: Subscription,
}

/// Shows the search. The same one as before when it is about the same commit: people come back
/// for the next place.
pub fn open(
    search: Option<Entity<Search>>,
    repository: Entity<Repository>,
    commit: ObjectId,
    mode: Mode,
    window: &mut Window,
    cx: &mut Context<Project>,
) -> Entity<Search> {
    let project = cx.weak_entity();
    let known = search.filter(|search| search.read(cx).commit == commit);
    let view = known
        .unwrap_or_else(|| cx.new(|cx| Search::new(repository, project, commit, mode, window, cx)));
    let shown = view.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Search")
            .w(theme::HISTORY_DIALOG_WIDTH)
            .child(shown.clone())
    });
    view.update(cx, |search, cx| {
        search.set_mode(mode, window, cx);
        search.input.update(cx, |input, cx| {
            input.focus(window, cx);
            // Typing begins a new search.
            input.select_all(window, cx);
        });
    });
    view
}

impl Search {
    fn new(
        repository: Entity<Repository>,
        project: WeakEntity<Project>,
        commit: ObjectId,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(mode.hint()));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.search(window, cx);
            }
        });
        // Whatever is typed first, the names are on their way.
        repository.read(cx).prepare_names(commit, cx);
        Self {
            repository,
            project,
            commit,
            mode,
            input,
            how: Sought::default(),
            tree: None,
            results: Rc::default(),
            found_for: (mode, String::new()),
            problem: None,
            chosen: 0,
            scroll: UniformListScrollHandle::new(),
            searching: None,
            opens_first: false,
            preview: None,
            previewing: None,
            _subscription: subscription,
        }
    }

    pub fn commit(&self) -> ObjectId {
        self.commit
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// The places on the list.
    pub fn found(&self) -> &[Found] {
        &self.results.found
    }

    pub fn problem(&self) -> Option<&SharedString> {
        self.problem.as_ref()
    }

    fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.input.update(cx, |input, cx| {
            input.set_placeholder(mode.hint(), window, cx);
        });
        self.results = Rc::default();
        self.search(window, cx);
    }

    fn turn(&mut self, is_forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let count = Mode::ALL.len();
        let at = Mode::ALL.iter().position(|mode| *mode == self.mode);
        let next = at.unwrap_or_default() + if is_forward { 1 } else { count - 1 };
        if let Some(mode) = Mode::ALL.get(next % count) {
            self.set_mode(*mode, window, cx);
        }
    }

    fn switch(&mut self, change: fn(&mut Sought), window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Text {
            change(&mut self.how);
            self.search(window, cx);
        }
    }

    fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.opens_first = false;
        let mode = self.mode;
        let text = self.input.read(cx).value().to_string();
        // Spaces before a line can be meant. Around a name they are not.
        let text = match mode {
            Mode::Text => text,
            Mode::Names | Mode::Files => text.trim().to_owned(),
        };
        if text.trim().is_empty() {
            self.searching = None;
            self.arrived((mode, String::new()), Ok(Results::default()), cx);
            return;
        }
        let repository = self.repository.read(cx);
        let commit = self.commit;
        let sought = text.clone();
        let read: Task<rgit_core::Result<(Results, Option<Arc<Tree>>)>> = match mode {
            Mode::Names => {
                let read = repository.search_names(commit, sought, MOST_NAMES, cx);
                cx.background_spawn(async move { Ok((read.await?, None)) })
            }
            Mode::Files => {
                let known = self.tree.clone();
                repository.read(
                    move |repo| {
                        let tree = match known {
                            Some(tree) => Some(tree),
                            None => repo.tree(commit, None)?.map(Arc::new),
                        };
                        let results = tree
                            .as_ref()
                            .map(|tree| tree.search_files(&sought, MOST_FILES));
                        Ok((results.unwrap_or_default(), tree))
                    },
                    cx,
                )
            }
            Mode::Text => {
                let how = Sought {
                    text: sought,
                    ..self.how.clone()
                };
                let repository = self.repository.downgrade();
                cx.spawn(async move |_, cx| {
                    cx.background_executor().timer(PAUSE).await;
                    let read = repository.read_with(cx, |repository, cx| {
                        repository.read(move |repo| repo.search_text(commit, &how, MOST_LINES), cx)
                    });
                    match read {
                        Ok(read) => Ok((read.await?, None)),
                        // The tab was closed.
                        Err(_) => Ok(Default::default()),
                    }
                })
            }
        };
        self.searching = Some(cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.searching = None;
                let results = read.map(|(results, tree)| {
                    if tree.is_some() {
                        this.tree = tree;
                    }
                    results
                });
                this.arrived((mode, text), results, cx);
                // Escape may have closed the window meanwhile.
                if std::mem::take(&mut this.opens_first) && window.has_active_dialog(cx) {
                    this.pick(0, window, cx);
                }
            });
        }));
        cx.notify();
    }

    fn arrived(
        &mut self,
        found_for: (Mode, String),
        results: rgit_core::Result<Results>,
        cx: &mut Context<Self>,
    ) {
        self.problem = None;
        self.results = Rc::new(results.unwrap_or_else(|error| {
            self.problem = Some(error.to_string().into());
            Results::default()
        }));
        self.found_for = found_for;
        self.chosen = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.read_preview(cx);
        cx.notify();
    }

    fn choose(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.chosen = ix;
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        self.read_preview(cx);
        cx.notify();
    }

    fn step(&mut self, is_down: bool, cx: &mut Context<Self>) {
        let count = self.results.found.len();
        if count > 0 {
            let step = if is_down { 1 } else { count - 1 };
            self.choose((self.chosen + step) % count, cx);
        }
    }

    fn read_preview(&mut self, cx: &mut Context<Self>) {
        let Some(found) = self.results.found.get(self.chosen) else {
            self.preview = None;
            self.previewing = None;
            return;
        };
        if self.preview.as_ref().map(|(path, _)| path) == Some(&found.path) {
            self.previewing = None;
            return;
        }
        let (path, commit) = (found.path.clone(), self.commit);
        let asked = path.clone();
        let read = self
            .repository
            .read(cx)
            .read(move |repo| repo.file(&asked, commit, false), cx);
        // The last one stays until this one is there.
        self.previewing = Some(cx.spawn(async move |this, cx| {
            let lines = match read.await.map(|content| content.body) {
                Ok(FileBody::Text(lines)) => lines,
                _ => Vec::new(),
            };
            let _ = this.update(cx, |this, cx| {
                this.previewing = None;
                this.preview = Some((path, Rc::new(lines)));
                cx.notify();
            });
        }));
    }

    /// Enter, maybe before the last letters were looked for.
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.searching.is_some() {
            self.opens_first = true;
        } else {
            self.pick(self.chosen, window, cx);
        }
    }

    /// Opens the place in the files of the commit.
    fn pick(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.results.found.get(ix) else {
            return;
        };
        let (commit, path, line) = (self.commit, found.path.clone(), found.line);
        self.chosen = ix;
        window.close_dialog(cx);
        let _ = self.project.update(cx, |project, cx| {
            project.visit(commit, &path, line, window, cx);
        });
    }

    /// Opens the place where it can be changed. The search stays for the next one.
    fn edit(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.results.found.get(ix) else {
            return;
        };
        let line = Some(found.line);
        let open = OpenFile::new(&found.path, OpenHow::Editor { line });
        let _ = self
            .project
            .update(cx, |project, cx| project.open_file(&open, window, cx));
    }

    fn render_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let modes = Mode::ALL.map(|mode| {
            let pick = cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                this.set_mode(mode, window, cx);
                this.input.update(cx, |input, cx| input.focus(window, cx));
            });
            let pick: OnPick = Box::new(pick);
            (mode.title().into(), self.mode == mode, pick)
        });
        let switch = |id: &'static str, icon, is_on, hint, action: Box<dyn gpui_kit::Action>| {
            controls::icon(id)
                .icon(icon)
                .selected(is_on)
                .tooltip_with_action(hint, &*action, Some("Search > Input"))
        };
        let how = &self.how;
        let switches = h_flex()
            .flex_none()
            .gap_1()
            // In place, so nothing moves when they come.
            .when(self.mode != Mode::Text, gpui_kit::Styled::invisible)
            .child(
                switch(
                    "match case",
                    IconName::CaseSensitive,
                    how.has_case,
                    "Match case",
                    Box::new(ToggleCase),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.switch(|how| how.has_case = !how.has_case, window, cx);
                })),
            )
            .child(
                switch(
                    "whole words",
                    IconName::WholeWord,
                    how.is_word,
                    "Whole words",
                    Box::new(ToggleWord),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.switch(|how| how.is_word = !how.is_word, window, cx);
                })),
            )
            .child(
                switch(
                    "pattern",
                    IconName::Regex,
                    how.is_pattern,
                    "Regular expression",
                    Box::new(TogglePattern),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.switch(|how| how.is_pattern = !how.is_pattern, window, cx);
                })),
            );
        h_flex()
            .gap_2()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.input)
                        .h(theme::FILTER_HEIGHT)
                        .prefix(Icon::new(IconName::Search).small())
                        .cleanable(true),
                ),
            )
            .child(switches)
            .child(controls::segments(modes, cx))
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mode = self.found_for.0;
        let rows = range.filter_map(|ix| {
            let found = self.results.found.get(ix)?;
            let id = format!("found {}:{} {}", found.path, found.line, found.text);
            let row = h_flex()
                .id(SharedString::from(id))
                .test_support()
                .w_full()
                .h(theme::file_row_height())
                .px_2()
                .gap_2()
                .text_sm()
                .cursor_pointer()
                .map(|row| selected(row, ix == self.chosen, cx))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        this.pick(ix, window, cx);
                    } else {
                        this.choose(ix, cx);
                    }
                }));
            let view = cx.entity().downgrade();
            let row = render_found(row, found, mode, cx);
            let row = row.context_menu(move |menu, _, _| {
                let view = view.clone();
                let item = PopupMenuItem::new("Open in Editor");
                menu.item(item.on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.edit(ix, window, cx));
                }))
            });
            Some(row.into_any_element())
        });
        rows.collect()
    }

    /// The lines around the chosen place. It keeps its height, so the list does not jump.
    fn render_preview(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let place = self.results.found.get(self.chosen);
        let place = place.zip(self.preview.as_ref());
        let place = place.filter(|(found, (path, _))| found.path == *path);
        let rows = place.map(|(found, (path, lines))| {
            let count = u32::try_from(lines.len()).unwrap_or(u32::MAX);
            let shown = AROUND * 2 + 1;
            // As many lines at the end of a file as everywhere.
            let last = (found.line.saturating_add(AROUND)).max(shown).min(count);
            let first = last.saturating_sub(shown - 1).max(1);
            let language = Language::of(path);
            let rows = (first..=last).filter_map(|number| {
                let line = lines.get(usize::try_from(number).ok()? - 1)?;
                let is_place = number == found.line && self.found_for.0 != Mode::Files;
                Some(
                    h_flex()
                        .h(theme::code_row_height())
                        .when(is_place, |row| row.bg(colors.list_active))
                        .child(
                            div()
                                .flex_none()
                                .w(theme::LINE_NUMBER_WIDTH)
                                .pr_2()
                                .text_right()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(colors.muted_foreground)
                                .child(number.to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(colored_all(line, language, &[], colors.warning)),
                        ),
                )
            });
            rows.collect::<Vec<_>>()
        });
        #[expect(clippy::cast_precision_loss, reason = "a small constant")]
        let height = theme::code_row_height() * (AROUND * 2 + 1) as f32;
        v_flex()
            .id("preview")
            .flex_none()
            .h(height)
            .overflow_hidden()
            .rounded(colors.radius)
            .bg(colors.muted)
            .font_family(colors.mono_font_family.clone())
            .text_size(colors.mono_font_size)
            .children(rows.into_iter().flatten())
    }

    /// What is said when there are no rows.
    fn note(&self) -> Option<SharedString> {
        if let Some(problem) = &self.problem {
            return Some(problem.clone());
        }
        if !self.results.found.is_empty() {
            return None;
        }
        Some(match (self.searching.is_some(), self.mode) {
            (true, Mode::Names) => "Reading the code…".into(),
            (true, _) => "Searching…".into(),
            (false, _) if self.found_for.1.is_empty() => "Type to search in this commit".into(),
            (false, _) => format!("Nothing here fits “{}”", self.found_for.1).into(),
        })
    }

    fn render_end(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let count = self.results.found.len();
        let word = match (self.found_for.0, count) {
            (Mode::Names, 1) => "name",
            (Mode::Names, _) => "names",
            (Mode::Files, 1) => "file",
            (Mode::Files, _) => "files",
            (Mode::Text, 1) => "line",
            (Mode::Text, _) => "lines",
        };
        let count = (count > 0).then(|| {
            let first = if self.results.is_cut { "First " } else { "" };
            format!("{first}{count} {word}")
        });
        let history = self.repository.read(cx).history();
        let row = history.row_of(self.commit);
        let subject = row.and_then(|row| history.commit(row));
        let subject = subject.map(|commit| commit.summary.clone());
        let hash = self.commit.to_hex_with_len(7).to_string();
        h_flex()
            .flex_none()
            .gap_3()
            .text_size(theme::SMALL_TEXT)
            .text_color(cx.theme().muted_foreground)
            .children(count)
            .child(div().flex_1())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(format!("In {hash} {}", subject.unwrap_or_default())),
            )
    }
}

/// A row of the list: what was found, and where.
fn render_found<R: ParentElement>(row: R, found: &Found, mode: Mode, cx: &App) -> R {
    let colors = cx.theme();
    let marked = colors.warning.opacity(0.28);
    let (folder, name) = found.path.rsplit_once('/').unwrap_or(("", &found.path));
    let place = |text: String| {
        div()
            .flex_none()
            .max_w_1_2()
            .truncate()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .child(text)
    };
    let code = || {
        div()
            .min_w_0()
            .truncate()
            .font_family(colors.mono_font_family.clone())
            .text_size(colors.mono_font_size)
    };
    match mode {
        Mode::Names => row
            .children(found.kind.map(|kind| sign(kind, cx)))
            .child(code().child(colored_all(&found.text, None, &found.marks, marked)))
            .children(found.owner.as_ref().map(|owner| {
                div()
                    .flex_none()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(owner.to_string())
            }))
            .child(div().flex_1())
            .child(place(format!("{}:{}", found.path, found.line))),
        Mode::Files => {
            // The marks belong to the whole path.
            let from = found.path.len() - name.len();
            let part = |range: Range<usize>| -> Vec<Range<usize>> {
                let marks = found.marks.iter();
                let marks = marks.map(|mark| {
                    let start = mark.start.clamp(range.start, range.end);
                    start - range.start..mark.end.clamp(start, range.end) - range.start
                });
                marks.filter(|mark| !mark.is_empty()).collect()
            };
            row.child(
                Icon::new(file_icon(name))
                    .small()
                    .flex_none()
                    .text_color(colors.muted_foreground),
            )
            .child(div().flex_none().child(colored_all(
                name,
                None,
                &part(from..found.path.len()),
                marked,
            )))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(colors.muted_foreground)
                    .child(colored_all(folder, None, &part(0..folder.len()), marked)),
            )
        }
        Mode::Text => row
            .child(code().flex_1().child(colored_all(
                &found.text,
                Language::of(&found.path),
                &found.marks,
                marked,
            )))
            .child(place(format!("{name}:{}", found.line))),
    }
}

impl Render for Search {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let note = self.note();
        v_flex()
            .h(theme::HISTORY_DIALOG_HEIGHT)
            .gap_3()
            // `=>` stays what is in the file.
            .font_features(theme::plain_letters())
            .key_context(KEYS)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &OpenSelected, window, cx| {
                this.enter(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenInEditor, window, cx| {
                this.edit(this.chosen, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextMode, window, cx| this.turn(true, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousMode, window, cx| {
                this.turn(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SearchNames, window, cx| {
                this.set_mode(Mode::Names, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SearchFiles, window, cx| {
                this.set_mode(Mode::Files, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SearchText, window, cx| {
                this.set_mode(Mode::Text, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleCase, window, cx| {
                this.switch(|how| how.has_case = !how.has_case, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleWord, window, cx| {
                this.switch(|how| how.is_word = !how.is_word, window, cx);
            }))
            .on_action(cx.listener(|this, _: &TogglePattern, window, cx| {
                this.switch(|how| how.is_pattern = !how.is_pattern, window, cx);
            }))
            .child(self.render_bar(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .when_some(note.clone(), |place, note| {
                        place.child(
                            h_flex()
                                .size_full()
                                .justify_center()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(note),
                        )
                    })
                    .when(note.is_none(), |place| {
                        place
                            .child(
                                uniform_list(
                                    "found",
                                    self.results.found.len(),
                                    cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
                                )
                                .track_scroll(&self.scroll)
                                .size_full(),
                            )
                            .vertical_scrollbar(&self.scroll)
                    }),
            )
            .child(self.render_preview(cx))
            .child(self.render_end(cx))
    }
}
