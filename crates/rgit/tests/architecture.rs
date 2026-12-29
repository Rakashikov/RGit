//! The boundaries from `docs/architecture.md`, checked instead of remembered.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

use std::path::{Path, PathBuf};

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned()
}

fn sources(dir: &Path) -> Vec<(String, String)> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(sources(&path));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            files.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
    files
}

/// Files under `dir`, except `allowed`, that contain one of `words`.
fn offenders(dir: &str, allowed: &[&str], words: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for (name, text) in sources(&crates().join(dir)) {
        for word in words {
            if !allowed.contains(&name.as_str()) && text.contains(word) {
                found.push(format!("{dir}/{name} uses {word}"));
            }
        }
    }
    found
}

fn dependencies(name: &str) -> String {
    let manifest = std::fs::read_to_string(crates().join(name).join("Cargo.toml")).unwrap();
    let start = manifest.find("[dependencies]").unwrap_or(manifest.len());
    let end = manifest[start..]
        .find("[dev-dependencies]")
        .map_or(manifest.len(), |ix| start + ix);
    manifest[start..end].to_owned()
}

#[test]
fn the_engine_does_not_know_the_interface() {
    assert!(!dependencies("rgit-core").contains("gpui"));
    assert!(!dependencies("rgit-update").contains("gpui"));
    assert!(!dependencies("rgit-mcp").contains("gpui"));
    assert!(!dependencies("rgit-core").contains("rgit-mcp"));
}

#[test]
fn what_only_computes_depends_on_nothing() {
    assert_eq!(dependencies("rgit-graph").trim(), "");
    assert_eq!(dependencies("rgit-symbols").trim(), "");
}

#[test]
fn the_interface_reaches_git_only_through_the_engine() {
    let dependencies = dependencies("rgit");
    assert!(!dependencies.contains("gix"));
    assert_eq!(offenders("rgit/src", &[], &["process::Command"]), [""; 0]);
    // Neither is a part of a repository: they are the window's own memory.
    assert_eq!(
        offenders(
            "rgit/src",
            &["session.rs", "commands.rs", "reports.rs"],
            &["std::fs"]
        ),
        [""; 0]
    );
}

/// An assistant that reads must not find a way around the window, where the user is asked.
#[test]
fn assistants_change_nothing_by_themselves() {
    let ways = [
        "repo.perform",
        "repo.revert(",
        "repo.type_in(",
        "GitCommand",
        "process::",
    ];
    assert_eq!(offenders("rgit-mcp/src", &[], &ways), [""; 0]);
}

#[test]
fn git_is_started_in_one_place() {
    assert_eq!(
        offenders(
            "rgit-core/src",
            &["command.rs"],
            &["process::", "Command::new(\"git\")"]
        ),
        [""; 0]
    );
}

#[test]
fn raw_colours_and_pixels_live_in_the_theme() {
    assert_eq!(
        offenders(
            "rgit/src",
            &["theme.rs"],
            &["px(", "rgb(", "rgba(", "hsla("]
        ),
        [""; 0]
    );
}

#[test]
fn repositories_are_changed_in_one_place() {
    assert_eq!(
        offenders(
            "rgit/src",
            &["repository.rs"],
            &["repo.perform(", "repo.revert(", "repo.resume(", "Repo::"]
        ),
        [""; 0]
    );
}
