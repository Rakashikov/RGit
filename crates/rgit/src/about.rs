//! What this program is, and what one needs to report a problem.

use std::time::{Duration, Instant};

use gpui_kit::{
    AppContext as _, ClipboardItem, Context, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Task, Window,
    assets::IconName,
    component::{ActiveTheme as _, StyledExt as _, WindowExt as _, h_flex, v_flex},
    div,
};
use rgit_core::GitCommand;

use crate::{controls, graph, logo::logo, motion, reports, theme, update};

/// How long the sign draws itself.
const DRAWING: Duration = Duration::from_millis(1100);
const VERSION: &str = env!("CARGO_PKG_VERSION");
const SOURCE: &str = env!("CARGO_PKG_REPOSITORY");

struct About {
    opened: Instant,
    git: SharedString,
    is_copied: bool,
    _reading: Task<()>,
}

pub fn open(window: &mut Window, cx: &mut gpui_kit::App) {
    let view = cx.new(About::new);
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("About RGit")
            .w(theme::ABOUT_WIDTH)
            .child(view.clone())
    });
}

impl About {
    fn new(cx: &mut Context<Self>) -> Self {
        let read = cx.background_spawn(async { GitCommand::version() });
        Self {
            opened: Instant::now(),
            git: "…".into(),
            is_copied: false,
            _reading: cx.spawn(async move |this, cx| {
                let version = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.git = version.map_or_else(|_| "Not found".into(), Into::into);
                    cx.notify();
                });
            }),
        }
    }

    fn facts(&self) -> [(&'static str, SharedString); 3] {
        let system = match std::env::consts::OS {
            "windows" => "Windows",
            "macos" => "macOS",
            "linux" => "Linux",
            other => other,
        };
        [
            ("RGit", VERSION.into()),
            ("Git", self.git.clone()),
            (
                "System",
                format!("{system}, {}", std::env::consts::ARCH).into(),
            ),
        ]
    }
}

impl Render for About {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let part = if motion::is_on(cx) {
            motion::part(self.opened.elapsed(), DRAWING)
        } else {
            1.
        };
        if part < 1. {
            window.request_animation_frame();
        }
        let colors = cx.theme();
        let link = |id: &'static str, label: &'static str, url: String| {
            controls::action(id)
                .label(label)
                .on_click(move |_, _, cx| cx.open_url(&url))
        };
        v_flex()
            .gap_4()
            .child(
                h_flex()
                    .relative()
                    .h(theme::ABOUT_STAGE)
                    .justify_center()
                    .overflow_hidden()
                    .rounded(colors.radius)
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.background)
                    .child(graph::backdrop())
                    .child(logo(part, colors.background).size(theme::BIG_LOGO_SIZE)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_xl().font_semibold().child("RGit"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(colors.muted_foreground)
                            .child("A fast Git client built around the branch graph."),
                    ),
            )
            .child(
                v_flex()
                    .text_sm()
                    .children(self.facts().map(|(name, value)| {
                        h_flex()
                            .py_1()
                            .child(
                                div()
                                    .w(theme::LABEL_WIDTH)
                                    .text_color(colors.muted_foreground)
                                    .child(name),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(value))
                    })),
            )
            .child(update::line(window, cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(link("source code", "Source code", SOURCE.into()))
                    .child(
                        controls::action("report a problem")
                            .label("Report a problem")
                            .on_click(|_, window, cx| reports::open(window, cx)),
                    )
                    .child(div().flex_1())
                    .child(
                        controls::icon("copy versions")
                            .icon(if self.is_copied {
                                IconName::Check
                            } else {
                                IconName::Copy
                            })
                            .tooltip("Copy the versions for a report")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let text =
                                    this.facts().map(|(name, value)| format!("{name}: {value}"));
                                cx.write_to_clipboard(ClipboardItem::new_string(text.join("\n")));
                                this.is_copied = true;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(theme::SMALL_TEXT)
                    .text_color(colors.muted_foreground)
                    .child(
                        "Free under the MIT or the Apache 2.0 license. The letters are Geist by \
                         Vercel, under the SIL Open Font License.",
                    ),
            )
    }
}
