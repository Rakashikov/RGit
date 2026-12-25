use gix::ObjectId;

use crate::{
    Choice, Error, GitCommand, Link, Moving, On, Portion, Result, Seen, Sending, Side, Suggestion,
    Verdict, split::commit,
};

/// A change the user can ask for, as plain data.
///
/// This is the only list of what RGit can do to a repository. Menus, shortcuts and drag and drop
/// all produce one of these values, and everything else is derived from it: the command, its
/// title, what it would destroy and how to take it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Switch {
        branch: String,
    },
    /// Creates a local branch that follows a remote one, like `origin/topic`, and switches to it.
    Track {
        remote_branch: String,
    },
    Checkout {
        commit: ObjectId,
    },
    CreateBranch {
        name: String,
        at: ObjectId,
        switch: bool,
    },
    RenameBranch {
        from: String,
        to: String,
    },
    DeleteBranch {
        name: String,
    },
    CreateTag {
        name: String,
        at: ObjectId,
        /// Makes it an annotated tag.
        message: Option<String>,
    },
    DeleteTag {
        name: String,
    },
    /// The whole change of these files goes into the next commit.
    Stage {
        paths: Vec<String>,
    },
    Unstage {
        paths: Vec<String>,
    },
    /// Single lines go into the next commit or leave it.
    StageLines(StageLines),
    /// Back to the last commit. New files are deleted.
    Discard {
        paths: Vec<String>,
    },
    /// Lines for the `.gitignore` at the root.
    Ignore {
        patterns: Vec<String>,
    },
    /// Files like these go into Git LFS from now on.
    TrackLarge {
        pattern: String,
        /// Exactly the file with this path, whatever letters are in it.
        is_file: bool,
    },
    /// Downloads the files that Git LFS keeps for this commit.
    PullLarge,
    /// Brings submodules to the commits they should be at. All of them without a path.
    UpdateModules {
        paths: Vec<String>,
    },
    /// Looks for the commit between these two that has broken something.
    StartBisect {
        working: ObjectId,
        broken: ObjectId,
    },
    Judge {
        commit: ObjectId,
        verdict: Verdict,
    },
    /// Back to where the search was begun.
    EndBisect,
    /// One file as it was in `commit`.
    RestoreFile {
        path: String,
        commit: ObjectId,
    },
    /// These files as they were in a copy of the uncommitted work. What is staged stays staged.
    BringBack {
        paths: Vec<String>,
        tree: ObjectId,
    },
    /// Puts a change that somebody has proposed into the file.
    Suggest(Suggestion),
    /// Several commits out of what is not committed, from the first to the last one.
    Split {
        portions: Vec<Portion>,
    },
    Commit {
        message: String,
        amend: bool,
        /// Includes everything that has changed, also what is not staged.
        all: bool,
    },
    Merge {
        branch: String,
    },
    Rebase {
        onto: String,
    },
    /// Rewrites the commits after `base`, or all of them.
    Rearrange {
        base: Option<ObjectId>,
        plan: Vec<Planned>,
    },
    /// Creates a branch on top of `on`, as a part of the same stack, and switches to it.
    StackBranch {
        name: String,
        on: String,
        at: ObjectId,
        /// What `on` stands on, when it was not a part of a stack yet.
        links: Vec<Link>,
    },
    /// Says which branches stand on which. No commit changes.
    Link {
        links: Vec<Link>,
    },
    /// Moves branches of a stack onto the newest version of what is below them.
    Restack {
        onto: ObjectId,
        /// From the bottom to the top.
        floors: Vec<Moving>,
        /// The new order, which counts from the moment the branches have moved.
        links: Vec<Link>,
    },
    /// Removes branches of a stack that are merged, and takes over what the server has made of the
    /// others.
    Tidy {
        gone: Vec<String>,
        /// Where to go when the current branch is one of them.
        switch_to: Option<String>,
        links: Vec<Link>,
        floors: Vec<Moving>,
    },
    /// Sends several branches at once: all of them arrive, or none.
    SendStack {
        remote: String,
        branches: Vec<Sending>,
    },
    /// Makes changes a part of an earlier commit of the current branch.
    AddTo {
        commit: ObjectId,
        /// The parent of `commit`, if it has one.
        base: Option<ObjectId>,
        /// These files, staged or not. `None` for what is staged.
        paths: Option<Vec<String>>,
    },
    CherryPick {
        commit: ObjectId,
        /// Merges need a side to compare with. It is always the first parent.
        is_merge: bool,
    },
    Revert {
        commit: ObjectId,
        is_merge: bool,
    },
    Reset {
        to: ObjectId,
        mode: ResetMode,
    },
    /// Takes one version of a file in conflict.
    TakeSide {
        path: String,
        side: Side,
        /// This side has deleted the file.
        is_deleted: bool,
    },
    /// Settles the conflicts of one file, one by one.
    Settle {
        path: String,
        seen: Seen,
        choices: Vec<Choice>,
    },
    /// Brings the conflicts of a resolved file back, as long as the merge goes on.
    Reopen {
        path: String,
    },
    Continue(Progress),
    Skip(Progress),
    Abort(Progress),
    Stash {
        message: String,
    },
    ApplyStash {
        index: usize,
        id: ObjectId,
        /// Removes it from the list when everything went well.
        drop: bool,
    },
    DropStash {
        index: usize,
        id: ObjectId,
    },
    /// Puts a stash that was deleted back on the list.
    StoreStash {
        id: ObjectId,
        message: String,
    },
    Fetch,
    Pull {
        rebase: bool,
    },
    Push {
        remote: String,
        branch: String,
        /// Its name on the server. Nearly always the same.
        to: String,
        force: bool,
        /// Also every tag the server does not have.
        tags: bool,
    },
    PushTag {
        remote: String,
        name: String,
    },
    DeleteRemoteBranch {
        remote: String,
        branch: String,
    },
    /// A second folder for the same repository, on another branch.
    AddWorktree {
        path: String,
        branch: String,
        from: WorktreeFrom,
    },
    /// Deletes the folder. The branch stays.
    RemoveWorktree {
        path: String,
    },
    AddRemote {
        name: String,
        url: String,
    },
    RemoveRemote {
        name: String,
    },
    /// Commits made in this repository carry this name and address from now on.
    SetAuthor {
        name: String,
        email: String,
    },
    /// As everywhere on this computer again. Says which of the two this repository has of its own.
    UnsetAuthor {
        name: bool,
        email: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageLines {
    pub path: String,
    /// The old path of a renamed file: its lines are compared with that one.
    pub from: Option<String>,
    pub include: bool,
    /// Line numbers in the file on disk.
    pub added: Vec<u32>,
    /// Line numbers in the last commit.
    pub removed: Vec<u32>,
    /// [`crate::FileDiff::seen`] of the picture these numbers come from.
    pub seen: u64,
}

/// One commit of a rearranged branch, in the order from old to new.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub commit: ObjectId,
    pub action: PlannedAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlannedAction {
    Keep,
    Reword(String),
    /// Becomes a part of the commit before it, with both messages.
    Squash,
    /// Becomes a part of the commit before it. Its message is dropped.
    Fixup,
    Drop,
}

/// Where the branch of a new worktree comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreeFrom {
    /// It is there already.
    Existing,
    /// It is new, and begins here.
    New(ObjectId),
    /// It is new, and follows this one, like `origin/topic`.
    Remote(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetMode {
    /// Keep all changes staged.
    Soft,
    /// Keep all changes, not staged.
    Mixed,
    /// Throw the changes away.
    Hard,
}

/// Something Git has begun and not finished, because it waits for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Progress {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl Progress {
    pub fn title(self) -> &'static str {
        match self {
            Self::Merge => "Merge",
            Self::Rebase => "Rebase",
            Self::CherryPick => "Cherry-pick",
            Self::Revert => "Revert",
        }
    }

    fn command(self, how: &str) -> GitCommand {
        let name = match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        };
        GitCommand::new([name, how])
    }
}

