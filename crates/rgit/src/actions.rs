//! Every command of the application, its shortcut and its place in the menu bar.

use std::path::PathBuf;

use gpui_kit::{Action, App, KeyBinding, Menu, MenuItem, SharedString, base::GlobalState};
use rgit_core::{ObjectId, Operation, WorktreeFrom};
use rgit_hosting::{Place, Runs};

use crate::diff::FileView;

/// Asks to change the repository.
///
/// The only way to do so: buttons, menus and shortcuts all dispatch this one action, so
/// confirmation, the journal and error messages exist once, in `Project`.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct Perform(pub Operation);

/// Asks the user for what an operation still needs, like the name of a branch.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct Ask(pub Question);

#[derive(Clone, Debug, PartialEq)]
pub enum Question {
    NewBranch {
        at: ObjectId,
    },
    RenameBranch {
        name: String,
    },
    /// A branch on top of this one, as a part of its stack.
    NewFloor {
        on: String,
    },
    NewTag {
        at: ObjectId,
    },
    EditMessage {
        commit: ObjectId,
    },
    /// Opens the plan with all commits from this one on.
    Rearrange {
        from: ObjectId,
    },
    Stash,
    AddRemote,
    /// A pull request from this branch.
    NewRequest {
        branch: String,
    },
    /// Puts a repository without a remote on a service.
    Publish,
    /// Where to push this branch, or the current one.
    Push {
        branch: Option<String>,
    },
    /// Which earlier commit these files belong to. `None` for what the next commit would contain.
    AddTo {
        paths: Option<Vec<String>>,
    },
    /// Which commit still worked, to find the one that broke it.
    Bisect,
    /// Where the second folder goes. The branch has no name yet when it is a new one.
    NewWorktree {
        branch: Option<String>,
        from: WorktreeFrom,
    },
    /// Nothing is missing, but it was easy to do by accident.
    Confirm(Operation),
}

/// Takes back so many steps, the newest first.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct UndoSteps(pub usize);

/// Does so many steps again that were taken back.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct RedoSteps(pub usize);

/// Shows the stack this branch is in.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct OpenStack(pub SharedString);

/// Earlier versions of one uncommitted file.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct SnapshotsOf(pub String);

/// Compares two commits, named the way the user chose them.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct Compare {
    pub from: (ObjectId, SharedString),
    pub to: (ObjectId, SharedString),
}

/// Searches all files of this commit.
#[derive(Clone, Copy, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct SearchIn(pub ObjectId);

/// The files in which a merge of this branch into the current one would stop.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct ShowClashes {
    pub id: ObjectId,
    pub name: SharedString,
}

/// Another folder of this computer, in its file manager.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct RevealFolder(pub PathBuf);

/// Its folder was removed, so nothing can be shown in its tab any more.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct CloseFolder(pub PathBuf);

/// Goes to a commit in the history.
#[derive(Clone, Copy, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct RevealCommit(pub ObjectId);

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct ShowFile {
    pub path: String,
    pub view: FileView,
}

/// Which branches the history shows.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct ShowOnly(pub Scope);

/// Lets the commits of this author stand out, or no longer if they do already.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct Highlight(pub SharedString);

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Scope {
    #[default]
    All,
    /// What the current branch contains, and its remote counterpart.
    Current,
    Branch(String),
}

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct Copy(SharedString);

impl Copy {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into().into())
    }

    pub fn text(&self) -> &SharedString {
        &self.0
    }
}

/// To something in a project, wherever that is.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct GoTo(pub crate::inbox::Target);

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct OpenUrl(pub SharedString);

/// Copies the path inside the repository as a path on this computer.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct CopyFullPath(pub String);

/// Hands a file of the repository to the system. An empty path is the repository itself.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct OpenFile {
    pub path: String,
    pub how: OpenHow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenHow {
    Default,
    Reveal,
    /// At this line, when one is known.
    Editor {
        line: Option<u32>,
    },
}

impl OpenFile {
    pub fn new(path: &str, how: OpenHow) -> Self {
        Self {
            path: path.to_owned(),
            how,
        }
    }
}

/// Shows all files of a commit, with this one open. Without a commit those of the selected one.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct Browse {
    pub commit: Option<ObjectId>,
    pub path: String,
}

/// What the service has built and tested, for a branch, a commit or a pull request.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct ShowRunsOf(pub Runs);

