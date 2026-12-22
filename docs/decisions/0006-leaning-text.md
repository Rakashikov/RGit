# 6. Leaning text is drawn from outlines

**Decision.** The names in the overview lean. GPUI draws text only level, so `lettering.rs` takes the
outlines of Geist with `skrifa` and fills them as paths.

**Considered.** `ttf-parser` does the same but is no longer maintained (RUSTSEC-2026-0192).

**Cost.** No hinting and no fallback font: a letter Geist does not have stays empty there.