/// Where [`crate::Repo::perform`] leaves the plan for `git rebase --interactive`, in the Git
/// directory. Git runs the editor through a shell, so nothing from the repository is in there.
pub(crate) const PLAN: &str = "rgit/plan";
const TAKE_PLAN: &str = r#"sequence.editor=cp "$(git rev-parse --git-path rgit/plan)""#;

impl Operation {
    /// A plain push to the branch of the same name.
    pub fn push(remote: impl Into<String>, branch: impl Into<String>) -> Self {
        let branch = branch.into();
        Self::Push {
            remote: remote.into(),
            to: branch.clone(),
            branch,
            force: false,
            tags: false,
        }
    }

    /// What the user reads in menus, in the journal and on the undo button.
    pub fn title(&self) -> String {
        let short = |id: &ObjectId| id.to_hex_with_len(7).to_string();
        let files = |paths: &[String]| match paths {
            [path] => path.rsplit('/').next().unwrap_or(path).to_owned(),
            paths => format!("{} files", paths.len()),
        };
        match self {
            Self::Switch { branch } => format!("Switch to {branch}"),
            Self::Track { remote_branch } => format!("Check out {remote_branch}"),
            Self::Checkout { commit } => format!("Check out {}", short(commit)),
            Self::CreateBranch { name, .. } => format!("Create {name}"),
            Self::RenameBranch { from, to } => format!("Rename {from} to {to}"),
            Self::DeleteBranch { name } => format!("Delete {name}"),
            Self::CreateTag { name, .. } => format!("Create tag {name}"),
            Self::DeleteTag { name } => format!("Delete tag {name}"),
            Self::Stage { paths } => format!("Include {}", files(paths)),
            Self::Unstage { paths } => format!("Exclude {}", files(paths)),
            Self::StageLines(lines) => {
                let verb = if lines.include { "Include" } else { "Exclude" };
                match lines.added.len() + lines.removed.len() {
                    1 => format!("{verb} 1 line"),
                    count => format!("{verb} {count} lines"),
                }
            }
            Self::Discard { paths } => format!("Discard {}", files(paths)),
            Self::Ignore { patterns } => match &patterns[..] {
                [pattern] => format!("Ignore {}", pattern.trim_start_matches('/')),
                patterns => format!("Ignore {} patterns", patterns.len()),
            },
            Self::TrackLarge { pattern, .. } => format!("Keep {pattern} in Git LFS"),
            Self::PullLarge => "Download large files".into(),
            Self::UpdateModules { paths } => match &paths[..] {
                [path] => format!("Update {path}"),
                _ => "Update submodules".into(),
            },
            Self::StartBisect { .. } => "Start bisect".into(),
            Self::Judge { commit, verdict } => match verdict {
                Verdict::Working => format!("Mark {} as working", short(commit)),
                Verdict::Broken => format!("Mark {} as broken", short(commit)),
                Verdict::Unknown => format!("Skip {}", short(commit)),
            },
            Self::EndBisect => "End bisect".into(),
            Self::RestoreFile { path, commit } => {
                let name = files(std::slice::from_ref(path));
                format!("Restore {name} from {}", short(commit))
            }
            Self::BringBack { paths, .. } => format!("Bring back {}", files(paths)),
            Self::Suggest(wanted) => {
                let path = std::slice::from_ref(&wanted.path);
                format!("Apply suggestion to {}", files(path))
            }
            Self::Split { portions } => match portions.len() {
                1 => "Commit".into(),
                count => format!("Make {count} commits"),
            },
            Self::Commit { amend: false, .. } => "Commit".into(),
            Self::Commit { amend: true, .. } => "Amend commit".into(),
            Self::Merge { branch } => format!("Merge {branch}"),
            Self::Rebase { onto } => format!("Rebase onto {onto}"),
            Self::Rearrange { .. } => "Rearrange commits".into(),
            Self::StackBranch { name, on, .. } => format!("Create {name} on {on}"),
            Self::Link { links } => match links.as_slice() {
                [Link { branch, on: None }, ..] => format!("Take {branch} out of its stack"),
                [
                    Link {
                        branch,
                        on: Some(on),
                    },
                ] => format!("Put {branch} on {}", on.parent),
                links => format!("Stack {} branches", links.len()),
            },
            Self::Restack { floors, .. } => match floors.as_slice() {
                [floor] => format!("Restack {}", floor.branch),
                floors => format!("Restack {} branches", floors.len()),
            },
            Self::Tidy { gone, floors, .. } => match (gone.as_slice(), floors.as_slice()) {
                ([], [floor]) => format!("Take over {} from the server", floor.branch),
                ([], floors) => format!("Take over {} branches from the server", floors.len()),
                ([one], _) => format!("Tidy up after {one}"),
                (gone, _) => format!("Tidy up after {} branches", gone.len()),
            },
            Self::SendStack { branches, .. } => match branches.as_slice() {
                [one] => format!("Push {}", one.branch),
                all => format!("Push {} branches", all.len()),
            },
            Self::AddTo { commit, .. } => format!("Add to {}", short(commit)),
            Self::CherryPick { commit, .. } => format!("Cherry-pick {}", short(commit)),
            Self::Revert { commit, .. } => format!("Revert {}", short(commit)),
            Self::Reset { to, .. } => format!("Reset to {}", short(to)),
            Self::TakeSide { path, .. } | Self::Settle { path, .. } => {
                format!("Resolve {}", files(std::slice::from_ref(path)))
            }
            Self::Reopen { path } => {
                format!("Start {} over", files(std::slice::from_ref(path)))
            }
            Self::Continue(progress) => format!("Continue {}", progress.title().to_lowercase()),
            Self::Skip(_) => "Skip commit".into(),
            Self::Abort(progress) => format!("Abort {}", progress.title().to_lowercase()),
            Self::Stash { .. } => "Stash changes".into(),
            Self::ApplyStash { drop: false, .. } => "Apply stash".into(),
            Self::ApplyStash { drop: true, .. } => "Pop stash".into(),
            Self::DropStash { .. } => "Delete stash".into(),
            Self::StoreStash { .. } => "Bring back stash".into(),
            Self::Fetch => "Fetch".into(),
            Self::Pull { .. } => "Pull".into(),
            Self::Push {
                branch, to, force, ..
            } => {
                let verb = if *force { "Force push" } else { "Push" };
                if branch == to {
                    format!("{verb} {branch}")
                } else {
                    format!("{verb} {branch} to {to}")
                }
            }
            Self::PushTag { name, .. } => format!("Push tag {name}"),
            Self::DeleteRemoteBranch { remote, branch } => format!("Delete {remote}/{branch}"),
            Self::AddWorktree { branch, .. } => format!("Add worktree for {branch}"),
            Self::RemoveWorktree { path } => {
                let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                format!("Remove worktree {name}")
            }
            Self::AddRemote { name, .. } => format!("Add remote {name}"),
            Self::RemoveRemote { name } => format!("Remove remote {name}"),
            Self::SetAuthor { name, .. } => format!("Commit as {name}"),
            Self::UnsetAuthor { .. } => "Commit under the usual name".into(),
        }
    }

