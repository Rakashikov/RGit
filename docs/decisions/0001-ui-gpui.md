# 1. UI: GPUI through gpui-kit

**Decision.** The interface is written with GPUI, taken from the `gpui-kit` crate.

**Why.** It draws on the GPU (Direct3D 11 on Windows), has retained state and virtual lists, lets
us paint the graph ourselves, and ships the desktop parts we need: title bar, menus, tabs, tree,
command palette, resizable panels and a diff view.

**Considered.** egui: quick to start, but heavy custom styling works against it. iced: fewer ready
desktop components. Slint: its own markup language and licence terms. Raw wgpu: text, input, focus
and accessibility would all be ours to write.

**Cost.** The API moves quickly and examples online are often outdated. Versions are pinned by
`Cargo.lock`, and updates are made on purpose, one at a time.
