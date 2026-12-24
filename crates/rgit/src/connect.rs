//! Connects an account: first the service, then how to sign in. What goes wrong is said right
//! there, and nothing that was typed is lost.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Task,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
        button::Button,
        h_flex,
        input::{Input, InputEvent, InputState},
        notification::Notification,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rgit_hosting::Service;

use crate::{
    controls::{self, OnPick},
    hosting::{self, Home, SignIn},
    motion, services,
    session::{self, Account},
    theme,
};

/// A place where repositories live, as people think of it.
struct Card {
    name: &'static str,
    /// `None` finds out what runs there.
    service: Option<Service>,
    host: &'static str,
    note: &'static str,
}

const CARDS: [Card; 8] = [
    Card {
        name: "GitHub",
        service: Some(Service::GitHub),
        host: "github.com",
        note: "Cloud or Enterprise server",
    },
    Card {
        name: "GitLab",
        service: Some(Service::GitLab),
        host: "gitlab.com",
        note: "Cloud or your own server",
    },
    Card {
        name: "Bitbucket",
        service: Some(Service::Bitbucket),
        host: "bitbucket.org",
        note: "bitbucket.org",
    },
    Card {
        name: "Azure DevOps",
        service: Some(Service::Azure),
        host: "dev.azure.com",
        note: "dev.azure.com",
    },
    Card {
        name: "Codeberg",
        service: Some(Service::Forgejo),
        host: "codeberg.org",
        note: "codeberg.org",
    },
    Card {
        name: "Gitea",
        service: Some(Service::Gitea),
        host: "gitea.com",
        note: "Cloud or your own server",
    },
    Card {
        name: "Forgejo",
        service: Some(Service::Forgejo),
        host: "",
        note: "Your own server",
    },
    Card {
        name: "Another server",
        service: None,
        host: "",
        note: "RGit finds out what it is",
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Choose,
    /// Only the address is known.
    Find,
    SignIn(Service),
}

pub struct Connect {
    step: Step,
    home: Option<Home>,
    server: Entity<InputState>,
    /// The organisation on Azure, the email on Bitbucket.
    owner: Entity<InputState>,
    token: Entity<InputState>,
    uses_token: bool,
    problem: Option<SharedString>,
    /// Set while the service is asked. Dropping it gives up.
    asking: Option<Task<()>>,
    entrance: motion::Entrance<Step>,
    _subscriptions: [Subscription; 3],
}

/// `home` is where the open repository lives, when it has no account yet.
pub fn open(home: Option<Home>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Connect::new(home, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        let title = view.read(cx).title(cx);
        dialog
            .title(title)
            .w(theme::DIALOG_WIDTH)
            .child(view.clone())
            .footer(footer(&view, cx))
    });
}

