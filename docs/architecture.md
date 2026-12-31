# Architecture

RGit is built around one idea: **a change to a repository is a value**. The user's wish becomes an
`Operation`, and everything else is derived from it: the command, its title, what it would
destroy, the journal entry and the way back.

```text
rgit         windows, views, actions, theme        what the user sees
  |
rgit-core    Repo, Operation, Risk, Step, Journal  what can be done to a repository
  |
rgit-graph   Layout, Rows                          where commits and lines are
rgit-symbols Symbols, Outline                      what a name in the code stands for

rgit-hosting Service, Client, Review               GitHub, GitLab and others; only rgit uses it
rgit-update  Updater, Note, Ready                  new versions of RGit itself; only rgit uses it
rgit-mcp     House, Access, Plan, Door             AI assistants; uses rgit-core and rgit-hosting
```

Dependencies point down only. `rgit-core` runs without a window, `rgit-graph` and `rgit-symbols` without Git.
`crates/rgit/tests/architecture.rs` checks these borders, so they do not depend on discipline.

## A change, from click to undo

```text
button, menu, shortcut
        |  Perform(Operation)              one action for every change
    Workspace                              asks Repo::risks, and the user when there are any
        |
    Repository (entity)                    one change at a time, in the background
        |
    Repo::perform                          moment before -> git -> moment after
        |
    Step -> Journal                        the difference is the undo
        |
    refresh                                read again; never guess what Git did
```

**Undo is not written per operation.** `Repo::perform` looks at the repository before and after, and a `Step` stores
the difference. A new operation therefore gets undo for free. A redo is the same step the other way round. What is
looked at is a `Moment` (`journal.rs`): `HEAD`, branches, tags, stashes, the settings file, and for everything that
can touch files a `State` (`undo.rs`):

- the index file as it is, with its conflicts;
- all files on disk as a tree, made with an index of our own, so the real one is not touched;
- the notes of Git about a merge or rebase in progress.

They are written as ordinary Git objects that nothing points to. Git cleans such objects up after two weeks, so steps
are kept for 13 days, and no more than 100.

Going back never overwrites newer work. Names move with `git update-ref <name> <new> <expected old>`. Where nothing
uncommitted has changed, `HEAD` moves with `switch` or `reset --keep`. Otherwise `read-tree -m -u` goes from the tree
after to the tree before: files edited since stay, and when the step was about one of them, nothing happens at all.

- **While Git is paused** every step can be taken back alone. When the merge or rebase is finished, `Journal::record`
  makes one step of all of them.
- **A push** is taken back with `--force-with-lease`, so commits of others are safe. `Step::on_server` says what
  would change there, and the user is asked first. They can also leave the server and undo only what came before.
- **The journal** is saved in `.git/rgit/undo.json`. It is dropped when the repository was changed elsewhere meanwhile.

Undo does not reach ignored files, new files over 100 MB, and what was done on the page of a service, such as merging
a pull request. `Risk` still asks before anything disappears.

**RGit opens as it was left.** `session.rs` keeps the settings and, from `state.rs`, where the user was:
the window, the panel sizes and for every repository the scope, the selection, the message that was begun
and the decisions in conflicts. `Workspace::remember` gathers all that every two seconds and at the end, and
writes in the background only what has changed. New state goes into `ProjectState`, with a view that can
note and restore it; no view saves anything by itself. A value that cannot be read costs only itself.

**Every command is remembered.** `commands.rs` keeps what RGit has run in any repository: the wish, the command,
when, how long and how it ended. `Repository::work` tells it beginning and end, and so do cloning, creating and
trusting. Fetches that RGit starts by itself are left out. The file `session-commands.jsonl` gets a line at the
beginning and one at the end, so nothing is rewritten and a crash loses nothing; after 10,000 commands the oldest
are forgotten at the start. Passwords and tokens in addresses are removed before anything is kept or shown.

