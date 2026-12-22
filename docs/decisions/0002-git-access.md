# 2. Git: gix for history, the git CLI for the rest

**Decision.** History and names are read in process with `gix`. Everything that changes a
repository or talks to a server runs the user's own `git`. So does `git status`.

**Why.** Reading history must be fast and must not start a process for each click. Writing must
behave as in the user's terminal: hooks, credential helpers, signing, LFS and config all apply
without us reimplementing them, and the status bar can show the exact command. Status is a read,
but `git` honours fsmonitor and the untracked cache, which decide its speed in large trees.

**Cost.** Git must be installed. The app says so plainly when it is missing.
