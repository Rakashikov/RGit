//! Drives the real window without a screen, on real repositories.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

use std::path::Path;

use gpui_kit::{
    Action, AnyWindowHandle, App, AppContext as _, Entity, ScrollDelta, TestAppContext, Window,
    WindowOptions, component::WindowExt as _, point, px, test::TestWindowExt as _,
};
use rgit::{
    actions::{self, Perform, PushWithTags, Redo, SelectNext, Undo},
    diff::FileView,
    files::Showing,
    history::Selection,
    project::Project,
    repository::{LabelKind, Repository},
    session, theme,
    workspace::Workspace,
};
use rgit_core::{Choice, GitCommand, Operation, ResetMode, Side};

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
        // Reading happens on real threads: the test waits for them instead of failing.
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            actions::init(cx);
            session::init(None, cx);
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
            repository.log().last().unwrap().command,
            "git switch --no-guess side"
        );
    });
    f.dispatch(Undo, cx);
    assert_eq!(f.git(["branch", "--show-current"]), "main");
    f.dispatch(Redo, cx);
    assert_eq!(f.git(["branch", "--show-current"]), "side");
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
            session.settings.motion = false;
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
            session.settings.motion = false;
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