fn footer(view: &Entity<Connect>, cx: &App) -> impl IntoElement + use<> {
    let this = view.read(cx);
    let (back, go) = (view.clone(), view.clone());
    let is_asking = this.asking.is_some();
    let verb = match this.step {
        Step::Choose => None,
        Step::Find => Some("Continue"),
        Step::SignIn(_) => Some("Connect"),
    };
    h_flex()
        .w_full()
        .gap_2()
        .when(verb.is_some(), |footer| {
            footer.child(
                controls::action("back")
                    .label("Back")
                    .on_click(move |_, _, cx| back.update(cx, Connect::back)),
            )
        })
        .child(div().flex_1())
        .child(
            controls::action("cancel")
                .label("Cancel")
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .children(verb.map(|verb| {
            controls::main_action("submit")
                .label(verb)
                .loading(is_asking)
                .on_click(move |_, window, cx| go.update(cx, |this, cx| this.submit(window, cx)))
        }))
}

impl Connect {
    fn new(home: Option<Home>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let server = cx.new(|cx| InputState::new(window, cx).placeholder("git.example.com"));
        let owner = cx.new(|cx| InputState::new(window, cx));
        let token = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Paste the token here")
                .masked(true)
        });
        let subscriptions = [&server, &owner, &token].map(|input| {
            cx.subscribe_in(
                input,
                window,
                |this: &mut Self, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    InputEvent::Change => {
                        this.problem = None;
                        cx.notify();
                    }
                    _ => {}
                },
            )
        });
        Self {
            step: Step::Choose,
            home,
            server,
            owner,
            token,
            uses_token: true,
            problem: None,
            asking: None,
            entrance: motion::Entrance::default(),
            _subscriptions: subscriptions,
        }
    }

    fn title(&self, cx: &App) -> SharedString {
        match self.step {
            Step::Choose => "Connect an account".into(),
            Step::Find => "Connect your server".into(),
            Step::SignIn(service) => {
                format!("Connect {}", services::name(service, &self.host(cx))).into()
            }
        }
    }

    /// The server as it was typed, without anything around it.
    fn host(&self, cx: &App) -> String {
        host_in(&self.server.read(cx).value())
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.asking = None;
        self.problem = None;
        self.step = Step::Choose;
        cx.notify();
    }

    fn choose(&mut self, home: &Home, window: &mut Window, cx: &mut Context<Self>) {
        let fill = |input: &Entity<InputState>, text: String, window: &mut Window, cx: &mut App| {
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        };
        fill(&self.server, home.host.clone(), window, cx);
        let owner = home.organisation.clone().unwrap_or_default();
        fill(&self.owner, owner, window, cx);
        // A token for one service must not go to another one.
        fill(&self.token, String::new(), window, cx);
        match home.service {
            Some(service) => self.sign_in_to(service, window, cx),
            None => {
                self.step = Step::Find;
                self.server.update(cx, |input, cx| input.focus(window, cx));
            }
        }
        self.problem = None;
        cx.notify();
    }

    fn sign_in_to(&mut self, service: Service, window: &mut Window, cx: &mut Context<Self>) {
        self.step = Step::SignIn(service);
        // There the sign-in of Git usually has the rights for pull requests, too.
        self.uses_token = !matches!(service, Service::GitHub | Service::Azure);
        let example = match service {
            Service::Bitbucket => "you@example.com",
            _ => "The name after dev.azure.com/",
        };
        self.owner.update(cx, |input, cx| {
            input.set_placeholder(example, window, cx);
        });
        self.focus_first(window, cx);
        cx.notify();
    }

    /// The first field that still waits for something.
    fn focus_first(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mut fields = vec![&self.server];
        if let Step::SignIn(service) = self.step {
            fields.extend(owner_label(service).map(|_| &self.owner));
            fields.extend(self.uses_token.then_some(&self.token));
        }
        let empty = fields.into_iter();
        let mut empty = empty.filter(|input| input.read(cx).value().is_empty());
        if let Some(input) = empty.next().cloned() {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking.is_some() {
            return;
        }
        let done = match self.step {
            Step::Choose => return,
            Step::Find => self.find(window, cx),
            Step::SignIn(service) => self.connect(service, window, cx),
        };
        self.problem = done.err();
        cx.notify();
    }

    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<(), SharedString> {
        let host = self.host(cx);
        if host.is_empty() {
            return Err("Enter the address of your server.".into());
        }
        let find = cx.background_spawn(async move { rgit_hosting::detect(&host) });
        self.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let found = find.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.asking = None;
                match found {
                    Ok(service) => this.sign_in_to(service, window, cx),
                    Err(problem) => this.problem = Some(problem.to_string().into()),
                }
                cx.notify();
            });
        }));
        Ok(())
    }

    fn connect(
        &mut self,
        service: Service,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        let host = self.host(cx);
        if host.is_empty() {
            return Err("Enter the address of your server.".into());
        }
        let owner = self.owner.read(cx).value().trim().to_owned();
        let organisation = match service {
            Service::Azure => Some(organisation_in(&owner)),
            _ => None,
        };
        if organisation.as_ref().is_some_and(String::is_empty) {
            return Err("Enter the name of the organisation.".into());
        }
        let token = if self.uses_token {
            let token = self.token.read(cx).value().trim().to_owned();
            if service == Service::Bitbucket && !owner.contains('@') {
                return Err("Enter the email of your Atlassian account.".into());
            }
            if token.is_empty() {
                return Err("Paste the token, or create one first.".into());
            }
            Some(match service {
                Service::Bitbucket => format!("{owner}:{token}"),
                _ => token,
            })
        } else {
            None
        };
        let sign_in = SignIn {
            service,
            host,
            organisation,
            token,
        };
        let connecting = hosting::connect(sign_in, cx);
        self.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let result = connecting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.asking = None;
                cx.notify();
                match result {
                    Ok(account) => connected(account, window, cx),
                    Err(problem) => this.problem = Some(problem),
                }
            });
        }));
        Ok(())
    }

    fn render_choice(&self, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let accounts = &session::session(cx).accounts;
        let cards = CARDS.iter().map(|card| {
            let mut mine = accounts.iter().filter(|account| {
                card.service.is_some()
                    && services::name(account.service, &account.host) == card.name
            });
            let note = match (mine.next(), mine.count()) {
                (None, _) => (card.note.into(), colors.muted_foreground),
                (Some(account), 0) => (
                    SharedString::from(format!("Connected as {}", account.name)),
                    colors.link,
                ),
                (Some(_), more) => (
                    format!("{} accounts connected", more + 1).into(),
                    colors.link,
                ),
            };
            let home = Home {
                service: card.service,
                host: card.host.to_owned(),
                organisation: None,
            };
            place(card.name, card.name.into(), note, home, cx)
        });
        let cards: Vec<_> = cards.collect();
        let note = |text: &'static str| {
            div()
                .text_sm()
                .text_color(colors.muted_foreground)
                .child(text)
        };
        v_flex()
            .gap_3()
            .children(self.home.clone().map(|home| {
                let title = match home.service {
                    Some(service) => {
                        let name = services::name(service, &home.host);
                        let is_usual = CARDS.iter().any(|card| card.host == home.host);
                        if is_usual {
                            name.to_owned()
                        } else {
                            format!("{name} on {}", home.host)
                        }
                    }
                    None => home.host.clone(),
                };
                let note = (
                    "The open repository lives there".into(),
                    colors.muted_foreground,
                );
                place("where it lives", title.into(), note, home, cx)
                    .map(|card| controls::lit(card, cx))
            }))
            .child(div().grid().grid_cols(2).gap_2().children(cards))
            .child(note(
                "An account shows pull requests and lists your repositories. Cloning, pulling and \
                 pushing work without one.",
            ))
            .into_any_element()
    }

    fn render_find(&self, cx: &Context<Self>) -> AnyElement {
        v_flex()
            .gap_4()
            .child(self.field("Address of the server", &self.server, cx))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        "RGit asks the server whether it is GitHub Enterprise, GitLab, Gitea or \
                         Forgejo. Nothing about you is sent.",
                    ),
            )
            .into_any_element()
    }

    fn render_sign_in(&self, service: Service, cx: &Context<Self>) -> AnyElement {
        let colors = cx.theme();
        let hint = |text: SharedString| {
            div()
                .text_sm()
                .text_color(colors.muted_foreground)
                .child(text)
        };
        let host = self.host(cx);
        let can_move = !matches!(service, Service::Bitbucket | Service::Azure);
        let ways = [("Git's sign-in", false), ("Access token", true)].map(|(label, value)| {
            let pick: OnPick = Box::new(cx.listener(move |this, _, window, cx| {
                this.uses_token = value;
                this.problem = None;
                this.focus_first(window, cx);
                cx.notify();
            }));
            (label.into(), self.uses_token == value, pick)
        });
        let replaced = session::session(cx).accounts.iter();
        let replaced = replaced
            .filter(|account| account.host == host)
            .map(|account| account.name.clone())
            .next();
        v_flex()
            .gap_3()
            .when(can_move, |form| {
                form.child(self.field("Server", &self.server, cx))
            })
            .children(owner_label(service).map(|label| self.field(label, &self.owner, cx)))
            // Git does not know the email there, and without it nothing is answered.
            .when(service != Service::Bitbucket, |form| {
                form.child(h_flex().child(controls::segments(ways, cx)))
            })
            .map(|form| {
                if self.uses_token {
                    form.child(self.render_token(service, cx))
                } else {
                    form.child(hint(git_hint(service, &host)))
                }
            })
            .children(replaced.map(|name| {
                hint(format!("This replaces the account {name} on this server.").into())
            }))
            .into_any_element()
    }

    /// Where a token comes from, what it has to be allowed to do, and where it goes.
    fn render_token(&self, service: Service, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme();
        let (is_filled, rights) = rights(service);
        let chips = rights.iter().map(|right| {
            div()
                .flex_none()
                .px_1p5()
                .rounded(theme::CHIP_RADIUS)
                .bg(colors.muted)
                .font_family(colors.mono_font_family.clone())
                .text_size(theme::SMALL_TEXT)
                .child(*right)
        });
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .items_start()
                    .gap_3()
                    .child(
                        controls::action("create token")
                            .icon(IconName::ExternalLink)
                            .label("Create a token")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_token_page(service, cx);
                            })),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .text_sm()
                            .text_color(colors.muted_foreground)
                            .child(if is_filled {
                                "The page is filled in already. It needs:"
                            } else {
                                "Tick these rights on the page:"
                            })
                            .child(h_flex().flex_wrap().gap_1().children(chips)),
                    ),
            )
            .child(
                Input::new(&self.token)
                    .h(theme::CONTROL_HEIGHT)
                    .mask_toggle()
                    .disabled(self.asking.is_some()),
            )
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child("Git's credential helper keeps the token. RGit writes it into no file."),
            )
    }

    fn open_token_page(&mut self, service: Service, cx: &mut Context<Self>) {
        let host = self.host(cx);
        let page = if service == Service::Azure {
            let organisation = organisation_in(&self.owner.read(cx).value());
            (!organisation.is_empty())
                .then(|| format!("https://{host}/{organisation}/_usersSettings/tokens"))
        } else {
            service.token_page(&host).filter(|_| !host.is_empty())
        };
        match page {
            Some(page) => cx.open_url(&page),
            None if service == Service::Azure => {
                self.problem = Some("Enter the name of the organisation first.".into());
            }
            None => self.problem = Some("Enter the address of your server first.".into()),
        }
        cx.notify();
    }

    fn field(
        &self,
        label: &'static str,
        input: &Entity<InputState>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(
                Input::new(input)
                    .h(theme::CONTROL_HEIGHT)
                    .disabled(self.asking.is_some()),
            )
    }
}

