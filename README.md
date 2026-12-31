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
- **Commit exactly what you want.** Stage files, whole folders, blocks or single lines, amend, commit and push.
- **One heap, several commits.** RGit suggests how to split your changes: files and lines that belong together, tests with their code,
  changes of spaces apart. Drag pieces between the commits, write the messages, and make all of them with one button.
- **A safety net for work that is not committed.** Every few minutes RGit copies your local changes on this computer. When an editor or a
  command has overwritten something, bring a file back as it was then.
- **Help with the message.** The issue from the name of the branch, co-authors, templates, and a hint when the title gets too long.
- **Undo for everything.** Commits, merges, rebases, hard resets, stashes, discarded files, deleted branches, answers
  to conflicts, even a push. Go back one step or many, also after a restart. Only ignored files and merged pull requests stay as they are.
- **Conflicts without markers.** Both files side by side, the result below, all at the same place.
  See what each side has changed, take a version, both or single lines, or write your own.
- **Colleagues at the same place.** A mark on a changed file tells who else has touched it on another branch, and whether
  it was the same lines.
- **Rewrite history.** Reorder, squash, reword and drop commits. Drag changed files onto an older commit to put them into it.
- **Find what broke it.** RGit offers a commit, you answer "works" or "broken", and the graph fades until one is left.
- **Stacks of branches.** Build a big change as small branches on each other. They lie there as plates: when a lower one changes, the
  ones above stick out, and one button puts them back in place. Another button sends all of them, each with a pull request that shows
  only its own part. On GitHub they become a real stack.
- **Several branches at once.** Worktrees open in tabs of their own.
- **Look around.** Blame, the history of a file or of a single function, comparison of commits, and an overview of the whole
  project.
- **Connect your service.** GitHub, GitLab, Bitbucket, Azure DevOps, Codeberg, Gitea, Forgejo, or a server of your own:
  RGit finds out what runs there.
- **Review pull requests.** Read and write comments between the lines, reply, resolve, approve or request changes, and merge, without a browser.
- **A review in one go.** Collect your remarks as a draft and send them together with your verdict. The draft stays when RGit is closed, and its
  remarks follow their lines when new commits arrive. Suggest a change right in the code, and apply the suggestions of others with a click.
- **Only what is new.** A pull request you have looked at before opens with what has come since. What was merged from the target branch,
  or came with a rebase, does not count.
- **Pictures before and after.** Both versions in one place with a curtain between them, or side by side.
- **Browse any commit.** All its files in a tree: search by name, read, compare, blame.
- **Time machine.** Drag along the history, or press play, and the files change before your eyes.
- **Search everything.** Any class, function, file or line of text in any commit, with the code around it at once. `UC` finds
  `UserController`.
- **Conflicts before the merge.** Branches that would clash with the current one have a mark, and one click shows the files
  and who has changed them.
- **Only real changes.** One key hides the lines that differ only in spaces.
- **Follow the code.** Ctrl and a click on a class, method or variable lead to its definition in the same commit, and from a
  definition to everything that uses it. PHP, JavaScript, TypeScript, Vue, Java, Kotlin, C#, Go, Rust, Python, Ruby, C and others.
- **See how it goes.** A summary in charts: when, who, how much and where, for any period and person.
- **Changed files as a list or in their folders.** One key switches, for commits, pull requests and local changes.
- **Always clear what is going on.** Fetch, pull and push show at once that they run, how far they are and how it went. One that hangs
  can be stopped.
- **Pipelines of GitHub Actions and GitLab CI.** A mark on commits, branches and pull requests shows how they went. A pipeline is drawn
  like the branch graph, with the last ones as bars beside it. A failed job opens at its first error, and a path in the log leads to the
  file. Run it again, stop it, or start a manual job.
- **What waits for you, in all projects.** One page with the requests to review, your own with their checks and answers, and the
  commits that were never pushed. Windows tells you when a pipeline has ended, a review is asked for or somebody has answered, and
  a click leads to the error or the line. Choose in the settings what you want to hear about.
- **The right author.** Say which name and address belong to which projects. RGit asks before a commit goes out under another one.
- **A look before you commit.** RGit points out forgotten `dd()` and `console.log`, conflict markers, keys and tokens, `.env` files
  and very large files. You decide.
- **Find what got lost.** Commits, branches and stashes that nothing points to any more, whoever removed them, come back with one click.
- **On to the editor.** `O` opens the line you are looking at in PhpStorm, VS Code, Cursor, Zed, Sublime Text, Notepad++ or your own.
- **Local changes your way.** Below the graph, or on a page of their own with unstaged and staged
  files, the diff in full height and the message below it. Switch in the settings.
- **Your look.** Accent, background, text and code size, compact rows, and which panels are shown.
- **AI assistants, on your terms.** Claude Code, Cursor and others that speak MCP can ask RGit about the projects you choose: history,
  conflicts ahead, who uses a name, why a pipeline failed. Changes go through the window, where you are asked and can undo them.