/// Opens a page of the service that hosts the repository.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct OpenPage(pub Page);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    Repository,
    Commit(ObjectId),
    Branch(String),
    Request(u64),
}

/// Does something with an open pull request, by its number.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct OnRequest(pub u64, pub RequestStep);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestStep {
    Show,
    CheckOut,
    Merge,
    Close,
}

/// Says something about the pull request on the screen.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct Say(pub Saying);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Saying {
    /// About a line, or about the whole request.
    Remark(Option<Place>),
    /// In the thread with this id.
    Answer(String),
    /// Resolves the thread with this id, or opens it again.
    Settle(String, bool),
    Approve,
    /// Something has to change first.
    Refuse,
    /// Another text for this line, which has this one now.
    Suggest(Place, String),
    /// Changes a remark that was not sent yet, or throws it away.
    Edit(u64),
    Discard(u64),
    /// Sends all of them, with a verdict.
    Finish,
}

/// Clones from this address, once the user has said where to.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct CloneFrom(pub SharedString);

/// Opens a repository in a tab, or goes to its tab.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct OpenPath(pub PathBuf);

/// Goes to tab number so many, from 1.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = rgit, no_json)]
pub struct GoToTab(pub usize);

gpui_kit::actions!(
    rgit,
    [
        OpenRepository,
        CloneRepository,
        NewRepository,
        ShowStart,
        /// The page with everything that waits for you.
        ShowMine,
        CloseTab,
        ReopenTab,
        /// Tells Git that the folder on the screen is safe, although somebody else owns it.
        TrustFolder,
        NextTab,
        PreviousTab,
        Refresh,
        Pull,
        /// Pushes the current branch to its upstream, or publishes it.
        Push,
        ForcePush,
        PushWithTags,
        /// Asks which branch goes where.
        PushOptions,
        /// Takes one version of the conflict on the screen.
        TakeOurs,
        TakeTheirs,
        TakeBoth,
        Undo,
        Redo,
        SelectNext,
        SelectPrevious,
        OpenSelected,
        NextChange,
        PreviousChange,
        /// Includes the selected file or lines in the next commit, or excludes them.
        ToggleFile,
        /// The same for the whole list.
        ToggleAllFiles,
        /// The selection of files grows or shrinks by a row.
        ExtendNext,
        ExtendPrevious,
        SelectAllFiles,
        CopySelection,
        Commit,
        CommitAndPush,
        NewBranchHere,
        NewTagHere,
        StashAll,
        AddRemote,
        ShowPalette,
        FindInHistory,
        /// A name, a file or text in all files of a commit.
        SearchNames,
        SearchFiles,
        SearchText,
        NextMode,
        PreviousMode,
        ToggleCase,
        ToggleWord,
        TogglePattern,
        GoToHead,
        GoToChanges,
        /// The author of the selected commit stands out, or nobody any more.
        HighlightAuthor,
        NextOfAuthor,
        PreviousOfAuthor,
        ToggleOverview,
        /// The four screens of a repository.
        ShowGit,
        ShowFiles,
        ShowSummary,
        ShowRuns,
        /// The stack of the current branch, or a way to begin one.
        ShowStack,
        /// Makes several commits out of the uncommitted changes.
        SplitChanges,
        /// The chosen changes go to the commit before or after theirs.
        MoveEarlier,
        MoveLater,
        /// The uncommitted files as they were some time ago.
        ShowSnapshots,
        /// The chosen branch goes one place up or down in its stack.
        FloorUp,
        FloorDown,
        /// These lead back to the graph, too.
        ToggleSummary,
        /// All files of the selected commit.
        ToggleExplorer,
        /// Opens and closes a folder there.
        UnfoldItem,
        FoldItem,
        NewerCommit,
        OlderCommit,
        ToggleSidebar,
        /// Opens the terminal, goes to it, or closes it when the keyboard is there already.
        ToggleTerminal,
        /// Goes on with the word in the terminal.
        CompleteCommand,
        /// Takes the grey rest of a command.
        AcceptSuggestion,
        StopCommand,
        ClearTerminal,
        ToggleLayers,
        ToggleSplit,
        /// Lines that differ only in spaces count as changes, or not.
        ToggleSpaces,
        ToggleTimeline,
        /// Uncommitted changes on a page of their own, or below the graph.
        ToggleSeparateChanges,
        /// Changed files in their folders, or one below the other.
        ToggleFolders,
        /// The file on the screen, at the marked line.
        OpenInEditor,
        /// To the definition of the word under the mouse. Ctrl and a click do the same.
        GoToDefinition,
        FindUsages,
        /// Back to where a definition was asked for, and forward again.
        GoBack,
        GoForward,
        /// The whole file as it was in the commit.
        ShowContent,
        ShowDiff,
        ShowBlame,
        ShowHistory,
        ShowLog,
        /// Commits that nothing leads to any more.
        FindLost,
        ShowSettings,
        ShowShortcuts,
        ShowAbout,
        /// Everything somebody needs to know about a problem, to look at and to copy.
        ReportProblem,
        CheckForUpdates,
        /// Puts the new version in place and starts it.
        RestartToUpdate,
        ConnectAccount,
        /// Opens the repository on the service that hosts it.
        OpenOnline,
        Dismiss,
        Quit,
    ]
);

