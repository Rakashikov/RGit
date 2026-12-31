# Design

The rules behind the look of RGit, so that new screens look like they belong. Values are defined in `crates/rgit/src/theme.rs`.

## Rules

1. **One material:** a thin light line with a translucent fill. No shadows, no blur, no second style.
2. **The graph comes first.** It sits at the top left of the work area, and nothing pushes it aside.
3. **Accent blue** marks the current branch, the main action, checkboxes and links. Nothing else.
4. **Line shape carries state:** solid is on the remote, hollow is local only, dashed is not committed. A stash is dashed too, on a line from the commit it was made on.
5. **Green and coral** mean added and removed code, and conflicts. They are never branch colours.
6. **Selection** is a light layer with a 2 px white bar on the left, everywhere.
7. **Geist** for the interface. **Geist Mono** only for code and hashes.
8. **Motion explains a change:** a commit joins the graph, a branch moves. Only unpushed commits run along a line. The level "Off" stops everything, and what moves by itself rests when nobody has touched the window for 20 seconds.
9. Dark only: black, graphite or midnight. Sentence case. Name the object and the verb: "Delete branch".

## Tokens

| Role | Value |
| --- | --- |
| Background / raised / field | `#07080a` / `#14161b` / `#0e1014` |
| Text / dim text | `#eceff4` / `#939aa8` |
| Line / strong line | `#dfe8ff17` / `#dfe8ff2b` |
| Hover / selected / selected in focus | `#dfe8ff0f` / `#dfe8ff14` / `#dfe8ff24` |
| Accent | `#6fd6ff`, or one of the branch colours. The branches then share the rest |
| Branches | `#6fd6ff` `#f0c274` `#a897ff` `#e39be8` `#7f9dff` `#c5cbd6` |
| Added / removed | `#7ee2a8` / `#ff8b7d` |

Radius 6 px, chips 4 px. History row 29 px, lanes 20 px apart, background dots every 20 px.

Controls are 32 px high in the toolbar and in forms, 26 px in panel headers, segments 22 px. Sizes are constants in `theme.rs`.

The values are the usual look. People choose the accent, the background, the size of text and code, and
the height of rows in the settings: `Look` in `theme.rs`. Ask `theme.rs` for a colour or a row height
when drawing, never keep one.

## The sign

An R made of two branches. One runs straight, the other comes back and goes on to a hollow commit.
`logo.rs` draws it in the colours of the look, `assets/rgit.svg` and `rgit.ico` are the same letter for
the system. In "About" it draws itself once.

## Where the accent is

It says "this is on", "this is waiting" or "this can be done here". One filled button at a time is the next
step (`main_action`). A tool that is on, or has something to do, is tinted (`lit`): Push with commits, Overview,
the next conflict. Words that do something where they stand are in the accent (`text`): Stage, Start over,
Use both. Numbers of what waits are, too. Everything else is grey.

## Several files, and Shift

- A click selects a file, Shift + click everything up to it, Ctrl + click one more. There are no boxes to tick
  for it: selected rows look selected. Whatever is done to one of them is done to all, and the button says to how
  many. The file clicked last is the one on the screen.
- While Shift is held, a button offers its bigger step and says so: Stage becomes "Stage all", Commit "Commit and
  push", Push "Tags" (the branch with all its tags), Undo "Redo" (`controls::has_shift`). The bigger step never destroys work.
- The button keeps its width, so nothing beside it moves (`controls::word`). Tools in a bar are as wide as
  what is in them, with the same space around it: a reserved width looks like a mistake. Capital letters in a message do not switch it.

## Files in folders

- Changed files stand in a list, or in their folders: the button above them and `T` switch, for commits, pull requests and
  local changes alike. The order is that of the screen Files, folders first.
- Folders with nothing in them but one other folder share a line. The number behind the name is how many files changed in
  there. A closed folder adds up their lines, and an open one leaves that to its files.