**What is typed goes the same way.** `rgit-core/src/typed.rs` reads a line from the terminal without a shell:
quotes, `&&` and Git aliases, nothing else. `Repo::type_in` compares the moments before and after, so undo works for
typed commands, too. `Typed::loss` says what would be gone, and the terminal then wants Enter twice.
`GitCommand::stream` passes the output on while it comes and can be stopped with all processes it has started.
In the window `terminal.rs` shows it, `ansi.rs` turns control sequences into colours, and `completion.rs` knows how
a line could go on. The keys up and down go through the command history, so they reach back before the last start.

**What will be looked at next is already there.** Starting Git takes about 80 ms on Windows, far longer than
the reading itself. So `Repository::read_ahead` reads the commits around the selected one with a single start
(`Repo::contents`), further in the direction the user goes, and `FilePanel`, `DiffView` and the layers take them
from memory in the same frame. Commits never change, so that is always right. Uncommitted files can change:
their text is shown from memory and read again at once. Never start Git once per step of the user: holding a key
would outrun it, and nothing would be shown at all.

**A tree is a flat list.** `Repo::tree` returns all files of a commit in the order of the screen, and every folder knows
where its content ends. Closing a folder skips to that place, so only open rows cost anything. Commits with the same tree
are not read again. The explorer follows the selection of the history, and shows a file with a second `DiffView`.

**The summary reads once and counts often.** `Repo::statistics` lists the commits, `Repo::count_lines` adds their
lines a part at a time, because Git has to compare files for that, and only for the newest 10,000. Commits that
were counted are never read again. `Statistics::digest` counts one period and person without Git, in the
background. `summary.rs` turns that into numbers from 0 to 1, and `chart.rs` moves and paints them.

**One change at a time, but no lost clicks.** While files are being staged, whatever is asked for next
waits in a queue. The boxes show the wish at once (`Repository::pending`) and Git confirms it with
the next status. Everything else is ignored while a change runs.

## Reading, from disk to screen

```text
gix walk -> Layout -> Page (512 rows) -> channel -> History -> visible rows -> canvas
     background thread              |  8 pages at most  |           UI thread
```

- **A page never changes.** It holds commits and their part of the graph, and is shared by `Arc`.
- **The graph is laid out in one pass**, with only the open lanes in memory. Each row describes
  all lines that cross it, so drawing needs no neighbours.
- **A stash is one row.** Git stores it as a commit with helper commits for what was staged and for new
  files. `Repo::stash_parts` finds them, and the history leaves them out.
- **Cancelling is structural.** A new reading drops the receiver, the sender fails, and the walk
  stops within one page. There are no flags or generation counters to forget.
- **The old answer stays** until the first page of the new one is there: no flicker, no spinner.
- **Equal `Refs` mean an equal graph**, so coming back to the window rereads only names and files.

## A name, from the code to its definition

`rgit-symbols` reads code without compiling it: a lexer for each family of languages, and an `Outline` of what a file
defines, extends and imports. `Symbols` joins the outlines of a commit and answers what a name at a place stands for: a
local variable, the type an import names, or a member of the class its object has, also an inherited one. What it cannot
know it does not guess: several candidates are all offered, the most likely first.

`Repo::index` reads the files of a commit on several threads. Outlines are kept by the id of the content, so another
commit only costs the files that differ. `Repo::meaning` takes the line from the version on the screen, also a removed or an
uncommitted one, and `Repo::usages` lets `git grep` find the word and asks for the meaning of every match.

In the window `diff/links.rs` turns the word under the mouse into a link while Ctrl is held. One question is on its way at a time.
A jump is `DiffEvent::Go`; `Project` opens the file in the explorer and remembers the way in a `Trail`.

## Search in a commit

`Search` in the window asks for one of three things, always about one commit: names from the same `Index` that leads to
definitions, paths from its `Tree`, and text through `git grep`, which reads a commit without a checkout. Text waits until
the typing stops. A search that is no longer wanted is dropped with its task. The window lives in `Project` and comes back
as it was when it is about the same commit.

## Spaces

`FileDiff::without_spaces` works on the exact diff, so what was read ahead stays useful, and a switch needs no Git. `hidden`
counts the lines that are left out. While it is not 0, single lines cannot be staged: what goes into a commit has to be on
the screen.

## Conflicts before a merge

