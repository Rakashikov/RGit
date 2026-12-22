# 3. Changes are data, and undo is the difference between names

**Decision.** `Operation` is a plain enum. Undo compares the local names before and after instead
of having an inverse for each operation.

**Why.** Hand-written inverses are where Git clients lose work: each one is a special case, and
each new command needs another. Nearly everything a user does to history moves names, and moving a
name back is exact, atomic and checked by Git.

**Considered.** Reading the reflog: it mixes in what the terminal did and says nothing about
deleted branches. Copying the repository state: safe, but slow in large trees.

**Cost.** Changes that move no name cannot be undone this way: staging, stashes, discarded edits,
pushes. Staging and stashes will get their own steps when they are built. For the rest
`Repo::risks` warns first.
