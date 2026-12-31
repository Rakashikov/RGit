//! Drives the real window without a screen, on real repositories.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

use std::{
    cell::Cell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use gpui_kit::{
    Action, AnyWindowHandle, App, AppContext as _, Capslock, Entity, Focusable as _, Modifiers,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, PlatformInput, ScrollDelta,
    SharedString, TestAppContext, Window, WindowOptions,
    component::WindowExt as _,
    point, px,
    test::{ClickOptions, TestQueryExt as _, TestWindowExt as _},
};
use rgit::{
    actions::{
        self, Browse, CheckForUpdates, FindInHistory, GoBack, GoToChanges, Highlight,
        HighlightAuthor, NextOfAuthor, OpenSelected, Perform, PushWithTags, Redo, RedoSteps,
        ReportProblem, SelectNext, SelectPrevious, ShowLog, ShowRuns, ToggleExplorer, ToggleFile,
        ToggleSeparateChanges, ToggleSummary, ToggleTerminal, Undo, UndoSteps,
    },
    activity::{Kind, Mark},
    commands::{self, End},
    diff::FileView,
    discussion::About,
    files::{Part, Showing},
    history::Selection,
    motion::Motion,
    project::Project,
    rail::Screen,
    reports::{self, Files},
    repository::{LabelKind, Repository, RepositoryEvent},
    runs::log::Log,
    search::Mode,
    session::{self, Account, EditorChoice},
    stacks::Next,
    summary::Period,
    theme,
    update::{self, State},
    workspace::Workspace,
};
use rgit_core::{
    Change, Choice, Comparison, Editor, GitCommand, ObjectId, Operation, ResetMode, Side,
    WorktreeFrom,
};
use rgit_hosting::{
    Checks, Job, Matter, Place, Remark, Request, Review, Role, Run, RunState, Service, Thread,
    Verdict,
};
use rgit_mcp::{
    Allowed, Assistants, Edits,
    door::{self, Wish},
};

struct Fixture {
    dir: tempfile::TempDir,
    window: AnyWindowHandle,
    view: Entity<Workspace>,
}

fn git<const N: usize>(dir: &Path, args: [&str; N]) -> String {
    let output = GitCommand::new(args).run(dir).unwrap();
    String::from_utf8(output).unwrap().trim().to_owned()
}

fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), ["init", "-b", "main"]);
    git(dir.path(), ["config", "user.name", "Ada"]);
    git(dir.path(), ["config", "user.email", "ada@example.com"]);
    git(dir.path(), ["config", "commit.gpgsign", "false"]);
    for name in ["first", "second"] {
        std::fs::write(dir.path().join(name), name).unwrap();
        git(dir.path(), ["add", "."]);
        git(dir.path(), ["commit", "-m", name]);
    }
    git(dir.path(), ["branch", "side", "HEAD~1"]);
    dir
}

impl Fixture {
    async fn open(dir: tempfile::TempDir, cx: &mut TestAppContext) -> Self {
        Self::open_saving(dir, None, cx).await
    }

    async fn open_saving(
        dir: tempfile::TempDir,
        file: Option<PathBuf>,
        cx: &mut TestAppContext,
    ) -> Self {
        // Reading happens on real threads: the test waits for them instead of failing.
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            actions::init(cx);
            session::init(file, cx);
        });
        let path = dir.path().to_owned();
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Workspace::new([path], window, cx))
                })
            })
            .await
            .unwrap();
        cx.run_until_parked();
        Self { dir, window, view }
    }

    /// Closes the window and starts again, with nothing but the file of the session.
    async fn restart(self, file: &Path, cx: &mut TestAppContext) -> Self {
        let Self { dir, window, view } = self;
        drop(view);
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        cx.update(|cx| session::flush(cx));
        cx.update(|cx| session::init(Some(file.to_owned()), cx));
        let (window, view) = cx
            .update(|cx| {
                let paths = session::session(cx).open.clone();
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| Workspace::new(paths, window, cx))
                })
            })
            .await
            .unwrap();
        cx.run_until_parked();
        Self { dir, window, view }
    }

    fn message(&self, cx: &mut TestAppContext) -> String {
        cx.update(|cx| {
            let files = self.project(cx).files().read(cx);
            files.subject().read(cx).value().to_string()
        })
    }

    fn type_message(&self, text: &str, cx: &mut TestAppContext) {
        self.in_window(cx, |window, cx| {
            let subject = self.project(cx).files().read(cx).subject().clone();
            subject.update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
        });
    }

    /// Acts on a freshly drawn window and waits for everything that follows.
    fn in_window(&self, cx: &mut TestAppContext, act: impl FnOnce(&mut Window, &mut App)) {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            act(window, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn dispatch(&self, action: impl Action, cx: &mut TestAppContext) {
        self.in_window(cx, |window, cx| {
            window.dispatch_action(Box::new(action), cx)
        });
    }

    fn project<'a>(&self, cx: &'a App) -> &'a Project {
        self.view.read(cx).project().unwrap().read(cx)
    }

    fn repository<'a>(&self, cx: &'a App) -> &'a Repository {
        self.project(cx).repository().read(cx)
    }

    fn git<const N: usize>(&self, args: [&str; N]) -> String {
        git(self.dir.path(), args)
    }
}

#[gpui_kit::test]
async fn shows_history_branches_and_uncommitted_changes(cx: &mut TestAppContext) {
    let dir = repository();
    std::fs::write(dir.path().join("new"), "").unwrap();
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| {
        let repository = f.repository(cx);
        assert!(repository.history().is_complete());
        let commit = repository.history().commit(0).unwrap();
        assert_eq!(&*commit.summary, "second");
        assert_eq!(repository.labels(commit.id)[0].kind, LabelKind::Current);
        assert_eq!(repository.status().files.len(), 1);
        assert_eq!(repository.refs().unwrap().branches.len(), 2);
    });
    let selected =
        |cx: &mut TestAppContext| cx.update(|cx| f.project(cx).history().read(cx).selected());
    assert_eq!(selected(cx), Some(Selection::Uncommitted));
    f.dispatch(SelectNext, cx);
    assert!(matches!(
        selected(cx),
        Some(Selection::Commit { row: 0, .. })
    ));
}

#[gpui_kit::test]
async fn an_operation_runs_and_is_undone_and_redone(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    f.dispatch(
        Perform(Operation::Switch {
            branch: "side".into(),
        }),
        cx,
    );
    assert_eq!(f.git(["branch", "--show-current"]), "side");
    cx.update(|cx| {
        let repository = f.repository(cx);
        assert_eq!(repository.refs().unwrap().head.branch(), Some("side"));
        assert_eq!(
            commands::last(repository.path(), cx).unwrap().command,
            "git switch --no-guess side"
        );
    });
    f.dispatch(Undo, cx);
    assert_eq!(f.git(["branch", "--show-current"]), "main");
    f.dispatch(Redo, cx);
    assert_eq!(f.git(["branch", "--show-current"]), "side");
}

fn undoable(f: &Fixture, cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        let steps = f.repository(cx).journal().undoable();
        steps.map(|step| step.title().to_owned()).collect()
    })
}

#[gpui_kit::test]
async fn several_steps_are_undone_at_once_after_a_restart(cx: &mut TestAppContext) {
    let saved = tempfile::tempdir().unwrap();
    let file = saved.path().join("session.json");
    let f = Fixture::open_saving(repository(), Some(file.clone()), cx).await;
    let names = f.git(["for-each-ref"]);
    let at = f.git(["rev-parse", "HEAD"]).parse().unwrap();
    let new = |name: &str| {
        let (name, switch) = (name.to_owned(), false);
        Perform(Operation::CreateBranch { name, at, switch })
    };
    f.dispatch(new("one"), cx);
    f.dispatch(new("two"), cx);
    f.dispatch(new("three"), cx);
    let f = f.restart(&file, cx).await;
    assert_eq!(undoable(&f, cx).len(), 3);
    f.dispatch(UndoSteps(2), cx);
    assert_eq!(
        f.git(["branch", "--list", "one", "two", "three"]).trim(),
        "one"
    );
    f.dispatch(RedoSteps(2), cx);
    assert_eq!(undoable(&f, cx).len(), 3);
    f.dispatch(UndoSteps(3), cx);
    assert_eq!(f.git(["for-each-ref"]), names);
}

#[gpui_kit::test]
async fn the_undo_of_a_push_asks_about_the_server(cx: &mut TestAppContext) {
    let server = tempfile::tempdir().unwrap();
    git(server.path(), ["init", "--bare", "-b", "main"]);
    let dir = repository();
    git(
        dir.path(),
        ["remote", "add", "origin", server.path().to_str().unwrap()],
    );
    git(dir.path(), ["push", "-u", "origin", "main"]);
    let pushed = git(server.path(), ["rev-parse", "main"]);
    let f = Fixture::open(dir, cx).await;
    let id = f.git(["rev-parse", "HEAD"]).parse().unwrap();
    f.dispatch(
        Perform(Operation::CreateBranch {
            name: "one".into(),
            at: id,
            switch: false,
        }),
        cx,
    );
    f.git(["commit", "--allow-empty", "-m", "third"]);
    f.dispatch(actions::Refresh, cx);
    f.dispatch(actions::Push, cx);
    let head = f.git(["rev-parse", "HEAD"]);
    let there = || git(server.path(), ["rev-parse", "main"]);
    assert_eq!(there(), head);

    f.dispatch(Undo, cx);
    assert_eq!(there(), head, "nothing happens before the answer");
    f.in_window(cx, |window, cx| window.click("change", cx));
    assert_eq!(there(), pushed);
    f.dispatch(Redo, cx);
    f.in_window(cx, |window, cx| window.click("change", cx));
    assert_eq!(there(), head);

    f.dispatch(Undo, cx);
    f.in_window(cx, |window, cx| window.click("leave", cx));
    assert_eq!(there(), head);
    assert_eq!(undoable(&f, cx), ["Create one"]);
}

#[gpui_kit::test]
async fn a_destructive_operation_waits_for_an_answer(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    let head = f.git(["rev-parse", "HEAD"]);
    let to = f.git(["rev-parse", "HEAD~1"]).parse().unwrap();
    let reset = Perform(Operation::Reset {
        to,
        mode: ResetMode::Hard,
    });
    // The dialog covers the window until its closing animation has ended.
    let let_it_close = |cx: &mut TestAppContext| {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        f.in_window(cx, |_, _| {});
    };

    // Cancel has the focus, so Enter pressed in a hurry loses nothing.
    f.dispatch(reset.clone(), cx);
    f.in_window(cx, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.press("enter", cx);
        assert!(!window.has_active_dialog(cx));
    });
    assert_eq!(f.git(["rev-parse", "HEAD"]), head);
    let_it_close(cx);

    f.dispatch(reset.clone(), cx);
    f.in_window(cx, |window, cx| window.click("ok", cx));
    assert_eq!(f.git(["rev-parse", "HEAD"]), f.git(["rev-parse", "side"]));
    let_it_close(cx);

    // The button in the toolbar, not the action: this is how a user takes it back.
    f.in_window(cx, |window, cx| window.click("undo", cx));
    assert_eq!(f.git(["rev-parse", "HEAD"]), head);
}

#[gpui_kit::test]
async fn a_branch_is_switched_with_the_mouse(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    f.in_window(cx, |window, cx| window.double_click("Branches:side", cx));
    assert_eq!(f.git(["branch", "--show-current"]), "side");

    f.in_window(cx, |window, cx| window.right_click("Branches:main", cx));
    f.in_window(cx, |window, cx| {
        window.press("down", cx);
        window.press("enter", cx);
    });
    assert_eq!(f.git(["branch", "--show-current"]), "main");
}

#[gpui_kit::test]
async fn a_failure_is_shown_and_changes_nothing(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    f.dispatch(
        Perform(Operation::Switch {
            branch: "missing".into(),
        }),
        cx,
    );
    assert_eq!(f.git(["branch", "--show-current"]), "main");
    cx.update_window(f.window, |_, window, cx| {
        assert_eq!(window.notifications(cx).len(), 1);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn a_plain_folder_gets_an_explanation(cx: &mut TestAppContext) {
    let f = Fixture::open(tempfile::tempdir().unwrap(), cx).await;
    cx.update(|cx| {
        let failure = f.repository(cx).failure().unwrap().clone();
        assert!(failure.contains("not a Git repository"), "{failure}");
    });
}

#[gpui_kit::test]
async fn buttons_work_on_a_page_without_panels(cx: &mut TestAppContext) {
    let f = Fixture::open(tempfile::tempdir().unwrap(), cx).await;
    git(f.dir.path(), ["init", "-b", "main"]);
    f.in_window(cx, |window, cx| window.click("retry", cx));
    cx.update(|cx| {
        let repository = f.repository(cx);
        assert_eq!(repository.failure(), None);
        assert_eq!(repository.refs().unwrap().head.branch(), Some("main"));
    });
}

#[gpui_kit::test]
async fn the_first_commit_is_made_in_the_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), ["init", "-b", "main"]);
    git(dir.path(), ["config", "user.name", "Ada"]);
    git(dir.path(), ["config", "user.email", "ada@example.com"]);
    git(dir.path(), ["config", "commit.gpgsign", "false"]);
    std::fs::write(dir.path().join("new"), "one\n").unwrap();
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| {
        let diff = f.project(cx).diff().read(cx).diff().unwrap();
        assert_eq!(diff.hunks.len(), 1);
    });
    // Without a message the button leads to the field, where typing goes on.
    f.in_window(cx, |window, cx| window.click("commit", cx));
    f.in_window(cx, |window, cx| {
        let subject = f.project(cx).files().read(cx).subject().clone();
        subject.update(cx, |input, cx| input.set_value("first", window, cx));
    });
    f.in_window(cx, |window, cx| window.click("commit", cx));
    assert_eq!(f.git(["log", "--format=%s"]), "first");
    cx.update(|cx| assert!(f.repository(cx).status().is_clean()));
}

/// Two branches that disagree about `first`, in the middle of their merge.
fn disagreement() -> tempfile::TempDir {
    let dir = repository();
    let write = |text: &str| std::fs::write(dir.path().join("first"), text).unwrap();
    write("ours\n");
    git(dir.path(), ["commit", "-am", "ours"]);
    git(dir.path(), ["switch", "side"]);
    write("theirs\n");
    git(dir.path(), ["commit", "-am", "theirs"]);
    git(dir.path(), ["switch", "main"]);
    // Git reports the conflict as a failure.
    assert!(GitCommand::new(["merge", "side"]).run(dir.path()).is_err());
    dir
}

/// The same with a long file, in which `main` has removed the lines that `side` has changed.
fn long_disagreement() -> tempfile::TempDir {
    let dir = repository();
    let write = |middle: &str, last: &str| {
        let lines = |from: usize| (from..from + 60).map(|line| format!("line {line}\n"));
        let (before, after) = (lines(0), lines(60));
        let text: String = before
            .chain([middle.to_owned()])
            .chain(after)
            .chain([last.to_owned()])
            .collect();
        std::fs::write(dir.path().join("first"), text).unwrap();
    };
    write("old\n", "end\n");
    git(dir.path(), ["commit", "-am", "long"]);
    git(dir.path(), ["switch", "side"]);
    git(dir.path(), ["reset", "--hard", "main"]);
    write("new 1\nnew 2\nnew 3\n", "their end\n");
    git(dir.path(), ["commit", "-am", "theirs"]);
    git(dir.path(), ["switch", "main"]);
    write("", "our end\n");
    git(dir.path(), ["commit", "-am", "ours"]);
    assert!(GitCommand::new(["merge", "side"]).run(dir.path()).is_err());
    dir
}

#[gpui_kit::test]
async fn a_conflict_is_shown_in_its_place_in_all_three_texts(cx: &mut TestAppContext) {
    let f = Fixture::open(long_disagreement(), cx).await;
    // A click has to find what it is for where it is, not on its way.
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));
    let choices =
        |cx: &mut TestAppContext| cx.update(|cx| f.project(cx).merge().read(cx).choices().to_vec());
    // The branches stay beside it.
    f.in_window(cx, |window, _| {
        assert!(window.find("branches").bounds().size.width > px(100.));
    });
    let positions =
        |cx: &mut TestAppContext| cx.update(|cx| f.project(cx).merge().read(cx).positions());
    let (above, below) = positions(cx);
    assert!(above > 40., "the conflict has to be in view: {above}");
    // The lower half is not as high, so its first row is another one.
    assert!((above - below).abs() < 12., "{above} and {below}");

    // The wheel over one half moves the other one with it.
    for id in ["two versions", "the result"] {
        let before = positions(cx);
        f.in_window(cx, |window, cx| {
            let up = ScrollDelta::Pixels(point(px(0.), px(100.)));
            window.scroll(id, up, cx);
        });
        let (above, below) = positions(cx);
        assert!(above < before.0 - 2., "{id}: {before:?} to {above}");
        assert!(below < before.1 - 2., "{id}: {before:?} to {below}");
    }

    for (by, is_top) in [(9000., true), (-9000., false)] {
        f.in_window(cx, |window, cx| {
            let far = ScrollDelta::Pixels(point(px(0.), px(by)));
            window.scroll("two versions", far, cx);
        });
        let (above, below) = positions(cx);
        assert_eq!(above < 0.1 && below < 0.1, is_top, "{above} and {below}");
    }
    f.in_window(cx, |window, cx| {
        window.scroll(
            "two versions",
            ScrollDelta::Pixels(point(px(0.), px(9000.))),
            cx,
        )
    });

    // The bar of a conflict takes a version, also the one without lines. Both can be in.
    f.in_window(cx, |window, cx| window.press("1", cx));
    assert_eq!(choices(cx), [Some(Choice::Take(Side::Ours)), None]);
    f.in_window(cx, |window, cx| window.press("down", cx));
    f.in_window(cx, |window, cx| window.press("up", cx));
    f.in_window(cx, |window, cx| window.click("theirs conflict 0", cx));
    assert_eq!(choices(cx)[0], Some(Choice::Both));
    f.in_window(cx, |window, cx| window.click("ours conflict 0", cx));
    assert_eq!(choices(cx)[0], Some(Choice::Take(Side::Theirs)));
    f.in_window(cx, |window, cx| window.click("all theirs", cx));
    assert_eq!(choices(cx), [const { Some(Choice::Take(Side::Theirs)) }; 2]);
}

#[gpui_kit::test]
async fn a_conflict_is_decided_with_one_key(cx: &mut TestAppContext) {
    let f = Fixture::open(disagreement(), cx).await;
    let choices =
        |cx: &mut TestAppContext| cx.update(|cx| f.project(cx).merge().read(cx).choices().to_vec());
    assert_eq!(choices(cx), [None]);
    f.in_window(cx, |window, cx| window.press("2", cx));
    assert_eq!(choices(cx), [Some(Choice::Take(Side::Theirs))]);
    f.in_window(cx, |window, cx| window.press("3", cx));
    assert_eq!(choices(cx), [Some(Choice::Both)]);
    f.in_window(cx, |window, cx| window.click("resolve", cx));
    let text = std::fs::read_to_string(f.dir.path().join("first")).unwrap();
    assert_eq!(text.replace("\r\n", "\n"), "ours\ntheirs\n");
    assert_eq!(f.git(["diff", "--name-only", "--diff-filter=U"]), "");
    cx.update(|cx| assert!(!f.project(cx).merge().read(cx).is_active()));
    // The message is there already.
    f.in_window(cx, |window, cx| window.click("commit", cx));
    assert_eq!(f.git(["log", "-1", "--format=%s"]), "Merge branch 'side'");
    assert_eq!(f.git(["rev-list", "--count", "--merges", "HEAD"]), "1");
}

#[gpui_kit::test]
async fn there_is_a_way_out_of_a_conflict(cx: &mut TestAppContext) {
    let dir = repository();
    let write = |text: &str| std::fs::write(dir.path().join("first"), text).unwrap();
    write("stashed\n");
    git(dir.path(), ["stash"]);
    write("newer\n");
    git(dir.path(), ["commit", "-am", "newer"]);
    let popped = GitCommand::new(["stash", "pop"]).run(dir.path());
    assert!(popped.is_err());
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));
    let is_wide = |cx: &mut TestAppContext| cx.update(|cx| f.project(cx).is_wide(cx));
    assert!(is_wide(cx));
    f.in_window(cx, |window, cx| window.press("escape", cx));
    assert!(!is_wide(cx));
    f.in_window(cx, |window, cx| window.click("merge size", cx));
    assert!(is_wide(cx));
    f.in_window(cx, |window, cx| window.click("merge size", cx));
    assert!(!is_wide(cx));

    f.in_window(cx, |window, cx| window.click("discard file", cx));
    f.in_window(cx, |window, cx| window.click("ok", cx));
    assert_eq!(f.git(["status", "--porcelain"]), "");
}

#[gpui_kit::test]
async fn a_push_goes_where_the_branch_belongs(cx: &mut TestAppContext) {
    let server = tempfile::tempdir().unwrap();
    git(server.path(), ["init", "--bare", "-b", "main"]);
    let dir = repository();
    let url = server.path().to_str().unwrap();
    git(dir.path(), ["remote", "add", "origin", url]);
    git(dir.path(), ["push", "-u", "origin", "main:trunk"]);
    git(dir.path(), ["commit", "--allow-empty", "-m", "third"]);
    git(dir.path(), ["tag", "v1"]);
    let f = Fixture::open(dir, cx).await;
    f.dispatch(PushWithTags, cx);
    let head = f.git(["rev-parse", "HEAD"]);
    assert_eq!(git(server.path(), ["rev-parse", "trunk"]), head);
    assert_eq!(git(server.path(), ["rev-parse", "v1"]), head);
    assert_eq!(git(server.path(), ["branch", "--list", "main"]), "");
}

#[gpui_kit::test]
async fn an_edit_that_changes_no_counts_is_shown(cx: &mut TestAppContext) {
    let dir = repository();
    let file = dir.path().join("first");
    std::fs::write(&file, "one\n").unwrap();
    let f = Fixture::open(dir, cx).await;
    let shown = |cx: &mut TestAppContext| {
        cx.update(|cx| format!("{:?}", f.project(cx).diff().read(cx).diff().unwrap()))
    };
    assert!(shown(cx).contains("one"));
    std::fs::write(&file, "two\n").unwrap();
    let repository = cx.update(|cx| f.project(cx).repository().clone());
    cx.update(|cx| repository.update(cx, |repository, cx| repository.refresh(cx)));
    cx.run_until_parked();
    assert!(shown(cx).contains("two"), "{}", shown(cx));
}

#[gpui_kit::test]
async fn quick_clicks_on_files_are_not_lost(cx: &mut TestAppContext) {
    let dir = repository();
    for name in ["first", "second", "third"] {
        std::fs::write(dir.path().join(name), "new\n").unwrap();
    }
    let f = Fixture::open(dir, cx).await;
    let repository = cx.update(|cx| f.project(cx).repository().clone());
    let stage = |name: &str| Operation::Stage {
        paths: vec![name.into()],
    };
    cx.update(|cx| {
        repository.update(cx, |repository, cx| {
            repository.perform(stage("first"), cx);
            repository.perform(stage("second"), cx);
            repository.perform(
                Operation::Unstage {
                    paths: vec!["first".into()],
                },
                cx,
            );
            assert_eq!(repository.pending("first"), Some(false));
            assert_eq!(repository.pending("second"), Some(true));
        });
    });
    cx.run_until_parked();
    assert_eq!(f.git(["diff", "--cached", "--name-only"]), "second");
    cx.update(|cx| assert!(!repository.read(cx).is_pending()));
}