- A click opens or closes, `Left` and `Right` do it around the selected file. A closed folder with the selected file in it keeps the line of
  a selected row. The button, the box, the menu and dragging mean all files of the folder, also those out of sight.
- Whoever is led to a file sees it: folders around it open. In every commit all folders are open at first. What was closed
  among the local changes stays closed, also after a restart.

## Several commits at once

- Every future commit is a plate with its message and its changes. A line with dots above them is the graph to come: a dot is hollow until
  its commit has a message.
- RGit suggests the plates, but never invents a message. Only commits that change nothing but spaces are named by themselves.
- The button says how many commits it makes. While a message is missing it leads there, and the line beside the title says so.
- What nobody has placed yet lies in "Stays uncommitted". New changes come there, too: a plan is never rearranged behind the user's back.
- Another suggestion moves changes, not messages: each message stays with the changes it was written for.
- The plates come one after the other, and the line grows with them. Those that change places glide past each other. A dot fills
  when its commit gets a message. Escape leaves a message first, then the page.

## The message

- At the end of the title stand only things that matter now: the issue to add, and the length from 50 letters on. It turns to the warning
  colour after 72.
- The issue is offered, not added. A second click takes it out again.

## Undo

- The button takes back the last step. The arrow beside it lists all steps with their age: a click takes back everything
  down to that one, or does it again.
- What was pushed is on the server, where others see it. The question has three answers: cancel, leave the server, change
  the server.

## Loading

- "Not read yet" never looks like "nothing there". Rows without words stand where commits, branches and files will be, and a light runs
  down them. No number and no sentence claims what nobody knows yet.
- A repository that opens within 120 ms shows none of it.
- Fetch, Pull and Push work from the first moment. A click before the repository is there waits, says so, and is done afterwards.

## The start

- Branches from below merge and draw the sign, a wave opens the window from the middle, and the sign flies to its place in the title bar.
- It takes a second until the window can be used. Everything is read meanwhile, and a click or a key ends it at once.
- Only accent and its shades. With Subtle the window fades in, with Off it is there.

## Nothing jumps

- Pointing at something changes colour, never size, weight or place.
- A button whose number changes has a minimum width. A tool without use keeps its place, invisible.
- Work done within 250 ms is not shown as running, so buttons do not flicker. What talks to a server is shown at once.
- In the overview a name, a chip and a point are the same target.
- Another tab is there at once and in its place, and the panels have the same sizes in all of them.
- A panel has the size somebody gave it, whatever happens to the window. Where there is no room it gives way, and comes back with the
  room. Only the history is a share of the height.
- Another commit appears in one step, once its text and files have been read. Until then the old one stays.
- Text that changes the height of a panel opens smoothly, so what is below it glides.

## What is going on

- The button that was pressed answers at once: its icon turns, and then is a green tick or a red cross for a moment.
- Under the bar runs a line. It fills as far as Git says, and a light runs through the rest, so it is seen that it lives. In the end it
  fills up in green, or in coral, and goes out.
- Beside the buttons stands what happens: "Pushing main, sending 45%, 1.20 MiB at 300 KiB/s". After two seconds also for how long,
  and Stop for a fetch and a push. On other pages the status bar says it.
- The answer has content: which branches have news, or that there is nothing new.
- A fetch that RGit makes by itself blocks nothing. What is clicked meanwhile waits for its turn and shows that. During anything else a
  click that cannot be followed is answered, never swallowed.

## Command history

`Ctrl+H`, or the last command in the status bar. Newest first, a heading for every day, one line for a command: how it
ended as a sign, the wish in words, the command in the code font, duration and time. All about the selected one stands
below, in a place of fixed height. Clearing asks in the same line.

## The highlighted author

One author at a time stands out, in the colour of a text marker, which means nothing else. Their rows have a stroke behind
them and a ring around the commit, the map shows where they are in the whole history. The others step back but stay
readable, and no row moves or disappears: that is what the filter is for.

## All files of a commit

