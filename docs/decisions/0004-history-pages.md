# 4. History is a stream of finished pages

**Decision.** The reader lays out the graph while it walks, and hands out immutable pages of 512
rows in order of commit time.

**Why.** The first screen appears in milliseconds, whatever the size of the repository. Finished
pages need no locks and no copies between threads.

**Considered.** Topological order: Git has to walk everything first when there is no commit graph
file. With commit times a parent can precede its child when clocks were wrong. The layout notices
that and ends the line instead of drawing it to the bottom.

**Cost.** Filtering and hiding branches need a new reading. At this speed that is acceptable.
