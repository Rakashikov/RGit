//! Programs to write code with: which ones are on this computer, and how each of them is told
//! to open a file at a line.

use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::command;

/// A program that opens files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Editor {
    pub name: String,
    pub program: PathBuf,
    /// How it is called when the user has said so. `{file}`, `{line}` and `{root}` are filled in.
    #[serde(default)]
    pub arguments: String,
}

/// How a program wants to hear about a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Manner {
    /// `--line 42 file`
    JetBrains,
    /// `--goto file:42`
    Code,
    /// `file:42`
    Colon,
    /// `-n42 file`
    Notepad,
    /// `+42 file`
    Vim,
}

struct Known {
    name: &'static str,
    /// The names of its program, without an ending.
    programs: &'static [&'static str],
    /// Where it lies in a folder of programs. The first part may be followed by a version.
    places: &'static [&'static str],
    manner: Manner,
}

const fn jet_brains(
    name: &'static str,
    programs: &'static [&'static str],
    places: &'static [&'static str],
) -> Known {
    Known {
        name,
        programs,
        places,
        manner: Manner::JetBrains,
    }
}

/// The first one that is installed is used until the user chooses another.
const KNOWN: [Known; 19] = [
    jet_brains(
        "PhpStorm",
        &["phpstorm64", "phpstorm"],
        &["PhpStorm/bin/phpstorm64.exe"],
    ),
    jet_brains(
        "IntelliJ IDEA",
        &["idea64", "idea"],
        &["IntelliJ IDEA/bin/idea64.exe"],
    ),
    jet_brains(
        "WebStorm",
        &["webstorm64", "webstorm"],
        &["WebStorm/bin/webstorm64.exe"],
    ),
    jet_brains(
        "GoLand",
        &["goland64", "goland"],
        &["GoLand/bin/goland64.exe"],
    ),
    jet_brains(
        "PyCharm",
        &["pycharm64", "pycharm"],
        &["PyCharm/bin/pycharm64.exe"],
    ),
    jet_brains(
        "RustRover",
        &["rustrover64", "rustrover"],
        &["RustRover/bin/rustrover64.exe"],
    ),
    jet_brains("Rider", &["rider64", "rider"], &["Rider/bin/rider64.exe"]),
    jet_brains("CLion", &["clion64", "clion"], &["CLion/bin/clion64.exe"]),
    jet_brains(
        "RubyMine",
        &["rubymine64", "rubymine"],
        &["RubyMine/bin/rubymine64.exe"],
    ),
    Known {
        name: "VS Code",
        programs: &["code"],
        places: &["Microsoft VS Code/Code.exe"],
        manner: Manner::Code,
    },
    Known {
        name: "Cursor",
        programs: &["cursor"],
        places: &["cursor/Cursor.exe"],
        manner: Manner::Code,
    },
    Known {
        name: "Windsurf",
        programs: &["windsurf"],
        places: &["Windsurf/Windsurf.exe"],
        manner: Manner::Code,
    },
    Known {
        name: "VSCodium",
        programs: &["codium", "vscodium"],
        places: &["VSCodium/VSCodium.exe"],
        manner: Manner::Code,
    },
    Known {
        name: "Trae",
        programs: &["trae"],
        places: &["Trae/Trae.exe"],
        manner: Manner::Code,
    },
    Known {
        name: "Zed",
        programs: &["zed", "zeditor"],
        places: &["Zed/bin/zed.exe"],
        manner: Manner::Colon,
    },
    Known {
        name: "Sublime Text",
        programs: &["subl", "sublime_text"],
        places: &["Sublime Text/subl.exe"],
        manner: Manner::Colon,
    },
    Known {
        name: "Notepad++",
        programs: &["notepad++"],
        places: &["Notepad++/notepad++.exe"],
        manner: Manner::Notepad,
    },
    Known {
        name: "Neovim",
        programs: &["nvim-qt", "neovide"],
        places: &["Neovim/bin/nvim-qt.exe"],
        manner: Manner::Vim,
    },
    Known {
        name: "Vim",
        programs: &["gvim"],
        places: &["Vim/gvim.exe"],
        manner: Manner::Vim,
    },
];

/// The folders to look into.
#[derive(Debug, Default)]
struct Places {
    /// Each program has a folder of its own in these.
    programs: Vec<PathBuf>,
    /// `PATH`: the programs themselves.
    path: Vec<PathBuf>,
    /// Small scripts of JetBrains Toolbox that name the real program.
    scripts: Option<PathBuf>,
}

impl Places {
    fn of_this_computer() -> Self {
        let folder = |name: &str| env::var_os(name).map(PathBuf::from);
        let local = folder("LOCALAPPDATA").filter(|_| cfg!(windows));
        let mut programs = Vec::new();
        if let Some(local) = &local {
            programs.push(local.join("Programs"));
        }
        if cfg!(windows) {
            for name in ["ProgramFiles", "ProgramFiles(x86)"] {
                let Some(folder) = folder(name) else { continue };
                programs.push(folder.join("JetBrains"));
                programs.push(folder);
            }
        }
        Self {
            programs,
            path: env::var_os("PATH")
                .map(|path| env::split_paths(&path).collect())
                .unwrap_or_default(),
            scripts: local.map(|local| local.join("JetBrains/Toolbox/scripts")),
        }
    }

