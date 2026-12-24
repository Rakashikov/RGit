//! The same files in their folders instead of one below the other.

use std::{cell::OnceCell, collections::HashSet, ops::Range, rc::Rc, time::Instant};

use gpui_kit::{
    AnyElement, AppContext as _, ClickEvent, Context, InteractiveElement as _, IntoElement as _,
    MouseButton, ParentElement as _, ScrollStrategy, SharedString, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        h_flex,
        menu::ContextMenuExt as _,
    },
    div,
    prelude::FluentBuilder as _,
};
use rgit_core::Counts;
use serde::{Deserialize, Serialize};

use super::{FilePanel, Part, Row, Showing, Staged, batch_items, files, movable, moving, total};
use crate::{
    actions::{Copy, LIST, Perform, ToggleFolders},
    additions::DraggedFiles,
    controls,
    explorer::{ENTERING, ROW_DELAY, ROW_ENTRY},
    motion, session, theme,
};

/// A folder that is closed in one list is still open in the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum List {
    Commit,
    Changes,
    Unstaged,
    Staged,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    File { ix: usize, depth: usize },
    Folder(Folder),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub path: String,
    /// Folders with nothing but one folder in them share a line: `src/app/http`.
    pub name: String,
    pub depth: usize,
    /// Its files, as places in the list. They stand together.
    pub files: Range<usize>,
    pub counts: Counts,
    pub staged: Staged,
    pub has_conflicts: bool,
    pub is_open: bool,
    /// What moves when it is dragged. Only made for a folder that is on the screen.
    paths: OnceCell<Rc<[String]>>,
}