pub const CONTEXT: &str = "Workspace";
/// Lists take single letters as shortcuts. Text fields never see this context.
pub const LIST: &str = "List";

pub fn init(cx: &mut App) {
    // Before the menus: they copy the shortcuts when they are created.
    let everywhere = Some(CONTEXT);
    // A letter typed into a field is a letter.
    let list = Some("List && !Input");
    cx.bind_keys([
        KeyBinding::new("ctrl-o", OpenRepository, everywhere),
        KeyBinding::new("ctrl-shift-o", CloneRepository, everywhere),
        KeyBinding::new("ctrl-alt-n", NewRepository, everywhere),
        KeyBinding::new("ctrl-t", ShowStart, everywhere),
        KeyBinding::new("ctrl-shift-a", ShowMine, everywhere),
        KeyBinding::new("ctrl-w", CloseTab, everywhere),
        KeyBinding::new("ctrl-shift-t", ReopenTab, everywhere),
        KeyBinding::new("ctrl-tab", NextTab, everywhere),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, everywhere),
        KeyBinding::new("f5", Refresh, everywhere),
        KeyBinding::new("ctrl-shift-r", Perform(Operation::Fetch), everywhere),
        KeyBinding::new("ctrl-shift-l", Pull, everywhere),
        KeyBinding::new("ctrl-shift-p", Push, everywhere),
        KeyBinding::new("ctrl-z", Undo, everywhere),
        KeyBinding::new("ctrl-shift-z", Redo, everywhere),
        KeyBinding::new("ctrl-y", Redo, everywhere),
        KeyBinding::new("ctrl-enter", Commit, everywhere),
        KeyBinding::new("ctrl-shift-enter", CommitAndPush, everywhere),
        KeyBinding::new("ctrl-b", NewBranchHere, everywhere),
        KeyBinding::new("ctrl-shift-s", StashAll, everywhere),
        KeyBinding::new("ctrl-k", ShowPalette, everywhere),
        KeyBinding::new("ctrl-f", FindInHistory, everywhere),
        KeyBinding::new("ctrl-1", GoToChanges, everywhere),
        KeyBinding::new("ctrl-0", GoToHead, everywhere),
        KeyBinding::new("ctrl-shift-g", ShowGit, everywhere),
        KeyBinding::new("ctrl-shift-e", ShowFiles, everywhere),
        KeyBinding::new("ctrl-shift-m", ShowSummary, everywhere),
        KeyBinding::new("ctrl-shift-u", ShowRuns, everywhere),
        KeyBinding::new("ctrl-shift-k", ShowStack, everywhere),
        KeyBinding::new("ctrl-shift-d", SplitChanges, everywhere),
        KeyBinding::new("down", SelectNext, Some("Split && !Input")),
        KeyBinding::new("up", SelectPrevious, Some("Split && !Input")),
        KeyBinding::new("ctrl-a", SelectAllFiles, Some("Split && !Input")),
        KeyBinding::new("alt-left", MoveEarlier, Some("Split && !Input")),
        KeyBinding::new("alt-right", MoveLater, Some("Split && !Input")),
        KeyBinding::new("down", SelectNext, Some("Stack")),
        KeyBinding::new("up", SelectPrevious, Some("Stack")),
        KeyBinding::new("alt-down", FloorDown, Some("Stack")),
        KeyBinding::new("alt-up", FloorUp, Some("Stack")),
        KeyBinding::new("enter", OpenSelected, Some("Stack")),
        KeyBinding::new("ctrl-alt-left", GoBack, everywhere),
        KeyBinding::new("ctrl-alt-right", GoForward, everywhere),
        KeyBinding::new("f12", GoToDefinition, everywhere),
        KeyBinding::new("alt-f7", FindUsages, everywhere),
        KeyBinding::new("down", SelectNext, Some("Choices")),
        KeyBinding::new("up", SelectPrevious, Some("Choices")),
        KeyBinding::new("enter", OpenSelected, Some("Choices")),
        KeyBinding::new("ctrl-,", ShowSettings, everywhere),
        KeyBinding::new("f1", ShowShortcuts, everywhere),
        KeyBinding::new("escape", Dismiss, everywhere),
        KeyBinding::new("down", SelectNext, list),
        KeyBinding::new("up", SelectPrevious, list),
        KeyBinding::new("j", NextChange, list),
        KeyBinding::new("k", PreviousChange, list),
        KeyBinding::new("space", ToggleFile, list),
        KeyBinding::new("shift-space", ToggleAllFiles, list),
        KeyBinding::new("shift-down", ExtendNext, list),
        KeyBinding::new("shift-up", ExtendPrevious, list),
        KeyBinding::new("ctrl-a", SelectAllFiles, list),
        KeyBinding::new("ctrl-c", CopySelection, list),
        KeyBinding::new("a", HighlightAuthor, list),
        KeyBinding::new("alt-down", NextOfAuthor, list),
        KeyBinding::new("alt-up", PreviousOfAuthor, list),
        KeyBinding::new("g", ToggleOverview, list),
        KeyBinding::new("m", ToggleSummary, list),
        KeyBinding::new("e", ToggleExplorer, list),
        KeyBinding::new("f", ShowContent, list),
        KeyBinding::new("e", ToggleExplorer, Some("Summary")),
        // The files are not on this page, so their keys must not reach them.
        KeyBinding::new("g", ToggleOverview, Some("Summary")),
        KeyBinding::new("m", ToggleSummary, Some("Summary")),
        KeyBinding::new("down", SelectNext, Some("Summary")),
        KeyBinding::new("down", SelectNext, Some("CommandHistory")),
        KeyBinding::new("up", SelectPrevious, Some("CommandHistory")),
        // Also while a command is searched for: one line of text has no use for them.
        KeyBinding::new("down", SelectNext, Some("CommandHistory > Input")),
        KeyBinding::new("up", SelectPrevious, Some("CommandHistory > Input")),
        KeyBinding::new("ctrl-h", ShowLog, everywhere),
        KeyBinding::new("ctrl-`", ToggleTerminal, everywhere),
        KeyBinding::new("up", SelectPrevious, Some("Terminal > Input")),
        KeyBinding::new("down", SelectNext, Some("Terminal > Input")),
        KeyBinding::new("tab", CompleteCommand, Some("Terminal > Input")),
        KeyBinding::new("right", AcceptSuggestion, Some("Terminal > Input")),
        KeyBinding::new("end", AcceptSuggestion, Some("Terminal > Input")),
        KeyBinding::new("ctrl-c", StopCommand, Some("Terminal > Input")),
        KeyBinding::new("ctrl-l", ClearTerminal, Some("Terminal > Input")),
        KeyBinding::new("escape", Dismiss, Some("Terminal > Input")),
        KeyBinding::new("up", SelectPrevious, Some("Summary")),
        KeyBinding::new("d", ShowDiff, list),
        KeyBinding::new("b", ShowBlame, list),
        KeyBinding::new("h", ShowHistory, list),
        KeyBinding::new("s", ToggleSplit, list),
        KeyBinding::new("w", ToggleSpaces, list),
        KeyBinding::new("t", ToggleFolders, list),
        KeyBinding::new("o", OpenInEditor, list),
        KeyBinding::new("right", UnfoldItem, list),
        KeyBinding::new("left", FoldItem, list),
        KeyBinding::new("1", TakeOurs, Some("Merge && !Input")),
        KeyBinding::new("2", TakeTheirs, Some("Merge && !Input")),
        KeyBinding::new("3", TakeBoth, Some("Merge && !Input")),
        KeyBinding::new("left", SelectNext, Some("Overview")),
        KeyBinding::new("right", SelectPrevious, Some("Overview")),
        KeyBinding::new("enter", OpenSelected, Some("Overview")),
    ]);
    // All files of a commit. Nothing can be staged there.
    let files = Some("Explorer && !Input");
    let found = Some("Explorer > Input");
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, files),
        KeyBinding::new("up", SelectPrevious, files),
        KeyBinding::new("right", UnfoldItem, files),
        KeyBinding::new("left", FoldItem, files),
        KeyBinding::new("enter", OpenSelected, files),
        KeyBinding::new("alt-up", NewerCommit, files),
        KeyBinding::new("alt-down", OlderCommit, files),
        KeyBinding::new("ctrl-c", CopySelection, files),
        KeyBinding::new("j", NextChange, files),
        KeyBinding::new("k", PreviousChange, files),
        KeyBinding::new("f", ShowContent, files),
        KeyBinding::new("d", ShowDiff, files),
        KeyBinding::new("b", ShowBlame, files),
        KeyBinding::new("h", ShowHistory, files),
        KeyBinding::new("s", ToggleSplit, files),
        KeyBinding::new("w", ToggleSpaces, files),
        KeyBinding::new("o", OpenInEditor, files),
        KeyBinding::new("e", ToggleExplorer, files),
        KeyBinding::new("g", ToggleOverview, files),
        KeyBinding::new("m", ToggleSummary, files),
        KeyBinding::new("down", SelectNext, found),
        KeyBinding::new("up", SelectPrevious, found),
        KeyBinding::new("enter", OpenSelected, found),
        KeyBinding::new("escape", Dismiss, found),
    ]);
    let runs = Some("Runs && !Input");
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, runs),
        KeyBinding::new("up", SelectPrevious, runs),
        KeyBinding::new("right", UnfoldItem, runs),
        KeyBinding::new("left", FoldItem, runs),
        KeyBinding::new("j", NextChange, runs),
        KeyBinding::new("k", PreviousChange, runs),
        KeyBinding::new("enter", OpenSelected, runs),
        KeyBinding::new("ctrl-c", CopySelection, runs),
        KeyBinding::new("escape", Dismiss, Some("Runs > Input")),
    ]);
    // The dialog is not inside the workspace.
    for place in [everywhere, Some("Search")] {
        cx.bind_keys([
            KeyBinding::new("ctrl-n", SearchNames, place),
            KeyBinding::new("ctrl-shift-n", SearchFiles, place),
            KeyBinding::new("ctrl-shift-f", SearchText, place),
        ]);
    }
    // Also while something is typed: one line of text has no use for them.
    let search = Some("Search > Input");
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, search),
        KeyBinding::new("up", SelectPrevious, search),
        KeyBinding::new("enter", OpenSelected, search),
        KeyBinding::new("tab", NextMode, search),
        KeyBinding::new("shift-tab", PreviousMode, search),
        KeyBinding::new("alt-enter", OpenInEditor, search),
        KeyBinding::new("alt-c", ToggleCase, search),
        KeyBinding::new("alt-w", ToggleWord, search),
        KeyBinding::new("alt-x", TogglePattern, search),
    ]);
    let lost = Some("Lost > Input");
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, lost),
        KeyBinding::new("up", SelectPrevious, lost),
        KeyBinding::new("enter", OpenSelected, lost),
    ]);
    let numbers = [
        "alt-1", "alt-2", "alt-3", "alt-4", "alt-5", "alt-6", "alt-7", "alt-8", "alt-9",
    ];
    let tabs = numbers.into_iter().zip(1..);
    cx.bind_keys(tabs.map(|(keys, ix)| KeyBinding::new(keys, GoToTab(ix), everywhere)));
    cx.on_action(|_: &Quit, cx| cx.quit());
    // The menu bar inside the window reads the first list, a system menu bar the second.
    let owned = menus().into_iter().map(Menu::owned).collect();
    GlobalState::global_mut(cx).set_app_menus(owned);
    cx.set_menus(menus());
}