A screen of its own: the tree on the left, the file or the folder on the right, the commit above both,
with a list of branches and tags to go to. "Browse Files" is in the menu of
every commit, branch, tag and stash.
Another commit changes the content and nothing else: the same file stays open at the same line, and one that is not there
yet says so. What the commit has changed carries the same letter as in the list of changes, folders with a change inside a
dot, and new lines a green edge. Nothing can be staged here, so those keys do nothing.

## Names in the code

With Ctrl held the name under the mouse is a link, wherever code is shown: in a file, in changes and in blame. It gets the link
colour and a line below, nothing moves, and a small card says what it is and where. A click goes to the definition in Files:
the line stands in the middle, stays marked, and a light runs along it once. Several definitions, or the usages of a definition,
open a list at the mouse with code first and comments last. Going back leads to the same line, or to the graph as it was left.

## Search

`Ctrl+N` for names, `Ctrl+Shift+N` for files, `Ctrl+Shift+F` for text, and Tab goes through them. One window for all three:
the field and the switches on top, a line for every place, the code around the chosen one below. The part that fits is
marked. The switches for text keep their place in the other modes, and the code keeps its height: nothing jumps. Enter opens
the place in Files, Back leads to where the search was opened. The end of the window says which commit it is about.

## Branches that clash

A warning sign and the number of files at the right of a branch, nothing for all others. The hint names the files. A click
shows them with the last commit of both sides, and only there is a button to merge.

## Colleagues

Two people at the right of a file: grey when somebody has changed other lines of it, yellow when it was the same lines. The
hint says who, where and when.

## The search for a broken commit

A bar above the graph asks one question, "Does c7c3f9c work?", with its answers beside it. Commits that are not suspected any
more fade, and the line below the bar gets shorter with every answer. Verdicts are chips in the row: green, red, grey. When uncommitted changes keep
Git from going on, the bar says so and offers "Stash" and "Go On" in place of the question.

## Time machine

A line with a dot for every commit, below the files. The handle follows the mouse at once, the tree comes after it: rows slide
to their new places, new ones are green, changed ones light up and go out. Play walks to the newest commit. Yellow marks are
commits that have changed the open file.

## Connecting an account

Two steps in one dialog of one height. First where the repositories live: a card for each service, and above them the
server of the open repository, if it has no account yet. Then how to sign in, with only the fields this service needs,
the rights a token has to have, and a button to the page that makes one. What goes wrong is said above the buttons, and
everything typed stays. Signs of services are in one colour, like all icons (`services.rs`).

## Pull requests

What the request is stands above the files, what people say about it below them, never more than two fifths of the panel, and four
files always stay in sight.
"Approve" is the one button with the accent. A thread hangs below its line with an edge in the accent, or grey when it is
resolved. "Reply" and "Resolve" stand at its end. A thread whose line is not among the changes comes after the last of them and
names its line. Over a line number a sign for a new remark appears, and nothing moves.

A dot in the accent beside a request says that something has come to it since the last look. It opens with "New", and "All changes" stands
beside it. Without a look before, or without anything new, there is no switch. A look counts after four seconds, a glance does not.

## A review as a draft

- A remark that was not sent looks like the others, with a line in the warning colour and the words "Not sent yet".
- A remark that comes in while the file is open appears in its place once. Those that were there do not move with it.
- While there is a draft, its button takes the place of Approve: the verdict belongs to all remarks.
- A suggestion is shown as code, never as the signs a service writes it with. "Apply" says why when it cannot be used.

## Pictures

- The old one is on the left of the curtain, the new one on the right. The line and its grip are the only accent.
- Two pictures of the same shape cover each other, whatever their size. Others keep their sizes to each other, in the middle.
- The ground is a grey chequered pattern: neither a black nor a white sign vanishes on it. Icons grow in whole steps.
- The curtain glides from the edge to the middle when a picture comes in, once. Then it only follows the hand.
- A picture that is new or deleted stands alone, with its name for it in the line below.

## Stacks

