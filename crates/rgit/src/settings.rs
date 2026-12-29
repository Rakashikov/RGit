//! The settings. Every change is visible at once in the window behind them.

use std::{path::PathBuf, sync::Arc};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Task, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::ScrollableElement as _,
        switch::Switch,
        v_flex,
    },
    div, fill,
    prelude::FluentBuilder as _,
};
use rgit_core::{Commit, Editor, ObjectId, Page};
use rgit_graph::Layout;
use rgit_mcp::Edits;

use crate::{
    actions::ConnectAccount,
    assistants,
    authors::{self, Person},
    controls::{self, OnPick},
    dialogs::{self, Field, Questions},
    effects::{self, Cue},
    graph::{self, Drift, Uncommitted},
    inbox::Pipelines,
    motion::{self, Motion},
    repository::folder_name,
    services,
    session::{self, EditorChoice, Settings},
    syntax::Token,
    theme::{self, Accent, Look, TextSize, Tone},
    wording::IssuePlace,
};

/// Fonts for code that many people have. Only those on this computer are offered.
const CODE_FONTS: [&str; 12] = [
    "Cascadia Code",
    "Cascadia Mono",
    "Consolas",
    "Fira Code",
    "Hack",
    "IBM Plex Mono",
    "Iosevka",
    "JetBrains Mono",
    "Menlo",
    "SF Mono",
    "Source Code Pro",
    "Ubuntu Mono",
];

/// Projects in the menu to choose one from.
const PROJECTS_OFFERED: usize = 15;

/// The program that the system has for a kind of file.
const SYSTEM: &str = "The system's program";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    General,
    Appearance,
    Notifications,
    Code,
    Git,
    Authors,
    Accounts,
    Assistants,
}

impl Section {
    const ALL: [Self; 8] = [
        Self::General,
        Self::Appearance,
        Self::Notifications,
        Self::Code,
        Self::Git,
        Self::Authors,
        Self::Accounts,
        Self::Assistants,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Notifications => "Notifications",
            Self::Code => "Code",
            Self::Git => "Git",
            Self::Authors => "Authors",
            Self::Accounts => "Accounts",
            Self::Assistants => "AI Assistants",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings2,
            Self::Appearance => IconName::Palette,
            Self::Notifications => IconName::Bell,
            Self::Code => IconName::Code,
            Self::Git => IconName::GitBranch,
            Self::Authors => IconName::UserPen,
            Self::Accounts => IconName::CircleUser,
            Self::Assistants => IconName::Bot,
        }
    }
}

struct SettingsView {
    section: Section,
    slider: motion::Slider,
    entrance: motion::Entrance<Section>,
    code_fonts: Vec<SharedString>,
    /// The editors on this computer. They are looked for while the page is already there.
    editors: Vec<Editor>,
    _looking: Task<()>,
    sample: Arc<Page>,
}

pub fn open(window: &mut Window, cx: &mut App) {
    open_at(Section::General, window, cx);
}

pub fn open_authors(window: &mut Window, cx: &mut App) {
    open_at(Section::Authors, window, cx);
}

fn open_at(section: Section, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| SettingsView::new(section, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Settings")
            .w(theme::WIDE_DIALOG_WIDTH)
            .child(view.clone())
    });
}

fn change(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    session::update(cx, |session| change(&mut session.settings));
}

/// One choice of several, for a setting.
fn choice(
    label: impl Into<SharedString>,
    is_chosen: bool,
    set: impl Fn(&mut Settings) + 'static,
) -> (SharedString, bool, OnPick) {
    let pick: OnPick = Box::new(move |_, _, cx| change(cx, &set));
    (label.into(), is_chosen, pick)
}

/// A line of the page: what it is about on the left, the control on the right.
fn setting(
    title: &'static str,
    hint: &'static str,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme();
    h_flex()
        .flex_none()
        .min_h(theme::SETTING_HEIGHT)
        .py_1p5()
        .gap_4()
        .text_sm()
        .border_b_1()
        .border_color(colors.border)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().font_medium().child(title))
                .when(!hint.is_empty(), |text| {
                    text.child(
                        div()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(hint),
                    )
                }),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

