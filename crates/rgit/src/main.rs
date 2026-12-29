#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use gpui_kit::{AppContext as _, TaskExt as _, WindowOptions, component::TitleBar};
use rgit::{actions, inbox, reports, session, theme, update, workspace::Workspace};
use rgit_update::Updater;

fn main() {
    let file = session::default_file();
    // An assistant has started it: no window, and the log belongs to the one that is open.
    if std::env::args_os().nth(1).is_some_and(|one| one == "--mcp") {
        if let Some(file) = file {
            // It has gone, or cannot be talked to. There is nobody to tell.
            let _ = rgit_mcp::run(file);
        }
        return;
    }
    reports::begin(file.as_deref());
    let path = std::env::args_os().nth(1).map(PathBuf::from);

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            inbox::introduce(cx);
            theme::init(cx);
            actions::init(cx);
            session::init(file.clone(), cx);
            update::init(Updater::of_this_program(), cx);
            // A repository named on the command line, or the tabs of the last time.
            let paths = match path {
                Some(path) => {
                    session::note(cx, |session| session.shows_mine = false);
                    vec![path]
                }
                None if !session::settings(cx).reopens => Vec::new(),
                None => {
                    let session = session::session(cx);
                    let mut paths = session.open.clone();
                    paths.sort_by_key(|path| Some(path) == session.active.as_ref());
                    paths
                }
            };
            let (bounds, display_id) = theme::window_bounds(session::session(cx).window, cx);
            let options = WindowOptions {
                window_bounds: Some(bounds),
                display_id,
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title("RGit");
                if let Some(file) = &file {
                    reports::tell(reports::Files::beside(file), window, cx);
                }
                cx.new(|cx| {
                    let workspace = Workspace::new(paths, window, cx);
                    workspace.introduce(cx);
                    workspace
                })
            })
            .detach_and_log_err(cx);
        });
}