- A branch is a thin plate seen at an angle, with a line per commit. In the accent it stands where it should. Amber, dashed and pushed
  to the side: it stands on an old version of what is below. Coral: it waits for a decision. Green: it is merged. Without a filling: it is
  only on this computer.
- The page says in one sentence how the stack is, and has exactly one main button for what comes next: resolve, tidy up, restack, send, or
  merge the lowest. A conflict is announced before the move, not after it.
- Plates find their place one after the other, from the bottom to the top, and shine for a moment. Nothing else moves.
- Beside the stack stands only what the chosen branch adds to the one below it.
- In the list of branches a stack has a line with dots, in the graph its branches carry `2/4`.
- With little room the plates get smaller. The names stay.

## Pipelines

- The map is the picture of the screen: from the commit, jobs that run side by side fork off and come together again, with the
  lines of the branch graph. A solid outline has begun, a dashed one has not. The way is green as far as it was free, and a
  cross ends it behind the job that failed.
- GitLab has stages, and they are the columns. GitHub does not tell what waits for what, so there a job stands behind those that had
  ended when it began. At most four rows, and what failed keeps its place.
- The bars above the list are the last runs, the newest on the right: height is time, colour is how it went. The line below a run that
  goes on is how far it should be, going by the ones before. It never reaches the end by itself.
- The map draws itself once, a light in front. A light runs to a job that runs, and through it. A job whose state changes sends out
  its outline once. Steps, new lines of a log and opened parts come in one after another, and the line somebody was led to glows.
- The list is never old: new pipelines come by themselves. The button beside the filter reads everything again, turns meanwhile, and
  then says with a tick or a cross how it went.
- A failed job opens at its first error. What is guessed from the text of a log is tinted, never hidden.
- Stopping and starting name the project, the branch and the job, and ask first: they happen for everybody.

## Mine

A page above all projects, so its button stands left of their tabs, with the number of what waits for you. On the left the requests: what
waits for you, your own, and those you have a say in. On the right what is only on this computer. The state and the age stand at the
right edge. A click leads to what is wrong first: the failed check, then the newest remark, then the request.

## Notifications

A note in the window when RGit is in front, one of Windows when it is not, never both. What was there before the first look is no
news, and a commit is told once. More than three at a time become one that leads to "Mine".

## The author

The name stands beside the message, quiet when it is the usual one and yellow when it is not. The question before the commit shows both
addresses, and the main button takes the usual one. Nothing is asked where no author was set for the project.

## Reporting a problem

After a crash a note at the next start says so once and stays until it is closed. The report is shown as it is, in a field that can be
changed. The words above it say that it goes nowhere by itself and that issues are public.

## Assistants

A question of an assistant names who asks, the project, what would be done and what may be lost. It can come while somebody is typing, so
the Enter key never says yes to it. Closing it is a no. A push and an undo are always asked for.

## Before a commit

Only what was added is looked at. No findings, no window. "Back" has the focus, and a secret is never shown in full.

## Lost commits

The quick look reads what Git remembers of every name. "Look deeper" goes through everything and can be stopped. The window
says that Git throws such things away in the end.

## Earlier versions of local changes

- A time on the left, what bringing it back would do on the right: green lines come back, red lines go. All files, or a single one.
- The times hang on a line like commits, the chosen one filled. A copy that cannot be read says so and leaves the others alone.
- The copies are silent. Nothing on the screen moves when one is made.

## Terminal

