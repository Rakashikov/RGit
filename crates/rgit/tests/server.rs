//! `rgit --mcp`, the real program.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

use std::{
    io::{Read as _, Write as _},
    process::{Command, Stdio},
};

#[test]
fn the_program_answers_an_assistant_without_a_window() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session.json");
    let settings = serde_json::json!({
        "assistants": { "is_on": true, "projects": [{ "path": dir.path() }] }
    });
    std::fs::write(&session, settings.to_string()).unwrap();
    let mut program = Command::new(env!("CARGO_BIN_EXE_rgit"))
        .arg("--mcp")
        .env("RGIT_SESSION", &session)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let ask = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"projects"}}"#,
        "\n"
    );
    program
        .stdin
        .take()
        .unwrap()
        .write_all(ask.as_bytes())
        .unwrap();
    let mut said = String::new();
    program
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut said)
        .unwrap();
    assert!(program.wait().unwrap().success());
    assert_eq!(said.lines().count(), 2, "{said}");
    assert!(said.contains("2025-11-25") && said.contains("only reading"));
    // It is not a run of the window: that one keeps its log.
    let files = std::fs::read_dir(dir.path()).unwrap().count();
    assert_eq!(files, 1);
}