#[gpui_kit::test]
async fn another_commit_appears_in_one_step(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    let files = cx.update(|cx| f.project(cx).files().clone());
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let _subscription = cx.update(|cx| {
        let seen = seen.clone();
        cx.observe(&files, move |files, cx| {
            let files = files.read(cx);
            let paths: Vec<_> = files.rows().iter().map(|row| row.path.clone()).collect();
            let state = (files.showing().clone(), paths);
            if seen.borrow().last() != Some(&state) {
                seen.borrow_mut().push(state);
            }
        })
    });
    let ids = ["HEAD", "HEAD~1"].map(|name| f.git(["rev-parse", name]).parse().unwrap());
    for id in ids {
        cx.update(|cx| {
            files.update(cx, |files, cx| files.show(Showing::Commit(id), cx));
        });
        cx.run_until_parked();
    }
    // Never the new commit with the files of the old one: that made the layers unfold twice.
    let expected = [(ids[0], "second"), (ids[1], "first")]
        .map(|(id, path)| (Showing::Commit(id), vec![path.to_owned()]));
    assert_eq!(*seen.borrow(), expected);
}

/// Where `git` itself is: a program that every computer with these tests has.
fn git_program() -> PathBuf {
    let name = format!("git{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap();
    let mut programs = std::env::split_paths(&path).map(|folder| folder.join(&name));
    programs.find(|program| program.is_file()).unwrap()
}

/// What the editor was told, as soon as it has written that down.
async fn told(note: &Path, cx: &mut TestAppContext) -> String {
    for _ in 0..200 {
        cx.run_until_parked();
        if let Ok(text) = std::fs::read_to_string(note)
            && text.ends_with('\n')
        {
            return text.lines().last().unwrap().trim().to_owned();
        }
        cx.background_executor.timer(Duration::from_millis(1)).await;
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the editor was not started");
}

#[gpui_kit::test]
async fn a_file_opens_in_the_editor_at_its_line(cx: &mut TestAppContext) {
    let dir = repository();
    let note = tempfile::tempdir().unwrap();
    let note = note.path().join("told");
    // Lines 1 to 9 are committed, then line 7 is changed.
    let text = |seventh: &str| format!("1\n2\n3\n4\n5\n6\n{seventh}\n8\n9\n");
    std::fs::write(dir.path().join("first"), text("7")).unwrap();
    git(dir.path(), ["commit", "-aqm", "lines"]);
    std::fs::write(dir.path().join("first"), text("seven")).unwrap();
    let f = Fixture::open(dir, cx).await;
    // Git plays the editor. It writes into a file what it was given.
    let arguments = format!(
        "config --file \"{}\" editor.told \"{{file}}:{{line}}\"",
        note.display()
    );
    cx.update(|cx| {
        session::update(cx, |session| {
            session.settings.animations = Motion::Off;
            let editor = Editor::new(git_program(), arguments);
            session.settings.editor = EditorChoice::Own(editor);
        });
    });
    cx.run_until_parked();
    f.in_window(cx, |window, cx| {
        window.render_frame(cx);
        // The rows of the diff: its head, three lines around the change, the old, the new, line 8.
        window.click("gutter old 6", cx);
    });
    f.dispatch(actions::OpenInEditor, cx);
    let place = told(&note, cx).await;
    assert!(place.contains("first:8"), "{place}");

    // A file that is gone says so, and nothing is started.
    std::fs::remove_file(&note).unwrap();
    let how = actions::OpenHow::Editor { line: None };
    f.dispatch(actions::OpenFile::new("gone.txt", how), cx);
    cx.run_until_parked();
    f.in_window(cx, |window, cx| {
        assert_eq!(window.notifications(cx).len(), 1)
    });
    assert!(!note.exists());
}

#[gpui_kit::test]
async fn an_accident_is_told_before_the_commit(cx: &mut TestAppContext) {
    let dir = repository();
    std::fs::write(dir.path().join("a.php"), "one();\ntwo();\ndd($user);\n").unwrap();
    git(dir.path(), ["add", "a.php"]);
    std::fs::write(dir.path().join("b.txt"), "b").unwrap();
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| {
        session::update(cx, |session| {
            session.settings.animations = Motion::Off;
        });
    });
    cx.run_until_parked();
    let head = f.git(["rev-parse", "HEAD"]);
    f.type_message("Add a", cx);
    f.dispatch(actions::Commit, cx);
    cx.run_until_parked();

    // Nothing has happened yet. A click leads to the line.
    assert_eq!(f.git(["rev-parse", "HEAD"]), head);
    f.in_window(cx, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.render_frame(cx);
        window.click("doubt Debug a.php:3", cx);
    });
    cx.run_until_parked();
    f.in_window(cx, |window, cx| {
        assert!(!window.has_active_dialog(cx));
        let diff = f.project(cx).diff().read(cx);
        assert_eq!(diff.place(), Some(("a.php", Some(3))));
    });

    // It is only a question.
    f.dispatch(actions::Commit, cx);
    cx.run_until_parked();
    f.in_window(cx, |window, cx| {
        window.render_frame(cx);
        window.click("commit anyway", cx);
    });
    cx.run_until_parked();
    assert_eq!(f.git(["log", "-1", "--format=%s"]), "Add a");
    assert_eq!(f.message(cx), "");

    // Whoever does not want it is not asked.
    std::fs::write(f.dir.path().join("a.php"), "dd(2);\n").unwrap();
    cx.update(|cx| session::update(cx, |session| session.settings.inspects = false));
    f.dispatch(actions::Refresh, cx);
    cx.run_until_parked();
    f.type_message("Again", cx);
    f.dispatch(actions::Commit, cx);
    cx.run_until_parked();
    assert_eq!(f.git(["log", "-1", "--format=%s"]), "Again");
}

#[gpui_kit::test]
async fn a_lost_commit_is_found_and_brought_back(cx: &mut TestAppContext) {
    let dir = repository();
    std::fs::write(dir.path().join("first"), "work\n").unwrap();
    git(dir.path(), ["commit", "-qam", "A day of work"]);
    let id = git(dir.path(), ["rev-parse", "HEAD"]);
    git(dir.path(), ["reset", "-q", "--hard", "HEAD~1"]);
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| {
        session::update(cx, |session| session.settings.animations = Motion::Off);
    });
    f.dispatch(actions::FindLost, cx);
    cx.run_until_parked();
    let row = SharedString::from(format!("lost {id}"));
    f.in_window(cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(row.clone()).is_some());
        window.click("bring back", cx);
    });
    cx.run_until_parked();
    f.in_window(cx, |window, cx| {
        window.render_frame(cx);
        window.input("day", cx);
        window.click("submit", cx);
    });
    cx.run_until_parked();
    assert_eq!(f.git(["rev-parse", "day"]), id);
    // It has a name now, so it leaves the list.
    f.in_window(cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(row.clone()).is_none());
        window.close_dialog(cx);
    });
    f.dispatch(Undo, cx);
    cx.run_until_parked();
    assert_eq!(f.git(["branch", "--list", "day"]), "");
}

#[gpui_kit::test]
async fn both_halves_of_a_split_diff_keep_their_place(cx: &mut TestAppContext) {
    let dir = repository();
    let long = "a long line ".repeat(9);
    std::fs::write(dir.path().join("first"), format!("first\n{long}\nshort\n")).unwrap();
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| {
        session::update(cx, |session| {
            session.settings.split_diff = true;
            // Lines come in from the side, one after the other.
            session.settings.animations = Motion::Off;
        });
    });
    f.in_window(cx, |window, cx| {
        window.render_frame(cx);
        let halves = [1, 2, 3].map(|row| {
            let gutter = gpui_kit::SharedString::from(format!("gutter new {row}"));
            window.find(gutter).bounds().left()
        });
        assert_eq!(halves, [halves[0]; 3]);
    });
}

#[gpui_kit::test]
async fn both_halves_of_a_split_diff_scroll_together(cx: &mut TestAppContext) {
    let dir = repository();
    let line = |word: &str| format!("{}\n", word.repeat(80));
    std::fs::write(dir.path().join("first"), line("a long line ")).unwrap();
    git(dir.path(), ["commit", "-am", "long"]);
    std::fs::write(dir.path().join("first"), line("another one ")).unwrap();
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| {
        session::update(cx, |session| {
            session.settings.split_diff = true;
            session.settings.animations = Motion::Off;
        });
    });
    let places = |window: &Window| {
        ["code old 1", "code new 1", "gutter old 1", "gutter new 1"]
            .map(|id| window.find(id).bounds().left())
    };
    f.in_window(cx, |window, cx| {
        window.render_frame(cx);
        let before = places(window);
        let mut scroll = |by: f32| {
            let delta = ScrollDelta::Pixels(point(px(by), px(0.)));
            window.scroll("code", delta, cx);
            window.render_frame(cx);
            places(window)
        };
        let after = scroll(-120.);
        assert_eq!(before[0] - after[0], px(120.));
        assert_eq!(before[1] - after[1], px(120.));
        assert_eq!(before[2..], after[2..], "line numbers stay");
        // Not further than the text goes, and back to its start.
        assert_eq!(scroll(-90_000.), scroll(-50.));
        assert_eq!(scroll(90_000.), before);
    });
}

#[gpui_kit::test]
async fn the_view_of_a_file_is_kept_for_the_next_one(cx: &mut TestAppContext) {
    let dir = repository();
    for name in ["first", "second", "unknown"] {
        std::fs::write(dir.path().join(name), "new\n").unwrap();
    }
    let f = Fixture::open(dir, cx).await;
    let files = cx.update(|cx| f.project(cx).files().clone());
    let view_of = |path: &str, cx: &mut TestAppContext| {
        cx.update(|cx| files.update(cx, |files, cx| files.select_path(path, cx)));
        cx.run_until_parked();
        cx.update(|cx| f.project(cx).diff().read(cx).view())
    };
    assert_eq!(view_of("first", cx), FileView::Diff);
    f.dispatch(actions::ShowBlame, cx);
    assert_eq!(view_of("second", cx), FileView::Blame);
    // A new file has no authors. That does not change what was chosen.
    assert_eq!(view_of("unknown", cx), FileView::Diff);
    assert_eq!(view_of("first", cx), FileView::Blame);
    cx.update(|cx| assert_eq!(session::settings(cx).file_view, FileView::Blame));
}

#[gpui_kit::test]
async fn a_stash_joins_the_history_and_leaves_it(cx: &mut TestAppContext) {
    let dir = repository();
    std::fs::write(dir.path().join("first"), "changed").unwrap();
    let f = Fixture::open(dir, cx).await;
    let message = "Half done".to_owned();
    f.dispatch(Perform(Operation::Stash { message }), cx);
    let id = cx.update(|cx| {
        let repository = f.repository(cx);
        let stash = repository.stashes()[0].clone();
        assert_eq!(repository.history().len(), 3);
        assert!(repository.history().row_of(stash.id).is_some());
        assert_eq!(repository.labels(stash.id)[0].kind, LabelKind::Stash);
        stash.id
    });
    let pop = Operation::ApplyStash {
        index: 0,
        id,
        drop: true,
    };
    f.dispatch(Perform(pop), cx);
    cx.update(|cx| assert_eq!(f.repository(cx).history().len(), 2));
}

/// A window on three changed files, with the changes on their own page.
async fn on_changes(cx: &mut TestAppContext) -> Fixture {
    let dir = repository();
    for name in ["first", "second", "third"] {
        std::fs::write(dir.path().join(name), "new\n").unwrap();
    }
    let f = Fixture::open(dir, cx).await;
    f.dispatch(ToggleSeparateChanges, cx);
    f.dispatch(GoToChanges, cx);
    f
}

/// The part and the file that are selected, and how many files each part has.
fn parts(f: &Fixture, cx: &mut TestAppContext) -> (Option<Part>, Option<String>, usize, usize) {
    cx.update(|cx| {
        let files = f.project(cx).files().read(cx);
        (
            files.selected_part(),
            files.selected().map(ToOwned::to_owned),
            files.listed(Part::Unstaged).len(),
            files.listed(Part::Staged).len(),
        )
    })
}

#[gpui_kit::test]
async fn changes_have_a_page_of_their_own(cx: &mut TestAppContext) {
    let f = on_changes(cx).await;
    let is_on_changes =
        |f: &Fixture, cx: &mut TestAppContext| cx.update(|cx| f.project(cx).is_on_changes(cx));
    assert!(is_on_changes(&f, cx));
    // The keys work although the history, which had the focus, has gone.
    f.in_window(cx, |_, _| ());
    f.dispatch(SelectNext, cx);
    assert_eq!(parts(&f, cx).1.as_deref(), Some("second"));

    f.in_window(cx, |window, cx| window.click("all commits", cx));
    assert!(!is_on_changes(&f, cx));
    f.in_window(cx, |_, _| ());
    // The arrow keys belong to the graph again, and do not turn the page.
    let row = |f: &Fixture, cx: &mut TestAppContext| {
        cx.update(|cx| match f.project(cx).history().read(cx).selected() {
            Some(Selection::Commit { row, .. }) => Some(row),
            _ => None,
        })
    };
    f.dispatch(SelectNext, cx);
    assert_eq!(row(&f, cx), Some(1));
    for _ in 0..3 {
        f.dispatch(SelectPrevious, cx);
    }
    assert_eq!(row(&f, cx), Some(0));
    assert!(!is_on_changes(&f, cx));
    f.in_window(cx, |window, cx| window.click("local changes", cx));
    assert!(is_on_changes(&f, cx));

    f.dispatch(FindInHistory, cx);
    assert!(!is_on_changes(&f, cx));
    f.in_window(cx, |window, cx| {
        let filter = f.project(cx).history().read(cx).filter().clone();
        assert!(gpui_kit::Focusable::focus_handle(&filter, cx).is_focused(window));
    });

    f.dispatch(GoToChanges, cx);
    f.dispatch(ToggleSeparateChanges, cx);
    assert!(!is_on_changes(&f, cx));
}

/// The selected files, in the order of their names.
fn marked(f: &Fixture, cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        let files = f.project(cx).files().read(cx);
        let rows = files.rows().iter().map(|row| row.path.clone());
        rows.filter(|path| files.is_marked(path)).collect()
    })
}

#[gpui_kit::test]
async fn several_files_are_staged_at_once(cx: &mut TestAppContext) {
    let f = on_changes(cx).await;
    let staged = |f: &Fixture| f.git(["diff", "--cached", "--name-only"]);
    let (shift, ctrl) = (Modifiers::shift(), Modifiers::control());
    let click = |id: &'static str, keys: Modifiers, cx: &mut TestAppContext| {
        f.in_window(cx, |window, cx| window.click_with_modifiers(id, keys, cx));
    };
    click("unstaged first", Modifiers::default(), cx);
    click("unstaged third", shift, cx);
    assert_eq!(marked(&f, cx), ["first", "second", "third"]);
    // The selection still begins where it began.
    click("unstaged second", shift, cx);
    assert_eq!(marked(&f, cx), ["first", "second"]);
    f.in_window(cx, |window, cx| window.press("space", cx));
    assert_eq!(staged(&f), "first\nsecond");
    assert_eq!(marked(&f, cx), ["third"]);

    click("staged first", Modifiers::default(), cx);
    click("staged second", ctrl, cx);
    assert_eq!(marked(&f, cx), ["first", "second"]);
    click("staged second", ctrl, cx);
    assert_eq!(marked(&f, cx), ["first"]);
    f.in_window(cx, |window, cx| window.press("shift-down", cx));
    assert_eq!(marked(&f, cx), ["first", "second"]);
    // The button beside one of them is for all of them.
    click("Unstage second", Modifiers::default(), cx);
    assert_eq!(staged(&f), "");

    // The button above the list is for the selection, and with Shift for the whole list.
    click("unstaged second", Modifiers::default(), cx);
    click("stage", Modifiers::default(), cx);
    assert_eq!(staged(&f), "second");
    click("stage", shift, cx);
    assert_eq!(staged(&f), "first\nsecond\nthird");
    f.in_window(cx, |window, cx| window.press("shift-space", cx));
    assert_eq!(staged(&f), "");
    f.in_window(cx, |window, cx| window.press("ctrl-a", cx));
    assert_eq!(marked(&f, cx), ["first", "second", "third"]);
    click("unstaged second", Modifiers::default(), cx);
    assert_eq!(marked(&f, cx), ["second"]);
}

/// Three files in two folders, and one beside them.
fn write_in_folders(dir: &Path) {
    for path in ["src/app/a", "src/app/b", "src/web/c", "zero"] {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "new\n").unwrap();
    }
}

#[gpui_kit::test]
async fn local_changes_stand_in_their_folders(cx: &mut TestAppContext) {
    let dir = repository();
    write_in_folders(dir.path());
    let f = Fixture::open(dir, cx).await;
    // Rows that are still coming in cannot be clicked.
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));
    f.dispatch(ToggleSeparateChanges, cx);
    f.dispatch(GoToChanges, cx);
    let staged = |f: &Fixture| f.git(["diff", "--cached", "--name-only"]);
    let has = |id: &'static str, cx: &mut TestAppContext| {
        let mut has = false;
        f.in_window(cx, |window, _| has = window.try_find(id).is_some());
        has
    };
    assert!(!has("unstaged src/", cx));
    f.in_window(cx, |window, cx| window.click("folders", cx));
    for id in ["unstaged src/", "unstaged src/app/", "unstaged src/app/a"] {
        assert!(has(id, cx), "{id}");
    }

    // A closed folder keeps its files, and the arrow keys go past them.
    f.in_window(cx, |window, cx| window.click("unstaged src/web/c", cx));
    f.in_window(cx, |window, cx| window.click("unstaged src/app/", cx));
    assert!(!has("unstaged src/app/a", cx));
    f.dispatch(SelectPrevious, cx);
    assert_eq!(parts(&f, cx).1.as_deref(), Some("src/web/c"));
    f.dispatch(SelectNext, cx);
    assert_eq!(parts(&f, cx).1.as_deref(), Some("zero"));

    // The button of a folder is for everything in it, seen or not.
    f.in_window(cx, |window, cx| window.click("Stage src/app/", cx));
    assert_eq!(staged(&f), "src/app/a\nsrc/app/b");
    assert!(has("staged src/app/a", cx) && !has("unstaged src/app/", cx));
    f.in_window(cx, |window, cx| window.click("Unstage src/app/", cx));
    assert_eq!(staged(&f), "");
    // It is still closed, but only in this list.
    assert!(has("unstaged src/app/", cx) && !has("unstaged src/app/a", cx));

    // Ctrl + click takes the whole folder into the selection.
    let ctrl = Modifiers::control();
    f.in_window(cx, |window, cx| window.click("unstaged zero", cx));
    f.in_window(cx, |window, cx| {
        window.click_with_modifiers("unstaged src/app/", ctrl, cx);
    });
    assert_eq!(marked(&f, cx), ["src/app/a", "src/app/b", "zero"]);

    // The keys close and open what is around the selected file.
    f.in_window(cx, |window, cx| window.click("unstaged src/web/c", cx));
    f.in_window(cx, |window, cx| window.press("left", cx));
    assert!(has("unstaged src/web/", cx) && !has("unstaged src/web/c", cx));
    f.in_window(cx, |window, cx| window.press("left", cx));
    assert!(!has("unstaged src/web/", cx));
    f.in_window(cx, |window, cx| window.press("right", cx));
    f.in_window(cx, |window, cx| window.press("right", cx));
    assert!(has("unstaged src/web/c", cx));

    // Back in the list the same file is selected.
    f.in_window(cx, |window, cx| window.press("t", cx));
    assert!(!has("unstaged src/", cx));
    assert_eq!(parts(&f, cx).1.as_deref(), Some("src/web/c"));
}

#[gpui_kit::test]
async fn a_closed_folder_stays_closed_after_a_restart(cx: &mut TestAppContext) {
    let place = tempfile::tempdir().unwrap();
    let file = place.path().join("session.json");
    let dir = repository();
    write_in_folders(dir.path());
    let f = Fixture::open_saving(dir, Some(file.clone()), cx).await;
    // Rows that are still coming in cannot be clicked.
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));
    f.dispatch(ToggleSeparateChanges, cx);
    f.dispatch(GoToChanges, cx);
    f.dispatch(actions::ToggleFolders, cx);
    f.in_window(cx, |window, cx| window.click("unstaged zero", cx));
    f.in_window(cx, |window, cx| window.click("unstaged src/app/", cx));
    let f = f.restart(&file, cx).await;
    f.in_window(cx, |window, _| {
        assert!(window.try_find("unstaged src/app/").is_some());
        assert!(window.try_find("unstaged src/app/a").is_none());
        assert!(window.try_find("unstaged src/web/c").is_some());
    });
}

#[gpui_kit::test]
async fn files_of_a_commit_stand_in_their_folders(cx: &mut TestAppContext) {
    let dir = repository();
    write_in_folders(dir.path());
    git(dir.path(), ["add", "."]);
    git(dir.path(), ["commit", "-m", "folders"]);
    std::fs::write(dir.path().join("src/app/a"), "newer\n").unwrap();
    std::fs::write(dir.path().join("src/web/c"), "newer\n").unwrap();
    let f = Fixture::open(dir, cx).await;
    // Rows that are still coming in cannot be clicked.
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));
    cx.update(|cx| session::update(cx, |session| session.settings.files_in_folders = true));
    let show = |showing: Showing, cx: &mut TestAppContext| {
        let files = cx.update(|cx| f.project(cx).files().clone());
        cx.update(|cx| files.update(cx, |files, cx| files.show(showing, cx)));
        cx.run_until_parked();
    };
    let has = |id: &'static str, cx: &mut TestAppContext| {
        let mut has = false;
        f.in_window(cx, |window, _| has = window.try_find(id).is_some());
        has
    };
    let last = f.git(["rev-parse", "HEAD"]).parse().unwrap();
    show(Showing::Commit(last), cx);
    cx.update(|cx| {
        let files = f.project(cx).files().read(cx);
        let paths: Vec<_> = files.rows().iter().map(|row| &*row.path).collect();
        assert_eq!(paths, ["src/app/a", "src/app/b", "src/web/c", "zero"]);
        assert_eq!(files.selected(), Some("src/app/a"));
    });
    f.in_window(cx, |window, cx| window.click("src/", cx));
    assert!(has("src/", cx) && !has("src/app/", cx));
    // Whoever is led to a file sees it.
    let files = cx.update(|cx| f.project(cx).files().clone());
    cx.update(|cx| files.update(cx, |files, cx| files.select_path("src/web/c", cx)));
    assert!(has("src/web/c", cx));

    // The box of a folder is for all its files.
    cx.update(|cx| session::update(cx, |session| session.settings.separate_changes = false));
    show(Showing::Working, cx);
    f.in_window(cx, |window, cx| window.click("src/app/", cx));
    assert!(!has("src/app/a", cx));
    f.in_window(cx, |window, cx| window.click("stage src/", cx));
    let staged = || f.git(["diff", "--cached", "--name-only"]);
    assert_eq!(staged(), "src/app/a\nsrc/web/c");
    // What was closed there is closed again after a look at a commit.
    show(Showing::Commit(last), cx);
    assert!(has("src/app/a", cx));
    show(Showing::Working, cx);
    assert!(has("src/app/", cx) && !has("src/app/a", cx));
    f.in_window(cx, |window, cx| window.click("stage src/", cx));
    assert_eq!(staged(), "");
}

#[gpui_kit::test]
async fn shift_commits_and_pushes(cx: &mut TestAppContext) {
    let f = on_changes(cx).await;
    let server = tempfile::tempdir().unwrap();
    git(server.path(), ["init", "--bare", "-b", "main"]);
    f.git(["remote", "add", "origin", server.path().to_str().unwrap()]);
    f.git(["push", "-u", "origin", "HEAD"]);
    f.dispatch(actions::Refresh, cx);
    let subject = cx.update(|cx| f.project(cx).files().read(cx).subject().clone());
    f.in_window(cx, |window, cx| {
        subject.update(cx, |subject, cx| subject.set_value("sent", window, cx));
    });
    f.in_window(cx, |window, cx| {
        window.click_with_modifiers("commit", Modifiers::shift(), cx);
    });
    assert_eq!(f.git(["log", "-1", "--format=%s", "@{upstream}"]), "sent");
}