    /// What runs, as it would be typed. For the command history.
    pub fn describe(&self) -> String {
        if let Self::Ignore { patterns } = self {
            return format!("# {} in .gitignore", patterns.join(", "));
        }
        if let Self::Suggest(wanted) = self {
            return format!("# line {} of {}", wanted.first, wanted.path);
        }
        match self.commands() {
            Ok(commands) => {
                let commands: Vec<_> = commands.iter().map(ToString::to_string).collect();
                commands.join(" && ")
            }
            Err(error) => error.to_string(),
        }
    }

    pub fn commands(&self) -> Result<Vec<GitCommand>> {
        let command = match self {
            Self::Switch { branch } => GitCommand::new(["switch", "--no-guess", name(branch)?]),
            Self::Track { remote_branch } => {
                let (_, local) = remote_branch
                    .split_once('/')
                    .ok_or_else(|| Error::UnsafeName(remote_branch.clone()))?;
                GitCommand::new([
                    "switch",
                    "-c",
                    name(local)?,
                    "--track",
                    name(remote_branch)?,
                ])
            }
            Self::Checkout { commit } => {
                GitCommand::new(["switch", "--detach"]).arg(commit.to_string())
            }
            Self::CreateBranch {
                name: branch,
                at,
                switch,
            } => {
                let command = if *switch {
                    GitCommand::new(["switch", "--no-track", "-c", name(branch)?])
                } else {
                    GitCommand::new(["branch", "--no-track", name(branch)?])
                };
                command.arg(at.to_string())
            }
            Self::RenameBranch { from, to } => {
                GitCommand::new(["branch", "-m", name(from)?, name(to)?])
            }
            // `-D`: whether commits get lost was already asked through `Repo::risks`.
            Self::DeleteBranch { name: branch } => GitCommand::new(["branch", "-D", name(branch)?]),
            Self::CreateTag {
                name: tag,
                at,
                message,
            } => {
                let command = GitCommand::new(["tag"]);
                let command = match message {
                    Some(message) => command.args(["--annotate", "--file=-"]).input(&**message),
                    None => command,
                };
                command.arg(name(tag)?).arg(at.to_string())
            }
            Self::DeleteTag { name: tag } => GitCommand::new(["tag", "-d", name(tag)?]),
            Self::Stage { paths } => GitCommand::literal(["add", "--all"]).paths(paths),
            Self::Unstage { paths } => GitCommand::literal(["reset", "--quiet"]).paths(paths),
            Self::StageLines(lines) => {
                GitCommand::literal(["update-index", "--cacheinfo", &lines.path])
            }
            Self::Discard { paths } => {
                return Ok(vec![
                    // First into the index: this way `restore` also removes files Git did not
                    // know, and their content stays in the repository for the undo.
                    GitCommand::literal(["add", "--all"]).paths(paths),
                    restore("HEAD", paths),
                ]);
            }
            // Git has no command for it.
            Self::Ignore { .. } => return Ok(Vec::new()),
            Self::TrackLarge { pattern, is_file } => {
                let command = GitCommand::new(["lfs", "track"]);
                let command = if *is_file {
                    command.arg("--filename")
                } else {
                    command
                };
                command.arg("--").arg(pattern)
            }
            Self::PullLarge => GitCommand::new(["lfs", "pull"]),
            Self::UpdateModules { paths } => {
                GitCommand::literal(["submodule", "update", "--init", "--recursive", "--"])
                    .args(paths.iter().cloned())
            }
            Self::StartBisect { working, broken } => {
                GitCommand::new(["bisect", "start"]).args([broken.to_string(), working.to_string()])
            }
            Self::Judge { commit, verdict } => {
                let word = match verdict {
                    Verdict::Working => "good",
                    Verdict::Broken => "bad",
                    Verdict::Unknown => "skip",
                };
                GitCommand::new(["bisect", word]).arg(commit.to_string())
            }
            Self::EndBisect => GitCommand::new(["bisect", "reset"]),
            Self::RestoreFile { path, commit } => {
                restore(&commit.to_string(), std::slice::from_ref(path))
            }
            Self::BringBack { paths, tree } => {
                GitCommand::literal(["restore", "--worktree", &format!("--source={tree}")])
                    .paths(paths)
            }
            // Git has no command for it.
            Self::Suggest(_) => return Ok(Vec::new()),
            Self::Split { portions } => {
                let commits = portions.iter().map(|portion| commit(&portion.message));
                return Ok(commits.collect());
            }
            Self::Commit {
                message,
                amend,
                all,
            } => {
                let command = GitCommand::new(["commit", "--file=-"]).input(&**message);
                let command = if *amend {
                    command.arg("--amend")
                } else {
                    command
                };
                if *all {
                    return Ok(vec![GitCommand::new(["add", "--all"]), command]);
                }
                command
            }
            Self::Merge { branch } => GitCommand::new(["merge", "--no-edit", name(branch)?]),
            Self::Rebase { onto } => GitCommand::new(["rebase", "--autostash", name(onto)?]),
            Self::Rearrange { base, .. } => by_plan(*base),
            Self::StackBranch {
                name: branch,
                on,
                at,
                links,
            } => {
                let link = Link {
                    branch: name(branch)?.to_owned(),
                    on: Some(On {
                        parent: name(on)?.to_owned(),
                        base: *at,
                    }),
                };
                let create = GitCommand::new(["switch", "--no-track", "-c", branch]);
                let mut commands = vec![create.arg(at.to_string())];
                commands.extend(links.iter().chain([&link]).flat_map(Link::commands));
                return Ok(commands);
            }
            Self::Tidy {
                gone,
                switch_to,
                links,
                floors,
            } => {
                let mut commands = Vec::new();
                if let Some(branch) = switch_to {
                    commands.push(GitCommand::new(["switch", name(branch)?]));
                }
                commands.extend(links.iter().flat_map(Link::commands));
                if !gone.is_empty() {
                    commands.push(GitCommand::new(["branch", "-D", "--"]).args(gone));
                }
                // Last, because it can stop.
                if let Some(from) = floors.first().and_then(|floor| floor.from) {
                    commands.push(restack(from));
                }
                return Ok(commands);
            }
            Self::Link { links } => return Ok(links.iter().flat_map(Link::commands).collect()),
            Self::Restack { onto, .. } => restack(*onto),
            Self::SendStack { remote, branches } => {
                let command =
                    GitCommand::new(["push", "--porcelain", "--atomic", "--set-upstream"]);
                let command = command.args(branches.iter().map(|one| {
                    // Exactly what the user has seen, not what was fetched meanwhile.
                    let there = one.replaces.map(|id| id.to_string()).unwrap_or_default();
                    format!("--force-with-lease=refs/heads/{}:{there}", one.branch)
                }));
                let mut command = command.arg(name(remote)?);
                for one in branches {
                    let branch = name(&one.branch)?;
                    command = command.arg(format!("refs/heads/{branch}:refs/heads/{branch}"));
                }
                command
            }
            Self::AddTo {
                commit,
                base,
                paths,
            } => {
                let fixup = format!("--fixup={commit}");
                let mut commands = match paths {
                    Some(paths) => vec![
                        GitCommand::literal(["add", "--all"]).paths(paths),
                        GitCommand::literal(["commit", "--quiet", "--only", &fixup]).paths(paths),
                    ],
                    None => vec![GitCommand::new(["commit", "--quiet", &fixup])],
                };
                commands.push(by_plan(*base));
                return Ok(commands);
            }
            Self::CherryPick { commit, is_merge } => {
                let command = GitCommand::new(["cherry-pick"]);
                first_parent(command, *is_merge).arg(commit.to_string())
            }
            Self::Revert { commit, is_merge } => {
                let command = GitCommand::new(["revert", "--no-edit"]);
                first_parent(command, *is_merge).arg(commit.to_string())
            }
            Self::Reset { to, mode } => {
                let mode = match mode {
                    ResetMode::Soft => "--soft",
                    ResetMode::Mixed => "--mixed",
                    ResetMode::Hard => "--hard",
                };
                GitCommand::new(["reset", "--quiet", mode]).arg(to.to_string())
            }
            Self::TakeSide {
                path,
                is_deleted: true,
                ..
            } => GitCommand::literal(["rm", "--quiet", "--force", "--"]).arg(path),
            Self::TakeSide { path, side, .. } => {
                let side = match side {
                    Side::Ours => "--ours",
                    Side::Theirs => "--theirs",
                };
                return Ok(vec![
                    GitCommand::literal(["checkout", side, "--"]).arg(path),
                    GitCommand::literal(["add", "--"]).arg(path),
                ]);
            }
            Self::Settle { path, .. } => GitCommand::literal(["add", "--"]).arg(path),
            Self::Reopen { path } => GitCommand::literal(["checkout", "--merge", "--"]).arg(path),
            Self::Continue(progress) => progress.command("--continue"),
            Self::Skip(progress) => progress.command("--skip"),
            Self::Abort(progress) => progress.command("--abort"),
            Self::Stash { message } => {
                let command = GitCommand::new(["stash", "push", "--include-untracked"]);
                if message.is_empty() {
                    command
                } else {
                    command.arg(format!("--message={message}"))
                }
            }
            // With `--index` it is staged again exactly as it was.
            Self::ApplyStash { index, drop, .. } => apply_stash(*index, *drop, &["--index"]),
            Self::DropStash { index, .. } => {
                GitCommand::new(["stash", "drop"]).arg(format!("stash@{{{index}}}"))
            }
            Self::StoreStash { id, message } => GitCommand::new(["stash", "store"])
                .arg(format!("--message={message}"))
                .arg(id.to_string()),
            Self::Fetch => GitCommand::new(["fetch", "--all", "--prune"]),
            Self::Pull { rebase } => {
                let how = if *rebase { "--rebase" } else { "--no-rebase" };
                GitCommand::new(["pull", "--no-edit", "--autostash", how])
            }
            Self::Push {
                remote,
                branch,
                to,
                force,
                tags,
            } => {
                let command = GitCommand::new(["push", "--porcelain", "--set-upstream"]);
                // The lease refuses to overwrite commits that were never fetched, so never seen.
                let command = if *force {
                    command.arg("--force-with-lease")
                } else {
                    command
                };
                let branch = if branch == to {
                    name(branch)?.to_owned()
                } else {
                    format!("{}:refs/heads/{}", name(branch)?, name(to)?)
                };
                let mut commands = vec![command.arg(name(remote)?).arg(branch)];
                if *tags {
                    // On its own: a tag is never forced, whatever happens to the branch.
                    commands.push(GitCommand::new([
                        "push",
                        "--porcelain",
                        "--tags",
                        name(remote)?,
                    ]));
                }
                return Ok(commands);
            }
            Self::PushTag { remote, name: tag } => {
                GitCommand::new(["push", "--porcelain", name(remote)?])
                    .arg(format!("refs/tags/{tag}"))
            }
            Self::DeleteRemoteBranch { remote, branch } => GitCommand::new([
                "push",
                "--porcelain",
                "--delete",
                name(remote)?,
                name(branch)?,
            ]),
            Self::AddWorktree { path, branch, from } => {
                let command = GitCommand::new(["worktree", "add"]);
                match from {
                    WorktreeFrom::Existing => command.arg(name(path)?).arg(name(branch)?),
                    WorktreeFrom::New(at) => command
                        .args(["--no-track", "-b", name(branch)?, name(path)?])
                        .arg(at.to_string()),
                    WorktreeFrom::Remote(remote) => {
                        command.args(["--track", "-b", name(branch)?, name(path)?, name(remote)?])
                    }
                }
            }
            // What is not committed there was already asked about through `Repo::risks`.
            Self::RemoveWorktree { path } => {
                GitCommand::new(["worktree", "remove", "--force", name(path)?])
            }
            Self::AddRemote { name: remote, url } => {
                GitCommand::new(["remote", "add", "-f", name(remote)?, name(url)?])
            }
            Self::RemoveRemote { name: remote } => {
                GitCommand::new(["remote", "remove", name(remote)?])
            }
            Self::SetAuthor {
                name: author,
                email,
            } => {
                // There may be more than one line of it.
                let set = |key, value| {
                    GitCommand::new(["config", "--local", "--replace-all", key, value])
                };
                return Ok(vec![
                    set("user.name", name(author)?),
                    set("user.email", name(email)?),
                ]);
            }
            Self::UnsetAuthor {
                name: has_name,
                email,
            } => {
                let keys = [("user.name", has_name), ("user.email", email)];
                let keys = keys.into_iter().filter(|(_, is_there)| **is_there);
                let unset = |(key, _)| GitCommand::new(["config", "--local", "--unset-all", key]);
                return Ok(keys.map(unset).collect());
            }
        };
        Ok(vec![command])
    }