pub fn is_inside(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Puts the files into the order in which they are shown.
pub fn arrange(rows: &mut [Row], in_folders: bool, is_working: bool) {
    if in_folders {
        // Folders first, as in Files.
        rows.sort_by_cached_key(|row| {
            let mut parts = row.path.split('/').peekable();
            let mut key = Vec::new();
            while let Some(part) = parts.next() {
                let is_file = parts.peek().is_none();
                key.push((is_file, part.to_lowercase(), part.to_owned()));
            }
            key
        });
    } else if is_working {
        rows.sort_by_cached_key(|row| (!row.is_conflicted(), row.path.to_lowercase()));
    } else {
        rows.sort_by(|a, b| a.path.cmp(&b.path));
    }
}

/// The lines of a list: `list` are its places in `rows`.
pub fn lines(
    rows: &[Row],
    list: &[usize],
    in_folders: bool,
    is_closed: &dyn Fn(&str) -> bool,
) -> Vec<Line> {
    if !in_folders {
        let files = list.iter().map(|ix| Line::File { ix: *ix, depth: 0 });
        return files.collect();
    }
    let list: Vec<_> = list
        .iter()
        .filter_map(|ix| Some((*ix, rows.get(*ix)?)))
        .collect();
    let mut lines = Vec::new();
    grow(&list, 0, 0, 0, is_closed, &mut lines);
    lines
}

/// Adds the files of one folder, whose paths go on at `from`. The first one is at `first` in the
/// whole list.
fn grow(
    list: &[(usize, &Row)],
    first: usize,
    from: usize,
    depth: usize,
    is_closed: &dyn Fn(&str) -> bool,
    lines: &mut Vec<Line>,
) {
    let mut at = 0;
    while let Some((ix, row)) = list.get(at) {
        let next = |from: usize| Some(from + row.path.get(from..)?.find('/')?);
        let Some(mut end) = next(from) else {
            lines.push(Line::File { ix: *ix, depth });
            at += 1;
            continue;
        };
        let rest = list.get(at..).unwrap_or_default();
        let folder = |end: usize| row.path.get(..end).unwrap_or_default();
        let count = rest.partition_point(|(_, other)| is_inside(&other.path, folder(end)));
        let inside = rest.get(..count).unwrap_or_default();
        while let Some(deeper) = next(end + 1) {
            if !inside
                .iter()
                .all(|(_, row)| is_inside(&row.path, folder(deeper)))
            {
                break;
            }
            end = deeper;
        }
        let path = folder(end);
        let is_open = !is_closed(path);
        let own: Vec<_> = inside.iter().map(|(_, row)| *row).collect();
        lines.push(Line::Folder(Folder {
            path: path.to_owned(),
            name: path.get(from..).unwrap_or_default().to_owned(),
            depth,
            files: first + at..first + at + count,
            counts: total(own.iter().copied()),
            staged: staged(&own),
            has_conflicts: own.iter().any(|row| row.is_conflicted()),
            is_open,
            paths: OnceCell::new(),
        }));
        if is_open {
            grow(inside, first + at, end + 1, depth + 1, is_closed, lines);
        }
        at += count;
    }
}

fn staged(rows: &[&Row]) -> Staged {
    let mut rows = rows.iter().filter(|row| !row.is_conflicted());
    let Some(first) = rows.next() else {
        return Staged::No;
    };
    if rows.all(|row| row.staged == first.staged) {
        first.staged
    } else {
        Staged::Partly
    }
}

/// The rows of a folder that was just opened are on their way.
pub struct Opening {
    list: Option<List>,
    folder: String,
    first: usize,
    since: Instant,
}

impl Opening {
    pub fn is_over(&self) -> bool {
        #[expect(clippy::cast_possible_truncation, reason = "a small constant")]
        let length = ROW_ENTRY + ROW_DELAY * ENTERING as u32;
        self.since.elapsed() >= length
    }

    fn light(&self, list: List, ix: usize, path: &str) -> f32 {
        let is_meant = match self.list {
            Some(own) => own == list && is_inside(path, &self.folder),
            None => true,
        };
        if !is_meant {
            return 1.;
        }
        let late = ix.saturating_sub(self.first).min(ENTERING);
        #[expect(clippy::cast_possible_truncation, reason = "at most ENTERING")]
        let passed = self.since.elapsed().saturating_sub(ROW_DELAY * late as u32);
        motion::settle(motion::part(passed, ROW_ENTRY))
    }
}

impl FilePanel {
    fn list_of(&self, part: Option<Part>) -> List {
        match part {
            Some(Part::Unstaged) => List::Unstaged,
            Some(Part::Staged) => List::Staged,
            None if self.showing == Showing::Working => List::Changes,
            None => List::Commit,
        }
    }

    pub(super) fn lines(&self, part: Option<Part>) -> &Rc<Vec<Line>> {
        let [all, unstaged, staged] = &self.lines;
        match part {
            None => all,
            Some(Part::Unstaged) => unstaged,
            Some(Part::Staged) => staged,
        }
    }

    /// After every change of the files, of what is closed, and of the way they are shown.
    pub(super) fn lay_out(&mut self) {
        self.lines = [None, Some(Part::Unstaged), Some(Part::Staged)].map(|part| {
            if part.is_some() && self.showing != Showing::Working {
                return Rc::default();
            }
            let place = self.list_of(part);
            let closed = self.closed.iter().filter(|(list, _)| *list == place);
            let closed: HashSet<_> = closed.map(|(_, path)| path.as_str()).collect();
            let is_closed = |path: &str| closed.contains(path);
            let list = self.list(part);
            Rc::new(lines(&self.rows, &list, self.in_folders, &is_closed))
        });
    }

    pub(super) fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let in_folders = session::settings(cx).files_in_folders;
        if self.in_folders == in_folders {
            return;
        }
        self.in_folders = in_folders;
        let mut rows = self.rows.to_vec();
        arrange(&mut rows, in_folders, self.showing == Showing::Working);
        self.rows = Rc::new(rows);
        self.opening = motion::is_on(cx).then(|| Opening {
            list: None,
            folder: String::new(),
            first: 0,
            since: Instant::now(),
        });
        self.lay_out();
        if let Some(ix) = self.selected_ix() {
            self.scroll_to(self.current_part(cx), ix);
        }
        cx.notify();
    }

    /// Opens the folders a file is in, or it could not be seen.
    pub(super) fn open_around(&mut self, part: Option<Part>, path: &str) {
        let place = self.list_of(part);
        let before = self.closed.len();
        self.closed
            .retain(|(list, folder)| *list != place || !is_inside(path, folder));
        if self.closed.len() != before {
            self.lay_out();
        }
    }

    pub(super) fn scroll_to(&self, part: Option<Part>, ix: usize) {
        let lines = self.lines(part);
        let is_it = |line: &Line| matches!(line, Line::File { ix: own, .. } if *own == ix);
        let Some(at) = lines.iter().position(is_it) else {
            return;
        };
        let mut above = lines.iter().take(at);
        // The first file has nothing but its folders above it. They belong into the picture.
        let at = if above.all(|line| matches!(line, Line::Folder(_))) {
            0
        } else {
            at
        };
        let scroll = match part {
            Some(part) => &self.part_scrolls[part as usize],
            None => &self.scroll,
        };
        scroll.scroll_to_item(at, ScrollStrategy::Nearest);
    }

    /// The files that can be seen, in their order.
    pub(super) fn in_sight(&self, part: Option<Part>) -> impl Iterator<Item = usize> {
        self.lines(part).iter().filter_map(|line| match line {
            Line::File { ix, .. } => Some(*ix),
            Line::Folder(_) => None,
        })
    }

    fn set_open(&mut self, part: Option<Part>, path: &str, is_open: bool, cx: &mut Context<Self>) {
        let list = self.list_of(part);
        let key = (list, path.to_owned());
        if is_open {
            self.closed.remove(&key);
        } else {
            self.closed.insert(key);
        }
        self.lay_out();
        let is_it = |line: &Line| matches!(line, Line::Folder(folder) if folder.path == path);
        let at = self.lines(part).iter().position(is_it);
        self.opening = at
            .filter(|_| is_open && motion::is_on(cx))
            .map(|at| Opening {
                list: Some(list),
                folder: path.to_owned(),
                first: at + 1,
                since: Instant::now(),
            });
        cx.notify();
    }

    /// Opens or closes a folder around the selected file: closing goes outwards, opening inwards.
    pub(super) fn fold(&mut self, is_open: bool, cx: &mut Context<Self>) {
        let part = self.current_part(cx);
        let Some(selected) = self.selected.as_deref() else {
            return;
        };
        let mut around = self.lines(part).iter().filter_map(|line| match line {
            Line::Folder(folder)
                if folder.is_open != is_open && is_inside(selected, &folder.path) =>
            {
                Some(folder.path.clone())
            }
            _ => None,
        });
        let folder = if is_open {
            around.next()
        } else {
            around.last()
        };
        if let Some(folder) = folder {
            self.set_open(part, &folder, is_open, cx);
        }
    }

    pub(super) fn rows_in(&self, part: Option<Part>, files: Range<usize>) -> Vec<Row> {
        let list = self.list(part);
        let list = list.get(files).unwrap_or_default().iter();
        list.filter_map(|ix| self.rows.get(*ix).cloned()).collect()
    }

    /// Adds the files of a folder to the selection.
    fn select_folder(&mut self, part: Option<Part>, files: Range<usize>, cx: &mut Context<Self>) {
        let rows = self.rows_in(part, files);
        let Some(first) = rows.first().map(|row| row.path.clone()) else {
            return;
        };
        let mut marked = std::mem::take(&mut self.marked);
        if part == self.current_part(cx) {
            marked.extend(self.selected.clone());
        } else {
            marked.clear();
        }
        marked.extend(rows.into_iter().map(|row| row.path));
        let is_shown = part == self.current_part(cx)
            && self
                .selected
                .as_ref()
                .is_some_and(|path| marked.contains(path));
        let first = self.rows.iter().position(|row| row.path == first);
        if let (false, Some(first)) = (is_shown, first) {
            self.select_only(part, first, cx);
        }
        if marked.len() > 1 {
            self.marked = marked;
        }
        cx.notify();
    }

    pub(super) fn light(&self, part: Option<Part>, line: usize, path: &str) -> f32 {
        let entering = self.entrance.part(line);
        let opening = self.opening.as_ref();
        opening.map_or(entering, |opening| {
            entering.min(opening.light(self.list_of(part), line, path))
        })
    }

    /// The button that switches between both ways.
    pub(super) fn render_switch(&self) -> Button {
        let hint = if self.in_folders {
            "Show files as a list"
        } else {
            "Show files in their folders"
        };
        controls::icon("folders")
            .icon(IconName::FolderTree)
            .selected(self.in_folders)
            .tooltip_with_action(hint, &ToggleFolders, Some(LIST))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleFolders), cx))
    }

    pub(super) fn render_folder(
        &self,
        part: Option<Part>,
        line: usize,
        folder: &Folder,
        cx: &Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme();
        let is_working = self.showing == Showing::Working;
        let is_paused = self.repository.read(cx).progress().is_some();
        let light = self.light(part, line, &folder.path);
        let (count, is_open) = (folder.files.len(), folder.is_open);
        let (path, places) = (folder.path.clone(), folder.files.clone());
        // Not the name of a file that was replaced by a folder.
        let id = format!("{path}/");
        // Closing a folder does not lose the file that is shown.
        let hides_selected = !is_open
            && part == self.current_part(cx)
            && self
                .selected
                .as_deref()
                .is_some_and(|selected| is_inside(selected, &path));
        let toggle = |this: &Self, part, places, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(operation) = moving(part, &this.rows_in(part, places)) {
                window.dispatch_action(Box::new(Perform(operation)), cx);
            }
        };
        let row = h_flex()
            .id(SharedString::from(match part {
                Some(part) => format!("{} {id}", part.name()),
                None => id.clone(),
            }))
            .test_support()
            .relative()
            .left(theme::ENTRY * (light - 1.))
            .opacity(light)
            .w_full()
            .h(theme::file_row_height())
            .pl_2p5()
            .pr_3()
            .gap_2()
            .text_sm()
            .border_l_2()
            .border_color(if hides_selected {
                colors.list_active_border
            } else {
                colors.transparent
            })
            .hover(|row| row.bg(colors.list_hover))
            .on_click(cx.listener({
                let (path, places) = (path.clone(), places.clone());
                move |this, event: &ClickEvent, window, cx| {
                    this.focus.focus(window, cx);
                    let keys = event.modifiers();
                    if keys.shift || keys.secondary(cx) {
                        this.select_folder(part, places.clone(), cx);
                    } else {
                        this.set_open(part, &path, !is_open, cx);
                    }
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| this.focus.focus(window, cx)),
            )
            .when(is_working && !is_paused, |row| {
                let paths = folder.paths.get_or_init(|| {
                    let rows = self.rows_in(part, places.clone());
                    movable(&rows).flat_map(Row::paths).collect()
                });
                if paths.is_empty() {
                    return row;
                }
                let dragged = DraggedFiles {
                    paths: paths.clone(),
                    label: format!("{}, {}", folder.name, files(count)).into(),
                };
                row.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            })
            .when(
                is_working && part.is_none() && !folder.has_conflicts,
                |row| {
                    let places = places.clone();
                    row.child(
                        Checkbox::new(SharedString::from(format!("stage {id}")))
                            .checked(folder.staged == Staged::Yes)
                            .indeterminate(folder.staged == Staged::Partly)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                toggle(this, None, places.clone(), window, cx);
                            })),
                    )
                },
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(guides(folder.depth, cx))
                    .child(
                        h_flex().flex_none().w(theme::TREE_INDENT).child(
                            Icon::new(if is_open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .xsmall()
                            .text_color(colors.muted_foreground),
                        ),
                    )
                    .child(
                        Icon::new(if is_open {
                            IconName::FolderOpen
                        } else {
                            IconName::Folder
                        })
                        .small()
                        .flex_none()
                        .text_color(colors.link),
                    )
                    .child(
                        div()
                            .ml_1p5()
                            .min_w_0()
                            .truncate()
                            .when(folder.has_conflicts && !is_open, |name| {
                                name.text_color(colors.danger)
                            })
                            .child(folder.name.clone()),
                    )
                    .child(
                        div()
                            .ml_1p5()
                            .flex_none()
                            .text_size(theme::SMALL_TEXT)
                            .text_color(colors.muted_foreground)
                            .child(count.to_string()),
                    ),
            )
            // Inside an open folder every file says it for itself.
            .when(!is_open, |row| {
                row.child(super::render_counts(folder.counts, cx))
            })
            .when_some(part.filter(|_| !folder.has_conflicts), |row, part| {
                let (icon, name) = match part {
                    Part::Unstaged => (IconName::Plus, "Stage"),
                    Part::Staged => (IconName::Minus, "Unstage"),
                };
                row.child(
                    Button::new(SharedString::from(format!("{name} {id}")))
                        .ghost()
                        .xsmall()
                        .icon(icon)
                        .tooltip(format!("{name} {}", files(count)))
                        .on_click(cx.listener({
                            let places = places.clone();
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                toggle(this, Some(part), places.clone(), window, cx);
                            }
                        })),
                )
            });
        let view = cx.entity().downgrade();
        row.context_menu(move |menu, _, cx| {
            let Some(view) = view.upgrade() else {
                return menu;
            };
            let rows = view.read(cx).rows_in(part, places.clone());
            batch_items(menu, part, &rows, is_working, is_paused)
                .menu("Copy Path of the Folder", Box::new(Copy::new(path.clone())))
        })
        .into_any_element()
    }
}