`Repo::forecast` merges branches with `git merge-tree` and keeps what that writes in a temporary folder, so the repository
does not grow. `Repository` tries the tips of all branches with the current one, the local ones first, once the graph is
there. An answer belongs to two commits and stays right as long as both are the same: another commit on the current branch
drops all of them. It needs Git 2.40. An older one means no marks and no message.

## Colleagues at the same place

`Repo::overlaps` compares the uncommitted files with what other branches have done since they left the current one. It sees
only what was fetched, commits of the last 90 days, and no renames. `Repository` asks again when a branch or a file has
moved, never while the user waits.

## Changes for an older commit

`Operation::AddTo` takes files out of the working tree into any commit of the current branch and builds the commits after it
anew. The files on the disk do not change. When a later commit changes the same lines, nothing happens at all.

## The search for a broken commit

`Repo::bisect` reads the notes of `git bisect`, so a search that was begun in a terminal goes on in RGit. The notes and
`refs/bisect` belong to a `Moment`: every answer is a step that can be undone, also one after which Git could not check out
the next commit. The words of the search may be others than `good` and `bad`; `Repo::judge` uses those it was begun with.

## A function through time

`Repo::story` finds the function around a line with `rgit-symbols` and asks `git log -L` for its lines. The view gets whole
versions with their diffs, one list, and nothing is read while it scrolls.

## Submodules and large files

A submodule is a repository of its own and opens in a tab. The outer one knows only its commit. Undo does not reach into it,
so commits that would be left behind there are a `Risk`. For Git LFS the engine reads the pointers: a diff tells two sizes
instead of three lines nobody understands.

## A pull request, from the service to the lines

`Client::review` gives threads that look the same for all services: a `Place`, and remarks. A place without a line belongs to
an older version. `Discussion` holds them for the request on the screen and reads them again every minute. `DiffView` weaves
them into its rows, a row for every line of a remark, because all rows of the list are equally high. When remarks arrive, the
scroll position moves by the rows above it, so the code stays where it is. Whether a thread is resolved GitHub only tells
through GraphQL. A token that may not use it still gets the remarks.

`Say` is the only way to write. A remark and an approval belong to the commit that was looked at: what was pushed since is
not approved unseen. A text that was refused comes back into its form.

`Repo::since` tells what is new since a version that was looked at. It puts the old version onto the ground the branch stands on now, with
`git merge-tree`, and compares that with the branch: so neither a merge of the target nor a rebase counts as new. The tree it makes stays
among the objects without a name until Git tidies up. When both sides have changed the same lines, the old version itself is compared, and
the panel says so. `Requests` holds the `Looked` versions, which are saved with the `ProjectState`. Among only the new changes the old side
is not that of the request: remarks are matched by their new line, and a new remark first looks for its line among all changes.

## A review as a draft

- `rgit/src/drafts.rs` keeps remarks with the version of the request they were written for. `Repo::follow` finds their lines in another
  version. A remark whose line has gone moves into the summary, so no words are lost.
- `Client::submit` (`rgit-hosting/src/draft.rs`) sends everything in one call where the service can do that. `Sent` says what has arrived, and
  only that leaves the draft.
- `passages` finds suggestions in a remark, `Operation::Suggest` puts one into the file. It is refused when the lines are not those that were
  looked at.

## A picture, before and after

`Repo::picture` gives both sides of any comparison, also from the disk, from Git LFS and from the new files of a stash. `DiffView` unpacks
them in the background, and lets go of them when another file comes. SVG stays text: unpacking it would open files and addresses that are
named in it, and it may come from anybody.

## How far it is

- `GitCommand::run_watched` asks Git for `--progress` and reads its lines while it runs (`rgit-core/src/headway.rs`). A `Watch` holds the
  last one, what a fetch has brought, and the way to stop it.
- `Repository` owns an `Activity` (`rgit/src/activity.rs`), which looks at the `Watch` ten times a second. It is an entity of its own:
  progress must not wake everything that listens to the repository.
- `Repository::perform` puts what is asked for during a routine fetch into its queue. `busy()` is only about work the user has asked for.
- After a stop nobody waits for the pipes: a program that a hook has started may keep them open.

## A stack of branches