impl Render for Connect {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.entrance.update(self.step, window, cx);
        let page = match self.step {
            Step::Choose => self.render_choice(cx),
            Step::Find => self.render_find(cx),
            Step::SignIn(service) => self.render_sign_in(service, cx),
        };
        let colors = cx.theme();
        let waits_for_git = matches!(self.step, Step::SignIn(_)) && !self.uses_token;
        let note = match &self.problem {
            Some(problem) => Some((problem.clone(), colors.danger)),
            None if self.asking.is_some() && waits_for_git => Some((
                "Git asks for your sign-in. It may open a window or the browser.".into(),
                colors.muted_foreground,
            )),
            None => None,
        };
        v_flex()
            .h(theme::CONNECT_HEIGHT)
            .child(self.entrance.page(div().flex_1().min_h_0().child(page)))
            // It has its place below, so nothing moves when it comes.
            .children(note.map(|(text, color)| {
                div()
                    .id("connect note")
                    .test_support()
                    .flex_none()
                    .text_sm()
                    .text_color(color)
                    .child(text)
            }))
    }
}

/// A button with a sign, a name and a line below it.
fn place(
    id: &'static str,
    title: SharedString,
    (note, color): (SharedString, gpui_kit::Hsla),
    home: Home,
    cx: &Context<Connect>,
) -> Button {
    let colors = cx.theme();
    let sign = services::sign(
        home.service,
        &home.host,
        theme::SERVICE_ICON,
        colors.foreground,
    );
    controls::action(id)
        .w_full()
        .h(theme::SERVICE_HEIGHT)
        .justify_start()
        .accessibility_label(title.clone())
        .child(
            h_flex()
                .w_full()
                .gap_3()
                .child(sign)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .items_start()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(colors.foreground)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(theme::SMALL_TEXT)
                                .text_color(color)
                                .child(note),
                        ),
                )
                .child(
                    Icon::new(IconName::ChevronRight)
                        .small()
                        .text_color(colors.muted_foreground),
                ),
        )
        .on_click(cx.listener(move |this, _, window, cx| this.choose(&home, window, cx)))
}

