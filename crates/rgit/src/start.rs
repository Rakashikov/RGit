//! The page of a new tab: the repositories you know, and where you left off in them.

use std::{collections::HashMap, path::PathBuf, rc::Rc};

use gpui_kit::{
    AppContext as _, ClickEvent, ContentMask, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TestSupportExt as _, Window,
    assets::IconName,
    canvas,
    component::{
        ActiveTheme as _, StyledExt as _, h_flex,
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, PopupMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};

use rgit_core::Error;
use rgit_hosting::Listed;

use crate::{
    actions::{
        CloneFrom, CloneRepository, ConnectAccount, NewRepository, OpenPath, OpenRepository, Scope,
    },
    controls,
    files::files,
    hosting, motion,
    panorama::{self, Look, Mode, View},
    repository::{self, Repository, Summary, folder_name},
    services,
    session::{self, Account, Recent},
    theme, time,
};

pub struct Start {
    filter: Entity<InputState>,
    /// `Err` says in two words why there is nothing to say.
    summaries: HashMap<PathBuf, Result<Summary, SharedString>>,
    /// The account whose repositories are listed. `None` is this computer.
    source: Option<Account>,
    /// The source from the last time is back. That asks a server, so it waits for the page.
    is_restored: bool,
    listed: Result<Vec<Listed>, SharedString>,
    listing: Option<Task<()>>,
    /// The list by its account, and the picture by its repository.
    entrances: (
        motion::Entrance<Option<Account>>,
        motion::Entrance<Option<PathBuf>>,
    ),
    /// The chosen repository, read for the picture.
    preview: Option<Entity<Repository>>,
    _reading: Task<()>,
    _subscriptions: [Subscription; 1],
    _preview: Option<Subscription>,
}

impl Start {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find a repository"));
        let subscriptions = [cx.subscribe(&filter, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })];
        let mut this = Self {
            filter,
            summaries: HashMap::new(),
            source: None,
            is_restored: false,
            listed: Ok(Vec::new()),
            listing: None,
            entrances: Default::default(),
            preview: None,
            _reading: Task::ready(()),
            _subscriptions: subscriptions,
            _preview: None,
        };
        this.refresh(cx);
        this
    }

    /// The page is on the screen.
    pub fn opened(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.is_restored, true) {
            let session = session::session(cx);
            let source = session.source.clone();
            let source = source.filter(|source| session.accounts.contains(source));
            if source.is_some() {
                self.show_source(source, cx);
            }
        }
    }

    /// `None` while that is not known yet.
    pub fn source_to_keep(&self) -> Option<Option<Account>> {
        self.is_restored.then(|| self.source.clone())
    }

    /// Looks again at every repository: this page may have been open for long.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let recent = &session::session(cx).recent;
        let paths: Vec<_> = recent.iter().map(|recent| recent.path.clone()).collect();
        if self.preview.is_none()
            && let Some(first) = paths.first()
        {
            self.choose(first.clone(), cx);
        }
        self._reading = cx.spawn(async move |this, cx| {
            for path in paths {
                let read = cx.background_spawn({
                    let path = path.clone();
                    async move { repository::summary(&path) }
                });
                let summary = read.await.map_err(|error| match error {
                    Error::NotTrusted { .. } => "Not trusted".into(),
                    Error::NotARepository { .. } => "Not found".into(),
                    _ => "Cannot be read".into(),
                });
                let updated = this.update(cx, |this, cx| {
                    this.summaries.insert(path, summary);
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
        });
    }

    fn show_source(&mut self, source: Option<Account>, cx: &mut Context<Self>) {
        self.source.clone_from(&source);
        self.listed = Ok(Vec::new());
        self.listing = source.map(|account| {
            let read = hosting::projects(account, cx);
            cx.spawn(async move |this, cx| {
                let listed = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.listed = listed;
                    this.listing = None;
                    cx.notify();
                });
            })
        });
        cx.notify();
    }

    fn render_sources(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let tab = |label: SharedString, source: Option<Account>| {
            let is_active = self.source == source;
            let color = cx.theme().foreground;
            let sign = source.as_ref().map(|account| {
                let service = Some(account.service);
                services::sign(service, &account.host, theme::SMALL_SIGN, color)
            });
            controls::tool(SharedString::from(format!("source {label}")))
                .h(theme::ICON_BUTTON)
                .when(is_active, |button| button.bg(cx.theme().list_active))
                .accessibility_label(label.clone())
                .children(sign)
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_source(source.clone(), cx);
                }))
        };
        let accounts = session::session(cx).accounts.iter();
        h_flex()
            .flex_wrap()
            .gap_1()
            .child(tab("On this computer".into(), None))
            .children(accounts.map(|account| tab(services::label(account), Some(account.clone()))))
            .child(
                controls::icon("connect")
                    .icon(IconName::Plus)
                    .tooltip("Connect GitHub, GitLab or another service")
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(ConnectAccount), cx);
                    }),
            )
    }

    /// The repositories of an account, to clone.
    fn render_listed(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let list = v_flex().id("listed").flex_1().min_h_0().overflow_y_scroll();
        let note = |text: SharedString| {
            div()
                .p_4()
                .text_sm()
                .text_color(colors.muted_foreground)
                .child(text)
        };
        let listed = match &self.listed {
            _ if self.listing.is_some() => return list.child(note("Loading…".into())),
            Err(problem) => return list.child(note(problem.clone())),
            Ok(listed) => listed,
        };
        let found = listed
            .iter()
            .filter(|listed| listed.path.to_lowercase().contains(&filter));
        let rows = found.map(|listed| {
            let url = SharedString::from(listed.url.clone());
            h_flex()
                .flex_none()
                .h(theme::RECENT_HEIGHT)
                .px_4()
                .gap_3()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(listed.path.clone()))
                        .child(
                            div()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(colors.muted_foreground)
                                .child(if listed.is_private {
                                    "Private"
                                } else {
                                    "Public"
                                }),
                        ),
                )
                .child(
                    controls::action(SharedString::from(format!("clone {url}")))
                        .label("Clone")
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(Box::new(CloneFrom(url.clone())), cx);
                        }),
                )
        });
        let rows: Vec<_> = rows.collect();
        if rows.is_empty() {
            let text = if filter.is_empty() {
                "This account has no repositories yet"
            } else {
                "No repository matches"
            };
            return list.child(note(text.into()));
        }
        list.children(rows)
    }

    fn choose(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let is_chosen = self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.read(cx).path() == path);
        if !is_chosen {
            let preview = cx.new(|cx| Repository::new(path, Scope::All, cx));
            self._preview = Some(cx.observe(&preview, |_, _, cx| cx.notify()));
            self.preview = Some(preview);
            cx.notify();
        }
    }

    fn render_recent(&self, recent: &Recent, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let path = recent.path.clone();
        let is_chosen = self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.read(cx).path() == path);
        let (above, below): (SharedString, SharedString) = match self.summaries.get(&path) {
            None => ("".into(), "".into()),
            Some(Err(problem)) => (problem.clone(), "".into()),
            Some(Ok(summary)) => (summary.branch.clone().into(), state_of(summary).into()),
        };
        let is_missing = matches!(self.summaries.get(&path), Some(Err(_)));
        let chosen = path.clone();
        let menu_path = path.clone();
        let is_pinned = recent.is_pinned;
        h_flex()
            .id(SharedString::from(path.display().to_string()))
            .test_support()
            .flex_none()
            .h(theme::RECENT_HEIGHT)
            .px_4()
            .gap_3()
            .border_l_2()
            .border_color(colors.background)
            .map(|row| {
                if is_chosen {
                    row.bg(colors.list_active)
                        .border_color(colors.list_active_border)
                } else {
                    row.hover(|row| row.bg(colors.list_hover))
                }
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    window.dispatch_action(Box::new(OpenPath(chosen.clone())), cx);
                } else {
                    this.choose(chosen.clone(), cx);
                }
            }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_semibold().child(folder_name(&path)))
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(path.display().to_string()),
                    ),
            )
            .child(
                v_flex()
                    .flex_none()
                    .items_end()
                    .text_sm()
                    .child(
                        div()
                            .when(is_missing, |text| text.text_color(colors.danger))
                            .child(above),
                    )
                    .child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(below),
                    ),
            )
            .context_menu(move |menu, _, _| {
                let (pin, forget) = (menu_path.clone(), menu_path.clone());
                menu.menu("Open", Box::new(OpenPath(menu_path.clone())))
                    .item(
                        PopupMenuItem::new(if is_pinned { "Unpin" } else { "Pin to top" })
                            .on_click(move |_, _, cx| {
                                session::update(cx, |session| {
                                    let mut all = session.recent.iter_mut();
                                    if let Some(found) = all.find(|recent| recent.path == pin) {
                                        found.is_pinned = !found.is_pinned;
                                    }
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("Remove from List").on_click(move |_, _, cx| {
                            session::update(cx, |session| session.forget(&forget));
                        }),
                    )
            })
    }

    fn render_list(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let session = session::session(cx);
        let found = |pinned: bool| {
            let recent = session.recent.iter().filter(move |r| r.is_pinned == pinned);
            recent
                .filter(|recent| {
                    let path = recent.path.display().to_string();
                    path.to_lowercase().contains(&filter)
                })
                .enumerate()
                .map(|(ix, recent)| {
                    let part = self.entrances.0.part(ix);
                    div()
                        .relative()
                        .left(theme::ENTRY * (1. - part))
                        .opacity(part)
                        .child(self.render_recent(recent, cx))
                })
                .collect::<Vec<_>>()
        };
        let heading = |text: &'static str| {
            div()
                .px_4()
                .pt_4()
                .pb_1()
                .text_size(theme::SMALL_TEXT)
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        let (pinned, others) = (found(true), found(false));
        let is_empty = pinned.is_empty() && others.is_empty();
        v_flex()
            .id("repositories")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .when(!pinned.is_empty(), |list| {
                list.child(heading("Pinned")).children(pinned)
            })
            .when(!others.is_empty(), |list| {
                list.child(heading("Recent")).children(others)
            })
            .when(is_empty, |list| {
                list.child(
                    div()
                        .p_4()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(if filter.is_empty() {
                            "Open a repository on this computer, or clone one from a server."
                        } else {
                            "No repository matches"
                        }),
                )
            })
    }

    fn render_preview(
        &self,
        preview: &Entity<Repository>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let shown = preview.clone();
        let repository = preview.read(cx);
        let path = repository.path().to_owned();
        let picture = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    let look = Look {
                        view: View::START,
                        mode: Mode::Panorama,
                        selected: None,
                        hovered: None,
                        highlighted: None,
                        opened: 1.,
                        list: None,
                        eye: (0., 0.),
                        mouse: None,
                        has_names: false,
                        gap: Rc::default(),
                        signs: Rc::default(),
                    };
                    panorama::paint(window, bounds, &shown, &look, cx);
                });
            },
        );
        let heading = |text: &'static str| {
            div()
                .pb_2()
                .text_sm()
                .font_semibold()
                .text_color(colors.muted_foreground)
                .child(text)
        };
        let divergence = repository.divergence().unwrap_or_default();
        // The list on the left may know it before the repository has been read.
        let changes = match self.summaries.get(&path) {
            Some(Ok(summary)) => Some(summary.changes),
            _ => Some(repository.status().files.len()).filter(|count| *count > 0),
        };
        let branch = repository
            .refs()
            .map(|refs| refs.head.branch().unwrap_or("Detached HEAD").to_owned());
        let left_off = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(heading("Where you left off"))
            .children(branch.map(|branch| {
                h_flex().child(
                    div()
                        .px_2()
                        .rounded(theme::CHIP_RADIUS)
                        .bg(colors.primary)
                        .text_color(colors.primary_foreground)
                        .text_sm()
                        .font_semibold()
                        .child(branch),
                )
            }))
            .child(div().text_sm().child(match changes {
                None => "Looking for changes…".to_owned(),
                Some(0) => "Everything is committed".to_owned(),
                Some(changes) => format!("{} not committed yet", files(changes)),
            }))
            .when(divergence.ahead > 0, |text| {
                text.child(
                    div()
                        .text_sm()
                        .child(format!("{} to push", commits(divergence.ahead))),
                )
            })
            .when(divergence.behind > 0, |text| {
                text.child(
                    div()
                        .text_sm()
                        .child(format!("{} to pull", commits(divergence.behind))),
                )
            });
        let now = time::now();
        let latest =
            (0..5)
                .filter_map(|ix| repository.history().commit(ix))
                .map(|commit| {
                    h_flex()
                        .py_1()
                        .gap_4()
                        .text_sm()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(commit.summary.to_string()),
                        )
                        .child(div().flex_none().text_color(colors.muted_foreground).child(
                            format!("{}, {}", commit.author, time::age(commit.time, now)),
                        ))
                });
        let latest: Vec<_> = latest.collect();
        let failure = match repository.distrusted() {
            Some(_) => Some("Git does not trust this folder yet. Open it to decide.".into()),
            None => repository.failure().cloned(),
        };
        v_flex()
            .size_full()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_b_1()
                    .border_color(colors.border)
                    .child(picture.size_full()),
            )
            .child(
                v_flex()
                    .flex_none()
                    .p_6()
                    .gap_6()
                    .child(
                        h_flex()
                            .gap_4()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_2xl()
                                            .font_semibold()
                                            .child(repository.name()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_sm()
                                            .text_color(colors.muted_foreground)
                                            .child(path.display().to_string()),
                                    ),
                            )
                            .child(
                                controls::main_action("open chosen")
                                    .label("Open repository")
                                    .on_click(move |_, window, cx| {
                                        window
                                            .dispatch_action(Box::new(OpenPath(path.clone())), cx);
                                    }),
                            ),
                    )
                    .map(|details| match failure {
                        Some(failure) => {
                            details.child(div().text_color(colors.danger).child(failure))
                        }
                        None => details.child(
                            h_flex().items_start().gap_8().child(left_off).child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(heading("Latest commits"))
                                    .children(latest),
                            ),
                        ),
                    }),
            )
    }
}