#[gpui_kit::test]
async fn files_move_between_unstaged_and_staged(cx: &mut TestAppContext) {
    let f = on_changes(cx).await;
    let unstaged = Some(Part::Unstaged);
    assert_eq!(parts(&f, cx), (unstaged, Some("first".into()), 3, 0));
    f.in_window(cx, |_, _| ());
    // The next file takes its turn, so the same key stages one after another.
    f.dispatch(ToggleFile, cx);
    assert_eq!(parts(&f, cx), (unstaged, Some("second".into()), 2, 1));
    f.in_window(cx, |window, cx| window.click("Stage second", cx));
    assert_eq!(parts(&f, cx), (unstaged, Some("third".into()), 1, 2));
    assert_eq!(f.git(["diff", "--cached", "--name-only"]), "first\nsecond");
    f.in_window(cx, |window, cx| window.click("Unstage first", cx));
    assert_eq!(f.git(["diff", "--cached", "--name-only"]), "second");
    // Changed again after it was staged: it stands in both parts.
    std::fs::write(f.dir.path().join("second"), "newer\n").unwrap();
    f.dispatch(actions::Refresh, cx);
    let (_, _, left, right) = parts(&f, cx);
    assert_eq!((left, right), (3, 1));

    let subject = cx.update(|cx| f.project(cx).files().read(cx).subject().clone());
    f.in_window(cx, |window, cx| {
        subject.update(cx, |subject, cx| subject.set_value("third", window, cx));
    });
    f.in_window(cx, |window, cx| window.click("commit", cx));
    assert_eq!(f.git(["log", "-1", "--format=%s"]), "third");
    assert_eq!(f.git(["show", "HEAD:second"]), "new");
    let (_, _, left, right) = parts(&f, cx);
    assert_eq!((left, right), (3, 0));
}

#[gpui_kit::test]
async fn the_look_changes_at_once_and_can_be_reset(cx: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme as _;

    let f = Fixture::open(repository(), cx).await;
    let usual = cx.update(|cx| (cx.theme().primary, theme::row_height()));
    f.dispatch(actions::ShowSettings, cx);
    f.in_window(cx, |window, cx| window.click("Appearance", cx));
    f.in_window(cx, |window, cx| window.click("accent Violet", cx));
    f.in_window(cx, |window, cx| window.click("Compact", cx));
    cx.update(|cx| {
        assert_eq!(cx.theme().primary, theme::Accent::Violet.color());
        assert_eq!(theme::branch(0), theme::Accent::Violet.color());
        assert!(theme::row_height() < usual.1);
        // Settings of an older version know nothing of a look: they are read all the same.
        let old = serde_json::from_str::<session::Settings>(r#"{"motion":false}"#).unwrap();
        assert!(old.animations == Motion::Off && old.look == theme::Look::default());
        for (stored, level) in [
            (r#"{"motion":true}"#, Motion::default()),
            (r#"{"animations":"Wild"}"#, Motion::Wild),
            // A newer version may know more of them.
            (r#"{"animations":"Cosmic"}"#, Motion::default()),
        ] {
            let read = serde_json::from_str::<session::Settings>(stored).unwrap();
            assert_eq!(read.animations, level);
        }
        session::update(cx, |session| session.settings.look = theme::Look::default());
        assert_eq!((cx.theme().primary, theme::row_height()), usual);
    });
}

#[gpui_kit::test]
async fn the_wildest_animations_are_never_in_the_way(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    f.dispatch(actions::ShowSettings, cx);
    f.in_window(cx, |window, cx| window.click("Appearance", cx));
    f.in_window(cx, |window, cx| window.click("Wild", cx));
    cx.update(|cx| assert_eq!(session::settings(cx).animations, Motion::Wild));
    // The light of the choice is over the dialog now, and the next click goes through it.
    f.in_window(cx, |window, cx| window.click("Subtle", cx));
    cx.update(|cx| assert_eq!(session::settings(cx).animations, Motion::Subtle));
    f.in_window(cx, |window, cx| window.click("Wild", cx));
    f.in_window(cx, |window, cx| window.press("escape", cx));

    let place = |cx: &mut TestAppContext| {
        let mut place = None;
        f.in_window(cx, |window, _| {
            place = Some(window.find("branches").bounds())
        });
        place.unwrap()
    };
    let before = place(cx);
    std::fs::write(f.dir.path().join("new"), "").unwrap();
    f.dispatch(actions::Refresh, cx);
    let paths = vec!["new".into()];
    f.dispatch(Perform(Operation::Stage { paths }), cx);
    let commit = Operation::Commit {
        message: "new".into(),
        amend: false,
        all: false,
    };
    f.dispatch(Perform(commit), cx);
    assert_eq!(f.git(["log", "-1", "--format=%s"]), "new");
    assert_eq!(place(cx), before);
}

/// A release 9.0.0 on a small server, for a program in `dir`.
fn release(dir: &Path) -> rgit_update::Updater {
    use std::io::{BufRead as _, BufReader, Write as _};
    let secret = rgit_update::secret_key().unwrap();
    let version = rgit_update::Version::new(9, 0, 0);
    let note = rgit_update::Note::new(version, "rgit-x64.exe", b"new");
    let note = rgit_update::sign(&note, &secret).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            let is_note = first.contains(rgit_update::NOTE);
            let body = if is_note { note.as_slice() } else { b"new" };
            let length = body.len();
            let head =
                format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
            let stream = reader.get_mut();
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(body).unwrap();
        }
    });
    let exe = dir.join("rgit.exe");
    std::fs::write(&exe, "old").unwrap();
    let text = rgit_update::public_key(&secret).unwrap();
    let key = (0..text.len()).step_by(2);
    let key = key.map(|ix| u8::from_str_radix(&text[ix..ix + 2], 16).unwrap());
    let old = rgit_update::Version::new(0, 1, 0);
    rgit_update::Updater::at(base, key.collect(), exe, old)
}

#[gpui_kit::test]
async fn a_new_version_waits_until_the_user_has_time(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    let folder = tempfile::tempdir().unwrap();
    let updater = release(folder.path());
    // Nothing is looked for when the user does not want it.
    cx.update(|cx| {
        session::update(cx, |session| session.settings.updates = false);
        update::init(Some(updater), cx);
    });
    cx.run_until_parked();
    cx.update(|cx| assert!(matches!(update::state(cx), Some(State::Idle))));

    f.dispatch(CheckForUpdates, cx);
    cx.update(|cx| {
        let Some(State::Ready(ready)) = update::state(cx) else {
            panic!("the update is not ready");
        };
        assert_eq!(ready.version().to_string(), "9.0.0");
    });
    f.in_window(cx, |window, cx| window.close_dialog(cx));

    // A message that was begun waits for the new version.
    let subject = cx.update(|cx| f.project(cx).files().read(cx).subject().clone());
    f.in_window(cx, |window, cx| {
        subject.update(cx, |subject, cx| subject.set_value("half a", window, cx));
    });
    f.in_window(cx, |window, cx| window.click("restart to update", cx));
    let exe = folder.path().join("rgit.exe");
    assert_ne!(std::fs::read_to_string(&exe).unwrap(), "old");
    cx.update(|cx| assert_eq!(session::session(cx).projects[0].subject, "half a"));
}

#[gpui_kit::test]
async fn another_tab_is_there_at_once_and_has_the_same_panels(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    let other = repository();
    // The second one is read behind the first.
    f.in_window(cx, |window, cx| {
        let open = actions::OpenPath(other.path().to_owned());
        window.dispatch_action(Box::new(open), cx);
        window.dispatch_action(Box::new(actions::NextTab), cx);
    });
    let width = |window: &Window| window.find("branches").bounds().size.width;
    f.dispatch(actions::NextTab, cx);
    f.in_window(cx, |window, cx| {
        assert_eq!(f.project(cx).repository().read(cx).path(), other.path());
        let (before, edge) = (width(window), window.find("branches").bounds());
        let from = point(edge.right(), edge.center().y);
        window.drag(from, point(from.x + px(60.), from.y), cx);
        window.render_frame(cx);
        assert!(width(window) > before + px(40.), "the border did not move");
    });
    let mut widths = Vec::new();
    for _ in 0..2 {
        f.in_window(cx, |window, _| widths.push(width(window)));
        f.dispatch(actions::NextTab, cx);
    }
    assert_eq!(widths[0], widths[1]);
}

/// Drags the border at the right of the branches, left of the code, and below the history.
fn drag_borders(window: &mut Window, cx: &mut App) {
    window.render_frame(cx);
    let at = window.find("branches").bounds();
    let from = point(at.right(), at.center().y);
    window.drag(from, point(from.x + px(60.), from.y), cx);
    window.render_frame(cx);
    let at = window.find("code").bounds();
    let from = point(at.left(), at.center().y);
    window.drag(from, point(from.x + px(50.), from.y), cx);
    window.render_frame(cx);
    // The header of the files begins at the border.
    let at = window.find("folders").bounds().center();
    let from = point(at.x, at.y - theme::HEADER_HEIGHT / 2.);
    window.drag(from, point(from.x, from.y - px(40.)), cx);
}

#[gpui_kit::test]
async fn panels_keep_the_size_they_were_given(cx: &mut TestAppContext) {
    let place = tempfile::tempdir().unwrap();
    let file = place.path().join("session.json");
    let f = Fixture::open_saving(repository(), Some(file.clone()), cx).await;
    let sizes = |f: &Fixture, cx: &mut TestAppContext| {
        // The new room is known after one picture, and used in the next.
        for _ in 0..4 {
            f.in_window(cx, |_, _| {});
        }
        let mut sizes = Vec::new();
        f.in_window(cx, |window, _| {
            let branches = window.find("branches").bounds();
            let code = window.find("code").bounds();
            sizes = vec![
                branches.size.width,
                code.left() - branches.right(),
                code.top(),
            ];
        });
        sizes
    };
    let mut room = gpui_kit::Size::default();
    f.in_window(cx, |window, _| room = window.viewport_size());
    let before = sizes(&f, cx);
    f.in_window(cx, drag_borders);
    let chosen = sizes(&f, cx);
    assert!(chosen[0] > before[0] + px(40.), "{before:?} {chosen:?}");
    assert!(chosen[1] > before[1] + px(30.), "{before:?} {chosen:?}");
    assert!(chosen[2] < before[2] - px(20.), "{before:?} {chosen:?}");

    // A bigger window, and one that is too small, change nothing about it.
    for (width, height) in [(2400., 1500.), (560., 420.)] {
        cx.simulate_window_resize(f.window, gpui_kit::size(px(width), px(height)));
        let now = sizes(&f, cx);
        if width > 2000. {
            assert_eq!(now[..2], chosen[..2]);
        } else {
            assert!(now[0] + now[1] < px(width), "the code has no room: {now:?}");
        }
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(3));
        cx.run_until_parked();
    }
    cx.simulate_window_resize(f.window, room);
    let near = |now: &[gpui_kit::Pixels]| {
        now.iter()
            .zip(&chosen)
            .all(|(now, chosen)| (*now - *chosen).abs() < px(1.5))
    };
    let now = sizes(&f, cx);
    assert!(near(&now), "{now:?} instead of {chosen:?}");

    let f = f.restart(&file, cx).await;
    cx.simulate_window_resize(f.window, room);
    let now = sizes(&f, cx);
    assert!(near(&now), "{now:?} instead of {chosen:?}");
}

#[gpui_kit::test]
async fn a_closed_tab_comes_back_as_it_was(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    f.type_message("half a", cx);
    f.dispatch(actions::CloseTab, cx);
    cx.update(|cx| assert!(f.view.read(cx).is_empty()));
    f.dispatch(actions::ReopenTab, cx);
    assert_eq!(f.message(cx), "half a");
}

#[gpui_kit::test]
async fn everything_is_there_again_after_a_restart(cx: &mut TestAppContext) {
    let place = tempfile::tempdir().unwrap();
    let file = place.path().join("session.json");
    let f = Fixture::open_saving(repository(), Some(file.clone()), cx).await;
    let commit = f.git(["rev-parse", "HEAD~1"]).parse().unwrap();
    f.type_message("half a", cx);
    f.dispatch(actions::ShowOnly(actions::Scope::Current), cx);
    f.in_window(cx, |window, cx| {
        let history = f.project(cx).history().clone();
        history.update(cx, |history, cx| history.reveal(commit, window, cx));
    });
    let width = |window: &Window| window.find("branches").bounds().size.width;
    let mut wide = px(0.);
    f.in_window(cx, |window, cx| {
        let edge = window.find("branches").bounds();
        let from = point(edge.right(), edge.center().y);
        window.drag(from, point(from.x + px(60.), from.y), cx);
        window.render_frame(cx);
        wide = width(window);
    });
    // Without waiting for the end: it is on the disk while RGit runs.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(3));
    cx.run_until_parked();
    assert!(std::fs::read_to_string(&file).unwrap().contains("half a"));

    let f = f.restart(&file, cx).await;
    f.in_window(cx, |window, _| assert_eq!(width(window), wide));
    cx.update(|cx| {
        let selected = f.project(cx).history().read(cx).selected();
        assert!(matches!(selected, Some(Selection::Commit { id, .. }) if id == commit));
        let files = f.project(cx).files().read(cx);
        assert_eq!(*files.showing(), Showing::Commit(commit));
        assert_eq!(*f.repository(cx).scope(), actions::Scope::Current);
    });
    assert_eq!(f.message(cx), "half a");
}

#[gpui_kit::test]
async fn the_open_file_is_there_again_after_a_restart(cx: &mut TestAppContext) {
    let place = tempfile::tempdir().unwrap();
    let file = place.path().join("session.json");
    let dir = repository();
    for name in ["a", "b", "c"] {
        std::fs::write(dir.path().join(name), name).unwrap();
    }
    let f = Fixture::open_saving(dir, Some(file.clone()), cx).await;
    cx.update(|cx| {
        let files = f.project(cx).files().clone();
        files.update(cx, |files, cx| files.select_path("b", cx));
    });
    let f = f.restart(&file, cx).await;
    cx.update(|cx| {
        let files = f.project(cx).files().read(cx);
        assert_eq!(files.selected(), Some("b"));
    });
}

#[gpui_kit::test]
async fn decisions_in_a_conflict_survive_a_restart(cx: &mut TestAppContext) {
    let place = tempfile::tempdir().unwrap();
    let file = place.path().join("session.json");
    let f = Fixture::open_saving(disagreement(), Some(file.clone()), cx).await;
    f.in_window(cx, |window, cx| window.press("2", cx));
    let f = f.restart(&file, cx).await;
    let choices =
        |f: &Fixture, cx: &App| -> Vec<_> { f.project(cx).merge().read(cx).choices().to_vec() };
    cx.update(|cx| assert_eq!(choices(&f, cx), [Some(Choice::Take(Side::Theirs))]));
    // They were made for this content. With another one they are void.
    let path = f.dir.path().join("first");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}more\n")).unwrap();
    let f = f.restart(&file, cx).await;
    cx.update(|cx| assert_eq!(choices(&f, cx), [None]));
}

#[gpui_kit::test]
async fn an_amend_is_only_restored_for_its_own_commit(cx: &mut TestAppContext) {
    let place = tempfile::tempdir().unwrap();
    let file = place.path().join("session.json");
    let dir = repository();
    std::fs::write(dir.path().join("new"), "").unwrap();
    let f = Fixture::open_saving(dir, Some(file.clone()), cx).await;
    let amends = |cx: &mut TestAppContext, f: &Fixture| {
        cx.update(|cx| f.project(cx).state(cx).amends.is_some())
    };
    f.in_window(cx, |window, cx| window.click("amend", cx));
    f.type_message("better", cx);
    let f = f.restart(&file, cx).await;
    assert_eq!(f.message(cx), "better");
    assert!(amends(cx, &f));
    f.git(["commit", "--allow-empty", "-m", "from a terminal"]);
    let f = f.restart(&file, cx).await;
    assert_eq!(f.message(cx), "better");
    assert!(!amends(cx, &f));
}

#[test]
fn a_damaged_value_does_not_cost_the_session() {
    let text = r#"{
        "open": ["one"],
        "window": "left",
        "panels": {"columns": "wide"},
        "projects": [{"path": 5}, {"path": "two", "subject": "half a", "future": 1}]
    }"#;
    let session = serde_json::from_str::<session::Session>(text).unwrap();
    assert_eq!(session.open, [PathBuf::from("one")]);
    assert_eq!(session.window, None);
    assert!(session.panels.is_empty());
    assert_eq!(session.projects.len(), 1);
    assert_eq!(session.projects[0].subject, "half a");
}

#[gpui_kit::test]
async fn text_written_for_a_conflict_goes_along_to_the_next_one(cx: &mut TestAppContext) {
    let f = Fixture::open(long_disagreement(), cx).await;
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));
    let choices =
        |cx: &mut TestAppContext| cx.update(|cx| f.project(cx).merge().read(cx).choices().to_vec());
    // Only looking into the editor decides nothing.
    f.in_window(cx, |window, cx| window.click("edit", cx));
    f.in_window(cx, |window, cx| window.click("next conflict", cx));
    assert_eq!(choices(cx), [None, None]);
    f.in_window(cx, |window, cx| window.click("edit", cx));
    f.in_window(cx, |window, cx| window.input("mine ", cx));
    f.in_window(cx, |window, cx| window.click("previous conflict", cx));
    let choices = choices(cx);
    assert_eq!(choices[0], None);
    let Some(Choice::Text(text)) = &choices[1] else {
        panic!("{choices:?}");
    };
    assert!(text.contains("mine "), "{text}");
}

#[gpui_kit::test]
async fn a_message_with_paragraphs_is_edited_as_it_is(cx: &mut TestAppContext) {
    let dir = repository();
    let body = "One \\n is no line.\n\nAnother paragraph.";
    git(dir.path(), ["commit", "--amend", "-m", "old", "-m", body]);
    let f = Fixture::open(dir, cx).await;
    let commit = f.git(["rev-parse", "HEAD"]).parse().unwrap();
    f.dispatch(actions::Ask(actions::Question::EditMessage { commit }), cx);
    // The subject has the focus.
    f.in_window(cx, |window, cx| {
        window.press("ctrl-a", cx);
        window.input("new", cx);
    });
    f.in_window(cx, |window, cx| window.click("submit", cx));
    assert_eq!(
        f.git(["log", "-1", "--format=%B"]),
        format!("new\n\n{body}")
    );
}

#[gpui_kit::test]
async fn the_old_message_goes_when_the_commit_is_not_amended(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    std::fs::write(f.dir.path().join("new"), "").unwrap();
    f.dispatch(actions::Refresh, cx);
    let subject = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let subject = f.project(cx).files().read(cx).subject().clone();
            subject.read(cx).value().to_string()
        })
    };
    f.in_window(cx, |window, cx| window.click("amend", cx));
    assert_eq!(subject(cx), "second");
    f.in_window(cx, |window, cx| window.click("amend", cx));
    assert_eq!(subject(cx), "");
}

#[gpui_kit::test]
async fn a_fetch_nobody_asked_for_reports_a_trouble_once(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    f.git(["remote", "add", "origin", "./missing"]);
    f.dispatch(actions::Refresh, cx);
    let repository = cx.update(|cx| f.project(cx).repository().clone());
    for _ in 0..2 {
        cx.update(|cx| repository.update(cx, |repository, cx| repository.fetch_routinely(cx)));
        cx.run_until_parked();
    }
    cx.update_window(f.window, |_, window, cx| {
        assert_eq!(window.notifications(cx).len(), 1);
    })
    .unwrap();
    cx.update(|cx| {
        assert!(repository.read(cx).fetched().is_none());
        assert!(repository.read(cx).fetch_tried().is_some());
    });
    // One that the user wants always answers.
    f.dispatch(Perform(Operation::Fetch), cx);
    cx.update_window(f.window, |_, window, cx| {
        assert_eq!(window.notifications(cx).len(), 2);
    })
    .unwrap();
}

fn with_server() -> (tempfile::TempDir, tempfile::TempDir) {
    let server = tempfile::tempdir().unwrap();
    git(server.path(), ["init", "--bare", "-b", "main"]);
    let dir = repository();
    let address = server.path().to_str().unwrap();
    git(dir.path(), ["remote", "add", "origin", address]);
    git(dir.path(), ["push", "-u", "origin", "main"]);
    git(dir.path(), ["commit", "--allow-empty", "-m", "third"]);
    (server, dir)
}

/// RGit looks for news by itself. Who clicks meanwhile waits a moment, and nothing gets lost.
#[gpui_kit::test]
async fn what_is_clicked_during_a_routine_fetch_comes_after_it(cx: &mut TestAppContext) {
    let (server, dir) = with_server();
    let f = Fixture::open(dir, cx).await;
    let repository = cx.update(|cx| f.project(cx).repository().clone());
    let mark = |kind, cx: &App| repository.read(cx).activity().read(cx).mark(kind);
    cx.update(|cx| {
        repository.update(cx, |repository, cx| {
            repository.fetch_routinely(cx);
            assert!(repository.busy().is_none(), "nobody has to wait for it");
            repository.perform(Operation::push("origin", "main"), cx);
        });
        assert_eq!(mark(Kind::Push, cx), Mark::Running);
        assert_eq!(mark(Kind::Fetch, cx), Mark::Usual);
    });
    cx.run_until_parked();
    let head = f.git(["rev-parse", "HEAD"]);
    assert_eq!(git(server.path(), ["rev-parse", "main"]), head);
    cx.update(|cx| assert_eq!(mark(Kind::Push, cx), Mark::Done));
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.update(|cx| assert_eq!(mark(Kind::Push, cx), Mark::Usual));

    // An undo waits, too.
    cx.update(|cx| {
        repository.update(cx, |repository, cx| {
            repository.fetch_routinely(cx);
            repository.undo(1, false, cx);
        });
    });
    cx.run_until_parked();
    assert_ne!(git(server.path(), ["rev-parse", "main"]), head);

    // The fetch that is on its way already is the one that was clicked, and it answers.
    let count = |cx: &mut TestAppContext| {
        let mut count = 0;
        f.in_window(cx, |window, cx| count = window.notifications(cx).len());
        count
    };
    assert_eq!(count(cx), 1, "only the push was asked for");
    cx.update(|cx| {
        repository.update(cx, |repository, cx| {
            repository.fetch_routinely(cx);
            repository.perform(Operation::Fetch, cx);
        });
        assert_eq!(mark(Kind::Fetch, cx), Mark::Running);
    });
    cx.run_until_parked();
    assert_eq!(count(cx), 2);
    cx.update(|cx| assert!(repository.read(cx).running().is_none()));
}