/// The lines that lead from a folder down to what is in it.
pub fn guides(depth: usize, cx: &gpui_kit::App) -> impl Iterator<Item = gpui_kit::Div> + use<> {
    let color = cx.theme().border;
    (0..depth).map(move |_| {
        div().flex_none().w(theme::TREE_INDENT).h_full().child(
            div()
                .h_full()
                .ml(theme::TREE_GUIDE)
                .border_l_1()
                .border_color(color),
        )
    })
}

#[cfg(test)]
mod tests {
    use rgit_core::Change;

    use super::*;

    fn rows(paths: &[&str]) -> Vec<Row> {
        let rows = paths.iter().map(|path| Row {
            path: (*path).to_owned(),
            from: None,
            change: if path.ends_with('!') {
                Change::Conflicted
            } else {
                Change::Modified
            },
            counts: Some(Counts {
                added: 1,
                removed: 2,
            }),
            staged: if path.contains('+') {
                Staged::Yes
            } else {
                Staged::No
            },
        });
        rows.collect()
    }

    /// Each line with its depth as spaces. Folders end with a slash and the number of files.
    fn shown(rows: &[Row], list: &[usize], closed: &[&str]) -> Vec<String> {
        let lines = lines(rows, list, true, &|path| closed.contains(&path));
        let shown = lines.iter().map(|line| match line {
            Line::File { ix, depth } => {
                format!("{}{}", " ".repeat(*depth), rows[*ix].name().0)
            }
            Line::Folder(folder) => {
                let depth = " ".repeat(folder.depth);
                format!("{depth}{}/ {}", folder.name, folder.files.len())
            }
        });
        shown.collect()
    }