fn toggle(
    title: &'static str,
    hint: &'static str,
    value: bool,
    set: fn(&mut Settings, bool),
    cx: &App,
) -> AnyElement {
    let switch = Switch::new(title)
        .accessibility_label(title)
        .checked(value)
        .on_click(move |checked, _, cx| {
            let checked = *checked;
            change(cx, |settings| set(settings, checked));
        });
    setting(title, hint, switch, cx)
}

impl SettingsView {
    fn new(section: Section, cx: &Context<Self>) -> Self {
        let editors = cx.background_spawn(async { Editor::installed() });
        let looking = cx.spawn(async move |this, cx| {
            let editors = editors.await;
            let _ = this.update(cx, |this, cx| {
                this.editors = editors;
                cx.notify();
            });
        });
        let installed = cx.text_system().all_font_names();
        Self {
            section,
            code_fonts: CODE_FONTS
                .into_iter()
                .filter(|font| installed.iter().any(|name| name == font))
                .map(SharedString::from)
                .collect(),
            editors: Vec::new(),
            _looking: looking,
            slider: motion::Slider::default(),
            entrance: motion::Entrance::default(),
            sample: Arc::new(sample()),
        }
    }

    fn render_nav(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let back = cx.theme().list_active;
        v_flex()
            .flex_none()
            .w(theme::SETTINGS_NAV_WIDTH)
            .gap_0p5()
            .relative()
            .child(self.slider.mark(move |bounds, window| {
                window.paint_quad(fill(bounds, back).corner_radii(theme::CHIP_RADIUS));
            }))
            .children(Section::ALL.map(|section| {
                let is_shown = self.section == section;
                let colors = cx.theme();
                let button = controls::tool(section.name())
                    .w_full()
                    .accessibility_label(section.name())
                    .child(
                        // A button centres what is in it. Names in a list begin at one edge.
                        h_flex()
                            .flex_none()
                            .w(theme::SETTINGS_NAV_WIDTH - theme::NAV_PADDING)
                            .gap_2()
                            .child(Icon::new(section.icon()).small())
                            .child(section.name()),
                    )
                    .text_color(if is_shown {
                        colors.foreground
                    } else {
                        colors.muted_foreground
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.section = section;
                        cx.notify();
                    }));
                div()
                    .relative()
                    .when(is_shown, |place| place.child(self.slider.target()))
                    .child(button)
            }))
    }

    fn general(settings: &Settings, cx: &App) -> Vec<AnyElement> {
        vec![
            toggle(
                "Reopen tabs on start",
                "Begin with the repositories that were open the last time",
                settings.reopens,
                |settings, value| settings.reopens = value,
                cx,
            ),
            toggle(
                "Keep RGit up to date",
                "New versions load in the background and are installed when you close RGit",
                settings.updates,
                |settings, value| settings.updates = value,
                cx,
            ),
        ]
    }

    fn appearance(&self, settings: &Settings, cx: &App) -> Vec<AnyElement> {
        let look = &settings.look;
        let colors = cx.theme();
        let accents = Accent::ALL.map(|accent| {
            let is_chosen = look.accent == accent;
            controls::icon(SharedString::from(format!("accent {accent:?}")))
                .p_0()
                .rounded_full()
                .border_1()
                .border_color(if is_chosen {
                    theme::ring()
                } else {
                    colors.transparent
                })
                .child(div().flex_none().size_4().rounded_full().bg(accent.color()))
                .tooltip(format!("{accent:?}"))
                .on_click(move |_, _, cx| change(cx, |settings| settings.look.accent = accent))
        });
        let motions = Motion::ALL.map(|level| {
            let pick: OnPick = Box::new(move |_, window, cx| {
                change(cx, |settings| settings.animations = level);
                effects::play(Cue::Sample(window.mouse_position()), cx);
            });
            let label = SharedString::from(format!("{level:?}"));
            (label, settings.animations == level, pick)
        });
        let tones = Tone::ALL.map(|tone| {
            choice(format!("{tone:?}"), look.tone == tone, move |settings| {
                settings.look.tone = tone;
            })
        });
        let texts = TextSize::ALL.map(|text| {
            choice(format!("{text:?}"), look.text == text, move |settings| {
                settings.look.text = text;
            })
        });
        let rows = [("Comfortable", false), ("Compact", true)].map(|(label, is_compact)| {
            choice(label, look.is_compact == is_compact, move |settings| {
                settings.look.is_compact = is_compact;
            })
        });
        let reset = controls::text("reset appearance", has_own_look(look), cx)
            .label("Reset appearance")
            .on_click(|_, _, cx| {
                change(cx, |settings| {
                    // The font of the code is on another page, and stays.
                    let old = std::mem::take(&mut settings.look);
                    settings.look.code_font = old.code_font;
                    settings.look.code_size = old.code_size;
                });
            });
        vec![
            self.render_sample(cx).into_any_element(),
            setting(
                "Accent",
                "The current branch, the main button and links",
                h_flex().gap_1().children(accents),
                cx,
            ),
            setting(
                "Animations",
                settings.animations.about(),
                controls::segments(motions, cx),
                cx,
            ),
            setting("Background", "", controls::segments(tones, cx), cx),
            setting("Text size", "", controls::segments(texts, cx), cx),
            setting(
                "Rows",
                "Compact rows put more commits and files on the screen",
                controls::segments(rows, cx),
                cx,
            ),
            toggle(
                "Show local changes on their own page",
                "Unstaged and staged files apart, and the code in full height",
                settings.separate_changes,
                |settings, value| settings.separate_changes = value,
                cx,
            ),
            toggle(
                "Changed files in their folders",
                "A tree instead of a list, for commits and for local changes",
                settings.files_in_folders,
                |settings, value| settings.files_in_folders = value,
                cx,
            ),
            toggle(
                "Grid behind the graph",
                "",
                look.has_grid,
                |settings, value| settings.look.has_grid = value,
                cx,
            ),
            toggle(
                "Branches panel",
                "",
                look.shows_sidebar,
                |settings, value| settings.look.shows_sidebar = value,
                cx,
            ),
            toggle(
                "File layers",
                "The files of a commit as a stack beside the graph",
                look.shows_layers,
                |settings, value| settings.look.shows_layers = value,
                cx,
            ),
            toggle(
                "History map",
                "The narrow strip with the whole history",
                look.shows_map,
                |settings, value| settings.look.shows_map = value,
                cx,
            ),
            h_flex().flex_none().py_3().child(reset).into_any_element(),
        ]
    }

    /// A small history in the chosen look: the window behind may show none.
    fn render_sample(&self, cx: &App) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let rows = self.sample.commits.iter().enumerate().map(|(ix, commit)| {
            let look = graph::Look {
                uncommitted: Uncommitted::None,
                is_selected: ix == 0,
                is_alone: false,
                phase: None,
                flow: None,
                highlighted: None,
                author: None,
                files: 3,
                drift: Drift::default(),
            };
            h_flex()
                .flex_none()
                .h(theme::row_height())
                .when(ix == 0, |row| row.bg(colors.list_active))
                .child(
                    div()
                        .flex_none()
                        .h_full()
                        .w(graph::width(self.sample.graph.width()))
                        .child(graph::row(self.sample.clone(), ix, look)),
                )
                .child(
                    div()
                        .pl_3()
                        .text_sm()
                        .child(SharedString::from(commit.summary.to_string())),
                )
        });
        div()
            .relative()
            .flex_none()
            .h(theme::PREVIEW_HEIGHT)
            .mb_2()
            .overflow_hidden()
            .rounded(colors.radius)
            .border_1()
            .border_color(colors.border)
            .bg(colors.background)
            .child(graph::backdrop())
            .child(
                v_flex()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .justify_center()
                    .children(rows),
            )
    }

    fn code(&self, settings: &Settings, cx: &App) -> Vec<AnyElement> {
        let look = &settings.look;
        let size = look.code_size;
        let fonts = self.code_fonts.clone();
        let chosen = look.code_font.clone();
        let font = controls::action("code font")
            .label(chosen.clone().unwrap_or_else(|| theme::FONT_MONO.into()))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let own = [None].into_iter();
                own.chain(fonts.iter().cloned().map(Some))
                    .fold(menu, |menu, font| {
                        let font = font.map(|font| font.to_string());
                        let label = font.clone().unwrap_or_else(|| theme::FONT_MONO.into());
                        menu.item(PopupMenuItem::new(label).checked(chosen == font).on_click(
                            move |_, _, cx| {
                                let font = font.clone();
                                change(cx, |settings| settings.look.code_font = font);
                            },
                        ))
                    })
            });
        let step = |id: &'static str, name: &'static str, icon, to: u8| {
            controls::icon(id)
                .icon(icon)
                .tooltip(name)
                .disabled(!theme::CODE_SIZES.contains(&to))
                .on_click(move |_, _, cx| change(cx, |settings| settings.look.code_size = to))
        };
        let sizes = h_flex()
            .child(step(
                "smaller code",
                "Smaller",
                IconName::Minus,
                size.saturating_sub(1),
            ))
            .child(
                div()
                    .w(theme::CODE_SIZE_WIDTH)
                    .text_center()
                    .child(format!("{size} px")),
            )
            .child(step(
                "bigger code",
                "Bigger",
                IconName::Plus,
                size.saturating_add(1),
            ));
        vec![
            render_code(cx).into_any_element(),
            setting("Font", "", font, cx),
            setting("Size", "", sizes, cx),
            setting(
                "Editor",
                "Opens files at the line you are at, with O",
                self.editor(settings, cx),
                cx,
            ),
            toggle(
                "Diff in two columns",
                "The old code on the left, the new code on the right",
                settings.split_diff,
                |settings, value| settings.split_diff = value,
                cx,
            ),
            toggle(
                "Hide changes of spaces",
                "Lines that differ only in spaces, tabs or line ends count as the same",
                settings.hides_spaces,
                |settings, value| settings.hides_spaces = value,
                cx,
            ),
        ]
    }

    /// The menu with the editors.
    fn editor(&self, settings: &Settings, _: &App) -> impl IntoElement + use<> {
        let chosen = settings.editor.clone();
        let editors = self.editors.clone();
        let first = editors.first().map(|editor| editor.name.clone());
        let automatic = match &first {
            Some(name) => format!("Automatic ({name})"),
            None => "Automatic".to_owned(),
        };
        let label = match &chosen {
            EditorChoice::Automatic => automatic.clone(),
            EditorChoice::System => SYSTEM.to_owned(),
            EditorChoice::Own(editor) => editor.name.clone(),
        };
        controls::action("editor")
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let item = |label: String, choice: EditorChoice| {
                    let is_chosen = chosen == choice;
                    PopupMenuItem::new(label)
                        .checked(is_chosen)
                        .on_click(move |_, _, cx| {
                            let choice = choice.clone();
                            change(cx, |settings| settings.editor = choice);
                        })
                };
                let mut menu = menu
                    .item(item(automatic.clone(), EditorChoice::Automatic))
                    .separator();
                for editor in &editors {
                    let choice = EditorChoice::Own(editor.clone());
                    menu = menu.item(item(editor.name.clone(), choice));
                }
                // One the user has described is not among those that were found.
                if let EditorChoice::Own(own) = &chosen
                    && !editors.contains(own)
                {
                    menu = menu.item(item(own.name.clone(), chosen.clone()));
                }
                let own = match &chosen {
                    EditorChoice::Own(editor) => Some(editor.clone()),
                    _ => None,
                };
                menu.item(item(SYSTEM.to_owned(), EditorChoice::System))
                    .separator()
                    .item(
                        PopupMenuItem::new("Another Program…").on_click(move |_, window, cx| {
                            ask_editor(own.clone(), window, cx);
                        }),
                    )
            })
    }

    /// What is looked for before a commit.
    fn rules(settings: &Settings, cx: &App) -> Vec<AnyElement> {
        let rules = settings.rules;
        let mut rows = vec![toggle(
            "Look through a commit before it is made",
            "Tells about accidents, and lets you commit anyway",
            settings.inspects,
            |settings, value| settings.inspects = value,
            cx,
        )];
        if settings.inspects {
            rows.extend([
                toggle(
                    "Passwords and keys",
                    "Keys of known services, passwords in quotes, and .env files",
                    rules.secrets,
                    |settings, value| settings.rules.secrets = value,
                    cx,
                ),
                toggle(
                    "Conflict markers",
                    "",
                    rules.conflicts,
                    |settings, value| settings.rules.conflicts = value,
                    cx,
                ),
                toggle(
                    "Debugging",
                    "dd(), console.log(), debugger, dbg!() and the like",
                    rules.debug,
                    |settings, value| settings.rules.debug = value,
                    cx,
                ),
                toggle(
                    "Big files",
                    "More than 5 MB, and not in Git LFS",
                    rules.big_files,
                    |settings, value| settings.rules.big_files = value,
                    cx,
                ),
                toggle(
                    "To do",
                    "New lines with TODO or FIXME",
                    rules.todos,
                    |settings, value| settings.rules.todos = value,
                    cx,
                ),
            ]);
        }
        rows
    }

    fn git(settings: &Settings, cx: &App) -> Vec<AnyElement> {
        let intervals = [(0, "Never"), (5, "5 min"), (15, "15 min"), (60, "1 hour")];
        let intervals = intervals.map(|(minutes, label)| {
            choice(label, settings.fetch_minutes == minutes, move |settings| {
                settings.fetch_minutes = minutes
            })
        });
        let copies = [(0, "Never"), (3, "3 min"), (5, "5 min"), (15, "15 min")];
        let copies = copies.map(|(minutes, label)| {
            choice(
                label,
                settings.snapshot_minutes == minutes,
                move |settings| settings.snapshot_minutes = minutes,
            )
        });
        let places = [
            ("In front", IssuePlace::Before),
            ("After", IssuePlace::After),
            ("Below", IssuePlace::Below),
            ("Off", IssuePlace::Nowhere),
        ];
        let places = places.map(|(label, place)| {
            choice(label, settings.issue_place == place, move |settings| {
                settings.issue_place = place
            })
        });
        let mut rows = vec![
            setting(
                "Copy local changes",
                "Brings a file back that was overwritten before it was committed",
                controls::segments(copies, cx),
                cx,
            ),
            setting(
                "Issue in the message",
                "Offers the one that the branch is named after, like ABC-12",
                controls::segments(places, cx),
                cx,
            ),
            setting(
                "Fetch in the background",
                "Looks for new commits on the remote",
                controls::segments(intervals, cx),
                cx,
            ),
            toggle(
                "Pull with rebase",
                "Puts your commits after the new ones instead of making a merge",
                settings.pull_with_rebase,
                |settings, value| settings.pull_with_rebase = value,
                cx,
            ),
        ];
        rows.extend(Self::rules(settings, cx));
        rows
    }

    fn news(settings: &Settings, cx: &App) -> Vec<AnyElement> {
        let news = settings.news;
        let mut rows = vec![toggle(
            "Notifications",
            "Tell what has changed in your projects, also while RGit is in the background",
            news.is_on,
            |settings, value| settings.news.is_on = value,
            cx,
        )];
        if news.is_on {
            let pipelines = [
                ("Never", Pipelines::None),
                ("Failed", Pipelines::Failed),
                ("All", Pipelines::All),
            ];
            let pipelines = pipelines.map(|(label, which)| {
                choice(label, news.pipelines == which, move |settings| {
                    settings.news.pipelines = which;
                })
            });
            rows.extend([
                toggle(
                    "Somebody asks for your review",
                    "",
                    news.reviews,
                    |settings, value| settings.news.reviews = value,
                    cx,
                ),
                toggle(
                    "Comments and answers",
                    "On your requests, and where you have said something",
                    news.remarks,
                    |settings, value| settings.news.remarks = value,
                    cx,
                ),
                toggle(
                    "Your request is approved or refused",
                    "",
                    news.verdicts,
                    |settings, value| settings.news.verdicts = value,
                    cx,
                ),
                setting(
                    "Pipelines and checks",
                    "Those you have started, in open tabs and in your requests",
                    controls::segments(pipelines, cx),
                    cx,
                ),
            ]);
        }
        rows
    }

    /// The names to commit under.
    fn authors(cx: &App) -> Vec<AnyElement> {
        let colors = cx.theme();
        let small = |text: String| {
            div()
                .text_size(theme::SMALL_TEXT)
                .text_color(colors.muted_foreground)
                .truncate()
                .child(text)
        };
        let people = session::session(cx).people.iter().enumerate();
        let mut rows: Vec<_> = people
            .map(|(ix, person)| {
                let email = person.email.clone();
                let id = |what: &str| SharedString::from(format!("{what} {email}"));
                let (edit, remove) = (id("edit"), id("remove"));
                let known = person.clone();
                let places = if person.places.is_empty() {
                    "Only where you choose it".to_owned()
                } else {
                    format!("For {}", person.places.join(", "))
                };
                h_flex()
                    .flex_none()
                    .min_h(theme::SETTING_HEIGHT)
                    .py_1p5()
                    .gap_4()
                    .text_sm()
                    .border_b_1()
                    .border_color(colors.border)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_medium().truncate().child(person.name.clone()))
                            .child(small(email.clone()))
                            .child(small(places)),
                    )
                    .child(controls::text(edit, true, cx).label("Edit").on_click(
                        move |_, window, cx| {
                            authors::ask(known.clone(), Some(ix), false, window, cx);
                        },
                    ))
                    .child(controls::text(remove, true, cx).label("Remove").on_click(
                        move |_, _, cx| {
                            session::update(cx, |session| {
                                session.people.retain(|person| person.email != email);
                            });
                        },
                    ))
                    .into_any_element()
            })
            .collect();
        if rows.is_empty() {
            rows.push(
                div()
                    .py_2()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .child(
                        "Add the address you use at work and the one for everything else, and say \
                         where each belongs. RGit tells you before a commit goes out under the \
                         wrong one.",
                    )
                    .into_any_element(),
            );
        }
        let add = controls::action("add author")
            .icon(IconName::Plus)
            .label("Add an author")
            .on_click(|_, window, cx| authors::ask(Person::default(), None, false, window, cx));
        rows.push(h_flex().flex_none().py_3().child(add).into_any_element());
        rows
    }

    fn accounts(cx: &App) -> Vec<AnyElement> {
        let colors = cx.theme();
        let accounts = &session::session(cx).accounts;
        let mut rows: Vec<_> = accounts
            .iter()
            .map(|account| {
                let host = account.host.clone();
                let name = services::name(account.service, &host);
                let whose = match &account.organisation {
                    Some(organisation) => format!("{} in {organisation} on {host}", account.name),
                    None => format!("{} on {host}", account.name),
                };
                let way = if account.has_token {
                    "Access token"
                } else {
                    "Git's sign-in"
                };
                h_flex()
                    .flex_none()
                    .min_h(theme::SETTING_HEIGHT)
                    .gap_4()
                    .text_sm()
                    .border_b_1()
                    .border_color(colors.border)
                    .child(services::sign(
                        Some(account.service),
                        &host,
                        theme::SERVICE_ICON,
                        colors.foreground,
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_medium().child(name))
                            .child(
                                div()
                                    .text_size(theme::SMALL_TEXT)
                                    .text_color(colors.muted_foreground)
                                    .truncate()
                                    .child(whose),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(way),
                    )
                    .child(
                        controls::text(SharedString::from(format!("disconnect {host}")), true, cx)
                            .label("Disconnect")
                            .on_click(move |_, _, cx| {
                                crate::hosting::disconnect(&host, cx);
                            }),
                    )
                    .into_any_element()
            })
            .collect();
        if rows.is_empty() {
            rows.push(
                div()
                    .py_2()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .child(
                        "Connect GitHub, GitLab, Bitbucket, Azure DevOps, Codeberg or a server of \
                         your own to see pull requests and to clone your repositories. Everything \
                         else works without an account.",
                    )
                    .into_any_element(),
            );
        }
        let connect = controls::action("connect")
            .icon(IconName::Plus)
            .label("Connect an account")
            .on_click(|_, window, cx| {
                window.close_dialog(cx);
                window.dispatch_action(Box::new(ConnectAccount), cx);
            });
        rows.push(
            h_flex()
                .flex_none()
                .py_3()
                .child(connect)
                .into_any_element(),
        );
        rows
    }
}

