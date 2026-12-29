//! A look at what is about to be committed: things that often get in by accident.
//!
//! It only tells. What it finds may be meant, and what it does not know it cannot find.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{
    Change, GitCommand, LineKind, Progress, Repo, Result,
    diff::{MAX_FILE, PLAIN, Patch, is_binary, split_files},
    error::read,
};

/// What is looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub conflicts: bool,
    pub debug: bool,
    pub secrets: bool,
    pub big_files: bool,
    pub todos: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            conflicts: true,
            debug: true,
            secrets: true,
            big_files: true,
            todos: false,
        }
    }
}

impl Rules {
    fn is_empty(self) -> bool {
        let Self {
            conflicts,
            debug,
            secrets,
            big_files,
            todos,
        } = self;
        !(conflicts || debug || secrets || big_files || todos)
    }
}

/// In the order in which they matter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Trouble {
    Secret,
    /// A file with settings of one computer.
    PrivateFile,
    Conflict,
    Debug,
    BigFile,
    Todo,
}

/// Something that may not belong into the commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub path: String,
    /// In the new file.
    pub line: Option<u32>,
    pub trouble: Trouble,
    /// The line, or what there is to say about the file. A secret is never in it.
    pub text: String,
}

/// Files bigger than this belong into Git LFS.
const BIG: u64 = 5 * 1024 * 1024;
/// A patch is not read any further than this.
const MAX_PATCH: usize = 64 * 1024 * 1024;
/// Longer lines were not written by hand.
const MAX_LINE: usize = 2_000;
/// Nobody reads a longer list.
const MOST: usize = 500;
/// So many letters of a line are shown.
const SHOWN: usize = 160;

impl Repo {
    /// Looks through what the next commit adds. `all` is a commit of everything that has
    /// changed, not only of what is staged.
    ///
    /// # Errors
    ///
    /// When Git cannot compare the files.
    pub fn inspect(&self, all: bool, rules: Rules) -> Result<Vec<Finding>> {
        // What a merge brings was looked at when it was written.
        let rules = if self.progress() == Some(Progress::Merge) {
            Rules {
                debug: false,
                secrets: false,
                big_files: false,
                todos: false,
                ..rules
            }
        } else {
            rules
        };
        if rules.is_empty() {
            return Ok(Vec::new());
        }
        let root = self.root();
        let command = GitCommand::literal(["--no-optional-locks", "diff", "--unified=0"]);
        let command = command.args(PLAIN);
        let command = if all {
            command
        } else {
            command.arg("--cached")
        };
        let (patch, _) = command.run_up_to(&root, MAX_PATCH)?;
        let mut found = Vec::new();
        let mut changed = Vec::new();
        for (path, patch) in split_files(&patch) {
            let head = patch.split(|&byte| byte == b'\n').take(5);
            let is_new = head.clone().any(|line| line.starts_with(b"new file mode "));
            if head.clone().any(|line| line.starts_with(b"deleted file ")) {
                continue;
            }
            let patch = Patch::parse(patch);
            let lines = patch.hunks.iter().flat_map(|hunk| &hunk.lines);
            let added = lines.filter(|line| line.kind == LineKind::Added);
            let added = added.filter_map(|line| Some((line.new?, line.text)));
            look(&path, is_new, added, rules, &mut found);
            changed.push(path);
        }
        if all {
            for file in self.status()?.files {
                if file.unstaged != Some(Change::Untracked) {
                    continue;
                }
                let path = file.name();
                let text = content(&root.join(&path)).unwrap_or_default();
                let lines = text.split(|&byte| byte == b'\n');
                let lines = (1..).zip(lines);
                look(&path, true, lines, rules, &mut found);
                changed.push(path);
            }
        }
        if rules.big_files {
            let big = if all {
                self.big_on_disk(changed)?
            } else {
                self.big_in_index(&changed)?
            };
            found.extend(big.into_iter().map(|(path, size)| Finding {
                path,
                line: None,
                trouble: Trouble::BigFile,
                text: format!("{} MB, and not in Git LFS", size / 1024 / 1024),
            }));
        }
        found.sort_by(|a, b| (a.trouble, &a.path, a.line).cmp(&(b.trouble, &b.path, b.line)));
        found.truncate(MOST);
        Ok(found)
    }

    /// A file in LFS is only a few lines here.
    fn big_in_index(&self, paths: &[String]) -> Result<Vec<(String, u64)>> {
        if paths.is_empty() {
            // Maybe there is no index at all.
            return Ok(Vec::new());
        }
        let index = self.gix().open_index().map_err(read)?;
        let sizes = paths.iter().filter_map(|path| {
            let entry = index.entry_by_path(path.as_str().into())?;
            let size = self.gix().find_header(entry.id).ok()?.size();
            (size > BIG).then(|| (path.clone(), size))
        });
        Ok(sizes.collect())
    }

