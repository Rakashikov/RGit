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
8. **Motion explains a change:** a commit joins the graph, a branch moves. Only unpushed commits run along a line. Reduced motion switches it off, and what moves by itself rests when nobody has touched the window for 20 seconds.
9. Dark only. Sentence case. Name the object and the verb: "Delete branch".

## Tokens

| Role | Value |
| --- | --- |
| Background / raised / field | `#07080a` / `#14161b` / `#0e1014` |
| Text / dim text | `#eceff4` / `#939aa8` |
| Line / strong line | `#dfe8ff17` / `#dfe8ff2b` |
| Hover / selected / selected in focus | `#dfe8ff0f` / `#dfe8ff14` / `#dfe8ff24` |
| Accent / text on accent / accent text | `#6fd6ff` / `#00171f` / `#8adeff` |
| Branches | `#6fd6ff` `#f0c274` `#a897ff` `#e39be8` `#7f9dff` `#c5cbd6` |
| Added / removed | `#7ee2a8` / `#ff8b7d` |

Radius 6 px, chips 4 px. History row 29 px, lanes 20 px apart, background dots every 20 px.

Controls are 32 px high in the toolbar and in forms, 26 px in panel headers, segments 22 px. Sizes are constants in `theme.rs`.

## Nothing jumps

- Pointing at something changes colour, never size, weight or place.
- A button whose number changes has a minimum width. A tool without use keeps its place, invisible.
- Work done within 250 ms is not shown as running, so buttons do not flicker.
- In the overview a name, a chip and a point are the same target.
- Another commit appears in one step, once its text and files have been read. Until then the old one stays.
- Text that changes the height of a panel opens smoothly, so what is below it glides.

## Code

Two columns are halves, whatever is written in them, and scroll sideways as one. Line numbers stay. The bar for
it has a place of its own below the code and never covers a line. Diff, Blame or History, and one or two columns,
are kept for the next file and the next start. A file without authors or history shows its changes.

## Layers

One layer per file, all of them: the stack scrolls when it is higher than its panel, and only layers in
sight are drawn. The selected layer comes into sight by itself.

## Conflicts

Two versions side by side, the result below, and a line from each that lights up when its code goes
into the result. Blue is always the version that is here, the second colour is the one that comes in.
Keys: `1` ours, `2` theirs, `3` both. One button in one place leads on: next conflict, then
"Resolve file", then the next file opens by itself.

## Window

Title bar with menu and project tabs, toolbar, branches on the left with collapsible sections,
graph and history on top, file layers to the right of the graph, files and diff below, status bar.