    /// It may change what is not committed, or stop half-way and leave conflicts.
    pub(crate) fn touches_files(&self) -> bool {
        match self {
            Self::Switch { .. }
            | Self::Track { .. }
            | Self::Checkout { .. }
            | Self::CreateBranch { .. }
            | Self::RenameBranch { .. }
            | Self::DeleteBranch { .. }
            | Self::CreateTag { .. }
            | Self::DeleteTag { .. }
            | Self::Commit { .. }
            | Self::Split { .. }
            | Self::DropStash { .. }
            | Self::StoreStash { .. }
            | Self::Fetch
            | Self::Push { .. }
            | Self::PushTag { .. }
            | Self::DeleteRemoteBranch { .. }
            | Self::AddWorktree { .. }
            | Self::RemoveWorktree { .. }
            | Self::AddRemote { .. }
            | Self::RemoveRemote { .. }
            | Self::SetAuthor { .. }
            | Self::UnsetAuthor { .. }
            | Self::StackBranch { .. }
            | Self::Link { .. }
            | Self::SendStack { .. } => false,
            Self::Stage { .. }
            | Self::Unstage { .. }
            | Self::StageLines(_)
            | Self::Discard { .. }
            | Self::RestoreFile { .. }
            | Self::BringBack { .. }
            | Self::Suggest(_)
            | Self::Ignore { .. }
            | Self::TrackLarge { .. }
            | Self::PullLarge
            | Self::UpdateModules { .. }
            | Self::StartBisect { .. }
            | Self::Judge { .. }
            | Self::EndBisect
            | Self::Merge { .. }
            | Self::Rebase { .. }
            | Self::Rearrange { .. }
            | Self::Restack { .. }
            | Self::Tidy { .. }
            | Self::AddTo { .. }
            | Self::CherryPick { .. }
            | Self::Revert { .. }
            | Self::Reset { .. }
            | Self::TakeSide { .. }
            | Self::Settle { .. }
            | Self::Reopen { .. }
            | Self::Continue(_)
            | Self::Skip(_)
            | Self::Abort(_)
            | Self::Stash { .. }
            | Self::ApplyStash { .. }
            | Self::Pull { .. } => true,
        }
    }

