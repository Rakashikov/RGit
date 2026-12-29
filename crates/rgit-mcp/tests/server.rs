//! The server as an assistant sees it, on real repositories.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed setup must fail the test"
)]

use std::{
    io::{BufReader, Cursor, Write},
    path::Path,
    sync::{Arc, Mutex, mpsc},
};

use rgit_core::GitCommand;
use rgit_mcp::{
    House,
    door::{Door, Knock, Wish},
    plan, serve,
};
use serde_json::{Value, json};

struct Fixture {
    dir: tempfile::TempDir,
    house: Arc<House>,
}

#[derive(Clone, Default)]
struct Paper(Arc<Mutex<Vec<u8>>>);

impl Write for Paper {
    fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend(text);
        Ok(text.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn git<const N: usize>(at: &Path, args: [&str; N]) -> String {
    let output = GitCommand::new(args).run(at);
    let output = output.unwrap_or_else(|error| panic!("{args:?}: {error}"));
    String::from_utf8_lossy(&output).trim().to_owned()
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let shop = dir.path().join("shop");
        std::fs::create_dir_all(shop.join("src")).unwrap();
        for args in [
            ["init", "-b", "main"],
            ["config", "user.name", "Ада"],
            ["config", "user.email", "ada@example.com"],
            ["config", "core.autocrlf", "false"],
            ["config", "commit.gpgsign", "false"],
        ] {
            git(&shop, args);
        }
        let house = Arc::new(House::new(dir.path().join("session.json")));
        let this = Self { dir, house };
        this.write("src/a.rs", "fn one() {}\nfn two() { one() }\n");
        this.write(".gitignore", "hidden.txt\n");
        this.commit("Begin");
        this.allow("Never");
        this
    }

    fn shop(&self) -> std::path::PathBuf {
        self.dir.path().join("shop")
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.shop().join(file), text).unwrap();
    }

    fn commit(&self, message: &str) {
        git(&self.shop(), ["add", "-A"]);
        git(&self.shop(), ["commit", "-m", message]);
    }

    fn allow(&self, edits: &str) {
        let session = json!({
            "recent": [],
            "assistants": { "is_on": true, "projects": [{ "path": self.shop(), "edits": edits }] },
        });
        std::fs::write(self.dir.path().join("session.json"), session.to_string()).unwrap();
    }

    fn talk(&self, lines: &str) -> Vec<Value> {
        let paper = Paper::default();
        let input = BufReader::new(Cursor::new(lines.to_owned()));
        serve(input, paper.clone(), self.house.clone()).unwrap();
        let text = String::from_utf8(paper.0.lock().unwrap().clone()).unwrap();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn call(&self, tool: &str, arguments: Value) -> Result<String, String> {
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": tool, "arguments": arguments } });
        let answers = self.talk(&format!("{call}\n"));
        let result = &answers[0]["result"];
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        if result["isError"] == json!(true) {
            Err(text)
        } else {
            Ok(text)
        }
    }
}

#[test]
fn both_ways_to_begin_are_understood() {
    let f = Fixture::new();
    let answers = f.talk(concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"x"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n\n",
        r#"{"jsonrpc":"2.0","id":"two","method":"tools/list"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
        "\n"
    ));
    assert_eq!(answers.len(), 3);
    assert_eq!(answers[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(answers[1]["id"], "two");
    assert!(answers[1]["result"]["tools"].as_array().unwrap().len() > 20);

    let modern = |version: &str, method: &str| {
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": {
            "_meta": { "io.modelcontextprotocol/protocolVersion": version } } });
        f.talk(&format!("{message}\n")).remove(0)
    };
    let found = modern("2026-07-28", "server/discover");
    assert_eq!(found["result"]["resultType"], "complete");
    assert_eq!(found["result"]["supportedVersions"][0], "2026-07-28");
    assert_eq!(modern("1999-01-01", "tools/list")["error"]["code"], -32022);
    assert_eq!(
        modern("2026-07-28", "resources/list")["error"]["code"],
        -32601
    );
}

#[test]
fn nonsense_does_not_end_the_conversation() {
    let f = Fixture::new();
    let answers = f.talk(concat!(
        "not json\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"reset"}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"file","arguments":{"file":1}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
        "\n"
    ));
    let of = |id: Value| answers.iter().find(|one| one["id"] == id).unwrap();
    assert_eq!(of(Value::Null)["error"]["code"], -32700);
    assert_eq!(of(json!(1))["error"]["code"], -32602);
    assert_eq!(of(json!(2))["result"]["isError"], true);
    assert!(of(json!(3))["result"].is_object());
}