    fn big_on_disk(&self, paths: Vec<String>) -> Result<Vec<(String, u64)>> {
        let root = self.root();
        let sizes = paths.into_iter().filter_map(|path| {
            let file = std::fs::symlink_metadata(root.join(&path)).ok()?;
            (file.is_file() && file.len() > BIG).then_some((path, file.len()))
        });
        let mut big: Vec<_> = sizes.collect();
        if big.is_empty() {
            return Ok(big);
        }
        // Those that will go into LFS as soon as they are added.
        let ask = GitCommand::new(["check-attr", "-z", "filter", "--"])
            .args(big.iter().map(|(path, _)| path.clone()));
        let said = ask.run(&root)?;
        let said: Vec<_> = said.split(|&byte| byte == 0).collect();
        let is_large = |path: &str| {
            let (answers, _) = said.as_chunks::<3>();
            let mut answers = answers.iter();
            answers.any(|[name, _, filter]| *name == path.as_bytes() && *filter == b"lfs")
        };
        big.retain(|(path, _)| !is_large(path));
        Ok(big)
    }
}

/// The text of a new file, when it is one.
fn content(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::symlink_metadata(path).ok()?;
    if !file.is_file() || file.len() > MAX_FILE {
        return None;
    }
    std::fs::read(path).ok().filter(|text| !is_binary(text))
}

/// Looks through the new lines of one file.
fn look<'a>(
    path: &str,
    is_new: bool,
    lines: impl Iterator<Item = (u32, &'a [u8])>,
    rules: Rules,
    found: &mut Vec<Finding>,
) {
    let name = path.rsplit('/').next().unwrap_or(path);
    let mut add = |line, trouble, text| {
        if found.len() < MOST * 2 {
            found.push(Finding {
                path: path.to_owned(),
                line,
                trouble,
                text,
            });
        }
    };
    if rules.secrets && is_new && is_private_file(name) {
        let text = "Settings of one computer, often with passwords".to_owned();
        add(None, Trouble::PrivateFile, text);
    }
    let language = Language::of(name);
    for (number, text) in lines {
        if text.len() > MAX_LINE {
            continue;
        }
        let text = String::from_utf8_lossy(text);
        let text = text.trim_end();
        let line = Some(number);
        if rules.conflicts && is_marker(text) {
            add(line, Trouble::Conflict, shown(text));
        }
        if rules.secrets
            && let Some(hidden) = secret(text)
        {
            add(line, Trouble::Secret, shown(&hidden));
        }
        if rules.debug && language.is_some_and(|language| language.is_debugging(text)) {
            add(line, Trouble::Debug, shown(text));
        }
        if rules.todos && ["TODO", "FIXME"].iter().any(|word| has_word(text, word)) {
            add(line, Trouble::Todo, shown(text));
        }
    }
}