#[gpui_kit::test]
async fn a_click_at_the_wrong_moment_gets_an_answer(cx: &mut TestAppContext) {
    let (_server, dir) = with_server();
    let f = Fixture::open(dir, cx).await;
    let repository = cx.update(|cx| f.project(cx).repository().clone());
    let at = ObjectId::from_hex(f.git(["rev-parse", "HEAD"]).as_bytes()).unwrap();
    let tag = Operation::CreateTag {
        name: "late".into(),
        at,
        message: None,
    };
    let refused = Rc::new(Cell::new(0));
    let seen = refused.clone();
    let _listening = cx.update(|cx| {
        cx.subscribe(&repository, move |_, event, _| {
            if matches!(event, RepositoryEvent::Refused(_)) {
                seen.set(seen.get() + 1);
            }
        })
    });
    cx.update(|cx| {
        repository.update(cx, |repository, cx| {
            repository.perform(Operation::Fetch, cx);
            assert!(repository.busy().is_some(), "it is seen at once");
            // The same button again is no question.
            repository.perform(Operation::Fetch, cx);
            repository.perform(tag, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(refused.get(), 1);
    assert_eq!(f.git(["tag"]), "");
}

/// The note of a change stays for a moment. Its button must not take back something else by then.
#[gpui_kit::test]
async fn a_note_takes_back_only_its_own_change(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    let at = ObjectId::from_hex(f.git(["rev-parse", "HEAD"]).as_bytes()).unwrap();
    f.dispatch(
        Perform(Operation::CreateTag {
            name: "kept".into(),
            at,
            message: None,
        }),
        cx,
    );
    let name = "kept".into();
    f.dispatch(Perform(Operation::DeleteTag { name }), cx);
    assert_eq!(f.git(["tag"]), "");
    f.dispatch(actions::Undo, cx);
    assert_eq!(f.git(["tag"]), "kept");
    // It slides in first.
    cx.executor().advance_clock(Duration::from_millis(500));
    f.in_window(cx, |window, cx| window.click("undo it", cx));
    assert_eq!(f.git(["tag"]), "kept");
}

/// Every commit on the way shows its files, however long the key is held.
#[gpui_kit::test]
async fn leafing_through_commits_never_outruns_their_files(cx: &mut TestAppContext) {
    let dir = repository();
    let tree = git(dir.path(), ["rev-parse", "HEAD^{tree}"]);
    let mut parent = git(dir.path(), ["rev-parse", "HEAD"]);
    for number in 0..60 {
        let message = format!("number {number}");
        parent = git(
            dir.path(),
            ["commit-tree", &tree, "-p", &parent, "-m", &message],
        );
    }
    git(dir.path(), ["update-ref", "refs/heads/main", &parent]);
    let f = Fixture::open(dir, cx).await;
    f.in_window(cx, |window, cx| {
        for _ in 0..30 {
            window.press("down", cx);
        }
    });
    for _ in 0..30 {
        f.in_window(cx, |window, cx| window.press("down", cx));
        cx.update(|cx| {
            let project = f.project(cx);
            let Some(Selection::Commit { id, .. }) = project.history().read(cx).selected() else {
                panic!("no commit is selected");
            };
            assert_eq!(*project.files().read(cx).showing(), Showing::Commit(id));
            assert!(f.repository(cx).content(id).is_some());
        });
    }
}

#[gpui_kit::test]
async fn the_summary_counts_and_leads_back_to_the_graph(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    f.dispatch(ToggleSummary, cx);
    let summary = cx.update(|cx| f.project(cx).summary().unwrap().clone());
    let commits = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let summary = summary.read(cx);
            assert!(!summary.is_counting());
            summary.digest().totals
        })
    };
    let totals = commits(cx);
    assert_eq!((totals.commits, totals.people, totals.added), (2, 1, 2));

    // A commit made while it is open is counted, too.
    std::fs::write(f.dir.path().join("third"), "a\nb\n").unwrap();
    f.git(["add", "."]);
    f.git(["-c", "user.name=Bob", "commit", "-m", "third"]);
    f.dispatch(actions::Refresh, cx);
    let totals = commits(cx);
    assert_eq!((totals.commits, totals.people, totals.added), (3, 2, 4));

    // One person, and another period.
    f.in_window(cx, |_, cx| {
        summary.update(cx, |summary, cx| {
            summary.choose_person(Some("Bob".into()), cx);
            summary.choose_period(Period::Month, cx);
        });
    });
    assert_eq!(commits(cx).commits, 1);
    cx.update(|cx| assert_eq!(summary.read(cx).digest().people.len(), 2));

    // Keys for files must do nothing here: the files cannot be seen.
    std::fs::write(f.dir.path().join("first"), "changed").unwrap();
    f.dispatch(actions::Refresh, cx);
    f.in_window(cx, |window, cx| window.press("space", cx));
    assert_eq!(f.git(["diff", "--cached", "--name-only"]), "");

    f.dispatch(actions::Dismiss, cx);
    cx.update(|cx| assert!(!f.project(cx).shows_summary()));
    f.dispatch(ToggleSummary, cx);
    f.dispatch(actions::GoToHead, cx);
    cx.update(|cx| {
        assert!(!f.project(cx).shows_summary());
        let selected = f.project(cx).history().read(cx).selected();
        assert!(matches!(selected, Some(Selection::Commit { .. })));
    });
}

#[gpui_kit::test]
async fn every_screen_has_the_window_for_itself(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    let screen = |cx: &mut TestAppContext| cx.update(|cx| f.project(cx).screen());
    assert_eq!(screen(cx), Screen::Git);
    for (keys, shown) in [
        ("ctrl-shift-e", Screen::Files),
        // Once more changes nothing: it is no switch.
        ("ctrl-shift-e", Screen::Files),
        ("ctrl-shift-m", Screen::Summary),
        ("ctrl-shift-g", Screen::Git),
        ("ctrl-shift-g", Screen::Git),
    ] {
        f.in_window(cx, |window, cx| window.press(keys, cx));
        assert_eq!(screen(cx), shown);
    }
    // The branches are on the first screen. Asking for them leads there, and does not hide them.
    f.dispatch(actions::ShowFiles, cx);
    f.dispatch(actions::ToggleSidebar, cx);
    assert_eq!(screen(cx), Screen::Git);
    let shows_sidebar =
        |cx: &mut TestAppContext| cx.update(|cx| rgit::session::settings(cx).look.shows_sidebar);
    assert!(shows_sidebar(cx));
    f.dispatch(actions::ToggleSidebar, cx);
    assert!(!shows_sidebar(cx));
}

#[gpui_kit::test]
async fn an_open_summary_is_there_again_after_a_restart(cx: &mut TestAppContext) {
    let saved = tempfile::tempdir().unwrap();
    let file = saved.path().join("session.json");
    let f = Fixture::open_saving(repository(), Some(file.clone()), cx).await;
    f.dispatch(ToggleSummary, cx);
    let f = f.restart(&file, cx).await;
    cx.update(|cx| {
        assert!(f.project(cx).shows_summary());
        let summary = f.project(cx).summary().unwrap().read(cx);
        assert_eq!(summary.digest().totals.commits, 2);
    });
}

/// Title and end of every command in the history, oldest first.
fn history(cx: &App) -> Vec<(String, Option<End>)> {
    let entries = commands::all(cx).iter();
    entries
        .map(|entry| (entry.title.clone(), entry.end))
        .collect()
}

#[gpui_kit::test]
async fn the_command_history_survives_a_restart(cx: &mut TestAppContext) {
    let saved = tempfile::tempdir().unwrap();
    let file = saved.path().join("session.json");
    let f = Fixture::open_saving(repository(), Some(file.clone()), cx).await;
    let switch = |branch: &str| {
        Perform(Operation::Switch {
            branch: branch.into(),
        })
    };
    f.dispatch(switch("side"), cx);
    f.dispatch(Undo, cx);
    f.dispatch(switch("missing"), cx);
    let expected = [
        ("Switch to side".to_owned(), Some(End::Done)),
        ("Undo: Switch to side".to_owned(), Some(End::Done)),
        ("Switch to missing".to_owned(), Some(End::Failed)),
    ];
    cx.update(|cx| assert_eq!(history(cx), expected));

    let f = f.restart(&file, cx).await;
    cx.update(|cx| {
        assert_eq!(history(cx), expected);
        let last = commands::last(f.repository(cx).path(), cx).unwrap();
        assert!(last.said.contains("missing"), "{}", last.said);
        assert!(last.millis.is_some());
    });
    f.dispatch(switch("side"), cx);
    cx.update(|cx| assert_eq!(history(cx).len(), 4));

    cx.update(|cx| commands::clear(None, cx));
    cx.run_until_parked();
    let _f = f.restart(&file, cx).await;
    cx.update(|cx| assert_eq!(history(cx), []));
}

#[gpui_kit::test]
async fn an_unfinished_command_is_not_running_after_a_restart(cx: &mut TestAppContext) {
    let saved = tempfile::tempdir().unwrap();
    let file = saved.path().join("session.json");
    let f = Fixture::open_saving(repository(), Some(file.clone()), cx).await;
    let id = cx.update(|cx| {
        let url = "git clone https://me:secret@example.com/a.git";
        let id = commands::begin(Path::new("a"), "Clone a", url, cx);
        assert!(commands::is_running(id, cx));
        id
    });
    let _f = f.restart(&file, cx).await;
    cx.update(|cx| {
        assert_eq!(history(cx), [("Clone a".to_owned(), None)]);
        assert!(!commands::is_running(id, cx));
    });
    let text = std::fs::read_to_string(saved.path().join("session-commands.jsonl")).unwrap();
    assert!(!text.contains("secret"));
}

#[gpui_kit::test]
async fn the_command_history_opens_and_lists(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    f.dispatch(
        Perform(Operation::Switch {
            branch: "side".into(),
        }),
        cx,
    );
    f.dispatch(Undo, cx);
    f.dispatch(ShowLog, cx);
    f.in_window(cx, |window, cx| assert!(window.has_active_dialog(cx)));
    f.in_window(cx, |window, _| {
        assert!(window.try_find_by_label("Copy command").is_some());
    });
    // The second one, although the cursor is in the text field.
    f.in_window(cx, |window, cx| window.press("down", cx));
    f.in_window(cx, |window, cx| window.click("copy command", cx));
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("git switch --no-guess side"));
}

/// Types a line into the terminal and waits for its end.
fn type_in(f: &Fixture, line: &str, cx: &mut TestAppContext) {
    f.in_window(cx, |window, cx| {
        let terminal = f.project(cx).terminal().clone();
        terminal.update(cx, |terminal, cx| terminal.set_line(line, window, cx));
    });
    f.in_window(cx, |window, cx| window.press("enter", cx));
}

fn printed(f: &Fixture, cx: &mut TestAppContext) -> String {
    cx.update(|cx| f.project(cx).terminal().read(cx).text())
}

#[gpui_kit::test]
async fn a_typed_command_runs_and_is_undone(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    f.dispatch(ToggleTerminal, cx);
    type_in(&f, "switch side && log --format=%s", cx);
    assert_eq!(f.git(["branch", "--show-current"]), "side");
    assert!(printed(&f, cx).contains("first"));
    cx.update(|cx| {
        assert_eq!(f.repository(cx).refs().unwrap().head.branch(), Some("side"));
        assert_eq!(f.project(cx).terminal().read(cx).line(cx), "");
    });
    f.dispatch(Undo, cx);
    assert_eq!(f.git(["branch", "--show-current"]), "main");
}

#[gpui_kit::test]
async fn a_command_that_loses_work_wants_enter_twice(cx: &mut TestAppContext) {
    let dir = repository();
    let file = dir.path().join("first");
    std::fs::write(&file, "changed").unwrap();
    let f = Fixture::open(dir, cx).await;
    f.dispatch(ToggleTerminal, cx);
    type_in(&f, "reset --hard", cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed");
    f.in_window(cx, |window, cx| window.press("enter", cx));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "first");
    f.dispatch(Undo, cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed");
}

#[gpui_kit::test]
async fn the_terminal_remembers_and_completes(cx: &mut TestAppContext) {
    let saved = tempfile::tempdir().unwrap();
    let file = saved.path().join("session.json");
    let f = Fixture::open_saving(repository(), Some(file.clone()), cx).await;
    f.dispatch(ToggleTerminal, cx);
    type_in(&f, "status -s", cx);
    type_in(&f, "switch missing", cx);
    let f = f.restart(&file, cx).await;
    cx.update(|cx| {
        assert!(session::settings(cx).shows_terminal);
        let ends: Vec<_> = history(cx).into_iter().map(|(_, end)| end).collect();
        assert_eq!(ends, [Some(End::Done), Some(End::Failed)]);
    });
    // It is open, so this goes there.
    f.dispatch(ToggleTerminal, cx);
    let line = |cx: &mut TestAppContext| cx.update(|cx| f.project(cx).terminal().read(cx).line(cx));
    let press = |key: &str, cx: &mut TestAppContext| {
        f.in_window(cx, |window, cx| window.press(key, cx));
    };
    press("up", cx);
    assert_eq!(line(cx), "git switch missing");
    press("up", cx);
    assert_eq!(line(cx), "git status -s");
    press("down", cx);
    press("down", cx);
    assert_eq!(line(cx), "");
    f.in_window(cx, |window, cx| {
        let terminal = f.project(cx).terminal().clone();
        terminal.update(cx, |terminal, cx| terminal.set_line("merge si", window, cx));
    });
    press("tab", cx);
    assert_eq!(line(cx), "merge side ");
    press("ctrl-c", cx);
    assert_eq!(line(cx), "");
    // A second time it closes.
    f.dispatch(ToggleTerminal, cx);
    cx.update(|cx| assert!(!session::settings(cx).shows_terminal));
}

#[gpui_kit::test]
async fn an_author_stands_out_until_nobody_does(cx: &mut TestAppContext) {
    let saved = tempfile::tempdir().unwrap();
    let file = saved.path().join("session.json");
    let dir = repository();
    git(dir.path(), ["config", "user.name", "Bob"]);
    for name in ["third", "fourth"] {
        git(dir.path(), ["commit", "--allow-empty", "-m", name]);
    }
    let f = Fixture::open_saving(dir, Some(file.clone()), cx).await;
    f.dispatch(actions::GoToHead, cx);
    f.dispatch(Highlight("Ada".into()), cx);
    let row = |f: &Fixture, cx: &mut TestAppContext| {
        cx.update(|cx| match f.project(cx).history().read(cx).selected() {
            Some(Selection::Commit { row, .. }) => Some(row),
            _ => None,
        })
    };
    let author = |f: &Fixture, cx: &mut TestAppContext| {
        cx.update(|cx| {
            let history = f.project(cx).history().read(cx);
            history.highlighted_author().map(str::to_owned)
        })
    };
    // It does not take anybody away from where they are.
    assert_eq!(row(&f, cx), Some(0));
    f.dispatch(NextOfAuthor, cx);
    assert_eq!(row(&f, cx), Some(2));
    f.dispatch(NextOfAuthor, cx);
    f.dispatch(NextOfAuthor, cx);
    assert_eq!(row(&f, cx), Some(3));
    let f = f.restart(&file, cx).await;
    assert_eq!(author(&f, cx).as_deref(), Some("Ada"));
    // The selected commit is hers, so the key ends it.
    f.dispatch(HighlightAuthor, cx);
    assert_eq!(author(&f, cx), None);
}

/// Two commits with folders: the second one changes `src/main.rs`.
fn project_with_folders() -> tempfile::TempDir {
    let dir = repository();
    std::fs::create_dir_all(dir.path().join("src/net")).unwrap();
    for (file, text) in [
        ("src/main.rs", "one\ntwo\n"),
        ("src/net/client.rs", "client\n"),
    ] {
        std::fs::write(dir.path().join(file), text).unwrap();
    }
    git(dir.path(), ["add", "."]);
    git(dir.path(), ["commit", "-m", "folders"]);
    std::fs::write(dir.path().join("src/main.rs"), "one\nnew\ntwo\n").unwrap();
    git(dir.path(), ["commit", "-am", "change"]);
    dir
}

fn shown_text(f: &Fixture, cx: &mut TestAppContext) -> Option<Vec<String>> {
    cx.update(|cx| {
        let viewer = f.project(cx).explorer().read(cx).viewer().read(cx);
        let lines = viewer.text()?.iter().map(ToString::to_string);
        Some(lines.collect())
    })
}

fn tree_rows(f: &Fixture, cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        let explorer = f.project(cx).explorer().read(cx);
        explorer.rows().into_iter().map(str::to_owned).collect()
    })
}

#[gpui_kit::test]
async fn all_files_of_a_commit_can_be_browsed(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_folders(), cx).await;
    f.dispatch(actions::GoToHead, cx);
    f.dispatch(ToggleExplorer, cx);
    assert_eq!(tree_rows(&f, cx), ["src", "first", "second"]);
    cx.update(|cx| {
        let explorer = f.project(cx).explorer().read(cx);
        assert_eq!(explorer.listed(), ["src", "first", "second"]);
        assert_eq!(explorer.change_of("src/main.rs"), Some(Change::Modified));
    });

    // With the keys: into the folder, and down to the file.
    f.in_window(cx, |window, cx| window.press("down", cx));
    f.in_window(cx, |window, cx| window.press("right", cx));
    assert_eq!(
        tree_rows(&f, cx),
        ["src", "src/net", "src/main.rs", "first", "second"]
    );
    f.in_window(cx, |window, cx| window.press("down", cx));
    f.in_window(cx, |window, cx| window.press("down", cx));
    assert_eq!(shown_text(&f, cx).unwrap(), ["one", "new", "two"]);

    // The same file in the commit before, and in one that does not have it yet.
    f.in_window(cx, |window, cx| window.press("alt-down", cx));
    assert_eq!(shown_text(&f, cx).unwrap(), ["one", "two"]);
    f.in_window(cx, |window, cx| window.press("alt-down", cx));
    assert_eq!(shown_text(&f, cx), None);
    assert_eq!(tree_rows(&f, cx), ["first", "second"]);
    f.in_window(cx, |window, cx| window.press("alt-up", cx));
    assert_eq!(shown_text(&f, cx).unwrap(), ["one", "two"]);

    // Left leads out of the folder and closes it.
    f.in_window(cx, |window, cx| window.press("left", cx));
    f.in_window(cx, |window, cx| window.press("left", cx));
    assert_eq!(tree_rows(&f, cx), ["src", "first", "second"]);

    f.dispatch(actions::Dismiss, cx);
    cx.update(|cx| {
        assert!(!f.project(cx).shows_explorer());
        let selected = f.project(cx).history().read(cx).selected();
        assert!(matches!(selected, Some(Selection::Commit { row: 1, .. })));
    });
}

#[gpui_kit::test]
async fn a_commit_without_a_row_can_be_browsed(cx: &mut TestAppContext) {
    let dir = project_with_folders();
    git(dir.path(), ["switch", "-c", "hidden", "HEAD~1"]);
    std::fs::write(dir.path().join("only here"), "text\n").unwrap();
    git(dir.path(), ["add", "."]);
    git(dir.path(), ["commit", "-m", "hidden"]);
    let hidden = git(dir.path(), ["rev-parse", "HEAD"]).parse().unwrap();
    git(dir.path(), ["switch", "main"]);
    let f = Fixture::open(dir, cx).await;
    f.dispatch(actions::ShowOnly(actions::Scope::Branch("main".into())), cx);
    let browse = Browse {
        commit: Some(hidden),
        path: String::new(),
    };
    f.dispatch(browse, cx);
    assert!(tree_rows(&f, cx).contains(&"only here".to_owned()));
    // It stays when something else changes in the repository.
    f.git(["tag", "new"]);
    f.dispatch(actions::Refresh, cx);
    assert!(tree_rows(&f, cx).contains(&"only here".to_owned()));
    // The next commit is one of the history again.
    f.in_window(cx, |window, cx| window.press("alt-down", cx));
    assert!(!tree_rows(&f, cx).contains(&"only here".to_owned()));
}

#[gpui_kit::test]
async fn a_file_is_found_by_its_name(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_folders(), cx).await;
    f.dispatch(ToggleExplorer, cx);
    f.dispatch(actions::FindInHistory, cx);
    f.in_window(cx, |window, cx| window.input("cli", cx));
    assert_eq!(tree_rows(&f, cx), ["src/net/client.rs"]);
    f.in_window(cx, |window, cx| window.press("enter", cx));
    assert_eq!(shown_text(&f, cx).unwrap(), ["client"]);
    // Escape takes the filter away. The file stays, and its folders are open now.
    f.dispatch(actions::Dismiss, cx);
    assert!(tree_rows(&f, cx).contains(&"src/net/client.rs".to_owned()));
    cx.update(|cx| assert!(f.project(cx).shows_explorer()));
}

#[gpui_kit::test]
async fn the_explorer_opens_on_a_file_and_is_there_after_a_restart(cx: &mut TestAppContext) {
    let saved = tempfile::tempdir().unwrap();
    let file = saved.path().join("session.json");
    let f = Fixture::open_saving(project_with_folders(), Some(file.clone()), cx).await;
    let old = f.git(["rev-parse", "HEAD~1"]).parse().unwrap();
    f.dispatch(
        Browse {
            commit: Some(old),
            path: "src/main.rs".into(),
        },
        cx,
    );
    assert_eq!(shown_text(&f, cx).unwrap(), ["one", "two"]);
    // Nothing can be staged from here.
    std::fs::write(f.dir.path().join("first"), "changed").unwrap();
    f.dispatch(actions::Refresh, cx);
    f.in_window(cx, |window, cx| window.press("space", cx));
    assert_eq!(f.git(["diff", "--cached", "--name-only"]), "");

    let f = f.restart(&file, cx).await;
    cx.update(|cx| {
        let explorer = f.project(cx).explorer().read(cx);
        assert!(f.project(cx).shows_explorer());
        assert_eq!(
            (explorer.commit(), explorer.path()),
            (Some(old), "src/main.rs")
        );
    });
    assert_eq!(shown_text(&f, cx).unwrap(), ["one", "two"]);
}

const USER_CLASS: &str = "<?php\nnamespace App;\n\nclass User\n{\n    public function rename() {}\n    public function save() { $this->rename(); }\n}\n";
const USER_JOB: &str = "<?php\nnamespace App;\n\nclass Job\n{\n    public function run(User $user)\n    {\n        $user->rename();\n    }\n}\n";

/// A project in PHP, with a change on top that calls a method.
fn project_with_classes() -> tempfile::TempDir {
    let dir = repository();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/User.php"), USER_CLASS).unwrap();
    std::fs::write(dir.path().join("src/Job.php"), "<?php\n").unwrap();
    git(dir.path(), ["add", "."]);
    git(dir.path(), ["commit", "-m", "user"]);
    std::fs::write(dir.path().join("src/Job.php"), USER_JOB).unwrap();
    git(dir.path(), ["commit", "-am", "job"]);
    dir
}

/// Ctrl and a click on `name` in a line of the code on the screen.
fn follow(f: &Fixture, row: usize, text: &str, name: &str, cx: &mut TestAppContext) {
    let id = SharedString::from(format!("line {row}"));
    f.in_window(cx, |window, cx| {
        let bounds = window.find(id.clone()).bounds();
        // Every letter is equally wide.
        let letters = f32::from(u16::try_from(text.len()).unwrap());
        let before = f32::from(u16::try_from(text.rfind(name).unwrap()).unwrap());
        let x = bounds.size.width * ((before + 0.5) / letters);
        let options = ClickOptions::new()
            .with_offset(point(x, bounds.size.height / 2.))
            .with_modifiers(Modifiers::secondary_key(cx));
        window.click_with_options(id, options, cx);
    });
}

/// The file in the explorer and the line somebody has come to.
fn landed(f: &Fixture, cx: &mut TestAppContext) -> (Screen, String, u32) {
    cx.update(|cx| {
        let project = f.project(cx);
        let explorer = project.explorer().read(cx);
        let line = explorer.viewer().read(cx).line();
        (project.screen(), explorer.path().to_owned(), line)
    })
}

#[gpui_kit::test]
async fn ctrl_and_a_click_lead_to_the_definition_and_back(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_classes(), cx).await;
    f.dispatch(actions::GoToHead, cx);
    // From the changes of a commit, where the first row is the heading of the lines.
    let shown = cx.update(|cx| {
        let diff = f.project(cx).viewer(cx).read(cx).diff().cloned().unwrap();
        let lines = diff.hunks[0].lines.iter();
        lines.map(|line| line.text.to_string()).collect::<Vec<_>>()
    });
    let call = "        $user->rename();";
    let row = shown.iter().position(|line| line == call).unwrap() + 1;
    follow(&f, row, call, "rename", cx);
    let user = "src/User.php".to_owned();
    assert_eq!(landed(&f, cx), (Screen::Files, user.clone(), 6));

    // On in the same file, and all the way back to the graph.
    follow(
        &f,
        6,
        "    public function save() { $this->rename(); }",
        "rename",
        cx,
    );
    assert_eq!(landed(&f, cx).2, 6);
    f.dispatch(actions::GoBack, cx);
    assert_eq!(landed(&f, cx), (Screen::Files, user.clone(), 7));
    f.dispatch(actions::GoBack, cx);
    assert_eq!(landed(&f, cx).0, Screen::Git);
    f.dispatch(actions::GoForward, cx);
    assert_eq!(landed(&f, cx), (Screen::Files, user, 7));
}