    /// Commits are all it makes when nothing goes wrong. Then their names lead back, and what is
    /// not committed was not touched.
    pub(crate) fn only_commits(&self) -> bool {
        matches!(
            self,
            Self::Merge { .. }
                | Self::Rebase { .. }
                | Self::Rearrange { .. }
                | Self::Restack { .. }
                | Self::CherryPick { .. }
                | Self::Revert { .. }
                | Self::Pull { .. }
        )
    }

    /// It talks to a server, so nobody knows how long it takes.
    pub fn asks_server(&self) -> bool {
        self.is_push()
            || matches!(
                self,
                Self::Fetch
                    | Self::Pull { .. }
                    | Self::PullLarge
                    | Self::UpdateModules { .. }
                    | Self::AddRemote { .. }
            )
    }

    /// It changes a server.
    pub fn is_push(&self) -> bool {
        matches!(
            self,
            Self::Push { .. }
                | Self::PushTag { .. }
                | Self::SendStack { .. }
                | Self::DeleteRemoteBranch { .. }
        )
    }

    /// It changes nothing that belongs to this repository, so there is nothing to undo.
    pub(crate) fn only_fetches(&self) -> bool {
        matches!(
            self,
            Self::Fetch | Self::PullLarge | Self::UpdateModules { .. }
        )
    }