    #[test]
    fn files_stand_in_their_folders() {
        let mut rows = rows(&[
            "README.md",
            "src/app/http/User.php",
            "src/app/http/api/Order.php",
            "src/app/http/api.php",
            "src/Zoo.php",
            "docs/deep/down/a.md",
            "srcs/b",
        ]);
        arrange(&mut rows, true, true);
        let all: Vec<_> = (0..rows.len()).collect();
        assert_eq!(
            shown(&rows, &all, &[]),
            [
                "docs/deep/down/ 1",
                " a.md",
                "src/ 4",
                " app/http/ 3",
                "  api/ 1",
                "   Order.php",
                "  api.php",
                "  User.php",
                " Zoo.php",
                "srcs/ 1",
                " b",
                "README.md",
            ]
        );
        assert_eq!(
            shown(&rows, &all, &["src/app/http", "docs"]),
            [
                "docs/deep/down/ 1",
                " a.md",
                "src/ 4",
                " app/http/ 3",
                " Zoo.php",
                "srcs/ 1",
                " b",
                "README.md",
            ]
        );
        // Without the others the way is shorter, and the places are those in the list.
        let list: Vec<_> = all.iter().copied().skip(1).take(3).collect();
        let lines = lines(&rows, &list, true, &|_| false);
        let Some(Line::Folder(folder)) = lines.first() else {
            panic!("{lines:?}");
        };
        assert_eq!(
            (&*folder.path, folder.files.clone()),
            ("src/app/http", 0..3)
        );
        assert_eq!(folder.counts.removed, 6);
    }