#[gpui_kit::test]
async fn a_definition_leads_to_its_usages(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_classes(), cx).await;
    f.dispatch(actions::GoToHead, cx);
    let browse = Browse {
        commit: None,
        path: "src/User.php".into(),
    };
    f.dispatch(browse, cx);
    // The only usage needs no list.
    follow(&f, 3, "class User", "User", cx);
    let job = "src/Job.php".to_owned();
    assert_eq!(landed(&f, cx), (Screen::Files, job.clone(), 6));
    f.dispatch(actions::GoBack, cx);
    follow(&f, 5, "    public function rename() {}", "rename", cx);
    let listed = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let viewer = f.project(cx).viewer(cx).read(cx);
            let list = viewer.choices()?.read(cx);
            let targets = list.targets().iter();
            Some(targets.map(|one| one.line).collect::<Vec<_>>())
        })
    };
    assert_eq!(listed(cx), Some(vec![8, 7]));
    f.in_window(cx, |window, cx| window.press("escape", cx));
    assert_eq!(listed(cx), None);
    assert_eq!(landed(&f, cx).0, Screen::Files);
    follow(&f, 5, "    public function rename() {}", "rename", cx);
    f.in_window(cx, |window, cx| window.press("down", cx));
    f.in_window(cx, |window, cx| window.press("up", cx));
    f.in_window(cx, |window, cx| window.press("enter", cx));
    assert_eq!(landed(&f, cx), (Screen::Files, job, 8));
}

#[gpui_kit::test]
async fn a_click_without_ctrl_only_marks_the_line(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_classes(), cx).await;
    f.dispatch(actions::GoToHead, cx);
    let browse = Browse {
        commit: None,
        path: "src/Job.php".into(),
    };
    f.dispatch(browse, cx);
    f.in_window(cx, |window, cx| window.click("line 7", cx));
    assert_eq!(landed(&f, cx), (Screen::Files, "src/Job.php".into(), 8));
    // A word that leads nowhere does nothing.
    follow(&f, 0, "<?php", "php", cx);
    assert_eq!(landed(&f, cx), (Screen::Files, "src/Job.php".into(), 8));
}

#[gpui_kit::test]
async fn the_menu_leads_on_only_from_a_name(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_classes(), cx).await;
    f.dispatch(actions::GoToHead, cx);
    let browse = Browse {
        commit: None,
        path: "src/Job.php".into(),
    };
    f.dispatch(browse, cx);
    let row = theme::code_row_height();
    // In rows, seen from the one with `$user->rename()`.
    let menu = |away: f32, cx: &mut TestAppContext| {
        f.in_window(cx, |window, cx| {
            let bounds = window.find("line 7").bounds();
            let position = point(
                bounds.left() + bounds.size.width * 0.8,
                bounds.center().y + row * away,
            );
            let event = MouseDownEvent {
                button: MouseButton::Right,
                position,
                click_count: 1,
                ..MouseDownEvent::default()
            };
            window.dispatch_event(PlatformInput::MouseDown(event), cx);
        });
        cx.run_until_parked();
        let mut entries = (false, false);
        f.in_window(cx, |window, _| {
            let has = |label| window.try_find_by_label(label).is_some();
            entries = (has("Copy Lines"), has("Go to Definition"));
        });
        f.in_window(cx, |window, cx| window.press("escape", cx));
        entries
    };
    assert_eq!(menu(0., cx), (true, true));
    assert_eq!(menu(-5., cx), (true, false), "an empty line");
}

#[gpui_kit::test]
async fn a_name_is_a_link_while_ctrl_is_held(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_classes(), cx).await;
    f.dispatch(actions::GoToHead, cx);
    let browse = Browse {
        commit: None,
        path: "src/Job.php".into(),
    };
    f.dispatch(browse, cx);
    let hold = |is_held: bool, cx: &mut TestAppContext| {
        f.in_window(cx, |window, cx| {
            let keys = Modifiers::secondary_key(cx);
            let modifiers = if is_held { keys } else { Modifiers::default() };
            let event = ModifiersChangedEvent {
                modifiers,
                capslock: Capslock::default(),
            };
            window.dispatch_event(PlatformInput::ModifiersChanged(event), cx);
        });
    };
    let link = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let link = f.project(cx).viewer(cx).read(cx).link()?;
            Some((link.name.to_string(), link.targets[0].path.to_string()))
        })
    };
    // Over `$user->rename()`, near its end.
    f.in_window(cx, |window, cx| {
        let bounds = window.find("line 7").bounds();
        let position = point(bounds.left() + bounds.size.width * 0.8, bounds.center().y);
        let event = MouseMoveEvent {
            position,
            ..MouseMoveEvent::default()
        };
        window.dispatch_event(PlatformInput::MouseMove(event), cx);
    });
    assert_eq!(link(cx), None);
    // The mouse does not move, only the key goes down.
    hold(true, cx);
    let rename = ("rename".to_owned(), "src/User.php".to_owned());
    assert_eq!(link(cx), Some(rename));
    hold(false, cx);
    assert_eq!(link(cx), None);
}

#[gpui_kit::test]
async fn a_list_of_usages_survives_a_look_around(cx: &mut TestAppContext) {
    let dir = project_with_classes();
    std::fs::write(
        dir.path().join("src/User.php"),
        USER_CLASS.replace("class User\n", "final class User\n"),
    )
    .unwrap();
    let f = Fixture::open(dir, cx).await;
    f.dispatch(actions::GoToChanges, cx);
    let shown = cx.update(|cx| {
        let diff = f.project(cx).viewer(cx).read(cx).diff().cloned().unwrap();
        let lines = diff.hunks[0].lines.iter();
        lines.map(|line| line.text.to_string()).collect::<Vec<_>>()
    });
    let text = "    public function rename() {}";
    let row = shown.iter().position(|line| line == text).unwrap() + 1;
    follow(&f, row, text, "rename", cx);
    let is_open = |cx: &mut TestAppContext| {
        cx.update(|cx| f.project(cx).viewer(cx).read(cx).choices().is_some())
    };
    assert!(is_open(cx));
    f.dispatch(actions::Refresh, cx);
    assert!(is_open(cx));
}

#[gpui_kit::test]
async fn the_menu_of_a_listed_folder_does_not_lead_into_it(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_folders(), cx).await;
    f.dispatch(ToggleExplorer, cx);
    f.in_window(cx, |window, cx| {
        let position = window.find("item src").bounds().center();
        let event = MouseDownEvent {
            button: MouseButton::Right,
            position,
            click_count: 1,
            ..MouseDownEvent::default()
        };
        window.dispatch_event(PlatformInput::MouseDown(event), cx);
    });
    cx.run_until_parked();
    f.in_window(cx, |window, _| {
        assert!(window.try_find_by_label("Copy Path").is_some());
    });
    cx.update(|cx| assert_eq!(f.project(cx).explorer().read(cx).path(), ""));
}

#[gpui_kit::test]
async fn the_period_of_the_summary_is_the_same_in_every_tab(cx: &mut TestAppContext) {
    let dir = repository();
    let old = [
        "commit",
        "--allow-empty",
        "--date=@1600000000 +0000",
        "-m",
        "old",
    ];
    git(dir.path(), old);
    let f = Fixture::open(dir, cx).await;
    f.dispatch(actions::ToggleSummary, cx);
    let days = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let summary = f.project(cx).summary().unwrap().read(cx);
            summary.digest().days
        })
    };
    let before = days(cx);
    // Another tab has changed it.
    cx.update(|cx| {
        session::update(cx, |session| {
            session.settings.summary_period = rgit::summary::Period::Month;
        });
    });
    cx.run_until_parked();
    let (first, last) = days(cx);
    assert_ne!((first, last), before);
    assert_eq!(last - first, 29);
}

#[gpui_kit::test]
async fn a_variable_of_a_removed_line_is_found_among_the_removed(cx: &mut TestAppContext) {
    let dir = project_with_classes();
    let class = "<?php\nclass Job\n{\n";
    std::fs::write(dir.path().join("src/Job.php"), class).unwrap();
    git(dir.path(), ["commit", "-am", "less"]);
    let f = Fixture::open(dir, cx).await;
    f.dispatch(actions::GoToHead, cx);
    let lines = cx.update(|cx| {
        let diff = f.project(cx).viewer(cx).read(cx).diff().cloned().unwrap();
        diff.hunks[0].lines.clone()
    });
    let text = "        $user->rename();";
    let row = lines.iter().position(|line| &*line.text == text).unwrap();
    assert_eq!(lines[row].new, None);
    follow(&f, row + 1, text, "user", cx);
    // It stays among the changes.
    assert_eq!(landed(&f, cx).0, Screen::Git);
}

#[gpui_kit::test]
async fn a_jump_leaves_no_search_behind(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_classes(), cx).await;
    f.dispatch(actions::GoToHead, cx);
    let browse = Browse {
        commit: None,
        path: "src/Job.php".into(),
    };
    f.dispatch(browse, cx);
    f.dispatch(actions::FindInHistory, cx);
    // The search is not finished yet when the click comes.
    cx.update(|cx| {
        let explorer = f.project(cx).explorer().clone();
        f.window
            .update(cx, |_, window, cx| {
                window.input("Job", cx);
                explorer.update(cx, |explorer, cx| explorer.jump("src/User.php", window, cx));
            })
            .unwrap();
    });
    cx.run_until_parked();
    let rows = tree_rows(&f, cx);
    assert!(rows.contains(&"src/User.php".to_owned()), "{rows:?}");
}

/// What the search has found, and the kind of search.
fn found(f: &Fixture, cx: &mut TestAppContext) -> (Mode, Vec<String>) {
    cx.update(|cx| {
        let search = f.project(cx).last_search().unwrap().read(cx);
        let found = search.found().iter();
        let found = found.map(|one| format!("{}:{} {}", one.path, one.line, one.text));
        (search.mode(), found.collect())
    })
}

fn look_for(f: &Fixture, text: &str, cx: &mut TestAppContext) {
    f.in_window(cx, |window, cx| {
        let search = f.project(cx).last_search().unwrap().read(cx);
        let input = search.input().clone();
        input.update(cx, |input, cx| input.select_all(window, cx));
        window.input(text, cx);
    });
    // Text is looked for when the typing stops.
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn a_class_is_found_by_a_part_of_its_name(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_classes(), cx).await;
    f.dispatch(actions::GoToHead, cx);
    f.in_window(cx, |window, cx| window.press("ctrl-n", cx));
    look_for(&f, "ren", cx);
    let rename = "src/User.php:6 rename".to_owned();
    assert_eq!(found(&f, cx), (Mode::Names, vec![rename]));
    look_for(&f, "us", cx);
    assert_eq!(found(&f, cx).1, ["src/User.php:4 User"]);
    f.in_window(cx, |window, cx| window.press("enter", cx));
    let class = (Screen::Files, "src/User.php".to_owned(), 4);
    assert_eq!(landed(&f, cx), class);
    // The way back leads to where the search was opened.
    f.dispatch(actions::GoBack, cx);
    assert_eq!(landed(&f, cx).0, Screen::Git);
}

#[gpui_kit::test]
async fn text_is_searched_in_all_files_of_a_commit(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_classes(), cx).await;
    f.in_window(cx, |window, cx| window.press("ctrl-shift-f", cx));
    look_for(&f, "RENAME(", cx);
    let places = found(&f, cx).1;
    assert_eq!(places.len(), 3);
    assert_eq!(places[0], "src/Job.php:8 $user->rename();");
    f.in_window(cx, |window, cx| window.press("alt-c", cx));
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(found(&f, cx).1, [""; 0]);
    f.in_window(cx, |window, cx| window.press("alt-c", cx));
    // What was typed stays for another kind of search.
    look_for(&f, "job", cx);
    f.in_window(cx, |window, cx| window.press("shift-tab", cx));
    let file = "src/Job.php:1 src/Job.php".to_owned();
    assert_eq!(found(&f, cx), (Mode::Files, vec![file]));
    // A pattern that is none is explained.
    f.in_window(cx, |window, cx| window.press("ctrl-shift-f", cx));
    f.in_window(cx, |window, cx| window.press("alt-x", cx));
    look_for(&f, "(", cx);
    cx.update(|cx| {
        let search = f.project(cx).last_search().unwrap().read(cx);
        assert!(search.problem().unwrap().contains("not a valid pattern"));
    });

    // The next search begins where this one has ended.
    f.in_window(cx, |window, cx| window.press("alt-x", cx));
    look_for(&f, "rename", cx);
    f.in_window(cx, |window, cx| window.press("down", cx));
    f.in_window(cx, |window, cx| window.press("enter", cx));
    assert_eq!(landed(&f, cx).1, "src/User.php");
    f.in_window(cx, |window, cx| window.press("ctrl-shift-f", cx));
    assert_eq!(found(&f, cx).1.len(), 3);
}

#[gpui_kit::test]
async fn enter_waits_for_the_last_letters(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_classes(), cx).await;
    f.in_window(cx, |window, cx| window.press("ctrl-n", cx));
    look_for(&f, "job", cx);
    assert_eq!(found(&f, cx).1, ["src/Job.php:4 Job"]);
    // Two keys, and no time to search between them.
    cx.update_window(f.window, |_, window, cx| {
        let search = f.project(cx).last_search().unwrap().read(cx);
        let input = search.input().clone();
        input.update(cx, |input, cx| input.select_all(window, cx));
        window.input("user", cx);
    })
    .unwrap();
    f.in_window(cx, |window, cx| window.press("enter", cx));
    assert_eq!(landed(&f, cx), (Screen::Files, "src/User.php".into(), 4));
}

#[gpui_kit::test]
async fn an_old_commit_can_be_searched(cx: &mut TestAppContext) {
    let f = Fixture::open(project_with_classes(), cx).await;
    let old = f.git(["rev-parse", "HEAD~1"]).parse().unwrap();
    f.dispatch(actions::SearchIn(old), cx);
    look_for(&f, "class", cx);
    assert_eq!(found(&f, cx).1, ["src/User.php:4 class User"]);
}

#[gpui_kit::test]
async fn changes_of_spaces_are_hidden(cx: &mut TestAppContext) {
    let dir = repository();
    let path = dir.path().join("first");
    std::fs::write(&path, "a\nb\nc\n").unwrap();
    git(dir.path(), ["commit", "-am", "lines"]);
    std::fs::write(&path, "a\n  b\nC\n").unwrap();
    let f = Fixture::open(dir, cx).await;
    f.dispatch(GoToChanges, cx);
    let counts = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let diff = f.project(cx).viewer(cx).read(cx).diff().unwrap();
            let counts = diff.counts();
            (counts.added, counts.removed, diff.hidden)
        })
    };
    assert_eq!(counts(cx), (2, 2, 0));
    f.dispatch(actions::ToggleSpaces, cx);
    assert_eq!(counts(cx), (1, 1, 1));
    // A line that cannot be seen must not be left out of a commit by accident.
    f.in_window(cx, |window, cx| window.click("gutter old 4", cx));
    assert_eq!(f.git(["diff", "--cached", "--name-only"]), "");
    f.dispatch(actions::ToggleSpaces, cx);
    assert_eq!(counts(cx), (2, 2, 0));

    std::fs::write(&path, "a\n  b\nc\n").unwrap();
    f.dispatch(actions::ToggleSpaces, cx);
    f.dispatch(actions::Refresh, cx);
    assert_eq!(counts(cx), (0, 0, 1));
}

#[gpui_kit::test]
async fn a_conflict_is_foretold(cx: &mut TestAppContext) {
    let dir = disagreement();
    git(dir.path(), ["merge", "--abort"]);
    git(dir.path(), ["branch", "fine", "HEAD~1"]);
    let f = Fixture::open(dir, cx).await;
    let clashes = |name: &str, cx: &mut TestAppContext| {
        cx.update(|cx| {
            let repository = f.repository(cx);
            let id = repository.refs().unwrap().branch(name).unwrap().id;
            repository.clashes(id).to_vec()
        })
    };
    assert_eq!(clashes("side", cx), ["first"]);
    assert_eq!(clashes("fine", cx), [""; 0]);
    f.in_window(cx, |window, cx| {
        assert!(window.try_find("clashes fine").is_none());
        window.click("clashes side", cx);
    });
    f.in_window(cx, |window, cx| {
        assert!(window.try_find("first side").is_some());
        window.click("merge anyway", cx);
    });
    assert_eq!(f.git(["diff", "--name-only", "--diff-filter=U"]), "first");
    f.git(["merge", "--abort"]);
    f.dispatch(actions::Refresh, cx);

    // Where there is nothing to decide any more, nothing is said.
    f.dispatch(
        Perform(Operation::Switch {
            branch: "side".into(),
        }),
        cx,
    );
    assert_eq!(clashes("main", cx), ["first"]);
    assert_eq!(clashes("side", cx), [""; 0]);
}

/// A server that Grace has pushed a change of the first file to.
fn with_a_colleague() -> tempfile::TempDir {
    let dir = repository();
    git(dir.path(), ["switch", "--detach", "HEAD"]);
    std::fs::write(dir.path().join("first"), "theirs").unwrap();
    git(
        dir.path(),
        [
            "-c",
            "user.name=Grace",
            "-c",
            "user.email=grace@example.com",
            "commit",
            "-am",
            "better first",
        ],
    );
    git(
        dir.path(),
        ["update-ref", "refs/remotes/origin/topic", "HEAD"],
    );
    git(dir.path(), ["switch", "main"]);
    std::fs::write(dir.path().join("first"), "ours").unwrap();
    std::fs::write(dir.path().join("second"), "ours, too").unwrap();
    dir
}

#[gpui_kit::test]
async fn the_work_of_a_colleague_is_told_before_the_commit(cx: &mut TestAppContext) {
    let f = Fixture::open(with_a_colleague(), cx).await;
    f.dispatch(GoToChanges, cx);
    let theirs = f.git(["rev-parse", "origin/topic"]);
    let theirs: rgit_core::ObjectId = theirs.parse().unwrap();
    cx.update(|cx| {
        let repository = f.repository(cx);
        let [overlap] = repository.overlaps("first") else {
            panic!("{:?}", repository.overlaps("first"));
        };
        assert_eq!(overlap.branch, "origin/topic");
        assert_eq!(overlap.touch.author, "Grace");
        assert!(overlap.is_same_lines);
        assert!(repository.overlaps("second").is_empty());
    });
    let mark = |file: &str, window: &Window| {
        let ids =
            ["others ", "others unstaged"].map(|list| SharedString::from(format!("{list}{file}")));
        ids.into_iter()
            .find(|id| window.try_find(id.clone()).is_some())
    };
    f.in_window(cx, |window, cx| {
        assert_eq!(mark("second", window), None);
        window.click(mark("first", window).unwrap(), cx);
    });
    cx.update(|cx| {
        let selected = f.project(cx).history().read(cx).selected();
        assert!(
            matches!(selected, Some(Selection::Commit { id, .. }) if id == theirs),
            "{selected:?}"
        );
    });

    // Taken over: there is nothing to say any more.
    f.git(["restore", "--source=origin/topic", "first"]);
    f.dispatch(actions::Refresh, cx);
    cx.update(|cx| assert!(f.repository(cx).overlaps("first").is_empty()));
}

#[gpui_kit::test]
async fn files_are_dropped_on_an_earlier_commit(cx: &mut TestAppContext) {
    let dir = repository();
    std::fs::write(dir.path().join("first"), "first, corrected").unwrap();
    std::fs::write(dir.path().join("second"), "not yet").unwrap();
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| session::update(cx, |session| session.settings.separate_changes = false));
    f.dispatch(GoToChanges, cx);
    let first = f.git(["rev-parse", "HEAD~1"]);
    f.in_window(cx, |window, cx| {
        let from = window.find("first").bounds().center();
        let to = window.find(SharedString::from(first)).bounds().center();
        window.drag(from, to, cx);
    });
    assert_eq!(f.git(["show", "HEAD~1:first"]), "first, corrected");
    assert_eq!(f.git(["log", "--format=%s"]), "second\nfirst");
    assert_eq!(f.git(["status", "--porcelain"]), "M second");
    f.dispatch(Undo, cx);
    assert_eq!(f.git(["show", "HEAD~1:first"]), "first");
    assert_eq!(f.git(["diff", "--name-only"]), "first\nsecond");
}

#[gpui_kit::test]
async fn the_commit_for_a_change_is_chosen_from_a_list(cx: &mut TestAppContext) {
    let dir = repository();
    std::fs::write(dir.path().join("first"), "first, corrected").unwrap();
    let f = Fixture::open(dir, cx).await;
    f.dispatch(actions::Ask(actions::Question::AddTo { paths: None }), cx);
    // The one that has changed the file comes first.
    f.in_window(cx, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.press("enter", cx);
    });
    assert_eq!(f.git(["show", "HEAD~1:first"]), "first, corrected");
    assert_eq!(f.git(["status", "--porcelain"]), "");
    // Without changes there is nothing to ask.
    f.dispatch(actions::Ask(actions::Question::AddTo { paths: None }), cx);
    f.in_window(cx, |window, cx| assert!(!window.has_active_dialog(cx)));
}

#[gpui_kit::test]
async fn a_branch_opens_in_a_worktree_of_its_own(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    let beside = tempfile::tempdir().unwrap();
    let place = beside.path().join("there");
    f.dispatch(
        actions::Ask(actions::Question::NewWorktree {
            branch: Some("side".into()),
            from: WorktreeFrom::Existing,
        }),
        cx,
    );
    f.in_window(cx, |window, cx| {
        window.press("ctrl-a", cx);
        window.input(&place.to_string_lossy(), cx);
        window.press("enter", cx);
    });
    let tabs = |cx: &mut TestAppContext| cx.update(|cx| f.view.read(cx).len());
    assert_eq!(tabs(cx), 2);
    let branch = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let refs = f.repository(cx).refs().unwrap();
            refs.head.branch().unwrap().to_owned()
        })
    };
    assert_eq!(branch(cx), "side");
    f.dispatch(actions::PreviousTab, cx);
    f.dispatch(actions::Refresh, cx);
    assert_eq!(branch(cx), "main");
    f.in_window(cx, |window, _| {
        assert!(window.try_find("elsewhere side").is_some());
        assert!(window.try_find("Worktrees:there side").is_some());
    });

    let path = cx.update(|cx| {
        let refs = f.repository(cx).refs().unwrap();
        refs.elsewhere("side").unwrap().path.clone()
    });
    f.dispatch(
        Perform(Operation::RemoveWorktree {
            path: path.to_string_lossy().into_owned(),
        }),
        cx,
    );
    assert!(!place.exists());
    assert_eq!(tabs(cx), 1);
    // There is nothing left that could be opened again.
    f.dispatch(actions::ReopenTab, cx);
    assert_eq!(tabs(cx), 1);
    f.in_window(cx, |window, _| {
        assert!(window.try_find("elsewhere side").is_none());
    });
    f.dispatch(Undo, cx);
    assert!(place.join("first").exists());

    // Taking back the way it came closes its tab, too.
    f.dispatch(actions::OpenPath(place.clone()), cx);
    assert_eq!(tabs(cx), 2);
    f.dispatch(actions::PreviousTab, cx);
    f.dispatch(Undo, cx);
    assert!(!place.exists());
    assert_eq!(tabs(cx), 1);
}