/// What the list of shortcuts shows: a name, the action, and where its key works.
pub fn shortcuts() -> Vec<(&'static str, Box<dyn Action>, Option<&'static str>)> {
    let all = Some(CONTEXT);
    let list = Some(LIST);
    vec![
        ("Search or run a command", Box::new(ShowPalette), all),
        ("Commit", Box::new(Commit), all),
        ("Commit and push", Box::new(CommitAndPush), all),
        ("Undo", Box::new(Undo), all),
        ("Redo", Box::new(Redo), all),
        ("Fetch", Box::new(Perform(Operation::Fetch)), all),
        ("Pull", Box::new(Pull), all),
        ("Push", Box::new(Push), all),
        ("New branch", Box::new(NewBranchHere), all),
        (
            "Conflict: use our version",
            Box::new(TakeOurs),
            Some("Merge"),
        ),
        (
            "Conflict: use their version",
            Box::new(TakeTheirs),
            Some("Merge"),
        ),
        ("Conflict: use both", Box::new(TakeBoth), Some("Merge")),
        ("Stash changes", Box::new(StashAll), all),
        ("Find in history", Box::new(FindInHistory), all),
        ("Go to a class or function", Box::new(SearchNames), all),
        ("Go to a file", Box::new(SearchFiles), all),
        ("Search text in all files", Box::new(SearchText), all),
        ("Uncommitted changes", Box::new(GoToChanges), all),
        ("Current branch", Box::new(GoToHead), all),
        ("Highlight the author", Box::new(HighlightAuthor), list),
        ("Next commit of the author", Box::new(NextOfAuthor), list),
        (
            "Previous commit of the author",
            Box::new(PreviousOfAuthor),
            list,
        ),
        ("Git", Box::new(ShowGit), all),
        ("Files", Box::new(ShowFiles), all),
        ("Pipelines", Box::new(ShowRuns), all),
        ("Summary", Box::new(ShowSummary), all),
        ("Stack of branches", Box::new(ShowStack), all),
        ("Stack: branch up", Box::new(FloorUp), Some("Stack")),
        ("Stack: branch down", Box::new(FloorDown), Some("Stack")),
        ("Split changes into commits", Box::new(SplitChanges), all),
        (
            "Split: to the commit before",
            Box::new(MoveEarlier),
            Some("Split"),
        ),
        (
            "Split: to the next commit",
            Box::new(MoveLater),
            Some("Split"),
        ),
        ("Overview", Box::new(ToggleOverview), list),
        ("Summary and back", Box::new(ToggleSummary), list),
        ("Files and back", Box::new(ToggleExplorer), list),
        ("The whole file", Box::new(ShowContent), list),
        (
            "All files: newer commit",
            Box::new(NewerCommit),
            Some("Explorer"),
        ),
        (
            "All files: older commit",
            Box::new(OlderCommit),
            Some("Explorer"),
        ),
        ("Go to the definition", Box::new(GoToDefinition), all),
        ("Find usages", Box::new(FindUsages), all),
        ("Back", Box::new(GoBack), all),
        ("Forward", Box::new(GoForward), all),
        ("Stage or unstage files", Box::new(ToggleFile), list),
        ("Stage or unstage all", Box::new(ToggleAllFiles), list),
        ("Select more files", Box::new(ExtendNext), list),
        ("Select all files", Box::new(SelectAllFiles), list),
        ("Next change", Box::new(NextChange), list),
        ("Previous change", Box::new(PreviousChange), list),
        ("Changes of a file", Box::new(ShowDiff), list),
        ("Blame", Box::new(ShowBlame), list),
        ("File history", Box::new(ShowHistory), list),
        ("One or two columns", Box::new(ToggleSplit), list),
        ("Changes of spaces", Box::new(ToggleSpaces), list),
        ("Changed files in folders", Box::new(ToggleFolders), list),
        ("Open in the editor", Box::new(OpenInEditor), list),
        ("Close the folder", Box::new(FoldItem), list),
        ("Open the folder", Box::new(UnfoldItem), list),
        ("Open repository", Box::new(OpenRepository), all),
        ("Mine: what waits for you", Box::new(ShowMine), all),
        ("New tab", Box::new(ShowStart), all),
        ("Close tab", Box::new(CloseTab), all),
        ("Next tab", Box::new(NextTab), all),
        ("Terminal", Box::new(ToggleTerminal), all),
        ("Command history", Box::new(ShowLog), all),
        ("Settings", Box::new(ShowSettings), all),
    ]
}