fn connected(account: Account, window: &mut Window, cx: &mut Context<Connect>) {
    let place = services::label(&account);
    let note = Notification::success(
        "Its repositories are on the start page, pull requests in the panel on the left.",
    )
    .title(format!("Connected to {place} as {}", account.name));
    if !account.has_token {
        // A token that was given for this server before is not needed any more.
        hosting::disconnect(&account.host, cx);
    }
    session::update(cx, |session| {
        session.accounts.retain(|old| old.host != account.host);
        session.accounts.push(account);
    });
    window.close_dialog(cx);
    window.push_notification(note, cx);
}

fn owner_label(service: Service) -> Option<&'static str> {
    match service {
        Service::Azure => Some("Organisation"),
        Service::Bitbucket => Some("Email of your Atlassian account"),
        _ => None,
    }
}

/// Whether the page to create a token knows them already, and what they are called there.
fn rights(service: Service) -> (bool, &'static [&'static str]) {
    match service {
        Service::GitHub => (true, &["repo"]),
        Service::GitLab => (true, &["api"]),
        Service::Bitbucket => (
            false,
            &[
                "read:user",
                "read:workspace",
                "read:repository",
                "write:repository",
                "read:pullrequest",
                "write:pullrequest",
            ],
        ),
        Service::Azure => (false, &["Code: Read & write", "Build: Read"]),
        Service::Gitea | Service::Forgejo => (
            false,
            &[
                "repository: read and write",
                "issue: read and write",
                "user: read and write",
            ],
        ),
    }
}

