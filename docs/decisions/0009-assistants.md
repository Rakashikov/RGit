# 9. Assistants read alone, and change things through the window

**Decision.** `rgit --mcp` is a small server for AI assistants, in the same program. It speaks MCP over stdin and stdout and reads
repositories by itself. A change is sent to the open window, which checks it, asks the user when it matters, and runs it as an
`Operation`. There is no tool that runs any Git command.

**Why.** An assistant can run `git` without us. RGit is worth asking for what Git does not say: conflicts a merge would have, who uses a
name, what a failed pipeline has printed. It is also worth asking for changes that a user can see and take back.

The undo lives in the window, and so does the order of changes. A second program that changes repositories would need a second journal, and
the two would disagree. When the window is closed nothing changes, and the assistant is told why.

A tool for any command, or one that resets, would make every question to the user pointless.

**What is open.** Nothing, until the user turns it on and names a project. The settings are read again for every call, so taking a project
away works at once. Ignored files, links that lead outside, and files that usually hold keys are not shown. What looks like a password is
hidden in every answer. That is a help and no promise: whatever an assistant reads goes to the company behind it, and the settings say so.

**The way into the window** is a port on this computer, with a key that is new at every start and lies beside the settings. Whoever can read
that key could change the settings, too, so it opens nothing new. Named pipes would need code of their own for each system.

**No library.** The protocol is one JSON message on every line and five methods. The usual library for it brings an asynchronous runtime that
nothing else here needs.

**Cost.** Both ways of the protocol have to be kept: with a handshake, and without one since 2026-07-28. An assistant that says yes to
everything in its own window can still commit what the user has not read, if the user has chosen to be asked only about risks.
