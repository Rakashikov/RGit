//! What a merge would stop at, before anybody merges.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _,
        button::ButtonVariants as _, h_flex, v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use rgit_core::{Clash, ObjectId, Operation, Touch};

use crate::{
    actions::{Compare, Perform},
    controls,
    project::Project,
    repository::Repository,
    theme, time,
};

/// A branch that was tried, and the one it would go into.
pub struct Trial {
    pub ours: (ObjectId, SharedString),
    pub theirs: (ObjectId, SharedString),
    pub files: Vec<String>,
}

/// Files on the list. Whoever has more needs another plan than a list.
const LISTED: usize = 100;

struct Clashes {
    trial: Trial,
    /// Who has changed the files. `None` while that is looked for.
    clashes: Option<Vec<Clash>>,
    project: Entity<Project>,
    is_paused: bool,
    _reading: Task<()>,
}

/// "2 files", as it stands in menus and hints.
pub fn files(count: usize) -> String {
    match count {
        1 => "1 file".into(),
        count => format!("{count} files"),
    }
}

/// How an entry of a menu says it.
pub fn told(label: String, count: usize) -> String {
    if count == 0 {
        return label;
    }
    format!("{label} (conflicts in {})", files(count))
}

pub fn open(
    trial: Trial,
    repository: &Entity<Repository>,
    window: &mut Window,
    cx: &mut Context<Project>,
) {
    let title = format!("Merging {} into {}", trial.theirs.1, trial.ours.1);
    let project = cx.entity();
    let repository = repository.read(cx);
    let (ours, theirs) = (trial.ours.0, trial.theirs.0);
    let paths: Vec<_> = trial.files.iter().take(LISTED).cloned().collect();
    let is_paused = repository.progress().is_some();
    let read = repository.read(move |repo| repo.clashes(ours, theirs, &paths), cx);
    let view = cx.new(|cx: &mut Context<Clashes>| Clashes {
        trial,
        clashes: None,
        project,
        is_paused,
        _reading: cx.spawn(async move |this, cx| {
            // The files are known without it.
            let clashes = read.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.clashes = Some(clashes);
                cx.notify();
            });
        }),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .w(theme::WIDE_DIALOG_WIDTH)
            .child(view.clone())
    });
}

impl Clashes {
    /// The last commit of one side that has changed the file. It leads there.
    fn render_touch(
        &self,
        path: &str,
        branch: &SharedString,
        touch: Option<&Touch>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme();
        let row = h_flex()
            .h(theme::file_row_height())
            .px_2()
            .gap_2()
            .text_size(theme::SMALL_TEXT)
            .text_color(colors.muted_foreground)
            .child(
                div()
                    .flex_none()
                    .w(theme::AUTHOR_WIDTH)
                    .truncate()
                    .text_color(colors.foreground)
                    .child(branch.clone()),
            );
        let Some(touch) = touch else {
            // The lines keep their places while they are read.
            return row.into_any_element();
        };
        let (id, project) = (touch.id, self.project.clone());
        row.id(SharedString::from(format!("{path} {branch}")))
            .test_support()
            .rounded(colors.radius)
            .cursor_pointer()
            .hover(|row| row.bg(colors.list_hover))
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                project.update(cx, |project, cx| project.reveal(id, window, cx));
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(touch.summary.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(theme::AUTHOR_WIDTH)
                    .truncate()
                    .child(touch.author.clone()),
            )
            .child(div().flex_none().child(time::ago(touch.time)))
            .into_any_element()
    }

    fn render_file(&self, path: &String, cx: &Context<Self>) -> impl IntoElement + use<> {
        let known = self.clashes.iter().flatten();
        let clash = known.clone().find(|clash| clash.path == *path);
        let sides = [
            (&self.trial.ours.1, clash.and_then(|one| one.ours.as_ref())),
            (
                &self.trial.theirs.1,
                clash.and_then(|one| one.theirs.as_ref()),
            ),
        ];
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        v_flex()
            .py_2()
            .child(
                h_flex()
                    .px_2()
                    .gap_2()
                    .text_sm()
                    .child(
                        Icon::new(IconName::FileDiff)
                            .small()
                            .flex_none()
                            .text_color(cx.theme().warning),
                    )
                    .child(div().flex_none().font_semibold().child(name.to_owned()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(folder.to_owned()),
                    ),
            )
            .children(sides.map(|(branch, touch)| self.render_touch(path, branch, touch, cx)))
    }
}

impl Render for Clashes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Trial {
            ours,
            theirs,
            files: paths,
        } = &self.trial;
        let compare = Compare {
            from: ours.clone(),
            to: theirs.clone(),
        };
        let merge = Perform(Operation::Merge {
            branch: theirs.1.to_string(),
        });
        let act = |action: Box<dyn gpui_kit::Action>| {
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                window.dispatch_action(action.boxed_clone(), cx);
            }
        };
        let more = paths.len().checked_sub(LISTED).filter(|more| *more > 0);
        let note = format!(
            "Both branches have changed the same places in {}. Everything else merges by itself.",
            files(paths.len())
        );
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(note),
            )
            .child(
                v_flex()
                    .id("clashes")
                    .max_h(theme::LIST_HEIGHT)
                    .overflow_y_scroll()
                    .children(
                        paths
                            .iter()
                            .take(LISTED)
                            .map(|path| self.render_file(path, cx)),
                    )
                    .children(more.map(|more| {
                        div()
                            .p_2()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("and {} more", files(more)))
                    })),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        controls::action("compare branches")
                            .label("Compare")
                            .on_click(act(Box::new(compare))),
                    )
                    .when(!self.is_paused, |buttons| {
                        buttons.child(
                            controls::action("merge anyway")
                                .primary()
                                .label("Merge and resolve")
                                .on_click(act(Box::new(merge))),
                        )
                    }),
            )
    }
}
