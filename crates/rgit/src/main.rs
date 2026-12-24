#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use gpui_kit::{AppContext as _, TaskExt as _, WindowOptions, component::TitleBar};
use rgit::{actions, inbox, session, theme, update, workspace::Workspace};
use rgit_update::Updater;
use tracing_subscriber::EnvFilter;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            // Only what is ours. GPUI looks for a font that does not exist on purpose, and
            // for graphics debugging tools, and complains about both at every start.
            EnvFilter::new("off,rgit=info,rgit_core=info,gpui=error,gpui_component=warn")
        }))
        .init();
    let path = std::env::args_os().nth(1).map(PathBuf::from);

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            inbox::introduce(cx);
            theme::init(cx);
            actions::init(cx);
            session::init(session::default_file(), cx);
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
            if display_id.is_none() {
                // Another window than the last one: its panels would not fit.
                session::note(cx, |session| session.panels.clear());
            }
            let options = WindowOptions {
                window_bounds: Some(bounds),
                display_id,
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                window.set_window_title("RGit");
                cx.new(|cx| Workspace::new(paths, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
