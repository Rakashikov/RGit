//! A crash is written down. In a program of its own: the hook belongs to the whole process.
#![allow(clippy::unwrap_used, clippy::panic, reason = "it breaks on purpose")]

use rgit::reports::{self, Files};

#[test]
fn a_crash_is_kept_and_told_once() {
    let folder = tempfile::tempdir().unwrap();
    let session = folder.path().join("new").join("session.json");
    let files = Files::beside(&session);
    std::fs::create_dir_all(folder.path().join("new")).unwrap();
    std::fs::write(&files.log, "the run before\n").unwrap();

    reports::begin(Some(&session));
    tracing::warn!(target: "rgit", "could not read https://ada:hidden@host.com/a.git");
    let broken = std::thread::Builder::new()
        .name("window".into())
        .spawn(|| panic!("no commit at https://ada:hidden@host.com/b.git"))
        .unwrap()
        .join();
    assert!(broken.is_err());
    // What breaks afterwards does not take the place of the reason.
    let _ = std::thread::spawn(|| panic!("the second one")).join();

    let crash = reports::last_crash(&files).unwrap();
    let at = |words: &str| {
        crash
            .find(words)
            .unwrap_or_else(|| panic!("no {words:?} in {crash}"))
    };
    assert!(at("no commit at https://***@host.com/b.git") < at("the second one"));
    assert!(crash.contains("reports.rs:") && crash.contains("in window"));
    assert!(crash.contains("could not read https://***@host.com/a.git"));
    assert!(crash.contains("\n0x"), "no way to the crash: {crash}");
    assert!(!crash.contains("hidden"));
    // It was told.
    assert!(reports::last_crash(&files).is_none());
    assert!(files.crash_told.exists());

    // The log is written behind the back of the window.
    let log = || std::fs::read_to_string(&files.log).unwrap_or_default();
    for _ in 0..200 {
        if log().contains("could not read") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(log().contains("started") && log().contains("***@host.com"));
    assert!(!log().contains("the run before") && !log().contains("hidden"));
    let before = std::fs::read_to_string(&files.log_before).unwrap();
    assert_eq!(before, "the run before\n");
}