impl SettingsView {
    /// What AI assistants may see and change.
    fn assistants(cx: &App) -> Vec<AnyElement> {
        let session = session::session(cx);
        let colors = cx.theme();
        let is_on = session.assistants.is_on;
        let switch = Switch::new("assistants")
            .accessibility_label("Let AI assistants in")
            .checked(is_on)
            .on_click(|checked, _, cx| {
                let is_on = *checked;
                session::update(cx, |session| session.assistants.is_on = is_on);
            });
        let mut rows = vec![setting(
            "Let AI assistants in",
            "Claude Code, Cursor and others can ask RGit about the projects below. What they \
             read goes to the company behind them. RGit hides ignored files and the usual kinds \
             of passwords, but cannot know every secret.",
            switch,
            cx,
        )];
        if !is_on {
            return rows;
        }
        let copy = h_flex()
            .gap_1()
            .child(
                controls::text("copy command", true, cx)
                    .label("For Claude Code")
                    .on_click(|_, window, cx| {
                        assistants::copy_command(cx);
                        window.push_notification("Copied. Paste it into a terminal", cx);
                    }),
            )
            .child(
                controls::text("copy settings", true, cx)
                    .label("For others")
                    .on_click(|_, window, cx| {
                        assistants::copy_settings(cx);
                        window.push_notification("Copied. Put it into the MCP settings", cx);
                    }),
            );
        rows.push(setting(
            "Connect an assistant",
            "Copies what it needs to find RGit. Changes only work while RGit is open.",
            copy,
            cx,
        ));
        let projects = &session.assistants.projects;
        rows.extend(projects.iter().map(|project| {
            let path = project.path.clone();
            let edits = [
                ("Only read", Edits::Never),
                ("Ask me", Edits::AskAlways),
                ("Ask if risky", Edits::AskWhenRisky),
            ];
            let edits = edits.map(|(label, edits)| {
                let path = path.clone();
                let pick: OnPick =
                    Box::new(move |_, _, cx| assistants::set_edits(&path, edits, cx));
                (label.into(), project.edits == edits, pick)
            });
            let id = SharedString::from(path.display().to_string());
            h_flex()
                // The same choices stand in every row.
                .id(id.clone())
                .flex_none()
                .min_h(theme::SETTING_HEIGHT)
                .py_1p5()
                .gap_4()
                .text_sm()
                .border_b_1()
                .border_color(colors.border)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_medium().truncate().child(folder_name(&path)))
                        .child(
                            div()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(colors.muted_foreground)
                                .truncate()
                                .child(id),
                        ),
                )
                .child(controls::segments(edits, cx))
                .child(
                    controls::text("forbid", true, cx)
                        .label("Remove")
                        .on_click(move |_, _, cx| assistants::forbid(&path, cx)),
                )
                .into_any_element()
        }));
        let is_new = |path: &PathBuf| !projects.iter().any(|one| one.path == *path);
        let recent = session.recent.iter().map(|recent| recent.path.clone());
        let known: Vec<_> = recent.filter(is_new).take(PROJECTS_OFFERED).collect();
        let is_empty = known.is_empty();
        let add = controls::action("add project")
            .icon(IconName::Plus)
            .label("Add a project")
            .disabled(is_empty)
            .dropdown_menu(move |mut menu, _, _| {
                for path in &known {
                    let label = format!("{}   {}", folder_name(path), path.display());
                    let path = path.clone();
                    let item = PopupMenuItem::new(label);
                    menu = menu
                        .item(item.on_click(move |_, _, cx| assistants::allow(path.clone(), cx)));
                }
                menu
            });
        let hint = if projects.is_empty() {
            "No project is open to them yet."
        } else {
            "You are always asked before a push and an undo."
        };
        rows.push(
            h_flex()
                .flex_none()
                .py_3()
                .gap_3()
                .child(add)
                .child(
                    div()
                        .text_size(theme::SMALL_TEXT)
                        .text_color(colors.muted_foreground)
                        .child(hint),
                )
                .into_any_element(),
        );
        rows
    }
}