    #[test]
    fn a_folder_knows_what_is_in_it() {
        let folder = |paths: &[&str]| {
            let mut rows = rows(paths);
            arrange(&mut rows, true, true);
            let all: Vec<_> = (0..rows.len()).collect();
            match lines(&rows, &all, true, &|_| false).swap_remove(0) {
                Line::Folder(folder) => (folder.staged, folder.has_conflicts),
                line => panic!("{line:?}"),
            }
        };
        assert_eq!(folder(&["a/b", "a/c"]), (Staged::No, false));
        assert_eq!(folder(&["a/b+", "a/c"]), (Staged::Partly, false));
        assert_eq!(folder(&["a/b+", "a/c+"]), (Staged::Yes, false));
        assert_eq!(folder(&["a/b+", "a/c!"]), (Staged::Yes, true));
    }

    /// Git can report a file as deleted that is a folder now, and names that are no Latin ones.
    #[test]
    fn strange_paths_do_no_harm() {
        let mut rows = rows(&["a", "a/b", "Ёж/Ёлка", "ёж/x", "a-b/c", ""]);
        arrange(&mut rows, true, false);
        let all: Vec<_> = (0..rows.len()).collect();
        let lines = lines(&rows, &all, true, &|_| false);
        let files = lines
            .iter()
            .filter(|line| matches!(line, Line::File { .. }));
        assert_eq!(files.count(), rows.len());
    }

    #[test]
    fn a_plain_list_has_conflicts_first() {
        let mut rows = rows(&["a", "Z!", "b/c"]);
        arrange(&mut rows, false, true);
        let paths: Vec<_> = rows.iter().map(|row| &*row.path).collect();
        assert_eq!(paths, ["Z!", "a", "b/c"]);
        assert_eq!(lines(&rows, &[0, 2], false, &|_| true).len(), 2);
    }
}