``Ctrl+` ``, or the button in the status bar. Below everything, in all tabs at the same height. A command and its output
are one block with an edge: accent while it runs, then green, red, or grey when it was stopped. Git keeps its colours,
in the shades of the design. The rest of a command that is probably meant stands behind the cursor in grey. Hints lie
over the output, so the line never moves. While a command runs, a light runs along the line.

## Summary

The commits of a project as a screen of charts. One period and one person apply to all of them.

- One hue, the accent: length, area or light say how much. Only added and removed lines have their green and coral,
  above and below a line. Text is never in the colour of a chart.
- Titles say what is counted, a note on the right says what is worth knowing or what a click does.
- Charts along the same time share the line under the mouse. The number comes first in the note at the mouse.
- A chart draws itself when it comes into sight. Another period or person changes the shapes, not the page.
- A few huge commits do not flatten the rest: their bars have a gap and go beyond the scale.
- Everything leads somewhere: a day and a commit to the graph, a file to its commits, a person to their part.

## Code

Two columns are halves, whatever is written in them, and scroll sideways as one. Line numbers stay. The bar for
it has a place of its own below the code and never covers a line. Diff, Blame or History, and one or two columns,
are kept for the next file and the next start. A file without authors or history shows its changes.

## Layers

One layer per file, all of them: the stack scrolls when it is higher than its panel, and only layers in
sight are drawn. The selected layer comes into sight by itself.

## Conflicts

Both versions as whole files side by side, the result below, the same place of the file in all three.
They scroll as one, down and sideways. A row stands for the same line everywhere: where a text has
nothing, its row is hatched. Inside the file:

- A conflict has a bar with its number and the colours of both versions. The colour of the current branch
  is the version that is here, the second colour is the one that comes in. In the result the bar is red until
  the conflict is decided.
- Green and red are lines that Git has added or taken out by itself. They need no answer.
- A strip on the right shows the whole file: red marks are open conflicts. A click goes there.

A checkbox takes a line, a whole version of one conflict, or, beside the name, a version in every
conflict. What is ticked first stands above. A choice does not move the lines after it.
Keys: `1` ours, `2` theirs, `3` both. One button in one place leads on: next conflict, then
"Resolve file", then the next file opens by itself.

A conflict is never a dead end. "Back to graph" and Escape make room for the history again. Where Git has
nothing to abort, as after a stash, "Discard…" brings the file back to the last commit.

## Motion

It answers something the user did, shows where things went, and is over in a quarter of a second.

- A page, a tab, a section of the settings: comes in from below (`Entrance`). Rows follow one another.
- The mark of a chosen tab, segment or section slides to the next one (`Slider`).
- Rows below a folded heading glide to their place. The code glides to the next conflict, and chosen lines glow
  in the result.
- Who leafs through quickly sees the content at once.

"Animations" in the settings has five levels. Each has everything of the one before:

| Level | What moves |
| --- | --- |
| Off | Nothing |
| Subtle | Things fade in and glide to their place |
| Smooth | Unpushed commits run along their line, layers breathe, a new commit sends a wave |
| Vivid | A light leads a curve that draws itself. Changes fly to their place in the graph, a push arrives with sparks, undo draws them together. The usual one |
| Wild | Lights run along all branches and through layers and code, with a faint light behind the views |

One thing that was done gets one answer. No fireworks, no confetti, nothing that follows the mouse.

The light (`effects.rs`) is painted over or under the views: it moves nothing and never gets the mouse. It has
the accent and its shades (`theme::light`), never a rainbow. Green, amber and coral keep their meaning: taken
in, put back or paused, gone or failed.

## Window

A narrow bar at the left edge has four screens: Git, Files, Summary and Pipelines. Each one replaces everything beside the bar,
the toolbar and the branches included. Only the terminal and the status bar stay. The number on Git is what waits for a
commit. Pressing the screen that is shown does nothing, Escape leads back to Git.

On the Git screen the branches stay on every page, also beside a conflict. Only the user hides them.

Title bar with menu and project tabs, the bar with the screens, toolbar, branches on the left with collapsible sections,
graph and history on top, file layers to the right of the graph, files and diff below, status bar.

Uncommitted changes stand below the graph, or on a page of their own: a setting, off at first. The page
has two lists, unstaged above staged, the code in full height and the message below it. Two entries at
the top of the sidebar lead to it and back. A file that was staged makes room for the next one, so one
key goes through them all. With single lines staged a file is in both lists, and shows the same code.