#[test]
fn only_what_is_allowed_is_open() {
    let f = Fixture::new();
    let other = f.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    git(&other, ["init"]);
    assert!(
        f.call("status", json!({ "project": other }))
            .unwrap_err()
            .contains("not allowed")
    );
    assert!(f.call("status", json!({ "project": "shop" })).is_ok());
    assert!(
        f.call("projects", json!({}))
            .unwrap()
            .contains("only reading")
    );
    // A folder inside of a repository that nobody has allowed.
    let inner = f.shop().join("src");
    let session = json!({ "assistants": { "is_on": true, "projects": [{ "path": inner }] } });
    let file = f.dir.path().join("session.json");
    std::fs::write(&file, session.to_string()).unwrap();
    assert!(f.call("status", json!({})).is_err());
    // Turned off while the assistant is there.
    std::fs::write(&file, r#"{"assistants":{"is_on":false}}"#).unwrap();
    assert!(
        f.call("status", json!({}))
            .unwrap_err()
            .contains("not turned on")
    );
    std::fs::write(&file, "damaged").unwrap();
    assert!(f.call("projects", json!({})).is_err());
}

#[test]
fn files_outside_and_secrets_stay_unseen() {
    let f = Fixture::new();
    let token = format!("ghp_{}", "a1B2".repeat(9));
    f.write("hidden.txt", "ignored");
    f.write(".env", "KEY=nobody-sees-this");
    f.write(
        "config.rs",
        &format!("let a = 1;\nlet token = \"{token}\";\n"),
    );
    std::fs::write(f.dir.path().join("outside.txt"), "outside").unwrap();
    for path in ["hidden.txt", ".env", "../outside.txt", ".git/config", "src"] {
        assert!(f.call("file", json!({ "path": path })).is_err(), "{path}");
    }
    let outside = f.dir.path().join("outside.txt");
    assert!(f.call("file", json!({ "path": outside })).is_err());
    let seen = f.call("file", json!({ "path": "config.rs" })).unwrap();
    assert!(seen.contains("1\tlet a = 1;") && !seen.contains(&token));
    let seen = f.call("changes", json!({})).unwrap();
    assert!(seen.contains("config.rs") && seen.contains(".env"));
    assert!(
        !seen.contains(&token) && !seen.contains("nobody-sees-this"),
        "{seen}"
    );
    f.commit("Secrets");
    for (tool, asked) in [
        ("changes", json!({ "commit": "HEAD" })),
        ("search", json!({ "text": "token" })),
        ("search", json!({ "text": "KEY=" })),
        ("file", json!({ "path": "config.rs", "at": "HEAD" })),
    ] {
        let seen = f.call(tool, asked).unwrap();
        assert!(
            !seen.contains(&token) && !seen.contains("nobody-sees-this"),
            "{seen}"
        );
    }
    assert!(
        f.call("file", json!({ "path": ".env", "at": "HEAD" }))
            .is_err()
    );
}

#[test]
fn everything_can_be_read() {
    let f = Fixture::new();
    let shop = f.shop();
    git(&shop, ["switch", "-c", "topic"]);
    f.write("src/a.rs", "fn one() {}\nfn two() { one(); one() }\n");
    f.commit("Count twice");
    git(&shop, ["switch", "main"]);
    f.write("src/a.rs", "fn one() {}\nfn two() { }\n");
    f.commit("Count never");
    f.write("Привет.txt", "мир\n");

    let status = f.call("status", json!({})).unwrap();
    assert!(
        status.contains("On branch main") && status.contains("Привет.txt"),
        "{status}"
    );
    let log = f.call("history", json!({ "message": "never" })).unwrap();
    assert!(
        log.contains("Ада: Count never") && !log.contains("Begin"),
        "{log}"
    );
    let log = f
        .call(
            "history",
            json!({ "code": "one(); one()", "from": "topic" }),
        )
        .unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    let log = f.call("history", json!({ "limit": 1 })).unwrap();
    assert!(log.contains("skip 1"), "{log}");
    let diff = f
        .call("changes", json!({ "from": "main", "to": "topic" }))
        .unwrap();
    assert!(diff.contains("+fn two() { one(); one() }"), "{diff}");
    assert!(diff.contains("-fn two() { one() }"), "{diff}");
    let diff = f
        .call("changes", json!({ "paths": ["Привет.txt"] }))
        .unwrap();
    assert!(diff.contains("+мир"), "{diff}");
    let clash = f.call("conflicts", json!({ "with": ["topic"] })).unwrap();
    assert!(
        clash.contains("conflicts in 1 file") && clash.contains("src/a.rs"),
        "{clash}"
    );
    let found = f.call("search", json!({ "text": "two" })).unwrap();
    assert!(found.contains("src/a.rs:2:"), "{found}");
    let found = f
        .call("search", json!({ "text": "a.rs", "in": "files" }))
        .unwrap();
    assert!(found.contains("src/a.rs"), "{found}");
    let found = f
        .call(
            "search",
            json!({ "text": "two", "in": "names", "path": "src" }),
        )
        .unwrap();
    assert!(found.contains("src/a.rs:2"), "{found}");
    let used = json!({ "path": "src/a.rs", "line": 2, "name": "one", "at": "topic" });
    let used = f.call("usages", used).unwrap();
    assert!(used.contains("src/a.rs:1"), "{used}");
    assert!(f.call("stacks", json!({})).is_ok());
    assert!(f.call("pipelines", json!({})).is_err());
    assert!(f.call("history", json!({ "from": "--all" })).is_err());
}

#[test]
fn long_answers_end_with_a_hint() {
    let f = Fixture::new();
    f.write(
        "long.txt",
        &"a line that is not short at all\n".repeat(5_000),
    );
    let seen = f.call("changes", json!({})).unwrap();
    assert!(seen.len() < 41_000 && seen.contains("only_names"));
    let seen = f
        .call("file", json!({ "path": "long.txt", "from_line": 4_999 }))
        .unwrap();
    assert!(seen.contains("lines 4999 to 5000 of 5000"), "{seen}");
}

#[test]
fn a_change_goes_through_the_door() {
    let f = Fixture::new();
    let session = f.dir.path().join("session.json");
    let asked = json!({ "name": "topic" });
    // Only reading, then without a window.
    assert!(
        f.call("create_branch", asked.clone())
            .unwrap_err()
            .contains("only read")
    );
    f.allow("AskAlways");
    assert!(
        f.call("create_branch", asked.clone())
            .unwrap_err()
            .contains("not open")
    );

    let (sender, knocks) = mpsc::channel::<Knock>();
    let sender = Mutex::new(sender);
    let door = Door::open(&session, move |knock| {
        let _ = sender.lock().unwrap().send(knock);
    })
    .unwrap();
    assert!(door.is_open());
    let window = std::thread::spawn(move || {
        let knock = knocks.recv().unwrap();
        assert!(matches!(&knock.wish, Wish::CreateBranch { name, .. } if name == "topic"));
        assert!(knock.answer.begin());
        knock.answer.say(Ok("Created.".into()));
        // The second one is closed without a word.
        drop(knocks.recv().unwrap());
        knocks
    });
    let done = f.call("create_branch", asked.clone()).unwrap();
    assert!(
        done.contains("Created.") && done.contains("On branch main"),
        "{done}"
    );
    assert!(
        f.call("create_branch", asked.clone())
            .unwrap_err()
            .contains("said no")
    );
    let _knocks = window.join().unwrap();

    // Somebody without the key is not heard.
    let file = f.dir.path().join("session-door.json");
    let real = std::fs::read_to_string(&file).unwrap();
    let mut wrong: Value = serde_json::from_str(&real).unwrap();
    wrong["key"] = json!("0".repeat(64));
    std::fs::write(&file, wrong.to_string()).unwrap();
    assert!(f.call("create_branch", asked.clone()).is_err());
    assert!(!door.is_open());
    std::fs::write(&file, real).unwrap();
    drop(door);
    assert!(!file.exists());
    assert!(
        f.call("create_branch", asked)
            .unwrap_err()
            .contains("not open")
    );
}

#[test]
fn plans_say_what_would_happen() {
    let f = Fixture::new();
    let repo = || rgit_core::Repo::discover(f.shop()).unwrap();
    let commit = |paths: &[&str]| Wish::Commit {
        message: "Work\n\nMore".into(),
        paths: paths.iter().map(|&path| path.into()).collect(),
    };
    let rules = Some(rgit_core::Rules::default());
    assert!(plan(&repo(), &commit(&[]), rules).is_err());
    f.write("src/a.rs", "fn one() { dbg!(1); }\n");
    f.write("b.txt", "b\n");
    // What RGit would warn the user about.
    let found = plan(&repo(), &commit(&["src"]), rules).unwrap_err();
    assert!(found.contains("src/a.rs:1"), "{found}");
    assert!(plan(&repo(), &commit(&["src"]), None).is_ok());
    let fine = plan(&repo(), &commit(&["b.txt"]), rules).unwrap();
    assert!(fine.title.contains("“Work”") && fine.details.contains("b.txt"));
    assert!(plan(&repo(), &commit(&["nothing.txt"]), rules).is_err());

    // Exactly the files that were named, and nothing else.
    git(&f.shop(), ["add", "src/a.rs"]);
    let fine = plan(&repo(), &commit(&["b.txt"]), rules).unwrap();
    repo().perform(&fine.operation.unwrap()).unwrap();
    let files = git(&f.shop(), ["show", "--name-only", "--format=%B", "HEAD"]);
    assert!(files.contains("More") && files.contains("b.txt") && !files.contains("a.rs"));
    let status = git(&f.shop(), ["status", "--porcelain"]);
    assert_eq!(status, "M  src/a.rs");

    let switch = Wish::SwitchBranch {
        name: "--force".into(),
    };
    assert!(plan(&repo(), &switch, None).is_err());
    assert!(plan(&repo(), &Wish::Push {}, None).is_err());
    git(
        &f.shop(),
        ["remote", "add", "origin", "https://example.com/a.git"],
    );
    let push = plan(&repo(), &Wish::Push {}, None).unwrap();
    assert!(push.is_delicate && push.details.contains("origin/main"));
}