/// Git notes the real place of a folder, whatever way led to it.
#[gpui_kit::test]
async fn a_folder_behind_a_link_is_the_same_folder(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    let (real, beside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let link = beside.path().join("link");
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&link, real.path()])
            .output();
        assert!(made.unwrap().status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(real.path(), &link).unwrap();

    let place = link.join("there");
    f.dispatch(
        Perform(Operation::AddWorktree {
            path: place.to_string_lossy().into_owned(),
            branch: "side".into(),
            from: WorktreeFrom::Existing,
        }),
        cx,
    );
    let tabs = |cx: &mut TestAppContext| cx.update(|cx| f.view.read(cx).len());
    assert_eq!(tabs(cx), 2);
    f.dispatch(actions::PreviousTab, cx);
    f.dispatch(actions::Refresh, cx);
    let path = cx.update(|cx| {
        let refs = f.repository(cx).refs().unwrap();
        refs.elsewhere("side").unwrap().path.clone()
    });
    // The other name for it leads to the same tab, and the tab goes with the folder.
    f.dispatch(actions::OpenPath(path.clone()), cx);
    assert_eq!(tabs(cx), 2);
    f.dispatch(actions::PreviousTab, cx);
    let path = path.to_string_lossy().into_owned();
    f.dispatch(Perform(Operation::RemoveWorktree { path }), cx);
    assert!(!place.exists());
    assert_eq!(tabs(cx), 1);
}

#[gpui_kit::test]
async fn the_palette_runs_what_was_chosen(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    f.dispatch(actions::ShowPalette, cx);
    f.in_window(cx, |window, cx| window.input("Summary of", cx));
    f.in_window(cx, |window, cx| window.press("enter", cx));
    f.in_window(cx, |window, cx| {
        assert!(!window.has_active_dialog(cx));
        assert_eq!(f.project(cx).screen(), Screen::Summary);
    });
}

#[gpui_kit::test]
async fn a_broken_commit_is_searched_for_in_the_graph(cx: &mut TestAppContext) {
    let dir = repository();
    for number in 0..6 {
        let name = format!("c{number}");
        std::fs::write(dir.path().join(&name), &name).unwrap();
        git(dir.path(), ["add", "."]);
        git(dir.path(), ["commit", "-m", &name]);
    }
    let f = Fixture::open(dir, cx).await;
    let id = |name: &str| -> rgit_core::ObjectId { f.git(["rev-parse", name]).parse().unwrap() };
    let (working, broken, guilty) = (id("main~6"), id("main"), id("main~3"));
    f.dispatch(Perform(Operation::StartBisect { working, broken }), cx);
    for _ in 0..4 {
        let is_found = cx.update(|cx| f.repository(cx).bisect().unwrap().found().is_some());
        if is_found {
            break;
        }
        // The commit that is asked about is the one on the screen.
        let head = f.git(["rev-parse", "HEAD"]);
        cx.update(|cx| {
            let selected = f.project(cx).history().read(cx).selected();
            assert!(
                matches!(selected, Some(Selection::Commit { id, .. }) if *id.to_string() == *head),
                "{selected:?}"
            );
        });
        let is_broken = f.git(["ls-files", "c2"]) == "c2";
        f.in_window(cx, |window, cx| {
            window.click(if is_broken { "broken" } else { "works" }, cx);
        });
    }
    cx.update(|cx| {
        assert_eq!(f.repository(cx).bisect().unwrap().found(), Some(guilty));
        let selected = f.project(cx).history().read(cx).selected();
        assert!(matches!(selected, Some(Selection::Commit { id, .. }) if id == guilty));
    });
    f.in_window(cx, |window, cx| window.click("end bisect", cx));
    assert_eq!(f.git(["branch", "--show-current"]), "main");
    cx.update(|cx| assert!(f.repository(cx).bisect().is_none()));
    f.in_window(cx, |window, _| {
        assert!(window.try_find("bisect").is_none());
    });
}

#[gpui_kit::test]
async fn a_search_goes_on_once_the_changes_are_out_of_the_way(cx: &mut TestAppContext) {
    let dir = repository();
    for number in 0..6 {
        let name = format!("c{number}");
        std::fs::write(dir.path().join(&name), &name).unwrap();
        git(dir.path(), ["add", "."]);
        git(dir.path(), ["commit", "-m", &name]);
    }
    let f = Fixture::open(dir, cx).await;
    let id = |name: &str| -> rgit_core::ObjectId { f.git(["rev-parse", name]).parse().unwrap() };
    let (working, broken) = (id("main~6"), id("main"));
    f.dispatch(Perform(Operation::StartBisect { working, broken }), cx);
    let head = f.git(["rev-parse", "HEAD"]);
    let newest = f.git(["log", "-1", "--format=%s"]);
    std::fs::write(f.dir.path().join(newest), "changed").unwrap();
    f.in_window(cx, |window, cx| window.click("broken", cx));
    assert_eq!(f.git(["rev-parse", "HEAD"]), head);
    f.in_window(cx, |window, _| {
        assert!(window.try_find("broken").is_none());
        assert!(window.try_find("stash for bisect").is_some());
    });
    f.git(["stash"]);
    f.dispatch(actions::Refresh, cx);
    f.in_window(cx, |window, cx| window.click("go on", cx));
    assert_ne!(f.git(["rev-parse", "HEAD"]), head);
    f.in_window(cx, |window, _| {
        assert!(window.try_find("broken").is_some());
    });
}

#[gpui_kit::test]
async fn a_function_tells_how_it_has_changed(cx: &mut TestAppContext) {
    let dir = repository();
    for (text, name) in [
        ("fn one() {\n    1\n}\n\nfn two() {\n    2\n}\n", "both"),
        ("fn one() {\n    1\n}\n\nfn two() {\n    3\n}\n", "only two"),
        ("fn one() {\n    4\n}\n\nfn two() {\n    3\n}\n", "only one"),
    ] {
        std::fs::write(dir.path().join("a.rs"), text).unwrap();
        git(dir.path(), ["add", "."]);
        git(dir.path(), ["commit", "-m", name]);
    }
    let f = Fixture::open(dir, cx).await;
    let head = f.git(["rev-parse", "HEAD"]);
    f.dispatch(
        Browse {
            commit: Some(head.parse().unwrap()),
            path: "a.rs".into(),
        },
        cx,
    );
    let viewer = cx.update(|cx| f.project(cx).explorer().read(cx).viewer().clone());
    cx.update(|cx| viewer.update(cx, |viewer, cx| viewer.tell(6..=6, cx)));
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(viewer.read(cx).told(), Some((Some("two"), 2))));
    // A click leads to the file in that commit.
    let then = f.git(["rev-parse", "HEAD~1"]);
    f.in_window(cx, |window, cx| {
        window.click(SharedString::from(format!("told {then}")), cx);
    });
    cx.update(|cx| {
        assert_eq!(viewer.read(cx).told(), None);
        assert_eq!(viewer.read(cx).view(), FileView::Content);
        let commit = f.project(cx).explorer().read(cx).commit().unwrap();
        assert_eq!(commit.to_string(), then);
    });
}

#[gpui_kit::test]
async fn submodules_open_in_a_tab_and_are_updated(cx: &mut TestAppContext) {
    let library = repository();
    let dir = repository();
    let from = library.path().to_string_lossy().into_owned();
    let add = ["-c", "protocol.file.allow=always", "submodule", "add", "--"];
    let add = GitCommand::new(add).arg(from).arg("lib");
    add.run(dir.path()).unwrap();
    git(dir.path(), ["commit", "-m", "library"]);
    git(&dir.path().join("lib"), ["checkout", "HEAD~1"]);
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| assert!(f.repository(cx).modules()[0].is_moved()));
    let update = Operation::UpdateModules {
        paths: vec!["lib".into()],
    };
    f.dispatch(Perform(update), cx);
    cx.update(|cx| assert!(!f.repository(cx).modules()[0].is_moved()));
    f.in_window(cx, |window, cx| window.double_click("Submodules:lib", cx));
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(f.repository(cx).name(), "lib"));
}

#[gpui_kit::test]
async fn the_files_follow_the_mouse_through_time(cx: &mut TestAppContext) {
    let dir = repository();
    for number in 0..6 {
        let name = format!("c{number}");
        std::fs::write(dir.path().join(&name), &name).unwrap();
        git(dir.path(), ["add", "."]);
        git(dir.path(), ["commit", "-m", &name]);
    }
    let f = Fixture::open(dir, cx).await;
    f.dispatch(ToggleExplorer, cx);
    let (first, last) = (f.git(["rev-parse", "main~7"]), f.git(["rev-parse", "main"]));
    let shown = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let explorer = f.project(cx).explorer().read(cx);
            let rows = explorer.rows().len();
            (explorer.commit().unwrap().to_string(), rows)
        })
    };
    assert_eq!(shown(cx), (last.clone(), 8));
    f.in_window(cx, |window, cx| {
        let strip = window.find("timeline").bounds();
        let y = strip.center().y;
        let from = point(strip.right() - px(2.), y);
        window.drag(from, point(strip.left() + px(2.), y), cx);
    });
    assert_eq!(shown(cx), (first.clone(), 1));
    // The graph on the other page has come along.
    cx.update(|cx| {
        let selected = f.project(cx).history().read(cx).selected();
        assert!(
            matches!(selected, Some(Selection::Commit { row: 7, .. })),
            "{selected:?}"
        );
    });
    f.in_window(cx, |window, cx| window.click("play history", cx));
    cx.update(|cx| assert!(f.project(cx).explorer().read(cx).is_playing()));
    for _ in 0..20 {
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
    }
    assert_eq!(shown(cx), (last, 8));
    cx.update(|cx| assert!(!f.project(cx).explorer().read(cx).is_playing()));
}

#[gpui_kit::test]
async fn remarks_stand_between_the_lines_of_a_request(cx: &mut TestAppContext) {
    let dir = repository();
    let write = |text: &str| std::fs::write(dir.path().join("a.txt"), text).unwrap();
    let id = || git(dir.path(), ["rev-parse", "HEAD"]).parse::<ObjectId>();
    write("one\ntwo\nthree\n");
    git(dir.path(), ["add", "."]);
    git(dir.path(), ["commit", "-m", "before"]);
    let base = id().unwrap();
    write("one\n2\nthree\n");
    git(dir.path(), ["commit", "-am", "after"]);
    let head = id().unwrap();
    let f = Fixture::open(dir, cx).await;
    // A button cannot be clicked while it is still coming in.
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));

    let request = Request {
        number: 7,
        title: "Digits".into(),
        author: "bob".into(),
        from: "digits".into(),
        into: "main".into(),
        head: head.to_string(),
        page: String::new(),
        is_draft: false,
    };
    let place = |old, new| Place {
        path: "a.txt".into(),
        from: None,
        old,
        new,
    };
    let thread = |id: &str, place: Option<Place>, texts: &[&str]| Thread {
        id: id.into(),
        place,
        is_resolved: false,
        key: Some(format!("key {id}")),
        can_reply: true,
        remarks: texts
            .iter()
            .map(|text| Remark {
                author: "ada".into(),
                text: (*text).into(),
                time: 0,
            })
            .collect(),
    };
    let about = About {
        project: rgit_hosting::Project {
            service: Service::GitHub,
            host: "test".into(),
            path: "ada/engine".into(),
        },
        account: Account {
            service: Service::GitHub,
            host: "test".into(),
            organisation: None,
            name: "eve".into(),
            has_token: false,
        },
        request: request.clone(),
        comparison: Comparison::Between(base, head),
        news: None,
    };
    let discussion = cx.update(|cx| f.project(cx).discussion().clone());
    let files = cx.update(|cx| f.project(cx).files().clone());
    cx.update(|cx| {
        discussion.update(cx, |discussion, cx| discussion.begin(about.clone(), cx));
        let showing = Showing::Request {
            request: Box::new(request),
            checks: Checks::None,
            base,
            head,
            words: ("pull request", "GitHub"),
            news: None,
            is_only_new: false,
        };
        files.update(cx, |files, cx| files.show(showing, cx));
    });
    cx.run_until_parked();
    let talk = |cx: &mut TestAppContext| cx.update(|cx| f.project(cx).diff().read(cx).talk());
    assert!(talk(cx).is_empty());

    let review = Review {
        threads: vec![
            thread(
                "1",
                Some(place(Some(2), None)),
                &["Why?", "Because\nof that"],
            ),
            thread("2", Some(place(None, Some(2))), &["Better"]),
            thread("3", Some(place(None, None)), &["Gone"]),
            thread("4", None, &["Nice"]),
            // Its line is not among the changes.
            thread("5", Some(place(None, Some(900))), &["Far away"]),
        ],
        approved_by: vec!["eve".into()],
        refused_by: Vec::new(),
    };
    cx.update(|cx| {
        discussion.update(cx, |discussion, cx| discussion.arrived(Ok(review), cx));
    });
    cx.run_until_parked();
    let all = ["Why?", "Because", "of that", "Better", "Far away"];
    assert_eq!(talk(cx), all);
    // Side by side they are the same.
    cx.update(|cx| session::update(cx, |session| session.settings.split_diff = true));
    cx.run_until_parked();
    assert_eq!(talk(cx), all);

    // Every way to say something leads to a form, and nothing is sent without words.
    let answer = actions::Say(actions::Saying::Answer("4".into()));
    for button in [
        Some("comment"),
        Some("request changes"),
        Some("reply 1"),
        None,
    ] {
        match button {
            Some(button) => f.in_window(cx, |window, cx| window.click(button, cx)),
            None => f.dispatch(answer.clone(), cx),
        }
        cx.run_until_parked();
        f.in_window(cx, |window, cx| {
            assert!(window.has_active_dialog(cx), "{button:?}");
            window.click("submit", cx);
            assert!(window.has_active_dialog(cx), "{button:?}");
            window.click("cancel", cx);
        });
        cx.run_until_parked();
    }

    f.in_window(cx, |window, _| {
        assert!(window.try_find("settle 1").is_some());
    });

    // What could not be sent stays, but never goes to a request that was opened meanwhile.
    let write = |text: &'static str, cx: &mut TestAppContext| {
        f.dispatch(answer.clone(), cx);
        f.in_window(cx, |window, cx| window.input(text, cx));
        let empty = Review::default();
        cx.update(|cx| {
            discussion.update(cx, |discussion, cx| discussion.arrived(Ok(empty), cx));
        });
        cx.run_until_parked();
    };
    write("for seven", cx);
    f.in_window(cx, |window, cx| window.click("submit", cx));
    cx.run_until_parked();
    f.in_window(cx, |window, cx| {
        assert!(window.has_active_dialog(cx), "the text is lost");
        window.click("submit", cx);
        let mut other = about.clone();
        other.request.number = 8;
        discussion.update(cx, |discussion, cx| discussion.begin(other, cx));
    });
    cx.run_until_parked();
    f.in_window(cx, |window, cx| assert!(!window.has_active_dialog(cx)));
    let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("for seven"));

    // Another commit has no remarks, and nobody can add any.
    cx.update(|cx| files.update(cx, |files, cx| files.show(Showing::Commit(head), cx)));
    cx.run_until_parked();
    assert!(talk(cx).is_empty());
    f.in_window(cx, |window, _| {
        assert!(window.try_find("comment").is_none())
    });
}

#[gpui_kit::test]
async fn an_account_is_connected_in_two_steps(cx: &mut TestAppContext) {
    let dir = repository();
    git(
        dir.path(),
        [
            "remote",
            "add",
            "origin",
            "https://127.0.0.1:1/ada/engine.git",
        ],
    );
    let f = Fixture::open(dir, cx).await;
    f.dispatch(actions::ConnectAccount, cx);
    // The server of the open repository is offered first, and its address is filled in.
    f.in_window(cx, |window, cx| {
        assert!(window.try_find("submit").is_none());
        window.click("where it lives", cx);
    });
    f.in_window(cx, |window, cx| {
        assert!(window.try_find("submit").is_some());
        assert!(window.try_find("create token").is_none());
        window.click("submit", cx);
    });
    // Nobody answers there: it is said in the dialog, which stays as it is.
    f.in_window(cx, |window, cx| {
        assert!(window.try_find("connect note").is_some());
        window.click("back", cx);
    });

    // Without what the service needs nothing is asked, and the dialog says what is missing.
    for (card, takes_token) in [
        ("GitHub", false),
        ("GitLab", true),
        ("Bitbucket", true),
        ("Azure DevOps", false),
        ("Codeberg", true),
        ("Forgejo", true),
        ("Another server", false),
    ] {
        f.in_window(cx, |window, cx| window.click(card, cx));
        f.in_window(cx, |window, cx| {
            assert_eq!(
                window.try_find("create token").is_some(),
                takes_token,
                "{card}"
            );
            assert!(window.try_find("connect note").is_none(), "{card}");
            // This one is ready as it is, and would ask Git.
            if card != "GitHub" {
                window.click("submit", cx);
            }
        });
        f.in_window(cx, |window, cx| {
            let says = window.try_find("connect note").is_some();
            assert_eq!(says, card != "GitHub", "{card}");
            assert!(window.has_active_dialog(cx));
            window.click("back", cx);
        });
    }

    // Once there is an account for the server, it is not offered any more.
    cx.update(|cx| {
        session::update(cx, |session| {
            session.accounts.push(Account {
                service: Service::Forgejo,
                host: "127.0.0.1:1".into(),
                organisation: None,
                name: "ada".into(),
                has_token: true,
            });
        });
    });
    f.in_window(cx, |window, cx| window.click("cancel", cx));
    f.dispatch(actions::ConnectAccount, cx);
    f.in_window(cx, |window, _| {
        assert!(window.try_find("GitHub").is_some());
        assert!(window.try_find("where it lives").is_none());
    });
}

fn run(id: u64, commit: &str, state: RunState) -> Run {
    Run {
        id,
        number: id,
        title: format!("Try {id}"),
        workflow: "Tests".into(),
        branch: "main".into(),
        commit: commit.into(),
        author: "ada".into(),
        state,
        began: 1_000,
        ended: Some(1_090),
        page: "https://example.com".into(),
    }
}

fn job(id: u64, name: &str, state: RunState) -> Job {
    Job {
        id,
        name: name.into(),
        stage: String::new(),
        state,
        may_fail: false,
        began: Some(1_000),
        ended: Some(1_080),
        page: String::new(),
        steps: Vec::new(),
        home: String::new(),
    }
}

#[gpui_kit::test]
async fn a_failed_run_leads_from_the_graph_to_the_line_that_broke(cx: &mut TestAppContext) {
    let dir = repository();
    let url = "https://github.com/ada/engine.git";
    git(dir.path(), ["remote", "add", "origin", url]);
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/sum.rs"), "one\ntwo\nthree\n").unwrap();
    git(dir.path(), ["add", "."]);
    git(dir.path(), ["commit", "-m", "sum"]);
    let head = git(dir.path(), ["rev-parse", "HEAD"]);
    let fixture = Fixture::open(dir, cx).await;
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));

    // Without an account the page says what to do.
    fixture.dispatch(ShowRuns, cx);
    cx.run_until_parked();
    fixture.in_window(cx, |window, cx| {
        window.render_frame(cx);
        assert_eq!(fixture.project(cx).screen(), Screen::Runs);
        assert!(window.try_find("connect").is_some());
    });
    fixture.dispatch(actions::ShowGit, cx);

    // The list marks the commits.
    let mark = format!("row checks {head}");
    fixture.in_window(cx, |window, cx| {
        let watch = fixture.project(cx).watch().clone();
        let list = vec![
            run(2, &head, RunState::Failed),
            run(1, &head, RunState::Passed),
        ];
        watch.update(cx, |watch, cx| watch.arrived(list, cx));
        window.render_frame(cx);
        window.click(SharedString::from(mark), cx);
    });
    cx.run_until_parked();

    // The run opens at the job that failed, and its log at the reason.
    fixture.in_window(cx, |_, cx| {
        assert_eq!(fixture.project(cx).screen(), Screen::Runs);
        let runs = fixture.project(cx).runs().clone();
        runs.update(cx, |runs, cx| {
            let jobs = vec![
                job(20, "lint", RunState::Passed),
                job(21, "test", RunState::Failed),
            ];
            runs.arrived(run(2, &head, RunState::Failed), jobs, cx);
            assert_eq!(runs.chosen_job().unwrap().name, "test");
            let text = "##[group]Prepare\nhidden\n##[endgroup]\n\
                error: wrong at /home/runner/work/engine/src/sum.rs:3:1\n\
                ##[error]Process completed with exit code 1.\n";
            runs.log_arrived(21, Some(Log::read(text.as_bytes(), false)), "", cx);
            assert_eq!(runs.text().len(), 3, "a part is closed");
            assert!(runs.marked_text().unwrap().starts_with("error: wrong"));
        });
    });
    cx.run_until_parked();
    fixture.in_window(cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("job 21").is_some());
        assert!(window.try_find("log 0 0").is_some());
        // The map leads to a job, and back to the one that failed.
        window.click("pill 20", cx);
        let runs = fixture.project(cx).runs().clone();
        assert_eq!(runs.read(cx).chosen_job().unwrap().id, 20);
        window.click("pill 21", cx);
        assert_eq!(runs.read(cx).chosen_job().unwrap().id, 21);
    });

    // From there to the line in the file, and back to the log.
    fixture.dispatch(OpenSelected, cx);
    cx.run_until_parked();
    fixture.in_window(cx, |_, cx| {
        let project = fixture.project(cx);
        assert_eq!(project.screen(), Screen::Files);
        assert_eq!(project.explorer().read(cx).path(), "src/sum.rs");
    });
    fixture.dispatch(GoBack, cx);
    cx.run_until_parked();
    fixture.in_window(cx, |window, cx| {
        assert_eq!(fixture.project(cx).screen(), Screen::Runs);
        assert!(fixture.project(cx).runs().read(cx).marked_text().is_some());
        // Escape leads to the graph.
        window.press("escape", cx);
    });
    cx.run_until_parked();
    fixture.in_window(cx, |_, cx| {
        assert_eq!(fixture.project(cx).screen(), Screen::Git);
    });
}

#[gpui_kit::test]
async fn the_bars_of_the_last_runs_choose_one_and_the_screen_is_remembered(
    cx: &mut TestAppContext,
) {
    let dir = repository();
    let url = "https://github.com/ada/engine.git";
    git(dir.path(), ["remote", "add", "origin", url]);
    let head = git(dir.path(), ["rev-parse", "HEAD"]);
    let place = tempfile::tempdir().unwrap();
    let file = place.path().join("session.json");
    let fixture = Fixture::open_saving(dir, Some(file.clone()), cx).await;
    fixture.dispatch(ShowRuns, cx);
    cx.run_until_parked();
    fixture.in_window(cx, |_, cx| {
        let watch = fixture.project(cx).watch().clone();
        let list = vec![
            run(3, &head, RunState::Running),
            run(2, &head, RunState::Failed),
            run(1, &head, RunState::Passed),
        ];
        watch.update(cx, |watch, cx| watch.arrived(list, cx));
    });
    cx.run_until_parked();
    fixture.in_window(cx, |window, cx| {
        window.render_frame(cx);
        let runs = fixture.project(cx).runs().clone();
        assert_eq!(runs.read(cx).chosen(), Some(3));
        window.click("bar 1", cx);
        assert_eq!(runs.read(cx).chosen(), Some(1));
    });
    let fixture = fixture.restart(&file, cx).await;
    cx.update(|cx| assert_eq!(fixture.project(cx).screen(), Screen::Runs));
}

#[gpui_kit::test]
async fn a_commit_under_the_wrong_name_is_a_question(cx: &mut TestAppContext) {
    let dir = repository();
    let remote = "https://github.com/Work/engine.git";
    git(dir.path(), ["remote", "add", "origin", remote]);
    std::fs::write(dir.path().join("a"), "a").unwrap();
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| {
        session::update(cx, |session| {
            session.settings.animations = Motion::Off;
            session.people = vec![rgit::authors::Person {
                name: "Ada at Work".into(),
                email: "ada@work.example".into(),
                places: vec!["github.com/work".into()],
            }];
        });
    });
    cx.run_until_parked();
    let head = f.git(["rev-parse", "HEAD"]);
    f.type_message("Add a", cx);
    f.dispatch(actions::Commit, cx);
    cx.run_until_parked();
    assert_eq!(
        f.git(["rev-parse", "HEAD"]),
        head,
        "nothing has happened yet"
    );

    f.in_window(cx, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.render_frame(cx);
        window.click("use author", cx);
    });
    cx.run_until_parked();
    let last = || f.git(["log", "-1", "--format=%s %ae"]);
    assert_eq!(last(), "Add a ada@work.example");

    // From now on it is right.
    std::fs::write(f.dir.path().join("b"), "b").unwrap();
    f.dispatch(actions::Refresh, cx);
    f.type_message("Add b", cx);
    f.dispatch(actions::Commit, cx);
    cx.run_until_parked();
    assert_eq!(last(), "Add b ada@work.example");
}