/// Asks for a program RGit has not found.
fn ask_editor(now: Option<Editor>, window: &mut Window, cx: &mut App) {
    let (program, arguments) = now.map_or_else(Default::default, |editor| {
        (editor.program.display().to_string(), editor.arguments)
    });
    let fields = vec![
        Field::new("Program", "The full path to it", program),
        Field::new(
            "Arguments",
            "Optional, for example --line {line} {file}",
            arguments,
        ),
    ];
    let questions = Questions {
        fields,
        ..Questions::default()
    };
    dialogs::ask(
        "Editor",
        "Use this editor",
        questions,
        |answers, _, cx| {
            let program = answers.required(0, "Enter the path to the program.")?;
            // As it comes from "Copy as path".
            let program = PathBuf::from(program.trim_matches('"'));
            let arguments = answers.text(1).to_owned();
            if !program.is_absolute() || !program.is_file() {
                return Err("There is no such file. The path has to be complete.".into());
            }
            if !arguments.is_empty() && !arguments.contains("{file}") {
                return Err("Say where the file goes: {file}".into());
            }
            let editor = Editor::new(program, arguments);
            if editor.is_script() {
                return Err("This is a script. Choose the program that it starts.".into());
            }
            change(cx, |settings| settings.editor = EditorChoice::Own(editor));
            Ok(())
        },
        window,
        cx,
    );
}