fn menus() -> [Menu; 7] {
    let line = MenuItem::separator;
    [
        Menu::new("File").items([
            MenuItem::action("Open Repository…", OpenRepository),
            MenuItem::action("Clone Repository…", CloneRepository),
            MenuItem::action("New Repository…", NewRepository),
            line(),
            MenuItem::action("New Tab", ShowStart),
            MenuItem::action("Close Tab", CloseTab),
            MenuItem::action("Reopen Closed Tab", ReopenTab),
            line(),
            MenuItem::action("Connect Account…", ConnectAccount),
            MenuItem::action("Settings…", ShowSettings),
            line(),
            MenuItem::action("Quit", Quit),
        ]),
        Menu::new("Edit").items([
            MenuItem::action("Undo", Undo),
            MenuItem::action("Redo", Redo),
            line(),
            MenuItem::action("Find in History", FindInHistory),
            MenuItem::action("Go to Class or Function…", SearchNames),
            MenuItem::action("Go to File…", SearchFiles),
            MenuItem::action("Search in All Files…", SearchText),
            MenuItem::action("Search or Run a Command…", ShowPalette),
        ]),
        Menu::new("View").items([
            MenuItem::action("Git", ShowGit),
            MenuItem::action("Files", ShowFiles),
            MenuItem::action("Pipelines", ShowRuns),
            MenuItem::action("Summary", ShowSummary),
            MenuItem::action("Mine, in All Projects", ShowMine),
            line(),
            MenuItem::action("Overview", ToggleOverview),
            MenuItem::action("Terminal", ToggleTerminal),
            MenuItem::action("Branches Panel", ToggleSidebar),
            MenuItem::action("File Layers", ToggleLayers),
            MenuItem::action("Time Machine", ToggleTimeline),
            MenuItem::action("Diff in Two Columns", ToggleSplit),
            MenuItem::action("Hide or Show Changes of Spaces", ToggleSpaces),
            MenuItem::action("Local Changes on Their Own Page", ToggleSeparateChanges),
            MenuItem::action("Changed Files in Folders", ToggleFolders),
            line(),
            MenuItem::action("Show Whole File", ShowContent),
            MenuItem::action("Show Changes", ShowDiff),
            MenuItem::action("Show Blame", ShowBlame),
            MenuItem::action("Show File History", ShowHistory),
            MenuItem::action("Open in Editor", OpenInEditor),
            line(),
            MenuItem::action("Highlight the Author", HighlightAuthor),
            line(),
            MenuItem::action("Back", GoBack),
            MenuItem::action("Forward", GoForward),
            MenuItem::action("Go to Uncommitted Changes", GoToChanges),
            MenuItem::action("Go to Current Branch", GoToHead),
        ]),
        Menu::new("Repository").items([
            MenuItem::action("Fetch", Perform(Operation::Fetch)),
            MenuItem::action("Pull", Pull),
            MenuItem::action("Push", Push),
            MenuItem::action("Push with All Tags", PushWithTags),
            MenuItem::action("Force Push…", ForcePush),
            MenuItem::action("Push To…", PushOptions),
            line(),
            MenuItem::action("Stash Changes…", StashAll),
            MenuItem::action("Add Remote…", AddRemote),
            MenuItem::action("Earlier Versions of Local Changes…", ShowSnapshots),
            MenuItem::action("Find Lost Commits…", FindLost),
            MenuItem::action("Open in Browser", OpenOnline),
            line(),
            MenuItem::action(
                "Update Submodules",
                Perform(Operation::UpdateModules { paths: Vec::new() }),
            ),
            MenuItem::action("Download Large Files (LFS)", Perform(Operation::PullLarge)),
            line(),
            MenuItem::action("Command History", ShowLog),
            MenuItem::action("Refresh", Refresh),
        ]),
        Menu::new("Branch").items([
            MenuItem::action("New Branch…", NewBranchHere),
            MenuItem::action("New Tag…", NewTagHere),
            line(),
            MenuItem::action("Stack of the Current Branch", ShowStack),
        ]),
        Menu::new("Commit").items([
            MenuItem::action("Commit", Commit),
            MenuItem::action("Commit and Push", CommitAndPush),
            MenuItem::action("Split Changes into Commits…", SplitChanges),
            line(),
            MenuItem::action("Find What Broke It…", Ask(Question::Bisect)),
        ]),
        Menu::new("Help").items([
            MenuItem::action("Keyboard Shortcuts", ShowShortcuts),
            MenuItem::action("Check for Updates…", CheckForUpdates),
            MenuItem::action("Report a Problem…", ReportProblem),
            line(),
            MenuItem::action("About RGit", ShowAbout),
        ]),
    ]
}