    pub(crate) fn is_about_worktrees(&self) -> bool {
        matches!(self, Self::AddWorktree { .. } | Self::RemoveWorktree { .. })
    }

    /// Changes only what the next commit contains, or files. No name moves.
    pub(crate) fn is_about_files(&self) -> bool {
        matches!(
            self,
            Self::Stage { .. }
                | Self::Unstage { .. }
                | Self::StageLines(_)
                | Self::Discard { .. }
                | Self::Ignore { .. }
                | Self::TrackLarge { .. }
                | Self::RestoreFile { .. }
                | Self::BringBack { .. }
                | Self::Suggest(_)
        )
    }
}

/// The rebase that moves branches by the plan that was written for it.
fn restack(onto: ObjectId) -> GitCommand {
    // A commit whose changes are there already is left out instead of stopping.
    GitCommand::new(["-c", TAKE_PLAN, "rebase", "--interactive"])
        .args(["--autostash", "--no-autosquash", "--update-refs"])
        .args(["--keep-empty", "--empty=drop"])
        .arg(onto.to_string())
}

/// Rewrites the commits after `base` the way the plan says.
fn by_plan(base: Option<ObjectId>) -> GitCommand {
    let command = GitCommand::new(["-c", TAKE_PLAN, "rebase", "--interactive"]).args([
        "--autostash",
        "--no-autosquash",
        "--keep-empty",
    ]);
    match base {
        Some(base) => command.arg(base.to_string()),
        None => command.arg("--root"),
    }
}

pub(crate) fn apply_stash(index: usize, drop: bool, options: &[&str]) -> GitCommand {
    GitCommand::new(["stash", if drop { "pop" } else { "apply" }])
        .args(options.iter().copied())
        .arg(format!("stash@{{{index}}}"))
}

/// The files as they were in `source`, in the index and on disk.
pub(crate) fn restore(source: &str, paths: &[String]) -> GitCommand {
    GitCommand::literal(["restore", "--staged", "--worktree"])
        .arg(format!("--source={source}"))
        .paths(paths)
}

fn first_parent(command: GitCommand, is_merge: bool) -> GitCommand {
    if is_merge {
        command.arg("--mainline=1")
    } else {
        command
    }
}

/// Git reads a leading dash as an option. Names come from the repository, which may be hostile.
fn name(name: &str) -> Result<&str> {
    if name.starts_with('-') {
        return Err(Error::UnsafeName(name.to_owned()));
    }
    Ok(name)
}