fn git_hint(service: Service, host: &str) -> SharedString {
    match service {
        Service::GitHub | Service::Azure => format!(
            "The easiest way: RGit uses the sign-in that Git has for {host}. If there is none yet, \
             its window opens and you sign in once."
        ),
        _ => format!(
            "Works when you have signed in to Git on {host} with a token that may use the API. With \
             a password or a sign-in in the browser, use an access token."
        ),
    }
    .into()
}

/// The server in what was typed, whole address or not.
fn host_in(typed: &str) -> String {
    let typed = typed.trim();
    let bare = typed.split_once("://").map_or(typed, |(_, rest)| rest);
    let host = bare.split('/').next().unwrap_or_default();
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    host.to_ascii_lowercase()
}

/// The organisation in what was typed: its name, or any address on Azure.
fn organisation_in(typed: &str) -> String {
    let typed = typed.trim();
    let bare = typed.split_once("://").map_or(typed, |(_, rest)| rest);
    let bare = bare.rsplit_once('@').map_or(bare, |(_, rest)| rest);
    let bare = bare.strip_prefix("dev.azure.com/").unwrap_or(bare);
    let name = bare.split('/').next().unwrap_or_default();
    name.strip_suffix(".visualstudio.com")
        .unwrap_or(name)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_may_be_typed_as_it_is_in_the_browser() {
        for (typed, host) in [
            ("  ", ""),
            ("git.example.com", "git.example.com"),
            (
                "https://Git.example.com:8443/team/a",
                "git.example.com:8443",
            ),
            ("https://ada@git.example.com/", "git.example.com"),
        ] {
            assert_eq!(host_in(typed), host);
        }
    }

    #[test]
    fn an_organisation_may_be_typed_as_an_address() {
        for typed in [
            " acme ",
            "dev.azure.com/acme",
            "https://dev.azure.com/acme/project/_git/engine",
            "https://acme@dev.azure.com/acme/",
            "https://acme.visualstudio.com/project",
        ] {
            assert_eq!(organisation_in(typed), "acme");
        }
        assert_eq!(organisation_in("  "), "");
    }
}
