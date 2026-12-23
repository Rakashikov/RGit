<img src="crates/rgit/assets/rgit.svg" width="72" alt="">

# RGit

A fast desktop Git client built around a live branch graph. Written in Rust, drawn on the GPU
with [GPUI](https://gpui-kit.com).

![The main window: branch graph, changed files and a diff](docs/images/window.png)

> RGit is young. It works on local repositories and is developed on Windows.

## Install

Download `RGit-Setup-x64.exe` from the [latest release](https://github.com/Rakashikov/RGit/releases/latest).
You need Windows 10 or 11 and [Git](https://git-scm.com), but no administrator.

The program carries no certificate yet, so Windows may warn about an unknown publisher: "More info", then
"Run anyway".

RGit keeps itself up to date. A new version loads in the background, its signature is checked, and it is
installed when you close RGit. You can switch this off in the settings.

## What it does

- **Branch graph first.** History, branches and uncommitted work in one picture. A hollow commit
  is only on your computer, a dashed one is not committed yet.
- **Commit exactly what you want.** Stage files, blocks or single lines, amend, commit and push.
- **Undo for everything.** Commits, merges, rebases, hard resets, stashes, discarded files, deleted branches, answers
  to conflicts, even a push. Go back one step or many, also after a restart. Only ignored files and merged pull requests stay as they are.
- **Conflicts without markers.** Both files side by side, the result below, all at the same place.
  See what each side has changed, take a version, both or single lines, or write your own.
- **Rewrite history.** Reorder, squash, reword and drop commits.
- **Look around.** Blame, file history, comparison of commits, and an overview of the whole project.
- **Browse any commit.** All its files in a tree: search by name, read, compare, blame, and go through time commit by commit.
- **Search everything.** Any class, function, file or line of text in any commit, with the code around it at once. `UC` finds
  `UserController`.
- **Conflicts before the merge.** Branches that would clash with the current one have a mark, and one click shows the files
  and who has changed them.
- **Only real changes.** One key hides the lines that differ only in spaces.
- **Follow the code.** Ctrl and a click on a class, method or variable lead to its definition in the same commit, and from a
  definition to everything that uses it. PHP, JavaScript, TypeScript, Vue, Java, Kotlin, C#, Go, Rust, Python, Ruby, C and others.
- **See how it goes.** A summary in charts: when, who, how much and where, for any period and person.
- **Local changes your way.** Below the graph, or on a page of their own with unstaged and staged
  files, the diff in full height and the message below it. Switch in the settings.
- **Your look.** Accent, background, text and code size, compact rows, and which panels are shown.
- **Your own Git.** Changes run through the `git` you have installed, so hooks, signing and
  sign-ins work as in the terminal. The command history
  shows every command RGit has run, also those of the last weeks. A terminal for everything that has
  no button: Git commands with completion, and undo works for them, too.

| Conflicts | Overview |
| --- | --- |
| ![Two versions of a file and the result](docs/images/merge.png) | ![All branches along a time line](docs/images/overview.png) |

![Commits, people and lines of a project in charts](docs/images/summary.png)

## Build it

You need:

- Windows 10 or 11 and [Git](https://git-scm.com)
- [Rust](https://rustup.rs); the right version is installed by itself
- Visual Studio Build Tools with the C++ workload, the Windows SDK and CMake

```powershell
git clone https://github.com/Rakashikov/RGit.git
cd RGit
cargo run --release -p rgit -- "C:\path\to\repository"
```

Without a path RGit opens the tabs of the last time, or the start screen.

## Shortcuts

| Keys | Action |
| --- | --- |
| `Ctrl+K` | Search or run a command |
| `Ctrl+O` | Open a repository |
| `Ctrl+F` | Find in the history |
| `Ctrl+N` / `Ctrl+Shift+N` | Go to a class or function / to a file |
| `Ctrl+Shift+F` | Search text in all files |
| `W` | Hide or show changes of spaces |
| `Shift+click` / `Ctrl+click` | Select several files |
| `Space` / `Shift+Space` | Stage or unstage the selected files / all files |
| `Ctrl+Enter` / `Ctrl+Shift+Enter` | Commit / commit and push |
| `Ctrl+Shift+P` / `Ctrl+Shift+L` | Push / pull |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |
| Hold `Shift` | Buttons offer more: Stage all, Commit and push, push with tags, Redo |
| `A` | Highlight the author of the selected commit |
| `Alt+Down` / `Alt+Up` | Next / previous commit of that author |
| `Ctrl` + click, `F12` | To the definition of the name under the mouse |
| `Alt+F7` | Everything that uses it |
| `Ctrl+Alt+Left` / `Ctrl+Alt+Right` | Back and forward |
| `Ctrl+Shift+G` / `Ctrl+Shift+E` / `Ctrl+Shift+M` | The screens: Git / Files / Summary |
| `G` | Overview |
| `E` | All files of the commit, and back |
| `F` | The whole file instead of its changes |
| `M` | Summary, and back |
| `Ctrl+H` | Command history |
| `` Ctrl+` `` | Terminal |
| `F1` | All shortcuts |

## Known limits

- The terminal runs Git, not a shell: no pipes, and no commands that ask while they run, like `add -p`.
- Sign-in and pull requests for GitHub and GitLab are written, but not yet tested with real accounts.
- GitLab needs an access token with the right `api`: the sign-in of Git opens repositories only.
- Bitbucket and Azure DevOps only open their pages in the browser.
- macOS and Linux are untested.

## Working on RGit

[just](https://just.systems), [cargo-nextest](https://nexte.st) and
[cargo-deny](https://embarkstudios.github.io/cargo-deny/) run the checks:

```powershell
just check   # format, lints, tests, licences and known vulnerabilities
just test    # only the tests
```

| Crate | Role |
| --- | --- |
| `crates/rgit` | The window |
| `crates/rgit-core` | Reads repositories, changes them and takes changes back |
| `crates/rgit-graph` | Turns commits into lanes and lines |
| `crates/rgit-symbols` | Finds what a name in the code stands for |
| `crates/rgit-hosting` | GitHub, GitLab and other services |
| `crates/rgit-update` | Finds, checks and installs new versions |

Start with [the architecture](docs/architecture.md). [Releasing](docs/releasing.md) tells how a version
gets to the users. [Design rules](docs/design.md) and
[decisions](docs/decisions) explain the rest.

## Licence

Either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.

The Geist fonts are under the [SIL Open Font License 1.1](crates/rgit/assets/fonts/OFL.txt).

Unless you state otherwise, any contribution you submit for inclusion in RGit is licensed as
above, without additional terms.