- What stands on what is written into `.git/config`, as `branch.<name>.rgit-parent` and `rgit-base`: the branch below, and the commit
  where the own commits begin. `rgit-core/src/stack.rs` reads it into a `Stack` of `Floor`s. Without the base nobody could tell the own
  commits from old versions of the ones below.
- `Operation::Restack` moves the whole stack in one `git rebase --interactive --update-refs` with a plan that RGit has written. So there is
  one Continue and one Abort, Git changes the branches only at the end, and one step of the undo takes back all of it, on any branch.
- `Operation::SendStack` pushes all branches with `--atomic` and a lease for exactly the commit the user has seen.
- `Repo::outlook` tries in the background what the stack needs: whether branches were merged on the server, and where a move would stop.
- `rgit/src/stacks.rs` is the page. `next` decides what the one button does, and is a plain function with tests.
- The requests follow after the push (`rgit-hosting/src/stack.rs`). When the order has changed they step aside before it: a service takes
  a request as merged once its commits are in the branch it goes into.

## Pipelines, from the service to the line of a log

`rgit-hosting/src/runs.rs` turns the answers of GitHub and GitLab into `Run`, `Job`, `Step` and `Log`. The token is not sent along when
the service leads to another server for a log.

- `Watch` (`runs/watch.rs`) asks for the newest runs once for the whole project: marks in the graph, in the sidebar and the list
  live on that one answer. Every 10 seconds while the screen is open, every 30 for the repository in front, every minute for the other
  tabs if they may tell news, and at once after a push. A hidden window asks only for news. When the service has had enough, it waits as long as it is told, and what was read before stays.
- `Connection` (`hosting.rs`) keeps the signed-in client for some minutes, so that not every question asks for the token.
- `runs/log.rs` reads what was printed, off the UI thread: colours, parts to fold, errors, and words that are files of the commit.
- `runs/map.rs` puts the jobs into columns (`plan`, pure) and paints the lines between them.
- Reruns, stops and manual jobs are no `Operation`: they change the server, and Undo does not know them.

## News, from the services to the line

- `rgit-hosting/src/mine.rs` asks one account for all requests that concern it, as `Matter`s: one question at GitHub, several at the others.
- `Inbox` (`inbox.rs`) belongs to the window, not to a project. It keeps the last answer of every account, and `news` (pure) compares it with
  the new one. `Watch` reports runs that have ended in open projects.
- A `Target` says where a piece of news leads. `Workspace` finds the repository on this computer or opens the web page, and
  `Project::lead_to` waits until the requests, the files and the remarks are there.
- Windows shows notifications only under a known identity: `inbox::introduce` and the shortcuts of the installer name the same one.

## The author of a commit

`Repo::identity` reads what Git would write. The people and their folders are in the session, and `authors::expected` (pure) says who fits a
repository. Changing it is `Operation::SetAuthor`, which writes only to the configuration of that repository.

## Lost commits, the look before a commit, and the editor

- `lost.rs` reads the reflogs with `gix`, and `git fsck` only when asked. Bringing something back is an `Operation` like any other.
- `inspect.rs` gets the patch that is about to be committed and has rules that are pure functions. When it fails, the commit goes on.
- `editor.rs` finds editors and builds their arguments. `command.rs` starts them, directly and never through a shell.

## Several commits out of one heap

- `Repo::pieces` cuts the changes into pieces, whole files or single hunks. `propose` sorts them into groups: a plain function with tests.
- `Operation::Split` makes all commits or none. Every piece says what it was when the user saw it, so a file that has changed since then
  is refused instead of committed half. It is one step of the undo.
- `rgit/src/split.rs` is the page. Pieces are known by their content, so the plan survives when the files are read again.

## An assistant, from its question to the undo

```text
Claude Code, Cursor ...
        |  JSON, one message on a line
    rgit --mcp                             no window; reads session.json for every call
        |            \
     reading          a Wish through the Door      127.0.0.1, with a key beside the session
        |                    |
      Repo             assistants.rs in the window
                             |  plan -> question -> plan again
                       Repository::perform_for     like every other change
```

- `access.rs` says what is open. `read.rs` and `logs.rs` answer, `tools.rs` describes the tools, and every answer goes
  through `hide_secrets`.