/// Nobody answers there.
fn nowhere() -> Account {
    Account {
        service: Service::GitHub,
        host: "127.0.0.1:1".into(),
        organisation: None,
        name: "ada".into(),
        has_token: true,
    }
}

/// A server that ends every call at once. A port where nobody listens takes seconds to say so.
fn hangs_up() -> String {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let host = server.local_addr().unwrap().to_string();
    std::thread::spawn(move || server.incoming().for_each(drop));
    host
}

fn matter(number: u64, role: Role) -> Matter {
    Matter {
        project: rgit_hosting::Project {
            service: Service::GitHub,
            host: "127.0.0.1:1".into(),
            path: "ada/engine".into(),
        },
        request: Request {
            number,
            title: format!("Request {number}"),
            author: "leo".into(),
            from: "search".into(),
            into: "main".into(),
            head: "abc".into(),
            page: format!("https://example.com/{number}"),
            is_draft: false,
        },
        role,
        verdict: Verdict::None,
        checks: Checks::None,
        updated: 1_000,
        remarks: 0,
        last: None,
    }
}

#[gpui_kit::test]
async fn news_are_told_and_lead_to_their_place(cx: &mut TestAppContext) {
    let dir = repository();
    let url = "http://127.0.0.1:1/ada/engine.git";
    git(dir.path(), ["remote", "add", "origin", url]);
    let head = git(dir.path(), ["rev-parse", "HEAD"]);
    let place = tempfile::tempdir().unwrap();
    let file = place.path().join("session.json");
    let f = Fixture::open_saving(dir, Some(file.clone()), cx).await;
    cx.update(|cx| {
        rgit::inbox::introduce(cx);
        session::update(cx, |session| {
            session.settings.animations = Motion::Off;
            session.accounts.push(nowhere());
        });
    });
    cx.run_until_parked();
    let inbox = cx.update(|cx| f.view.read(cx).inbox().clone());
    let answer = |matters: Vec<Matter>, cx: &mut TestAppContext| {
        cx.update(|cx| {
            inbox.update(cx, |inbox, cx| inbox.arrived(&nowhere(), Ok(matters), cx));
        });
        cx.run_until_parked();
    };
    let notes = |cx: &mut TestAppContext| {
        let mut count = 0;
        f.in_window(cx, |window, cx| count = window.notifications(cx).len());
        count + cx.shown_system_notifications().len()
    };
    // What was there before is no news.
    let before = notes(cx);
    answer(vec![matter(1, Role::Reviewer)], cx);
    assert_eq!(notes(cx), before);
    answer(
        vec![matter(1, Role::Reviewer), matter(2, Role::Reviewer)],
        cx,
    );
    assert_eq!(notes(cx), before + 1);

    // A pipeline of mine in an open tab. That of somebody else is not told.
    let runs = |state, author: &str, cx: &mut TestAppContext| {
        cx.update(|cx| {
            let watch = f.project(cx).watch().clone();
            let mut list = vec![run(7, &head, state)];
            list[0].author = author.into();
            watch.update(cx, |watch, cx| watch.arrived(list, cx));
        });
        cx.run_until_parked();
    };
    runs(RunState::Running, "leo", cx);
    runs(RunState::Failed, "leo", cx);
    assert_eq!(notes(cx), before + 1);
    runs(RunState::Running, "ada", cx);
    runs(RunState::Failed, "ada", cx);
    assert_eq!(notes(cx), before + 2);

    // The page counts what waits, and a click leads to the run.
    f.dispatch(actions::ShowMine, cx);
    cx.run_until_parked();
    f.in_window(cx, |window, cx| {
        window.render_frame(cx);
        assert!(f.view.read(cx).shows_mine());
        assert_eq!(inbox.read(cx).waiting(), 2);
        assert!(window.try_find("matter https://example.com/2").is_some());
    });
    let project = matter(1, Role::Author).project;
    let target = rgit::inbox::Target {
        project,
        goal: rgit::inbox::Goal::Run(7),
        page: String::new(),
    };
    f.dispatch(actions::GoTo(target), cx);
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(!f.view.read(cx).shows_mine());
        assert_eq!(f.project(cx).screen(), Screen::Runs);
        assert_eq!(f.project(cx).runs().read(cx).chosen(), Some(7));
    });

    // It is there again after a restart.
    f.dispatch(actions::ShowMine, cx);
    let f = f.restart(&file, cx).await;
    cx.update(|cx| assert!(f.view.read(cx).shows_mine()));
}

#[gpui_kit::test]
async fn forgotten_work_is_listed_and_opens(cx: &mut TestAppContext) {
    let server = tempfile::tempdir().unwrap();
    let dir = repository();
    let url = server.path().to_string_lossy().into_owned();
    git(dir.path(), ["init", "--bare", &url]);
    git(dir.path(), ["remote", "add", "origin", &url]);
    git(dir.path(), ["push", "origin", "side"]);
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));
    f.dispatch(actions::ShowMine, cx);
    cx.run_until_parked();
    let path = cx.update(|cx| session::session(cx).recent[0].path.clone());
    let row = SharedString::from(format!("left {}", path.display()));
    f.in_window(cx, |window, cx| {
        let inbox = f.view.read(cx).inbox().read(cx);
        let unsent = &inbox.left()[0].unsent;
        assert_eq!((&*unsent[0].branch, unsent[0].count), ("main", 1));
        window.render_frame(cx);
        window.click(row, cx);
    });
    cx.run_until_parked();
    cx.update(|cx| assert!(!f.view.read(cx).shows_mine()));
}

/// Three branches on each other: `one`, `two` and `three`. `one` has got a commit since then.
fn stack() -> tempfile::TempDir {
    let dir = repository();
    let mut parent = "main".to_owned();
    for name in ["one", "two", "three"] {
        git(dir.path(), ["switch", "-c", name]);
        std::fs::write(dir.path().join(format!("{name}.txt")), name).unwrap();
        git(dir.path(), ["add", "."]);
        git(dir.path(), ["commit", "-m", &format!("About {name}")]);
        let base = git(dir.path(), ["rev-parse", &parent]);
        let key = |key: &str| format!("branch.{name}.rgit-{key}");
        git(dir.path(), ["config", &key("parent"), &parent]);
        git(dir.path(), ["config", &key("base"), &base]);
        name.clone_into(&mut parent);
    }
    git(dir.path(), ["switch", "one"]);
    std::fs::write(dir.path().join("more.txt"), "more").unwrap();
    git(dir.path(), ["add", "."]);
    git(dir.path(), ["commit", "-m", "More"]);
    git(dir.path(), ["switch", "three"]);
    dir
}

/// The branch whose part of the stack is on the screen, and what the stack needs next.
fn on_stack(f: &Fixture, cx: &mut TestAppContext) -> Option<(String, Next)> {
    cx.update(|cx| {
        let project = f.project(cx);
        let Showing::Branch(added) = project.files().read(cx).showing() else {
            return None;
        };
        let next = project.stack().read(cx).next(cx);
        Some((added.branch.to_string(), next))
    })
}

#[gpui_kit::test]
async fn a_stack_is_opened_and_restacked(cx: &mut TestAppContext) {
    let f = Fixture::open(stack(), cx).await;
    assert_eq!(on_stack(&f, cx), None);
    f.dispatch(actions::ShowStack, cx);
    let (branch, next) = on_stack(&f, cx).unwrap();
    assert_eq!(branch, "three");
    let Next::Restack { operation, clash } = next else {
        panic!("{next:?}");
    };
    assert_eq!(clash, None);
    let files = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let rows = f.project(cx).files().read(cx).rows().iter();
            rows.map(|row| row.path.clone()).collect::<Vec<_>>()
        })
    };
    // Only what this branch adds, and not what is below it.
    assert_eq!(files(cx), ["three.txt"]);

    f.dispatch(actions::Perform(operation), cx);
    assert_eq!(on_stack(&f, cx), Some(("three".into(), Next::Nothing)));
    let subjects = f.git(["log", "--format=%s", "main..three"]);
    assert_eq!(subjects, "About three\nAbout two\nMore\nAbout one");
    // One step takes all of it back.
    f.dispatch(actions::Undo, cx);
    assert!(matches!(on_stack(&f, cx), Some((_, Next::Restack { .. }))));

    // The arrows go from branch to branch, and any way to the graph leaves the page.
    f.dispatch(actions::OpenStack("two".into()), cx);
    assert_eq!(files(cx), ["two.txt"]);
    f.dispatch(actions::GoToHead, cx);
    assert_eq!(on_stack(&f, cx), None);
    f.dispatch(actions::OpenStack("one".into()), cx);
    f.dispatch(actions::GoToChanges, cx);
    let showing = cx.update(|cx| f.project(cx).files().read(cx).showing().clone());
    assert_eq!(showing, Showing::Working);
}

#[gpui_kit::test]
async fn a_conflict_in_a_stack_leads_back_to_it(cx: &mut TestAppContext) {
    let dir = stack();
    git(dir.path(), ["switch", "one"]);
    std::fs::write(dir.path().join("two.txt"), "other").unwrap();
    git(dir.path(), ["add", "."]);
    git(dir.path(), ["commit", "-m", "Clash"]);
    let f = Fixture::open(dir, cx).await;
    f.dispatch(actions::OpenStack("two".into()), cx);
    let (_, next) = on_stack(&f, cx).unwrap();
    let Next::Restack { operation, clash } = next else {
        panic!("{next:?}");
    };
    // It is known before.
    assert_eq!(clash, Some(("two".into(), 1)));
    f.dispatch(actions::Perform(operation), cx);
    let expected = Next::Resolve {
        branch: Some("two".into()),
        files: 1,
    };
    assert_eq!(on_stack(&f, cx), Some(("two".into(), expected)));
    f.in_window(cx, |window, cx| window.click("resolve", cx));
    let is_conflict = cx.update(|cx| f.project(cx).merge().read(cx).is_active());
    assert!(is_conflict);
    assert_eq!(on_stack(&f, cx), None);

    std::fs::write(f.dir.path().join("two.txt"), "both").unwrap();
    f.dispatch(
        actions::Perform(Operation::Stage {
            paths: vec!["two.txt".into()],
        }),
        cx,
    );
    f.dispatch(
        actions::Perform(Operation::Continue(rgit_core::Progress::Rebase)),
        cx,
    );
    assert_eq!(on_stack(&f, cx), Some(("two".into(), Next::Nothing)));
    assert_eq!(f.git(["show", "three:two.txt"]), "both");
}

#[gpui_kit::test]
async fn a_stack_begins_with_a_branch_on_top(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    f.dispatch(actions::ShowStack, cx);
    // There is none, so it asks for the first branch. It cannot be answered before it is known.
    f.in_window(cx, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.close_all_dialogs(cx);
    });
    let main = f.git(["rev-parse", "main"]).parse().unwrap();
    let operation = Operation::StackBranch {
        name: "one".into(),
        on: "main".into(),
        at: main,
        links: Vec::new(),
    };
    f.dispatch(actions::Perform(operation), cx);
    assert_eq!(on_stack(&f, cx).unwrap().0, "one");
    assert_eq!(f.git(["branch", "--show-current"]), "one");
}

#[gpui_kit::test]
async fn an_open_stack_is_there_again_after_a_restart(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("session.json");
    let f = Fixture::open_saving(stack(), Some(file.clone()), cx).await;
    f.dispatch(actions::OpenStack("two".into()), cx);
    let f = f.restart(&file, cx).await;
    assert_eq!(on_stack(&f, cx).unwrap().0, "two");
}

/// The request goes from `work` into `main`, and both are on the server as they are here.
#[gpui_kit::test]
async fn a_request_shows_what_is_new_since_the_last_look(cx: &mut TestAppContext) {
    let dir = repository();
    let at = dir.path().to_owned();
    let save = |name: &str, text: &str| {
        std::fs::write(at.join(name), text).unwrap();
        git(&at, ["add", "."]);
        git(&at, ["commit", "-m", name]);
    };
    let send = || {
        for name in ["main", "work"] {
            let there = format!("refs/remotes/origin/{name}");
            git(&at, ["update-ref", &there, name]);
        }
    };
    let host = hangs_up();
    let address = format!("https://{host}/ada/engine.git");
    git(&at, ["remote", "add", "origin", &address]);
    git(&at, ["checkout", "-b", "work"]);
    save("a.txt", "one\ntwo\n");
    send();
    let file = dir.path().join(".git/session.json");
    let f = Fixture::open_saving(dir, Some(file.clone()), cx).await;
    cx.update(|cx| {
        session::update(cx, |session| {
            session.settings.animations = Motion::Off;
            session.accounts.push(Account { host, ..nowhere() });
        });
    });
    cx.run_until_parked();

    let list = |f: &Fixture, cx: &mut TestAppContext| {
        let request = Request {
            number: 7,
            title: "Lines".into(),
            author: "bob".into(),
            from: "work".into(),
            into: "main".into(),
            head: f.git(["rev-parse", "work"]),
            page: String::new(),
            is_draft: false,
        };
        cx.update(|cx| {
            let repository = f.project(cx).repository().clone();
            repository.update(cx, |repository, cx| repository.refresh(cx));
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let requests = f.project(cx).requests().clone();
            requests.update(cx, |requests, cx| {
                requests.arrived(Ok((vec![request], HashMap::new())), cx);
            });
        });
        cx.run_until_parked();
    };
    let open = |f: &Fixture, cx: &mut TestAppContext| {
        f.dispatch(actions::OnRequest(7, actions::RequestStep::Show), cx);
        cx.run_until_parked();
    };
    let names = |f: &Fixture, cx: &mut TestAppContext| -> Vec<String> {
        cx.update(|cx| {
            let files = f.project(cx).files().read(cx);
            files.rows().iter().map(|row| row.path.clone()).collect()
        })
    };
    let has = |f: &Fixture, id: &'static str, cx: &mut TestAppContext| {
        let mut found = false;
        f.in_window(cx, |window, _| found = window.try_find(id).is_some());
        found
    };
    list(&f, cx);
    open(&f, cx);
    assert_eq!(names(&f, cx), ["a.txt"]);
    assert!(!has(&f, "New", cx), "nothing to compare with yet");
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();

    // The author goes on, and takes over what is new in the target.
    save("b.txt", "new");
    git(&at, ["checkout", "main"]);
    save("theirs.txt", "not of the request");
    git(&at, ["checkout", "work"]);
    git(&at, ["merge", "--no-edit", "main"]);
    send();
    list(&f, cx);
    assert!(has(&f, "news 7", cx));
    open(&f, cx);
    assert_eq!(names(&f, cx), ["b.txt"]);
    f.in_window(cx, |window, cx| window.click("All changes", cx));
    cx.run_until_parked();
    assert_eq!(names(&f, cx), ["a.txt", "b.txt"]);
    // The file on the screen stays.
    f.in_window(cx, |window, cx| window.click("New", cx));
    cx.run_until_parked();
    assert_eq!(names(&f, cx), ["b.txt"]);

    // A remark is about the line among all changes.
    let place = |new| Place {
        path: "b.txt".into(),
        from: None,
        old: None,
        new: Some(new),
    };
    let remark = |line| actions::Say(actions::Saying::Remark(Some(place(line))));
    for (line, is_there) in [(1, true), (900, false)] {
        f.dispatch(remark(line), cx);
        cx.run_until_parked();
        f.in_window(cx, |window, cx| {
            assert_eq!(window.has_active_dialog(cx), is_there, "line {line}");
            if is_there {
                window.click("cancel", cx);
            }
        });
        cx.run_until_parked();
    }

    // A glance does not count: the news are still there after a restart.
    f.dispatch(GoToChanges, cx);
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    assert!(has(&f, "news 7", cx));
    let f = f.restart(&file, cx).await;
    list(&f, cx);
    assert!(has(&f, "news 7", cx));
    open(&f, cx);
    assert_eq!(names(&f, cx), ["b.txt"]);
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    assert!(!has(&f, "news 7", cx));

    // Now it is known. Everything comes first, and the news can still be seen.
    f.dispatch(GoToChanges, cx);
    open(&f, cx);
    assert_eq!(names(&f, cx), ["a.txt", "b.txt"]);
    assert!(has(&f, "New", cx));

    // Only rewritten: there is nothing to choose.
    git(&at, ["commit", "--amend", "-m", "other words"]);
    send();
    list(&f, cx);
    f.dispatch(GoToChanges, cx);
    open(&f, cx);
    assert_eq!(names(&f, cx), ["a.txt", "b.txt"]);
    assert!(!has(&f, "New", cx));
}

/// A picture of one colour.
fn bitmap(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
    let line = (width * 3).next_multiple_of(4);
    let mut bytes = b"BM".to_vec();
    for number in [54 + line * height, 0, 54, 40, width, height] {
        bytes.extend(number.to_le_bytes());
    }
    bytes.extend([1, 0, 24, 0]);
    bytes.extend([0; 24]);
    for _ in 0..height {
        let mut row = color.repeat(width as usize);
        row.resize(line as usize, 0);
        bytes.extend(row);
    }
    bytes
}

#[gpui_kit::test]
async fn two_versions_of_a_picture_have_a_curtain_between_them(cx: &mut TestAppContext) {
    let dir = repository();
    let at = dir.path().to_owned();
    let save = |name: &str, bytes: &[u8]| std::fs::write(at.join(name), bytes).unwrap();
    save("a.bmp", &bitmap(64, 32, [200, 20, 20]));
    git(&at, ["add", "."]);
    git(&at, ["commit", "-m", "picture"]);
    save("a.bmp", &bitmap(128, 64, [20, 20, 200]));
    save("b.bmp", &bitmap(8, 8, [20, 200, 20]));
    save("c.bmp", b"BM\0 broken");
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));
    f.dispatch(GoToChanges, cx);
    let select = |name: &str, cx: &mut TestAppContext| {
        cx.update(|cx| {
            let files = f.project(cx).files().clone();
            files.update(cx, |files, cx| files.select_path(name, cx));
        });
        cx.run_until_parked();
    };
    let curtain = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let diff = f.project(cx).diff().read(cx);
            diff.compares_pictures().then(|| diff.curtain())
        })
    };
    select("a.bmp", cx);
    assert_eq!(curtain(cx), Some(0.5));
    f.in_window(cx, |window, cx| {
        let place = window.find("curtain").bounds();
        let from = place.center();
        window.drag(from, point(place.right() + px(40.), from.y), cx);
    });
    assert_eq!(curtain(cx), Some(1.));
    // The same picture is read again: the curtain stays where it was put.
    cx.update(|cx| {
        let repository = f.project(cx).repository().clone();
        repository.update(cx, |repository, cx| repository.refresh(cx));
    });
    cx.run_until_parked();
    assert_eq!(curtain(cx), Some(1.));
    f.in_window(cx, |window, cx| window.click("Side by side", cx));
    f.in_window(cx, |window, cx| {
        assert!(window.try_find("curtain").is_none());
        window.click("Curtain", cx);
    });
    f.in_window(cx, |window, _| {
        assert!(window.try_find("curtain").is_some())
    });

    // A new one has nothing to be compared with, and a broken one breaks nothing.
    for name in ["b.bmp", "c.bmp"] {
        select(name, cx);
        assert_eq!(curtain(cx), None, "{name}");
        f.in_window(cx, |window, _| {
            assert!(window.try_find("curtain").is_none());
        });
    }
    // Another picture begins in the middle.
    select("a.bmp", cx);
    assert_eq!(curtain(cx), Some(0.5));
}

fn shown<T>(f: &Fixture, cx: &mut TestAppContext, look: impl FnOnce(&Project, &App) -> T) -> T {
    cx.update(|cx| look(f.project(cx), cx))
}

#[gpui_kit::test]
async fn a_heap_of_changes_becomes_several_commits(cx: &mut TestAppContext) {
    let dir = repository();
    let write = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("docs/guide.md", "Read this.\n");
    write("src/lamp.rs", "fn lamp() {}\n");
    write("scratch/later.txt", "not yet\n");
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));
    f.dispatch(actions::SplitChanges, cx);
    cx.run_until_parked();
    let arranged = |f: &Fixture, cx: &mut TestAppContext| {
        shown(f, cx, |project, cx| {
            let split = project.split().read(cx);
            let names = split.arrangement().into_iter();
            names
                .map(|one| one.into_iter().map(str::to_owned).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        })
    };
    let all = arranged(&f, cx);
    assert_eq!(all.concat().len(), 3, "{all:?}");
    assert_eq!(all.len(), 2, "the code is a commit of its own: {all:?}");
    let ix_of = |all: &[Vec<String>], name: &str| {
        all.iter()
            .position(|one| one.iter().any(|path| path == name))
    };
    let later = ix_of(&all, "scratch/later.txt").unwrap();
    let split = shown(&f, cx, |project, _| project.split().clone());

    // One stays out, and a commit without a message is not made.
    f.in_window(cx, |window, cx| {
        split.update(cx, |split, cx| {
            let mut keys = split.keys(later);
            keys.retain(|(path, _)| path == "scratch/later.txt");
            split.put(&keys, rgit::split::Goal::Nowhere, window, cx);
        });
    });
    f.in_window(cx, |window, cx| window.click("make commits", cx));
    cx.run_until_parked();
    assert_eq!(f.git(["rev-list", "--count", "HEAD"]), "2");

    let named = [
        ("docs/guide.md", "Write a guide"),
        ("src/lamp.rs", "Add a lamp"),
    ];
    for (path, title) in named {
        let ix = ix_of(&arranged(&f, cx), path).unwrap();
        f.in_window(cx, |window, cx| {
            let subject = split.read(cx).subject(ix).unwrap().clone();
            subject.update(cx, |input, cx| input.set_value(title, window, cx));
        });
    }
    f.in_window(cx, |window, cx| window.click("make commits", cx));
    cx.run_until_parked();
    assert_eq!(f.git(["rev-list", "--count", "HEAD"]), "4");
    let titles = f.git(["log", "-2", "--format=%s"]);
    assert!(titles.contains("Write a guide") && titles.contains("Add a lamp"));
    assert_eq!(f.git(["status", "--porcelain"]), "?? scratch/");
    // The page has done its work.
    f.in_window(cx, |window, _| {
        assert!(window.try_find("make commits").is_none())
    });
    f.dispatch(Undo, cx);
    assert_eq!(f.git(["rev-list", "--count", "HEAD"]), "2");
    assert_eq!(f.git(["status", "--porcelain"]).lines().count(), 3);
}