    fn find(&self, known: &Known) -> Option<PathBuf> {
        self.in_folders(known)
            .or_else(|| self.in_scripts(known))
            .or_else(|| self.on_path(known))
    }

    fn in_folders(&self, known: &Known) -> Option<PathBuf> {
        for folder in &self.programs {
            for place in known.places {
                let exact = joined(folder, place);
                if exact.is_file() {
                    return Some(exact);
                }
                // "PhpStorm 2026.3". The newest one counts.
                let Some((first, rest)) = place.split_once('/') else {
                    continue;
                };
                let mut versions: Vec<_> = std::fs::read_dir(folder)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .filter(|name| {
                        let after = name.strip_prefix(first);
                        after.is_some_and(|after| after.starts_with(' '))
                    })
                    .collect();
                versions.sort_by_key(|name| numbers(name));
                let found = versions.iter().rev().map(|name| {
                    let folder = folder.join(name);
                    joined(&folder, rest)
                });
                if let Some(found) = found.into_iter().find(|program| program.is_file()) {
                    return Some(found);
                }
            }
        }
        None
    }

    fn in_scripts(&self, known: &Known) -> Option<PathBuf> {
        let scripts = self.scripts.as_ref()?;
        known.programs.iter().find_map(|name| {
            let script = std::fs::read_to_string(scripts.join(format!("{name}.cmd"))).ok()?;
            program_in(&script).filter(|program| program.is_file())
        })
    }

    fn on_path(&self, known: &Known) -> Option<PathBuf> {
        let ending = if cfg!(windows) { ".exe" } else { "" };
        self.path.iter().find_map(|folder| {
            let names = known.programs.iter();
            names
                .map(|name| folder.join(format!("{name}{ending}")))
                .find(|program| program.is_file())
        })
    }
}

/// The path with the separators of this system.
fn joined(folder: &Path, place: &str) -> PathBuf {
    place
        .split('/')
        .fold(folder.to_owned(), |path, part| path.join(part))
}

/// The numbers in a name, so that 2026.10 comes after 2026.9.
fn numbers(name: &str) -> Vec<u64> {
    name.split(|letter: char| !letter.is_ascii_digit())
        .filter_map(|part| part.parse().ok())
        .collect()
}

/// The program a script of the Toolbox starts.
fn program_in(script: &str) -> Option<PathBuf> {
    let mut quoted = script.split('"').skip(1).step_by(2);
    quoted
        .find(|text| {
            let is_program = Path::new(text)
                .extension()
                .is_some_and(|ending| ending.eq_ignore_ascii_case("exe"));
            is_program && Path::new(text).is_absolute()
        })
        .map(PathBuf::from)
}

fn known(program: &Path) -> Option<&'static Known> {
    let name = program.file_stem()?.to_str()?.to_ascii_lowercase();
    KNOWN
        .iter()
        .find(|known| known.programs.contains(&name.as_str()))
}

impl Editor {
    /// All editors on this computer that RGit knows, the best guess first. Blocks.
    pub fn installed() -> Vec<Self> {
        Self::in_places(&Places::of_this_computer())
    }

    fn in_places(places: &Places) -> Vec<Self> {
        let found = KNOWN.iter().filter_map(|known| {
            Some(Self {
                name: known.name.to_owned(),
                program: places.find(known)?,
                arguments: String::new(),
            })
        });
        found.collect()
    }

    /// Any program. Without arguments a known one is called the way it likes.
    pub fn new(program: PathBuf, arguments: String) -> Self {
        let name = match known(&program) {
            Some(known) => known.name.to_owned(),
            None => program.file_stem().map_or_else(
                || program.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
        };
        Self {
            name,
            program,
            arguments,
        }
    }

    /// What it is started with.
    fn arguments(&self, root: &Path, file: &Path, line: Option<u32>) -> Vec<OsString> {
        let number = line.unwrap_or(1).to_string();
        if !self.arguments.trim().is_empty() {
            let fill = |part: String| {
                // In one go: a file may be called "{line}".
                let mut filled = OsString::new();
                let mut rest = part.as_str();
                while let Some(at) = rest.find('{') {
                    filled.push(&rest[..at]);
                    rest = &rest[at..];
                    if let Some(after) = rest.strip_prefix("{file}") {
                        filled.push(file);
                        rest = after;
                    } else if let Some(after) = rest.strip_prefix("{line}") {
                        filled.push(&number);
                        rest = after;
                    } else if let Some(after) = rest.strip_prefix("{root}") {
                        filled.push(root);
                        rest = after;
                    } else {
                        filled.push("{");
                        rest = &rest[1..];
                    }
                }
                filled.push(rest);
                filled
            };
            return parts(&self.arguments).into_iter().map(fill).collect();
        }
        let plain = || file.as_os_str().to_owned();
        let with_colon = || {
            let mut place = plain();
            place.push(":");
            place.push(&number);
            place
        };
        let (Some(known), Some(_)) = (known(&self.program), line) else {
            return vec![plain()];
        };
        match known.manner {
            Manner::JetBrains => vec!["--line".into(), number.into(), plain()],
            Manner::Code => vec!["--goto".into(), with_colon()],
            Manner::Colon => vec![with_colon()],
            Manner::Notepad => vec![format!("-n{number}").into(), plain()],
            Manner::Vim => vec![format!("+{number}").into(), plain()],
        }
    }

    /// Scripts of Windows are not started.
    pub fn is_script(&self) -> bool {
        let ending = self.program.extension();
        cfg!(windows)
            && ending.is_some_and(|ending| {
                ending.eq_ignore_ascii_case("cmd") || ending.eq_ignore_ascii_case("bat")
            })
    }

    /// Opens a file. Does not wait until the editor is closed.
    ///
    /// # Errors
    ///
    /// When the program is not there or cannot be started.
    pub fn open(&self, root: &Path, file: &Path, line: Option<u32>) -> io::Result<()> {
        if self.is_script() {
            // They would read signs in the name of a file as commands.
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "this is a script. Choose the program itself",
            ));
        }
        command::launch(&self.program, &self.arguments(root, file, line), root)
    }
}

