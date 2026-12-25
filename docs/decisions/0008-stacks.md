# 8. A stack is a note in `.git/config`, and one rebase

**Decision.** RGit remembers for each branch of a stack which branch it stands on, and from which commit on it has commits of its own. It
moves a stack with a single rebase that updates all branches at its end.

**Why.** Git knows no stacks. Guessing them from the history fails as soon as a lower branch is changed, which is the very moment they are
needed for. A file of our own would not go along when a branch is renamed or deleted: Git moves and removes the section of a branch in its
configuration by itself, and the undo of RGit covers that file already.

One rebase for each branch would be simpler to write. But a conflict in the third of five would leave two moved and two not, with nothing
that aborts all of it.

GitHub has stacks of its own. RGit tells it about them, but does not depend on it: with GitLab and the others a stack is a chain of
requests, and without any service it is still useful.

**Cost.** The note is only on this computer. Branches with merge commits in them, or open in another worktree, cannot be moved. A stack is a
line: two branches on the same one are two stacks.