/// A message belongs to its changes, wherever their commit goes.
#[gpui_kit::test]
async fn a_new_suggestion_keeps_messages_with_their_changes(cx: &mut TestAppContext) {
    let dir = repository();
    for (name, text) in [
        ("docs/guide.md", "Read this."),
        ("src/lamp.rs", "fn lamp() {}"),
    ] {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));
    f.dispatch(actions::SplitChanges, cx);
    cx.run_until_parked();
    let split = shown(&f, cx, |project, _| project.split().clone());
    let title_of = |path: &str, cx: &mut TestAppContext| {
        cx.update(|cx| {
            let split = split.read(cx);
            let all = split.arrangement();
            let ix = all.iter().position(|one| one.contains(&path)).unwrap();
            (ix, split.subject(ix).unwrap().read(cx).value().to_string())
        })
    };
    let (ix, _) = title_of("docs/guide.md", cx);
    assert_eq!(ix, 1, "code comes first");
    f.in_window(cx, |window, cx| {
        let subject = split.read(cx).subject(1).unwrap().clone();
        subject.update(cx, |input, cx| input.set_value("Write a guide", window, cx));
    });
    // Escape leaves the message, not the page.
    f.in_window(cx, |window, cx| {
        let subject = split.read(cx).subject(1).unwrap().read(cx);
        let subject = gpui_kit::Focusable::focus_handle(subject, cx);
        subject.focus(window, cx);
    });
    f.in_window(cx, |window, cx| window.press("escape", cx));
    f.in_window(cx, |window, cx| window.click("earlier 1", cx));
    assert_eq!(
        title_of("docs/guide.md", cx),
        (0, "Write a guide".to_owned())
    );
    f.in_window(cx, |window, cx| window.click("propose", cx));
    cx.run_until_parked();
    assert_eq!(
        title_of("docs/guide.md", cx),
        (1, "Write a guide".to_owned())
    );
    assert_eq!(title_of("src/lamp.rs", cx), (0, String::new()));
}

#[gpui_kit::test]
async fn a_split_keeps_its_plan_when_files_change(cx: &mut TestAppContext) {
    let dir = repository();
    std::fs::write(dir.path().join("first"), "other").unwrap();
    std::fs::write(dir.path().join("new"), "new").unwrap();
    let f = Fixture::open(dir, cx).await;
    f.dispatch(actions::SplitChanges, cx);
    cx.run_until_parked();
    let split = shown(&f, cx, |project, _| project.split().clone());
    f.in_window(cx, |window, cx| {
        let subject = split.read(cx).subject(0).unwrap().clone();
        subject.update(cx, |input, cx| input.set_value("A plan", window, cx));
    });
    let before = shown(&f, cx, |_, cx| split.read(cx).keys(0));
    std::fs::write(f.dir.path().join("third"), "third").unwrap();
    f.dispatch(actions::Refresh, cx);
    cx.run_until_parked();
    let (after, all) = cx.update(|cx| {
        let split = split.read(cx);
        (split.keys(0), split.arrangement().concat().len())
    });
    assert_eq!(before, after);
    assert_eq!(all, 2, "what is new waits for a decision");
    // Escape leaves, and the plan is there again.
    f.in_window(cx, |window, cx| window.press("escape", cx));
    f.in_window(cx, |window, _| {
        assert!(window.try_find("make commits").is_none())
    });
    f.dispatch(actions::SplitChanges, cx);
    cx.run_until_parked();
    let title = cx.update(|cx| {
        let subject = split.read(cx).subject(0).unwrap().read(cx);
        subject.value().to_string()
    });
    assert_eq!(title, "A plan");
}

#[gpui_kit::test]
async fn an_overwritten_file_comes_back(cx: &mut TestAppContext) {
    let dir = repository();
    let file = dir.path().join("first");
    std::fs::write(&file, "an hour of work").unwrap();
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));
    let wait = |cx: &mut TestAppContext| {
        // Whatever the timer has begun has to end before the next look.
        for _ in 0..12 {
            cx.executor().advance_clock(Duration::from_secs(4));
            cx.run_until_parked();
        }
    };
    wait(cx);
    // Some program was faster than the user.
    std::fs::write(&file, "nothing").unwrap();
    f.dispatch(actions::Refresh, cx);
    f.dispatch(actions::SnapshotsOf("first".into()), cx);
    cx.run_until_parked();
    f.in_window(cx, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.click("bring back files", cx);
    });
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "an hour of work");
    f.in_window(cx, |window, cx| window.close_dialog(cx));
    f.dispatch(Undo, cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "nothing");
}

#[gpui_kit::test]
async fn no_copies_are_made_when_they_are_not_wanted(cx: &mut TestAppContext) {
    let dir = repository();
    std::fs::write(dir.path().join("first"), "changed").unwrap();
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| session::update(cx, |session| session.settings.snapshot_minutes = 0));
    for _ in 0..12 {
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.run_until_parked();
    }
    assert!(!f.dir.path().join(".git/rgit/snapshots.json").exists());
}

#[gpui_kit::test]
async fn the_issue_of_the_branch_goes_into_the_message(cx: &mut TestAppContext) {
    let dir = repository();
    git(dir.path(), ["checkout", "-b", "feature/ENG-42-login"]);
    std::fs::write(dir.path().join("new"), "new").unwrap();
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| session::update(cx, |session| session.settings.animations = Motion::Off));
    f.type_message("Let people in", cx);
    f.in_window(cx, |window, cx| window.click("issue composer", cx));
    assert_eq!(f.message(cx), "ENG-42 Let people in");
    f.in_window(cx, |window, cx| window.click("issue composer", cx));
    assert_eq!(f.message(cx), "Let people in");
}

/// Remarks are collected, stay after a restart, and go along when the request changes.
#[gpui_kit::test]
async fn a_review_is_written_as_a_draft(cx: &mut TestAppContext) {
    let dir = repository();
    let at = dir.path().to_owned();
    let save = |text: &str, title: &str| {
        std::fs::write(at.join("a.txt"), text).unwrap();
        git(&at, ["add", "."]);
        git(&at, ["commit", "-m", title]);
    };
    let send = || {
        for name in ["main", "work"] {
            let there = format!("refs/remotes/origin/{name}");
            git(&at, ["update-ref", &there, name]);
        }
    };
    let host = hangs_up();
    let address = format!("https://{host}/ada/engine.git");
    git(&at, ["remote", "add", "origin", &address]);
    git(&at, ["checkout", "-b", "work"]);
    save("one\ntwo\nthree\n", "lines");
    send();
    let file = dir.path().join(".git/session.json");
    let f = Fixture::open_saving(dir, Some(file.clone()), cx).await;
    cx.update(|cx| {
        session::update(cx, |session| {
            session.settings.animations = Motion::Off;
            session.accounts.push(Account { host, ..nowhere() });
        });
    });
    cx.run_until_parked();
    let open = |f: &Fixture, cx: &mut TestAppContext| {
        let request = Request {
            number: 7,
            title: "Lines".into(),
            author: "bob".into(),
            from: "work".into(),
            into: "main".into(),
            head: f.git(["rev-parse", "work"]),
            page: String::new(),
            is_draft: false,
        };
        f.dispatch(actions::Refresh, cx);
        cx.run_until_parked();
        cx.update(|cx| {
            let requests = f.project(cx).requests().clone();
            requests.update(cx, |requests, cx| {
                requests.arrived(Ok((vec![request], HashMap::new())), cx);
            });
        });
        cx.run_until_parked();
        f.dispatch(actions::OnRequest(7, actions::RequestStep::Show), cx);
        cx.run_until_parked();
    };
    let talk = |f: &Fixture, cx: &mut TestAppContext| {
        shown(f, cx, |project, cx| project.diff().read(cx).talk())
    };
    let place = |line| Place {
        path: "a.txt".into(),
        from: None,
        old: None,
        new: Some(line),
    };
    open(&f, cx);
    for (line, text) in [(2, "Why two?"), (3, "And three")] {
        f.dispatch(actions::Say(actions::Saying::Remark(Some(place(line)))), cx);
        f.in_window(cx, |window, cx| window.input(text, cx));
        // The second time it is chosen already.
        if line == 2 {
            f.in_window(cx, |window, cx| window.click("option", cx));
        }
        f.in_window(cx, |window, cx| window.click("submit", cx));
        cx.run_until_parked();
    }
    assert_eq!(talk(&f, cx), ["Why two?", "And three"]);
    f.in_window(cx, |window, _| {
        assert!(window.try_find("finish review").is_some());
        assert!(window.try_find("approve").is_none());
    });

    let f = f.restart(&file, cx).await;
    // The third line is another one now, and the second one has moved.
    save("zero\none\ntwo\nother\n", "more");
    send();
    open(&f, cx);
    f.in_window(cx, |window, cx| {
        if window.try_find("All changes").is_some() {
            window.click("All changes", cx);
        }
    });
    cx.run_until_parked();
    assert_eq!(talk(&f, cx), ["Why two?"]);
    let draft = shown(&f, cx, |project, cx| {
        project.discussion().read(cx).draft().cloned().unwrap()
    });
    let lines: Vec<_> = draft.remarks.iter().map(|note| note.new).collect();
    assert_eq!(lines, [Some(3), None]);
    assert_eq!(draft.summary(), "`a.txt`: And three");

    // Nothing arrives there, so nothing is lost.
    f.in_window(cx, |window, cx| window.click("finish review", cx));
    f.in_window(cx, |window, cx| window.click("submit", cx));
    cx.run_until_parked();
    let left = shown(&f, cx, |project, cx| {
        project.discussion().read(cx).draft().cloned().unwrap()
    });
    assert_eq!(left.remarks, draft.remarks);
    assert_eq!(left.summary(), draft.summary());
}

/// Opens a window and stops before anything was read.
async fn just_opened(paths: Vec<PathBuf>, cx: &mut TestAppContext) -> Entity<Workspace> {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        theme::init(cx);
        actions::init(cx);
        session::init(None, cx);
    });
    let opened = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| {
                let workspace = Workspace::new(paths, window, cx);
                let project = workspace.project().unwrap().read(cx);
                assert!(project.repository().read(cx).opening().is_some());
                // Nobody can say yet that there is nothing.
                assert!(project.repository().read(cx).awaits_history().is_some());
                assert!(project.repository().read(cx).awaits_status().is_some());
                let project = workspace.project().unwrap().clone();
                project.update(cx, |project, cx| {
                    project.perform(&Perform(Operation::Fetch), window, cx);
                });
                workspace
            })
        })
    });
    opened.await.unwrap().1
}

#[gpui_kit::test]
async fn what_is_clicked_while_a_repository_opens_is_done_afterwards(cx: &mut TestAppContext) {
    let server = repository();
    let dir = repository();
    let address = server.path().to_str().unwrap();
    git(dir.path(), ["remote", "add", "origin", address]);
    let view = just_opened(vec![dir.path().to_owned()], cx).await;
    cx.run_until_parked();
    cx.update(|cx| {
        let project = view.read(cx).project().unwrap().read(cx);
        let repository = project.repository().read(cx);
        assert!(repository.opening().is_none());
        assert!(repository.fetched().is_some());
        assert!(!repository.refs().unwrap().remotes.is_empty());
    });
}

/// A repository without a server says so, and nothing goes on for ever.
#[gpui_kit::test]
async fn an_early_click_that_cannot_be_done_ends(cx: &mut TestAppContext) {
    let dir = repository();
    let view = just_opened(vec![dir.path().to_owned()], cx).await;
    cx.run_until_parked();
    cx.update(|cx| {
        let project = view.read(cx).project().unwrap().read(cx);
        let repository = project.repository().read(cx);
        assert!(repository.fetched().is_none());
        assert_eq!(repository.activity().read(cx).line(), None);
    });
}

#[gpui_kit::test]
async fn hidden_tabs_are_read_after_the_one_on_the_screen(cx: &mut TestAppContext) {
    let dirs = [repository(), repository(), repository()];
    let paths = dirs.iter().map(|dir| dir.path().to_owned()).collect();
    let view = just_opened(paths, cx).await;
    let asleep = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let projects = view.read(cx).projects();
            let asleep = projects.map(|one| one.read(cx).repository().read(cx).is_asleep());
            asleep.collect::<Vec<_>>()
        })
    };
    assert_eq!(asleep(cx), [true, true, false]);
    cx.run_until_parked();
    assert_eq!(asleep(cx), [false; 3]);
    cx.update(|cx| {
        for project in view.read(cx).projects() {
            let repository = project.read(cx).repository().read(cx);
            assert!(repository.history().is_complete());
        }
    });
}

#[gpui_kit::test]
async fn the_start_animation_gives_way_to_a_click(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    let intro = cx.update(|cx| f.view.read(cx).intro().clone());
    assert!(cx.update(|cx| intro.read(cx).is_over()));

    cx.update(|cx| f.view.update(cx, |view, cx| view.introduce(cx)));
    f.in_window(cx, |window, cx| {
        // It covers the button, so this only ends the animation.
        window.click("Files", cx);
    });
    let screen = |cx: &mut TestAppContext| cx.update(|cx| f.project(cx).screen());
    assert_eq!(screen(cx), rgit::rail::Screen::Git);
    f.in_window(cx, |window, cx| window.click("Files", cx));
    assert_eq!(screen(cx), rgit::rail::Screen::Files);
}

#[gpui_kit::test]
async fn a_problem_is_reported_by_hand(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    // From "About", which makes room for it.
    f.dispatch(actions::ShowAbout, cx);
    let wait = |cx: &mut TestAppContext| {
        for _ in 0..4 {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            f.in_window(cx, |window, cx| window.render_frame(cx));
        }
    };
    wait(cx);
    f.in_window(cx, |window, cx| window.click("report a problem", cx));
    wait(cx);
    f.in_window(cx, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.click("copy report", cx);
    });
    let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    let copied = copied.unwrap();
    assert!(copied.contains(concat!("RGit ", env!("CARGO_PKG_VERSION"))));
    assert!(copied.contains("Git 2.") && !copied.contains("The crash"));
    f.in_window(cx, |window, cx| window.press("escape", cx));
    wait(cx);

    // A crash of the last time is told, once, and is part of the report.
    let folder = tempfile::tempdir().unwrap();
    let files = Files::beside(&folder.path().join("session.json"));
    std::fs::write(&files.crash, "it broke here").unwrap();
    f.in_window(cx, |window, cx| reports::tell(files.clone(), window, cx));
    wait(cx);
    f.in_window(cx, |window, cx| window.click("report the crash", cx));
    wait(cx);
    f.in_window(cx, |window, cx| window.click("copy report", cx));
    let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert!(copied.unwrap().contains("The crash\n```\nit broke here"));
    assert!(!files.crash.exists());
    f.dispatch(ReportProblem, cx);
}

/// An assistant on the other side of the door, and what it hears in the end.
struct Assistant {
    session: PathBuf,
    project: PathBuf,
}

impl Assistant {
    async fn meet(
        dir: tempfile::TempDir,
        edits: Edits,
        cx: &mut TestAppContext,
    ) -> (Fixture, Self) {
        let session = dir.path().join(".git").join("session.json");
        let project = dir.path().to_owned();
        let f = Fixture::open_saving(dir, Some(session.clone()), cx).await;
        cx.update(|cx| {
            session::update(cx, |session| {
                session.assistants = Assistants {
                    is_on: true,
                    projects: vec![Allowed {
                        path: project.clone(),
                        edits,
                    }],
                };
            });
        });
        let this = Self { session, project };
        let door = this.session.with_file_name("session-door.json");
        this.wait(cx, |_| door.exists());
        (f, this)
    }

    /// Time goes on until it is so.
    fn wait(&self, cx: &mut TestAppContext, mut is_so: impl FnMut(&mut TestAppContext) -> bool) {
        for _ in 0..1_000 {
            cx.executor().advance_clock(Duration::from_millis(200));
            cx.run_until_parked();
            if is_so(cx) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("it never came");
    }

    fn ask(&self, wish: Wish) -> std::thread::JoinHandle<Result<String, String>> {
        let (session, project) = (self.session.clone(), self.project.clone());
        std::thread::spawn(move || door::knock(&session, &project, "Claude".into(), wish))
    }

    /// For a wish that needs no question, or gets a no from RGit itself.
    fn hear(&self, wish: Wish, f: &Fixture, cx: &mut TestAppContext) -> Result<String, String> {
        let asked = self.ask(wish);
        self.wait(cx, |_| asked.is_finished());
        assert!(!f.has_question(cx));
        asked.join().unwrap()
    }

    /// The user presses this button when the question comes.
    fn hear_after(
        &self,
        wish: Wish,
        press: &'static str,
        f: &Fixture,
        cx: &mut TestAppContext,
    ) -> Result<String, String> {
        let asked = self.ask(wish);
        self.wait(cx, |cx| f.has_question(cx));
        f.in_window(cx, |window, cx| window.click(press, cx));
        self.wait(cx, |_| asked.is_finished());
        asked.join().unwrap()
    }
}

impl Fixture {
    fn has_question(&self, cx: &mut TestAppContext) -> bool {
        cx.update_window(self.window, |_, window, cx| window.has_active_dialog(cx))
            .unwrap()
    }
}

fn wish_to_commit(message: &str, path: &str) -> Wish {
    Wish::Commit {
        message: message.into(),
        paths: vec![path.into()],
    }
}

#[gpui_kit::test]
async fn an_assistant_asks_before_it_changes_something(cx: &mut TestAppContext) {
    let dir = repository();
    std::fs::write(dir.path().join("new"), "text\n").unwrap();
    let (f, claude) = Assistant::meet(dir, Edits::AskAlways, cx).await;
    let before = f.git(["rev-parse", "HEAD"]);

    let said = claude.hear_after(wish_to_commit("Work", "new"), "refuse", &f, cx);
    assert_eq!(said.unwrap_err(), "The user said no.");
    assert_eq!(f.git(["rev-parse", "HEAD"]), before);

    let said = claude.hear_after(wish_to_commit("Work", "new"), "allow", &f, cx);
    assert!(said.unwrap().contains("done"));
    assert_eq!(f.git(["log", "-1", "--format=%s"]), "Work");
    // It stands in the history like everything else, and says who it was.
    cx.update(|cx| {
        let title = f
            .repository(cx)
            .journal()
            .next_undo()
            .map(|step| step.title().to_owned());
        assert!(title.is_some());
    });

    // Taking it back is always a question.
    let said = claude.hear_after(Wish::Undo {}, "allow", &f, cx);
    said.unwrap();
    assert_eq!(f.git(["rev-parse", "HEAD"]), before);

    // While the user is asked the files change: the yes was for something else.
    let asked = claude.ask(wish_to_commit("Work", "new"));
    claude.wait(cx, |cx| f.has_question(cx));
    std::fs::write(
        claude.project.join("new"),
        "<<<<<<< a\n=======\n>>>>>>> b\n",
    )
    .unwrap();
    f.in_window(cx, |window, cx| window.click("allow", cx));
    claude.wait(cx, |_| asked.is_finished());
    asked.join().unwrap().unwrap_err();
    assert_eq!(f.git(["rev-parse", "HEAD"]), before);
}

#[gpui_kit::test]
async fn an_assistant_stays_within_its_limits(cx: &mut TestAppContext) {
    let dir = repository();
    std::fs::write(dir.path().join("new"), "text\n").unwrap();
    let (f, claude) = Assistant::meet(dir, Edits::AskWhenRisky, cx).await;
    let before = f.git(["rev-parse", "HEAD"]);
    // Nothing is lost by a commit.
    let said = claude.hear(wish_to_commit("Work", "new"), &f, cx);
    assert!(said.unwrap().contains("Work"));
    assert_ne!(f.git(["rev-parse", "HEAD"]), before);
    // What is wrong comes back, without a question.
    assert!(claude.hear(wish_to_commit("Work", "new"), &f, cx).is_err());

    // The user is in the middle of something.
    f.dispatch(rgit::actions::ShowSettings, cx);
    assert!(f.has_question(cx));
    let asked = claude.ask(Wish::Fetch {});
    claude.wait(cx, |_| asked.is_finished());
    assert!(asked.join().unwrap().unwrap_err().contains("dialog"));
    f.in_window(cx, |window, cx| window.close_dialog(cx));
    claude.wait(cx, |cx| !f.has_question(cx));

    // The user changes their mind.
    cx.update(|cx| rgit::assistants::set_edits(&claude.project, Edits::Never, cx));
    let stash = Wish::Stash {
        message: String::new(),
    };
    assert!(
        claude
            .hear(stash, &f, cx)
            .unwrap_err()
            .contains("does not let you")
    );
    cx.update(|cx| session::update(cx, |session| session.assistants.is_on = false));
    let door = claude.session.with_file_name("session-door.json");
    claude.wait(cx, |_| !door.exists());
    assert!(
        claude
            .hear(Wish::Undo {}, &f, cx)
            .unwrap_err()
            .contains("not open")
    );
}

#[gpui_kit::test]
async fn a_button_on_a_page_with_a_question_works_wherever_the_focus_is(cx: &mut TestAppContext) {
    // Not a repository yet, so there is nothing to show but the reason.
    let f = Fixture::open(tempfile::tempdir().unwrap(), cx).await;
    f.in_window(cx, |window, cx| {
        assert!(f.repository(cx).failure().is_some());
        assert!(f.project(cx).focus_handle(cx).is_focused(window));
    });
    git(f.dir.path(), ["init", "-b", "main"]);
    // A list that is not on the screen takes the focus, as it does when a page is restored.
    f.in_window(cx, |window, cx| {
        let list = f.project(cx).history().focus_handle(cx);
        list.focus(window, cx);
        window.render_frame(cx);
        window.click("retry", cx);
    });
    f.in_window(cx, |_, cx| assert!(f.repository(cx).failure().is_none()));
}

#[gpui_kit::test]
async fn all_commits_opens_before_anything_is_read(cx: &mut TestAppContext) {
    let f = Fixture::open(repository(), cx).await;
    cx.update(|cx| session::update(cx, |session| session.settings.separate_changes = true));
    let head = ObjectId::from_hex(git(f.dir.path(), ["rev-parse", "HEAD"]).as_bytes()).unwrap();
    f.in_window(cx, |window, cx| {
        let path = f.dir.path().to_owned();
        // Like a tab right after the start: nothing of the repository is known.
        let project = cx.new(|cx| Project::new(path, true, window, cx));
        let (history, files) = {
            let project = project.read(cx);
            (project.history().clone(), project.files().clone())
        };
        history.update(cx, |history, cx| history.go_to_changes(cx));
        assert!(project.read(cx).is_on_changes(cx));
        history.update(cx, |history, cx| {
            assert!(history.go_to_commits(window, cx));
        });
        assert!(
            !project.read(cx).is_on_changes(cx),
            "the page turns at once"
        );

        // The same when the commit is known, but not what is in it.
        history.update(cx, |history, cx| history.go_to_changes(cx));
        files.update(cx, |files, cx| files.show(Showing::Commit(head), cx));
        assert!(!project.read(cx).is_on_changes(cx));
        files.update(cx, |files, cx| files.show(Showing::Working, cx));
        assert!(project.read(cx).is_on_changes(cx), "and back");
    });
}

#[gpui_kit::test]
async fn pipelines_are_read_again_by_a_button(cx: &mut TestAppContext) {
    let dir = repository();
    let host = hangs_up();
    let address = format!("https://{host}/ada/engine.git");
    git(dir.path(), ["remote", "add", "origin", &address]);
    let head = git(dir.path(), ["rev-parse", "HEAD"]);
    let f = Fixture::open(dir, cx).await;
    cx.update(|cx| {
        session::update(cx, |session| {
            session.settings.animations = Motion::Off;
            session.accounts.push(Account { host, ..nowhere() });
        });
    });
    cx.run_until_parked();
    f.dispatch(ShowRuns, cx);
    f.in_window(cx, |window, cx| {
        let watch = f.project(cx).watch().clone();
        let list = vec![run(1, &head, RunState::Passed)];
        watch.update(cx, |watch, cx| watch.arrived(list, cx));
        assert!(watch.read(cx).problem().is_none());
        window.render_frame(cx);
        window.click("refresh runs", cx);
        assert!(
            watch.read(cx).is_reading(),
            "it asks now, however new the list is"
        );
    });
    let mut problem = None;
    for _ in 0..200 {
        cx.run_until_parked();
        problem = cx.update(|cx| f.project(cx).watch().read(cx).problem().cloned());
        if problem.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(problem.is_some(), "the service has refused");
    // What was read before is still there, and the button can be used again.
    cx.executor().advance_clock(Duration::from_secs(5));
    f.in_window(cx, |window, cx| {
        let watch = f.project(cx).watch().clone();
        assert_eq!(watch.read(cx).list().len(), 1);
        window.render_frame(cx);
        window.click("refresh runs", cx);
        assert!(watch.read(cx).is_reading());
    });
}