pub fn commits(count: usize) -> String {
    if count == 1 {
        "1 commit".into()
    } else {
        format!("{count} commits")
    }
}

fn state_of(summary: &Summary) -> String {
    let mut parts = Vec::new();
    match summary.changes {
        0 => {}
        1 => parts.push("1 change".to_owned()),
        changes => parts.push(format!("{changes} changes")),
    }
    if summary.divergence.ahead > 0 {
        parts.push(format!("↑{}", summary.divergence.ahead));
    }
    if summary.divergence.behind > 0 {
        parts.push(format!("↓{}", summary.divergence.behind));
    }
    parts.join("  ")
}

impl Render for Start {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let path = self.preview.as_ref();
        let path = path.map(|preview| preview.read(cx).path().to_owned());
        self.entrances.0.update(self.source.clone(), window, cx);
        self.entrances.1.update(path, window, cx);
        let colors = cx.theme();
        h_flex()
            .size_full()
            .items_start()
            .child(
                v_flex()
                    .flex_none()
                    .w(theme::START_WIDTH)
                    .h_full()
                    .border_r_1()
                    .border_color(colors.border)
                    .child(
                        v_flex()
                            .p_4()
                            .gap_3()
                            .border_b_1()
                            .border_color(colors.border)
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_xl()
                                            .font_semibold()
                                            .child("Repositories"),
                                    )
                                    .child(
                                        controls::action("open")
                                            .icon(IconName::FolderOpen)
                                            .label("Open")
                                            .on_click(|_, window, cx| {
                                                window
                                                    .dispatch_action(Box::new(OpenRepository), cx);
                                            }),
                                    )
                                    .child(
                                        controls::action("clone")
                                            .icon(IconName::Copy)
                                            .label("Clone")
                                            .on_click(|_, window, cx| {
                                                window
                                                    .dispatch_action(Box::new(CloneRepository), cx);
                                            }),
                                    )
                                    .child(
                                        controls::action("new")
                                            .icon(IconName::Plus)
                                            .label("New")
                                            .on_click(|_, window, cx| {
                                                window.dispatch_action(Box::new(NewRepository), cx);
                                            }),
                                    ),
                            )
                            .child(self.render_sources(cx))
                            .child(
                                Input::new(&self.filter)
                                    .h(theme::CONTROL_HEIGHT)
                                    .cleanable(true),
                            ),
                    )
                    .map(|column| match self.source {
                        Some(_) => column.child(self.render_listed(cx)),
                        None => column.child(self.render_list(cx)),
                    }),
            )
            .child(
                self.entrances
                    .1
                    .page(div().flex_1().min_w_0().h_full())
                    .children(
                        self.preview
                            .as_ref()
                            .map(|preview| self.render_preview(preview, cx)),
                    ),
            )
    }
}