/// The arguments in a line of text. Quotes keep spaces together.
fn parts(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut part = None::<String>;
    let mut is_quoted = false;
    for letter in text.chars() {
        match letter {
            '"' => {
                is_quoted = !is_quoted;
                part.get_or_insert_default();
            }
            letter if letter.is_whitespace() && !is_quoted => parts.extend(part.take()),
            letter => part.get_or_insert_default().push(letter),
        }
    }
    parts.extend(part);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(program: &str, arguments: &str, line: Option<u32>) -> Vec<String> {
        let editor = Editor::new(program.into(), arguments.to_owned());
        let arguments = editor.arguments(Path::new("root"), Path::new("a {line} b.php"), line);
        let text = arguments.into_iter().map(|text| text.into_string());
        text.collect::<Result<_, _>>().expect("readable arguments")
    }

    #[test]
    fn every_editor_is_told_the_line_in_its_own_way() {
        let file = "a {line} b.php";
        assert_eq!(call("phpstorm64.exe", "", Some(7)), ["--line", "7", file]);
        assert_eq!(
            call("Code.exe", "", Some(7)),
            ["--goto", "a {line} b.php:7"]
        );
        assert_eq!(call("zed.exe", "", Some(7)), ["a {line} b.php:7"]);
        assert_eq!(call("notepad++.exe", "", Some(7)), ["-n7", file]);
        assert_eq!(call("gvim", "", Some(7)), ["+7", file]);
        assert_eq!(call("phpstorm64.exe", "", None), [file]);
        assert_eq!(call("unknown", "", Some(7)), [file]);
    }

    #[test]
    fn own_arguments_are_filled_in_once() {
        assert_eq!(
            call(
                "x",
                "-p {root} \"at {line}\" {file}:{line} {other} \"\"",
                Some(7)
            ),
            ["-p", "root", "at 7", "a {line} b.php:7", "{other}", ""]
        );
    }

    #[test]
    fn editors_are_found_where_they_are_installed() {
        let dir = tempfile::tempdir().expect("a folder");
        let put = |path: &str, text: &str| {
            let path = joined(dir.path(), path);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
            std::fs::write(&path, text).expect("a file");
            path
        };
        put("programs/PhpStorm 2026.9/bin/phpstorm64.exe", "");
        let newest = put("programs/PhpStorm 2026.10/bin/phpstorm64.exe", "");
        put("programs/PhpStormish/bin/phpstorm64.exe", "");
        let code = put("programs/Microsoft VS Code/Code.exe", "");
        let goland = put("elsewhere/goland64.exe", "");
        put(
            "scripts/goland.cmd",
            &format!("set \"wait=\" & start \"\" \"{}\" %*", goland.display()),
        );
        put(
            "scripts/webstorm.cmd",
            "start \"\" \"C:\\gone\\webstorm64.exe\"",
        );
        let ending = if cfg!(windows) { ".exe" } else { "" };
        let zed = put(&format!("path/zed{ending}"), "");
        let places = Places {
            programs: vec![dir.path().join("missing"), dir.path().join("programs")],
            path: vec![dir.path().join("path")],
            scripts: Some(dir.path().join("scripts")),
        };
        let found = Editor::in_places(&places);
        let found: Vec<_> = found
            .iter()
            .map(|editor| (editor.name.as_str(), editor.program.clone()))
            .collect();
        assert_eq!(
            found,
            [
                ("PhpStorm", newest),
                ("GoLand", goland),
                ("VS Code", code),
                ("Zed", zed)
            ]
        );
    }

    #[test]
    fn scripts_are_not_started() {
        let editor = Editor::new("editor.cmd".into(), String::new());
        if cfg!(windows) {
            let error = editor.open(Path::new("."), Path::new("a"), None);
            assert_eq!(
                error.expect_err("a refusal").kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }
}