fn shown(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(SHOWN) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// `=======` alone also underlines a heading.
fn is_marker(text: &str) -> bool {
    ["<<<<<<< ", ">>>>>>> ", "||||||| "]
        .iter()
        .any(|marker| text.starts_with(marker))
}

/// `.env` and its relatives, but not the example that everybody copies.
pub(crate) fn is_private_file(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(".env") else {
        return false;
    };
    let is_example = ["example", "dist", "sample", "template"]
        .iter()
        .any(|word| rest.contains(word));
    (rest.is_empty() || rest.starts_with('.')) && !is_example
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Language {
    Php,
    Script,
    Python,
    Ruby,
    Rust,
}

impl Language {
    fn of(name: &str) -> Option<Self> {
        let (_, ending) = name.rsplit_once('.')?;
        Some(match ending.to_ascii_lowercase().as_str() {
            "php" | "phtml" => Self::Php,
            "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "vue" | "svelte" => {
                Self::Script
            }
            "py" => Self::Python,
            "rb" => Self::Ruby,
            "rs" => Self::Rust,
            _ => return None,
        })
    }

    /// Whether the line prints or stops only for the one who writes it.
    fn is_debugging(self, line: &str) -> bool {
        let line = line.trim();
        let is_comment = ["//", "/*", "*", "<!--"]
            .iter()
            .any(|sign| line.starts_with(sign));
        if is_comment || (self != Self::Rust && line.starts_with('#')) {
            return false;
        }
        match self {
            Self::Php => {
                let functions = ["dd(", "dump(", "var_dump(", "ray("];
                functions.iter().any(|call| calls(line, call)) || line.contains("->dd(")
            }
            Self::Script => {
                let statement = line.trim_end_matches(';').trim_end();
                statement == "debugger" || calls(line, "console.log(")
            }
            Self::Python => calls(line, "breakpoint(") || calls(line, "pdb.set_trace("),
            Self::Ruby => calls(line, "binding.pry") || calls(line, "byebug"),
            Self::Rust => calls(line, "dbg!("),
        }
    }
}

/// Whether a function is called here: not a method, not a longer name, not a definition, and
/// not the text of a string.
fn calls(line: &str, call: &str) -> bool {
    line.match_indices(call).any(|(at, _)| {
        let before = &line[..at];
        let is_other = before.ends_with(|letter: char| {
            letter.is_alphanumeric() || matches!(letter, '_' | '$' | '>' | ':' | '.' | '\'' | '"')
        });
        let word = before.trim_end();
        !is_other && !word.ends_with("function") && !word.ends_with("def") && !word.ends_with("fn")
    })
}

fn has_word(text: &str, word: &str) -> bool {
    let is_letter = |letter: char| letter.is_alphanumeric() || letter == '_';
    text.match_indices(word).any(|(at, _)| {
        !text[..at].ends_with(is_letter) && !text[at + word.len()..].starts_with(is_letter)
    })
}

/// How a key begins, how long the rest is at least, and what it is made of.
type Key = (&'static str, usize, fn(char) -> bool);

/// Those of some services that many people use.
const KEYS: [Key; 17] = [
    ("ghp_", 36, is_plain),
    ("gho_", 36, is_plain),
    ("ghu_", 36, is_plain),
    ("ghs_", 36, is_plain),
    ("ghr_", 36, is_plain),
    ("github_pat_", 40, is_wide),
    ("glpat-", 20, is_wide),
    ("AKIA", 16, is_upper),
    ("ASIA", 16, is_upper),
    ("xoxb-", 20, is_wide),
    ("xoxp-", 20, is_wide),
    ("xoxa-", 20, is_wide),
    ("xoxr-", 20, is_wide),
    ("sk_live_", 20, is_plain),
    ("rk_live_", 20, is_plain),
    ("AIza", 35, is_wide),
    ("npm_", 36, is_plain),
];

fn is_plain(letter: char) -> bool {
    letter.is_ascii_alphanumeric()
}

fn is_wide(letter: char) -> bool {
    letter.is_ascii_alphanumeric() || matches!(letter, '_' | '-')
}

fn is_upper(letter: char) -> bool {
    letter.is_ascii_uppercase() || letter.is_ascii_digit()
}

/// The line with its secrets made unreadable, when it has any.
pub(crate) fn secret(line: &str) -> Option<String> {
    if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY") {
        return Some("A private key".to_owned());
    }
    let mut hidden = Vec::new();
    for (start, least, fits) in KEYS {
        for (at, _) in line.match_indices(start) {
            let rest = &line[at + start.len()..];
            let length = rest.find(|letter| !fits(letter)).unwrap_or(rest.len());
            if length >= least && !line[..at].ends_with(is_plain) {
                hidden.push((at + start.len(), at + start.len() + length));
            }
        }
    }
    hidden.extend(password(line));
    if hidden.is_empty() {
        return None;
    }
    hidden.sort_unstable();
    let mut text = String::new();
    let mut at = 0;
    for (from, to) in hidden {
        if from >= at {
            text.push_str(&line[at..from]);
            text.push_str("••••••");
        }
        at = at.max(to);
    }
    text.push_str(&line[at..]);
    Some(text)
}

/// Where the values stand in `password = "…"`, `'api_key' => '…'` and the like.
fn password(line: &str) -> Vec<(usize, usize)> {
    const NAMES: [&str; 8] = [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "api-key",
        "access_key",
    ];
    // Keeps the places of the letters, unlike `to_lowercase`.
    let lower = line.to_ascii_lowercase();
    if !NAMES.iter().any(|name| lower.contains(name)) {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(open) = line[from..].find(['"', '\'']) {
        let open = from + open;
        let quote = &line[open..=open];
        let Some(length) = line[open + 1..].find(quote) else {
            break;
        };
        let (start, end) = (open + 1, open + 1 + length);
        from = end + 1;
        // The name, maybe in quotation marks, then `=`, `:`, `=>` or `:=`.
        let before = lower[..open].trim_end();
        let name = before.trim_end_matches(['=', ':', '>']);
        if name.len() == before.len() {
            continue;
        }
        let name = name.trim_end().trim_end_matches(['"', '\'', ']']);
        let name = name
            .rsplit(|letter: char| !is_wide(letter))
            .next()
            .unwrap_or(name);
        let is_name = NAMES.iter().any(|secret| name.ends_with(secret));
        if is_name && is_real(&line[start..end]) {
            found.push((start, end));
        }
    }
    found
}

/// Whether a text looks like a password and not like a name, a sentence or a place for one.
fn is_real(value: &str) -> bool {
    const EXAMPLES: [&str; 8] = [
        "example",
        "changeme",
        "change_me",
        "xxx",
        "***",
        "your",
        "dummy",
        "placeholder",
    ];
    let lower = value.to_ascii_lowercase();
    value.len() >= 8
        && value.chars().any(|letter| letter.is_ascii_digit())
        && value.chars().any(char::is_alphabetic)
        && !value.contains(char::is_whitespace)
        && !value.contains(['{', '}', '<', '>', '$', '(', '%'])
        && !EXAMPLES.iter().any(|word| lower.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Put together here, so that nobody takes this file for a leak.
    fn key(start: &str, length: usize) -> String {
        format!("{start}{}", "A1".repeat(length / 2))
    }

    #[test]
    fn keys_of_services_are_found_and_hidden() {
        for (start, length) in [("ghp_", 36), ("glpat-", 20), ("AKIA", 16), ("xoxb-", 24)] {
            let line = format!("use {}, now", key(start, length));
            assert_eq!(secret(&line), Some(format!("use {start}••••••, now")));
        }
        assert_eq!(secret(&key("ghp_", 10)), None);
        assert_eq!(secret(&format!("x{}", key("AKIA", 16))), None);
        let begin = format!("-----BEGIN RSA {} KEY-----", "PRIVATE");
        assert_eq!(secret(&begin).as_deref(), Some("A private key"));
    }

    #[test]
    fn passwords_in_quotes_are_found_and_hidden() {
        let value = ["hunter", "2", "hunter"].concat();
        for (line, hidden) in [
            (format!("password = \"{value}\""), "password = \"••••••\""),
            (format!("'api_key' => '{value}',"), "'api_key' => '••••••',"),
            (
                format!("$x['token'] = '{value}';"),
                "$x['token'] = '••••••';",
            ),
            (
                format!("dbPassword: \"{value}\", a: 'é'"),
                "dbPassword: \"••••••\", a: 'é'",
            ),
        ] {
            assert_eq!(secret(&line).as_deref(), Some(hidden));
        }
        for line in [
            "password = \"\"",
            "'password' => 'The password must have 8 letters',",
            "password = \"${DB_PASSWORD_1}\"",
            "'token' => env('TOKEN_2000'),",
            "password = 'changeme123'",
            "'reset' => 'passwords.reset1',",
            "token_type = 'bearer'",
            "secret = 'unfinished",
        ] {
            assert_eq!(secret(line), None, "{line}");
        }
    }

    #[test]
    fn debugging_is_known_by_language() {
        for (name, line) in [
            ("a.php", "    dd($user);"),
            ("a.php", "\\dump($x);"),
            ("a.blade.php", "@dd($x)"),
            ("a.php", "$users->dd();"),
            ("a.vue", "debugger;"),
            ("a.ts", "if (x) console.log(x)"),
            ("a.py", "breakpoint()"),
            ("a.rs", "let x = dbg!(y);"),
        ] {
            let language = Language::of(name).expect("a language");
            assert!(language.is_debugging(line), "{line}");
        }
        for (name, line) in [
            ("a.php", "// dd($user);"),
            ("a.php", "$this->dump($x);"),
            ("a.php", "function dump($x)"),
            ("a.php", "add($x); $s = 'dd(';"),
            ("a.php", "array(1)"),
            ("a.ts", "my.console.log(x)"),
            ("a.ts", "const debugger1 = 1"),
        ] {
            let language = Language::of(name).expect("a language");
            assert!(!language.is_debugging(line), "{line}");
        }
        assert!(Language::of("notes.md").is_none());
    }

    #[test]
    fn examples_of_private_files_are_not_private() {
        for name in [".env", ".env.local", ".env.production"] {
            assert!(is_private_file(name), "{name}");
        }
        for name in [".env.example", ".env.dist", ".envrc", "env", ".environment"] {
            assert!(!is_private_file(name), "{name}");
        }
    }

    #[test]
    fn words_are_whole() {
        assert!(has_word("// TODO: later", "TODO"));
        assert!(!has_word("TODOS and MY_TODO", "TODO"));
        assert_eq!(shown(&"é".repeat(200)).chars().count(), SHOWN + 1);
    }
}
