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
        AddRemote, Ask, CheckForUpdates, CloneRepository, Commit, CommitAndPush, FindInHistory,
        FindLost, ForcePush, GoToChanges, GoToHead, Highlight, NewBranchHere, NewRepository,
        NewTagHere, OpenInEditor, OpenPath, OpenRepository, Perform, Pull, Push, PushOptions,
        PushWithTags, Question, Redo, Refresh, ReportProblem, SearchFiles, SearchNames, SearchText,
        ShowFiles, ShowGit, ShowLog, ShowMine, ShowRuns, ShowSettings, ShowShortcuts,
        ShowSnapshots, ShowStack, ShowSummary, SplitChanges, StashAll, ToggleFolders, ToggleLayers,
        ToggleOverview, ToggleSeparateChanges, ToggleSidebar, ToggleSpaces, ToggleSplit,
        ToggleTerminal, ToggleTimeline, Undo,
    },
    clashes,
    project::Project,
    repository::folder_name,
    session, spotlight, theme,
};

pub struct Entry {
    label: String,
    icon: IconName,
    action: Box<dyn Action>,
}

pub fn entry(label: impl Into<String>, icon: IconName, action: impl Action) -> Entry {
    Entry {
        label: label.into(),
        icon,
        action: Box::new(action),
    }
}

pub fn open(project: Option<&Project>, window: &mut Window, cx: &mut App) {
    let mut groups: Vec<(&'static str, Vec<Entry>)> = Vec::new();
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
                if let Some(there) = refs.elsewhere(name) {
                    let label = format!("Open worktree of {name}");
                    return entry(label, IconName::FolderGit2, OpenPath(there.path.clone()));
                }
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
        entry("Mine: what waits for you", IconName::Inbox, ShowMine),
        entry("Settings", IconName::Settings, ShowSettings),
        entry("Check for updates", IconName::Download, CheckForUpdates),
        entry("Keyboard shortcuts", IconName::Keyboard, ShowShortcuts),
    ];
    general.extend(recent);
    groups.push(("RGit", general));
    choose("Search or run a command", groups, window, cx);
}

/// Opens a list to search and to choose from.
pub fn choose(
    placeholder: &'static str,
    groups: Vec<(&'static str, Vec<Entry>)>,
    window: &mut Window,
    cx: &mut App,
) {
    let groups: Vec<_> = groups
        .into_iter()
        .filter(|(_, entries)| !entries.is_empty())
        .collect();
    let state = cx.new(|cx| CommandState::new(window, cx));
    let shown = state.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let actions: Vec<Vec<Box<dyn Action>>> = groups
            .iter()
            .map(|(_, entries)| entries.iter().map(|it| it.action.boxed_clone()).collect())
            .collect();
        let command = groups.iter().fold(
            Command::new(&shown)
                .placeholder(placeholder)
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
            .child(command.on_confirm(move |chosen, window, cx| {
                // The list stands beside the views that know the action, not in them. When it is
                // gone, the focus is back where the action can be heard.
                window.close_dialog(cx);
                let entries = actions.get(chosen.section);
                if let Some(action) = entries.and_then(|entries| entries.get(chosen.row)) {
                    window.dispatch_action(action.boxed_clone(), cx);
                }
            }))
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
        entry(
            "Add changes to an earlier commit",
            IconName::GitCommitHorizontal,
            Ask(Question::AddTo { paths: None }),
        ),
        entry(
            "Find the commit that broke something",
            IconName::Bug,
            Ask(Question::Bisect),
        ),
        entry(
            "Update all submodules",
            IconName::Package,
            Perform(Operation::UpdateModules { paths: Vec::new() }),
        ),
        entry(
            "Download large files (Git LFS)",
            IconName::HardDriveDownload,
            Perform(Operation::PullLarge),
        ),
        entry("New branch", IconName::GitBranch, NewBranchHere),
        entry("New tag", IconName::Tag, NewTagHere),
        entry("Stash changes", IconName::Archive, StashAll),
        entry("Undo", IconName::Undo2, Undo),
        entry("Redo", IconName::Redo2, Redo),
        entry("Stack of branches", IconName::Layers, ShowStack),
        entry("Split changes into commits", IconName::Split, SplitChanges),
        entry(
            "Earlier versions of local changes",
            IconName::FileClock,
            ShowSnapshots,
        ),
        entry("Overview", IconName::Waypoints, ToggleOverview),
        entry("Git: branches and changes", IconName::GitBranch, ShowGit),
        entry("Files of the commit", IconName::Files, ShowFiles),
        entry("Pipelines and their logs", IconName::Workflow, ShowRuns),
        entry("Summary of the project", IconName::ChartColumn, ShowSummary),
        entry("Report a problem", IconName::Bug, ReportProblem),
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
        entry(
            "Show or hide the time machine",
            IconName::ClockFading,
            ToggleTimeline,
        ),
        entry("Show or hide file layers", IconName::Layers, ToggleLayers),
        entry(
            "Diff in one or two columns",
            IconName::Columns2,
            ToggleSplit,
        ),
        entry(
            "Changed files as a list or in their folders",
            IconName::FolderTree,
            ToggleFolders,
        ),
        entry(
            "Open the file in the editor",
            IconName::SquarePen,
            OpenInEditor,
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
        entry(
            "Find lost commits and stashes",
            IconName::ArchiveRestore,
            FindLost,
        ),
        entry("Refresh", IconName::RefreshCw, Refresh),
    ]
}
