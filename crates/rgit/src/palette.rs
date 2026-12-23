//! Everything RGit can do, and every branch, one search away.

use gpui_kit::{
    Action, App, AppContext as _, ParentElement as _, Styled as _, Window,
    assets::IconName,
    component::{
        WindowExt as _,
        command::{Command, CommandGroup, CommandItem, CommandState},
        dialog::DialogEntrance,
    },
};
use rgit_core::Operation;

use crate::{
    actions::{
        AddRemote, CheckForUpdates, CloneRepository, Commit, CommitAndPush, FindInHistory,
        ForcePush, GoToChanges, GoToHead, Highlight, NewBranchHere, NewRepository, NewTagHere,
        OpenPath, OpenRepository, Perform, Pull, Push, PushOptions, PushWithTags, Redo, Refresh,
        SearchFiles, SearchNames, SearchText, ShowFiles, ShowGit, ShowLog, ShowSettings,
        ShowShortcuts, ShowSummary, StashAll, ToggleLayers, ToggleOverview, ToggleSeparateChanges,
        ToggleSidebar, ToggleSpaces, ToggleSplit, ToggleTerminal, Undo,
    },
    clashes,
    project::Project,
    repository::folder_name,
    session, spotlight, theme,
};

struct Entry {
    label: String,
    icon: IconName,
    action: Box<dyn Action>,
}

fn entry(label: impl Into<String>, icon: IconName, action: impl Action) -> Entry {
    Entry {
        label: label.into(),
        icon,
        action: Box::new(action),
    }
}

pub fn open(project: Option<&Project>, window: &mut Window, cx: &mut App) {
    let mut groups: Vec<(&str, Vec<Entry>)> = Vec::new();
    if let Some(project) = project {
        groups.push(("Repository", commands()));
        let repository = project.repository().read(cx);
        if let Some(refs) = repository.refs() {
            let current = refs.head.branch();
            let others = refs.branches.iter();
            let others = others.filter(|branch| current != Some(&branch.name));
            let others: Vec<_> = others
                .map(|branch| (branch.name.clone(), branch.id))
                .collect();
            let switch = others.iter().map(|(name, _)| {
                let branch = name.clone();
                entry(
                    format!("Switch to {name}"),
                    IconName::GitBranch,
                    Perform(Operation::Switch { branch }),
                )
            });
            groups.push(("Switch branch", switch.collect()));
            let merge = others.iter().map(|(name, id)| {
                let branch = name.clone();
                let count = repository.clashes(*id).len();
                entry(
                    clashes::told(format!("Merge {name}"), count),
                    IconName::GitMerge,
                    Perform(Operation::Merge { branch }),
                )
            });
            groups.push(("Merge", merge.collect()));
        }
        let authors = spotlight::authors(repository.history()).into_iter();
        let authors = authors.map(|(author, _)| {
            let label = format!("Highlight commits of {author}");
            entry(label, IconName::Highlighter, Highlight(author))
        });
        groups.push(("Authors", authors.collect()));
    }
    let recent = session::session(cx).recent.iter().map(|recent| {
        entry(
            format!("Open {}", folder_name(&recent.path)),
            IconName::FolderOpen,
            OpenPath(recent.path.clone()),
        )
    });
    let mut general = vec![
        entry("Open repository", IconName::FolderOpen, OpenRepository),
        entry("Clone repository", IconName::Copy, CloneRepository),
        entry("New repository", IconName::Plus, NewRepository),
        entry("Settings", IconName::Settings, ShowSettings),
        entry("Check for updates", IconName::Download, CheckForUpdates),
        entry("Keyboard shortcuts", IconName::Keyboard, ShowShortcuts),
    ];
    general.extend(recent);
    groups.push(("RGit", general));

    let state = cx.new(|cx| CommandState::new(window, cx));
    let shown = state.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let command = groups
            .iter()
            .filter(|(_, entries)| !entries.is_empty())
            .fold(
                Command::new(&shown)
                    .placeholder("Search or run a command")
                    .bordered(false)
                    .max_h(theme::LIST_HEIGHT),
                |command, (label, entries)| {
                    let items = entries.iter().map(|entry| {
                        CommandItem::new()
                            .label(entry.label.clone())
                            .icon(entry.icon)
                            .action(entry.action.boxed_clone())
                    });
                    command.group(CommandGroup::new().label(*label).items(items))
                },
            );
        dialog
            .close_button(false)
            .entrance(DialogEntrance::default())
            .w(theme::DIALOG_WIDTH)
            .p_0()
            .child(command.on_confirm(|_, window, cx| window.close_dialog(cx)))
    });
    state.update(cx, |state, cx| state.focus(window, cx));
}

fn commands() -> Vec<Entry> {
    vec![
        entry("Commit", IconName::Check, Commit),
        entry("Commit and push", IconName::CloudUpload, CommitAndPush),
        entry("Push", IconName::ArrowUp, Push),
        entry("Push with all tags", IconName::ArrowUp, PushWithTags),
        entry("Force push", IconName::ArrowUp, ForcePush),
        entry(
            "Push to another branch or remote",
            IconName::ArrowUp,
            PushOptions,
        ),
        entry("Pull", IconName::ArrowDown, Pull),
        entry("Fetch", IconName::RefreshCw, Perform(Operation::Fetch)),
        entry("New branch", IconName::GitBranch, NewBranchHere),
        entry("New tag", IconName::Tag, NewTagHere),
        entry("Stash changes", IconName::Archive, StashAll),
        entry("Undo", IconName::Undo2, Undo),
        entry("Redo", IconName::Redo2, Redo),
        entry("Overview", IconName::Waypoints, ToggleOverview),
        entry("Git: branches and changes", IconName::GitBranch, ShowGit),
        entry("Files of the commit", IconName::Files, ShowFiles),
        entry("Summary of the project", IconName::ChartColumn, ShowSummary),
        entry("Find in history", IconName::Search, FindInHistory),
        entry("Go to a class or function", IconName::Braces, SearchNames),
        entry("Go to a file", IconName::FileSearch, SearchFiles),
        entry("Search text in all files", IconName::TextSearch, SearchText),
        entry(
            "Go to uncommitted changes",
            IconName::CircleDashed,
            GoToChanges,
        ),
        entry("Go to current branch", IconName::GitBranch, GoToHead),
        entry("Add remote", IconName::Server, AddRemote),
        entry("Show or hide branches", IconName::Eye, ToggleSidebar),
        entry("Terminal", IconName::SquareTerminal, ToggleTerminal),
        entry("Show or hide file layers", IconName::Layers, ToggleLayers),
        entry(
            "Diff in one or two columns",
            IconName::Columns2,
            ToggleSplit,
        ),
        entry(
            "Hide or show changes of spaces",
            IconName::Pilcrow,
            ToggleSpaces,
        ),
        entry(
            "Local changes on their own page or below the graph",
            IconName::CircleDashed,
            ToggleSeparateChanges,
        ),
        entry("Command history", IconName::Terminal, ShowLog),
        entry("Refresh", IconName::RefreshCw, Refresh),
    ]
}