- **Submodules, Git LFS and `.gitignore`.** See which submodule is at another commit, update it, load large files, and ignore
  a file from its menu.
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
| `T` | Changed files as a list or in their folders |
| `Shift+click` / `Ctrl+click` | Select several files |
| `Space` / `Shift+Space` | Stage or unstage the selected files / all files |
| `Ctrl+Enter` / `Ctrl+Shift+Enter` | Commit / commit and push |
| `Ctrl+Shift+D` | Split the changes into several commits |
| `Ctrl+Shift+P` / `Ctrl+Shift+L` | Push / pull |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |
| Hold `Shift` | Buttons offer more: Stage all, Commit and push, push with tags, Redo |
| `A` | Highlight the author of the selected commit |
| `Alt+Down` / `Alt+Up` | Next / previous commit of that author |
| `Ctrl` + click, `F12` | To the definition of the name under the mouse |
| `Alt+F7` | Everything that uses it |
| `Ctrl+Alt+Left` / `Ctrl+Alt+Right` | Back and forward |
| `Ctrl+Shift+G` / `Ctrl+Shift+E` / `Ctrl+Shift+M` / `Ctrl+Shift+U` | The screens: Git / Files / Summary / Pipelines |
| `Ctrl+Shift+A` | Mine: what waits for you in all projects |
| `O` | Open the line in your editor |
| `G` | Overview |
| `E` | All files of the commit, and back |
| `F` | The whole file instead of its changes |
| `M` | Summary, and back |
| `Ctrl+H` | Command history |
| `` Ctrl+` `` | Terminal |
| `F1` | All shortcuts |

## AI assistants

Turn them on in the settings, under AI Assistants, and add the projects they may see. Then connect the assistant. For Claude Code:

```sh
claude mcp add --scope user rgit -- "C:\path\to\rgit.exe" --mcp
```

The settings copy this line with the right path, and the same for programs with an `mcpServers` file. For each project you choose whether
an assistant may only read, has to ask before every change, or only before risky ones. A push and an undo are always a question.
RGit has to be open for changes, not for reading. There is no tool to force a push, to reset or to delete.

**What an assistant reads goes to the company behind it.** RGit leaves out ignored files and files such as `.env`, and hides what looks
like a password or a token. It cannot know every secret.

## When something goes wrong

"Report a Problem" in the menu Help collects the versions and the last lines of the log. After a crash RGit offers that by itself at
the next start, with the place where it broke. You see all of the text, can change it, and copy it into an issue. RGit sends nothing.

The files lie beside the settings, in `%APPDATA%\RGit`: `session-log.txt` of this run, `session-log-before.txt` of the last one, and
`session-crash-told.txt`. Passwords in addresses and the name of your home folder are taken out before they are written.

## Known limits

- A crash inside a graphics driver or of Windows itself leaves a log, but no report.

- The terminal runs Git, not a shell: no pipes, and no commands that ask while they run, like `add -p`.
- Sign-in and pull requests, with their comments, are written for GitHub, GitLab, Bitbucket, Azure DevOps, Gitea and
  Forgejo with Codeberg, but not yet tested with real accounts. On Gitea and Forgejo threads cannot be marked as
  resolved from RGit, on GitLab one can approve but not request changes.
- Pipelines are shown for GitHub and GitLab, the newest 50 of them, and not yet tested with real accounts either. Elsewhere they open
  in the browser. GitHub hands out a log only when its job has ended. Reruns and stops happen on the server, so Undo cannot take them back.
- The page "Mine" and the notifications know GitHub, GitLab, Gitea and Forgejo, and are not yet tested with real accounts. Bitbucket and
  Azure DevOps are missing there. Notifications come while RGit runs, also minimised, and accounts are asked about every two minutes, pipelines every minute.
  On Gitea and Forgejo only your own requests and those you are asked to review are listed. Pipelines are told for open projects and your own requests.
- Updates of submodules and downloads of large files cannot be undone.
- GitLab needs an access token with the right `api`: the sign-in of Git opens repositories only.
- Bitbucket Data Center and Azure DevOps Server only open their pages in the browser. One account for each server, so
  one organisation on Azure DevOps at a time.
- The server for AI assistants follows the protocol and was tried with a small client of our own, not yet with every assistant.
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
| `crates/rgit-hosting` | GitHub, GitLab, Bitbucket, Azure DevOps, Gitea, Forgejo |
| `crates/rgit-mcp` | Answers AI assistants, and brings their wishes to the window |
| `crates/rgit-update` | Finds, checks and installs new versions |

Start with [the architecture](docs/architecture.md). [Releasing](docs/releasing.md) tells how a version
gets to the users. [Design rules](docs/design.md) and
[decisions](docs/decisions) explain the rest.

## Licence

Either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.

The Geist fonts are under the [SIL Open Font License 1.1](crates/rgit/assets/fonts/OFL.txt).

Unless you state otherwise, any contribution you submit for inclusion in RGit is licensed as
above, without additional terms.