- `plan` makes an `Operation` out of a `Wish`, or says why not. It runs twice when the user was asked: a yes counts only
  for what was shown.
- `Answer::begin` is the last moment to turn back. The assistant is never told that nothing was done while something is.

## Copies of uncommitted files

- `Repo::take_snapshot` writes a tree with an index of its own: neither the index of the user nor a name in the repository changes. The list
  is in `.git/rgit/snapshots.json`. Git throws the trees away by itself after they have left the list.
- `Project` asks for a copy in the same loop that looks at the files, for every open tab. `Operation::BringBack` restores files.

## A conflict, from Git to the result

`Repo::conflicts` reads the file Git left on disk as parts: agreed lines, and conflicts with the
exact lines of both sides. `MergeView` keeps one `Choice` per conflict: a side, both, single lines
in the order they were picked, or text written by hand. Nothing is written until every conflict is
decided. Then `Operation::Settle` replaces the conflicts and stages the file. It carries `Seen`, a
fingerprint of the file the answers were given for: if another program has written the file since,
nothing is changed and the user is told.

Decisions of a file wait while another one is on the screen, for as long as the file stays the same.
`Operation::Reopen` brings the conflicts of a settled file back.

## Invariants

1. The UI thread never touches the disk.
2. Only `rgit/src/repository.rs` opens and changes repositories, one change at a time.
3. Only `rgit-core/src/command.rs` starts `git`, without a shell. Names with a leading dash are
   refused: a hostile repository must not be able to pass options.
4. A background status never takes Git's locks away from the user's terminal.
5. Rows are identified by commit id. Positions are only a hint where to look.
6. Raw colours and pixels exist only in `rgit/src/theme.rs`.
7. A program is installed only with a good signature, and only if it is newer.

## Where new code goes

| New thing | Place |
| --- | --- |
| A change to the repository | A variant of `Operation`. The compiler then asks for its title, command and risks. Add it to the undo test |
| Something to read | A method of `Repo` that returns plain data, and a test on a real repository |
| A command without a change | An action in `rgit/src/actions.rs`, with shortcut and menu entry |
| A panel | A module in `rgit` that observes `Repository`. It keeps only view state: selection, scroll, collapsed sections |
| A service such as GitHub | `rgit-hosting`, in a file of its own when it speaks its own language, like `azure.rs`. Its card is in `connect.rs`, its sign in `services.rs`. It must not be needed to open a repository |
| Motion | The curves and clocks in `rgit/src/motion.rs`. A view stops asking for frames when nothing moves |
| A light for something that was done | A `Cue` in `rgit/src/effects.rs`, played where the event arrives |
| Something for the log or a report | `tracing`, and `rgit/src/reports.rs`. It takes out passwords and the home folder; do not log what is in files |
| A button, a field, a tab | `rgit/src/controls.rs`, so that sizes agree everywhere |

Split a crate off when a part has its own state and lifecycle, not because a file is long.

## Speed

Measured with `just measure` on 2026-12-28: release build, 12 threads, a generated repository with
100,000 commits, 100 branches and one file in the working tree.

| Step | Time | Budget |
| --- | --- | --- |
| Names | 12–16 ms | 50 ms |
| First page of the history | 3–4 ms | 50 ms |
| All 100,000 commits with their graph | 430–450 ms | 1 s |
| Status | 65–75 ms | depends on the working tree |
| Conflicts with 8 branches, in the background | 315 ms | 1 s |

What keeps it fast:

- **One way down.** `Repo::read_history` finds out on the way which commits the servers have. Asking for that first walked through
  the whole history before the first row was there.
- **Starting Git is the slow part on Windows**, about 50 ms without any work. `command.rs` starts the real `git.exe` and not the
  small program in the search path that starts it, which saves 23 ms each time. What `gix` can read needs no start at all.
- **One graph for all branches.** `Repo::forecast` reads the history once and tells Git where the lines have parted.
- **The tab on the screen comes first.** After the start the others are `Repository::asleep` until it is there, and then are read one
  after the other. Whoever opens one of them wakes it at once.

Scrolling is not measured yet. The target is 60 frames per second.