/// Whether something on the page about the appearance was changed.
fn has_own_look(look: &Look) -> bool {
    let usual = Look {
        code_font: look.code_font.clone(),
        code_size: look.code_size,
        ..Look::default()
    };
    *look != usual
}

fn render_code(cx: &App) -> impl IntoElement + use<> {
    let colors = cx.theme();
    let line = |change: Option<bool>, words: &[(Option<Token>, &'static str)]| {
        h_flex()
            .flex_none()
            .h(theme::code_row_height())
            .px_3()
            .when_some(change, |line, is_added| {
                line.bg(theme::changed(is_added, false))
            })
            .children(words.iter().map(|(token, text)| {
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(token.map_or(colors.foreground, theme::code))
                    .child(*text)
            }))
    };
    v_flex()
        .flex_none()
        .h(theme::PREVIEW_HEIGHT)
        .mb_2()
        .py_2()
        .overflow_hidden()
        .rounded(colors.radius)
        .border_1()
        .border_color(colors.border)
        .bg(colors.background)
        .font_family(colors.mono_font_family.clone())
        .text_size(colors.mono_font_size)
        .child(line(
            None,
            &[
                (Some(Token::Keyword), "fn "),
                (Some(Token::Call), "greet"),
                (None, "(name: &"),
                (Some(Token::Type), "str"),
                (None, ") {"),
            ],
        ))
        .child(line(
            Some(false),
            &[
                (None, "    println!("),
                (Some(Token::Text), "\"Hello\""),
                (None, ");"),
            ],
        ))
        .child(line(
            Some(true),
            &[
                (None, "    println!("),
                (Some(Token::Text), "\"Hello, {name}\""),
                (None, ");"),
            ],
        ))
        .child(line(None, &[(None, "}")]))
}

/// Four commits on two branches.
fn sample() -> Page {
    let id = |number: u8| ObjectId::from([number; 20]);
    let commits = [
        (4, vec![3, 2], "Merge the new menu", false),
        (3, vec![1], "Fix the frame rate on start", true),
        (2, vec![1], "Draw the menu", true),
        (1, vec![], "Load the map in the background", true),
    ];
    let mut page = Page::default();
    let mut layout = Layout::new(Some(id(4)));
    for (number, parents, summary, is_published) in commits {
        let parents: Vec<_> = parents.into_iter().map(id).collect();
        layout.push(&mut page.graph, id(number), &parents);
        page.commits.push(Commit {
            id: id(number),
            parents: parents.into(),
            summary: summary.into(),
            author: "".into(),
            time: 0,
            is_published,
            is_current: true,
            is_stash: false,
        });
    }
    page
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.entrance.update(self.section, window, cx);
        let settings = session::settings(cx).clone();
        let rows = match self.section {
            Section::General => Self::general(&settings, cx),
            Section::Appearance => self.appearance(&settings, cx),
            Section::Notifications => Self::news(&settings, cx),
            Section::Code => self.code(&settings, cx),
            Section::Git => Self::git(&settings, cx),
            Section::Authors => Self::authors(cx),
            Section::Accounts => Self::accounts(cx),
            Section::Assistants => Self::assistants(cx),
        };
        // One setting after another.
        let rows = rows.into_iter().enumerate().map(|(ix, row)| {
            let part = self.entrance.part(ix * 2);
            div()
                .relative()
                .left(theme::ENTRY * (1. - part))
                .opacity(part)
                .child(row)
        });
        let rows: Vec<_> = rows.collect();
        h_flex()
            .h(theme::SETTINGS_HEIGHT)
            .items_start()
            .gap_5()
            .child(self.render_nav(cx))
            .child(
                div().flex_1().min_w_0().h_full().child(
                    v_flex()
                        // Another section begins at its top.
                        .id(self.section.name())
                        .size_full()
                        .pr_3()
                        .overflow_y_scrollbar()
                        .children(rows),
                ),
            )
    }
}
