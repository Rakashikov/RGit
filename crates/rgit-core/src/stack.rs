//! Branches that stand on each other, so that big work can be looked at in small parts.
//!
//! Which branch stands on which is written into the settings of the repository, with the commit it
//! stood on: when the lower branch is rewritten, that commit still tells what is its own.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::PathBuf;

use gix::{
    ObjectId,
    bstr::{BStr, ByteSlice as _},
};

use crate::{
    Branch, Error, GitCommand, Operation, Refs, Repo, Result, error::read, forecast::Trial,
    operation::PLAN,
};

const PARENT: &str = "rgit-parent";
const BASE: &str = "rgit-base";
/// Links that come into force when the branches have moved.
const LINKS: &str = "rgit/links";
/// More branches than this on each other are a mistake, or a circle.
const HIGHEST: usize = 64;

/// Branches on each other, and what they all go into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stack {
    /// Like `main`, or `origin/main` when there is no local one.
    pub trunk: String,
    /// The newest commit of the trunk, also when only the server has it.
    pub trunk_id: ObjectId,
    /// From the bottom to the top. Never empty.
    pub floors: Vec<Floor>,
}

/// One branch of a stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Floor {
    pub branch: String,
    pub id: ObjectId,
    /// Its own commits begin after this one.
    pub base: ObjectId,
    /// What only this branch adds, newest first.
    pub own: Vec<Own>,
    /// One of its commits is a merge, so they cannot be moved one by one.
    pub has_merges: bool,
    /// It stands on the newest version of what is below it.
    pub stands: bool,
    /// Everything in it is in the branch below, too.
    pub is_merged: bool,
    pub sent: Sent,
    /// Another folder has it checked out, so Git does not move it.
    pub elsewhere: Option<PathBuf>,
}

/// A commit that only one branch of the stack has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Own {
    pub id: ObjectId,
    pub subject: String,
}

/// What the server knows of a branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    Never,
    /// It was there, and was deleted.
    Gone,
    All,
    /// This many commits are missing there, and nothing has to be replaced.
    Adds(usize),
    /// An older version of ours is there.
    Replaces {
        count: usize,
    },
    /// Something is there that was never here: of others, or of the service itself.
    Foreign {
        count: usize,
    },
}

/// Puts `branch` on another one, or takes it out of its stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub branch: String,
    pub on: Option<On>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct On {
    pub parent: String,
    pub base: ObjectId,
}

/// A branch of a stack that gets a new place, with its own commits, oldest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moving {
    pub branch: String,
    /// Where it was when the user looked.
    pub was: ObjectId,
    /// The commits go onto this one, and not onto the branch below.
    pub from: Option<ObjectId>,
    pub commits: Vec<ObjectId>,
}

/// What a stack needs next, as far as Git can tell by trying.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outlook {
    /// So many branches from the bottom are in the trunk already.
    pub merged: usize,
    /// Removes those, and takes over what the server has made of the others.
    pub tidy: Option<Operation>,
    /// The files each branch would stop at on its way. After the first one that stops nothing more
    /// is known.
    pub clashes: Vec<(String, Vec<String>)>,
}

/// A branch on its way to the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sending {
    pub branch: String,
    /// What has to be there still. `None` when it must not be there at all.
    pub replaces: Option<ObjectId>,
}

impl Stack {
    pub fn position(&self, branch: &str) -> Option<usize> {
        self.floors.iter().position(|floor| floor.branch == branch)
    }

    /// The branch below, or the trunk.
    pub fn below(&self, ix: usize) -> &str {
        let below = ix.checked_sub(1).and_then(|ix| self.floors.get(ix));
        below.map_or(&self.trunk, |floor| &floor.branch)
    }

    /// The lowest branch that stands on an old version. Everything from there on has to move.
    pub fn first_off(&self) -> Option<usize> {
        self.floors.iter().position(|floor| !floor.stands)
    }

    /// The branches from the first one that is off, and the commit they go onto.
    pub fn moving(&self) -> Option<(ObjectId, Vec<Moving>)> {
        let first = self.first_off()?;
        let below = first.checked_sub(1).and_then(|ix| self.floors.get(ix));
        let onto = below.map_or(self.trunk_id, |floor| floor.id);
        let floors = self.floors[first..].iter();
        Some((onto, floors.map(Floor::moving).collect()))
    }

    /// The same branches in another order: how they are linked then, and what has to move.
    /// `None` when the order does not name every branch once, or nothing changes.
    pub fn rearranged(&self, order: &[String]) -> Option<(ObjectId, Vec<Moving>, Vec<Link>)> {
        let same = self.floors.iter().zip(order);
        let first = same
            .take_while(|(floor, name)| floor.branch == **name)
            .count();
        let names: HashSet<_> = order.iter().collect();
        if order.len() != self.floors.len() || names.len() != order.len() || first == order.len() {
            return None;
        }
        let mut below = first.checked_sub(1).and_then(|ix| self.floors.get(ix));
        let onto = below.map_or(self.trunk_id, |floor| floor.id);
        let (mut moving, mut links) = (Vec::new(), Vec::new());
        for name in &order[first..] {
            let floor = &self.floors[self.position(name)?];
            moving.push(floor.moving());
            links.push(Link {
                branch: name.clone(),
                on: Some(On {
                    parent: below.map_or_else(|| self.trunk.clone(), |one| one.branch.clone()),
                    base: floor.base,
                }),
            });
            below = Some(floor);
        }
        Some((onto, moving, links))
    }

    /// Takes a branch out. The one above it goes onto the one below.
    pub fn without(&self, branch: &str) -> Vec<Link> {
        let Some(ix) = self.position(branch) else {
            return Vec::new();
        };
        let mut links = vec![Link {
            branch: branch.to_owned(),
            on: None,
        }];
        if let Some(above) = self.floors.get(ix + 1) {
            links.push(Link {
                branch: above.branch.clone(),
                on: Some(On {
                    parent: self.below(ix).to_owned(),
                    base: above.base,
                }),
            });
        }
        links
    }
}

impl Floor {
    fn moving(&self) -> Moving {
        Moving {
            branch: self.branch.clone(),
            was: self.id,
            from: None,
            commits: self.own.iter().rev().map(|own| own.id).collect(),
        }
    }
}

impl Link {
    pub(crate) fn commands(&self) -> Vec<GitCommand> {
        let key = |name: &str| format!("branch.{}.{name}", self.branch);
        let set = |name: &str, value: String| {
            GitCommand::new(["config", "--local", "--replace-all"])
                .arg(key(name))
                .arg(value)
        };
        match &self.on {
            Some(on) => vec![
                set(PARENT, on.parent.clone()),
                set(BASE, on.base.to_string()),
            ],
            None => [PARENT, BASE]
                .map(|name| GitCommand::new(["config", "--local", "--unset-all"]).arg(key(name)))
                .into(),
        }
    }
}

/// A name from the settings and the commit it stood on.
struct Known {
    parent: String,
    base: Option<ObjectId>,
}

impl Repo {
    /// All stacks. Two branches on the same one are two stacks: the first by name goes on, the
    /// other one begins there.
    pub fn stacks(&self, refs: &Refs) -> Result<Vec<Stack>> {
        let known = self.links()?;
        if known.is_empty() {
            return Ok(Vec::new());
        }
        // By name, so that they do not change places.
        let mut branches: Vec<&Branch> = refs.branches.iter().collect();
        branches.sort_by(|one, other| one.name.cmp(&other.name));
        let mut above: HashMap<&str, Vec<&Branch>> = HashMap::new();
        for branch in branches {
            if let Some(link) = known.get(&branch.name) {
                above.entry(&link.parent).or_default().push(branch);
            }
        }
        let is_first = |branch: &Branch| {
            known.get(&branch.name).is_some_and(|link| {
                let is_linked = known.contains_key(&link.parent);
                let first = above.get(&*link.parent).and_then(|all| all.first());
                !is_linked || first.is_none_or(|first| first.name != branch.name)
            })
        };
        let mut stacks = Vec::new();
        for bottom in refs.branches.iter().filter(|branch| is_first(branch)) {
            let Some(link) = known.get(&bottom.name) else {
                continue;
            };
            let Some(trunk_id) = self.trunk(refs, &link.parent)? else {
                continue;
            };
            let mut stack = Stack {
                trunk: link.parent.clone(),
                trunk_id,
                floors: Vec::new(),
            };
            let (mut next, mut below) = (Some(bottom), trunk_id);
            while let Some(branch) = next.filter(|_| stack.floors.len() < HIGHEST) {
                let base = known.get(&branch.name).and_then(|link| link.base);
                let Some(floor) = self.floor(refs, branch, below, base)? else {
                    break;
                };
                stack.floors.push(floor);
                below = branch.id;
                next = above
                    .get(&*branch.name)
                    .and_then(|all| all.first())
                    .copied();
            }
            if !stack.floors.is_empty() {
                stacks.push(stack);
            }
        }
        Ok(stacks)
    }

    fn floor(
        &self,
        refs: &Refs,
        branch: &Branch,
        below: ObjectId,
        known: Option<ObjectId>,
    ) -> Result<Option<Floor>> {
        let Some(met) = self.merge_base(below, branch.id)? else {
            return Ok(None);
        };
        // Whichever is newer. The commit that was noted wins when the lower branch was rewritten.
        let known = known.filter(|id| self.gix().has_object(id));
        let noted = match known {
            Some(id) if self.leads_to(id, branch.id)? => Some(id),
            _ => None,
        };
        let base = match noted {
            Some(id) if self.leads_to(met, id)? => id,
            _ => met,
        };
        let had_work = noted.is_some_and(|id| id != branch.id);
        let (own, has_merges) = self.own(branch.id, base)?;
        let elsewhere = refs.elsewhere(&branch.name);
        Ok(Some(Floor {
            branch: branch.name.clone(),
            id: branch.id,
            base,
            has_merges,
            stands: base == below,
            is_merged: had_work && met == branch.id,
            own,
            sent: self.sent(branch)?,
            elsewhere: elsewhere.map(|one| one.path.clone()),
        }))
    }

    /// The commits after `base`, newest first, and whether there is a merge among them.
    fn own(&self, tip: ObjectId, base: ObjectId) -> Result<(Vec<Own>, bool)> {
        let repo = self.gix();
        let subject = |commit: &gix::Commit<'_>| -> Result<String> {
            let message = commit.message().map_err(read)?;
            Ok(message.summary().to_str_lossy().into_owned())
        };
        let (mut own, mut next) = (Vec::new(), tip);
        while next != base {
            let commit = repo.find_commit(next).map_err(read)?;
            let mut parents = commit.parent_ids();
            let (Some(parent), None) = (parents.next(), parents.next()) else {
                let all = self.reachable([tip], [base])?.into_iter().map(|id| {
                    let subject = subject(&repo.find_commit(id).map_err(read)?)?;
                    Ok(Own { id, subject })
                });
                return Ok((all.collect::<Result<_>>()?, true));
            };
            own.push(Own {
                id: next,
                subject: subject(&commit)?,
            });
            next = parent.detach();
        }
        Ok((own, false))
    }

    fn leads_to(&self, old: ObjectId, new: ObjectId) -> Result<bool> {
        Ok(old == new || self.merge_base(old, new)? == Some(old))
    }

    fn sent(&self, branch: &Branch) -> Result<Sent> {
        let Some(upstream) = &branch.upstream else {
            return Ok(Sent::Never);
        };
        // A branch made from `origin/main` may follow it without ever having been sent.
        if upstream.name.split_once('/').map(|(_, name)| name) != Some(&*branch.name) {
            return Ok(Sent::Never);
        }
        let Some(there) = upstream.id else {
            return Ok(Sent::Gone);
        };
        if there == branch.id {
            return Ok(Sent::All);
        }
        let missing = self.reachable([there], [branch.id])?.len();
        if missing == 0 {
            let count = self.reachable([branch.id], [there])?.len();
            return Ok(Sent::Adds(count));
        }
        Ok(if self.was_here(&branch.name, there)? {
            Sent::Replaces { count: missing }
        } else {
            Sent::Foreign { count: missing }
        })
    }

    /// Whether the branch was at this commit once.
    fn was_here(&self, branch: &str, id: ObjectId) -> Result<bool> {
        let repo = self.gix();
        let reference = repo
            .find_reference(&format!("refs/heads/{branch}"))
            .map_err(read)?;
        let mut log = reference.log_iter();
        let Some(lines) = log.rev().map_err(read)? else {
            return Ok(false);
        };
        let mut lines = lines.filter_map(std::result::Result::ok);
        Ok(lines.any(|line| line.new_oid == id || line.previous_oid == id))
    }

    /// Where the trunk is. What the server has counts when it is only newer.
    fn trunk(&self, refs: &Refs, name: &str) -> Result<Option<ObjectId>> {
        let Some(local) = refs.branch(name) else {
            let remote = refs.remotes.iter().find(|branch| branch.name == name);
            return Ok(remote.map(|branch| branch.id));
        };
        let there = local.upstream.as_ref().and_then(|upstream| upstream.id);
        match there {
            Some(there) if self.leads_to(local.id, there)? => Ok(Some(there)),
            _ => Ok(Some(local.id)),
        }
    }

    /// Branches below `branch` that could be a stack with it, but were never said to be one.
    /// Nothing is written down.
    pub fn chain(&self, refs: &Refs, branch: &str, trunk: &str) -> Result<Vec<Link>> {
        let links = self.foundation(refs, branch, trunk)?;
        Ok(if links.len() > 1 { links } else { Vec::new() })
    }

    /// What has to be written down so that `branch` is part of a stack on `trunk`, with the
    /// branches it stands on. Empty when it is part of one, or can be none.
    pub fn foundation(&self, refs: &Refs, branch: &str, trunk: &str) -> Result<Vec<Link>> {
        if branch == trunk {
            return Ok(Vec::new());
        }
        let known = self.links()?;
        let (Some(top), Some(ground)) = (refs.branch(branch), self.trunk(refs, trunk)?) else {
            return Ok(Vec::new());
        };
        let Some(met) = self.merge_base(ground, top.id)? else {
            return Ok(Vec::new());
        };
        let (own, has_merges) = self.own(top.id, met)?;
        if known.contains_key(branch) {
            return Ok(Vec::new());
        }
        let alone = |parent: String, base| {
            vec![Link {
                branch: branch.to_owned(),
                on: Some(On { parent, base }),
            }]
        };
        if has_merges || own.is_empty() {
            return Ok(alone(trunk.to_owned(), met));
        }
        let (mut parent, mut base) = (trunk.to_owned(), met);
        let mut links = Vec::new();
        for id in own.iter().rev().map(|own| own.id) {
            // A new branch without commits is at the commit of the one below it. The upper one counts.
            let is_below = |name: &str| {
                let mut others = refs.branches.iter().filter(|one| one.id == id);
                others.any(|one| known.get(&one.name).is_some_and(|link| link.parent == name))
            };
            let here = refs.branches.iter();
            let mut here = here.filter(|one| one.id == id && !is_below(&one.name));
            let here = if id == top.id { Some(top) } else { here.next() };
            let Some(here) = here.filter(|one| one.name != trunk) else {
                continue;
            };
            if known.contains_key(&here.name) {
                // Below is a stack, and this branch goes on with it.
                (parent, base) = (here.name.clone(), here.id);
                links.clear();
                continue;
            }
            let on = On { parent, base };
            links.push(Link {
                branch: here.name.clone(),
                on: Some(on),
            });
            (parent, base) = (here.name.clone(), here.id);
        }
        Ok(links)
    }

    /// The branch everything goes into in the end: the one the server names, or the usual names.
    pub fn main_branch(&self, refs: &Refs) -> Option<String> {
        const USUAL: [&str; 3] = ["main", "master", "develop"];
        let repo = self.gix();
        let named = repo.try_find_reference("refs/remotes/origin/HEAD");
        let named = named.ok().flatten().and_then(|name| {
            let to = name.target().try_name()?.as_bstr().to_string();
            Some(to.strip_prefix("refs/remotes/origin/")?.to_owned())
        });
        let mut names: Vec<_> = named.into_iter().collect();
        names.extend(USUAL.map(str::to_owned));
        if let Some(local) = names.iter().find(|name| refs.branch(name).is_some()) {
            return Some(local.clone());
        }
        let mut remote = names.iter().map(|name| format!("origin/{name}"));
        remote.find(|name| refs.remotes.iter().any(|one| one.name == *name))
    }

    /// The commit a rebase has stopped at.
    pub fn stopped_at(&self) -> Option<ObjectId> {
        let text = std::fs::read_to_string(self.gix().git_dir().join("REBASE_HEAD")).ok()?;
        text.trim().parse().ok()
    }

    /// Tries what comes next. The repository does not change. Needs Git 2.40.
    pub fn outlook(&self, refs: &Refs, stack: &Stack) -> Result<Outlook> {
        let mut merged = 0;
        for floor in &stack.floors {
            let is_merged = floor.is_merged
                || !floor.own.is_empty()
                    && floor.base != stack.trunk_id
                    && self.is_contained(stack.trunk_id, floor.id)?;
            if !is_merged {
                break;
            }
            merged += 1;
        }
        let (gone, rest) = stack.floors.split_at(merged);
        let mut taken = Vec::new();
        for floor in rest {
            if matches!(floor.sent, Sent::Foreign { .. }) && floor.elsewhere.is_none() {
                taken.extend(self.take_over(refs, floor)?);
            }
        }
        let mut outlook = Outlook {
            merged,
            ..Outlook::default()
        };
        if merged > 0 || !taken.is_empty() {
            let is_leaving = gone
                .iter()
                .any(|floor| refs.head.branch() == Some(&floor.branch));
            let trunk = Some(&stack.trunk).filter(|trunk| refs.branch(trunk).is_some());
            let next = rest.first().map(|floor| &floor.branch).or(trunk);
            let is_blocked = gone.iter().any(|floor| floor.elsewhere.is_some());
            if !is_blocked && (!is_leaving || next.is_some()) {
                let link = rest.first().filter(|_| merged > 0).map(|floor| Link {
                    branch: floor.branch.clone(),
                    on: Some(On {
                        parent: stack.trunk.clone(),
                        base: floor.base,
                    }),
                });
                outlook.tidy = Some(Operation::Tidy {
                    gone: gone.iter().map(|floor| floor.branch.clone()).collect(),
                    switch_to: next.filter(|_| is_leaving).cloned(),
                    links: link.into_iter().collect(),
                    floors: taken,
                });
            }
        } else if let Some((onto, floors)) = stack.moving() {
            outlook.clashes = self.restack_forecast(onto, &floors)?;
        }
        Ok(outlook)
    }

    /// The branch as the server has it, and on top the commits that are only here.
    fn take_over(&self, refs: &Refs, floor: &Floor) -> Result<Option<Moving>> {
        let there = refs
            .branch(&floor.branch)
            .and_then(|branch| branch.upstream.as_ref()?.id);
        let Some(there) = there else {
            return Ok(None);
        };
        let said = GitCommand::new(["cherry"])
            .arg(there.to_string())
            .arg(floor.id.to_string())
            .arg(floor.base.to_string())
            .run(&self.root())?;
        let said = String::from_utf8_lossy(&said);
        let commits = said.lines().filter_map(|line| line.strip_prefix("+ "));
        let commits: Vec<_> = commits.filter_map(|id| id.trim().parse().ok()).collect();
        if floor.has_merges && !commits.is_empty() {
            return Ok(None);
        }
        Ok(Some(Moving {
            branch: floor.branch.clone(),
            was: floor.id,
            from: Some(there),
            commits,
        }))
    }

    /// In which files each of these branches would stop on its way. An empty list is a move
    /// without conflicts. After the first one that stops nothing more is known. Each branch is
    /// tried as a whole, so a conflict that a later commit undoes again is not seen.
    /// The repository does not change. Needs Git 2.40.
    pub fn restack_forecast(
        &self,
        onto: ObjectId,
        floors: &[Moving],
    ) -> Result<Vec<(String, Vec<String>)>> {
        let trial = Trial::new().map_err(read)?;
        let run = |command: GitCommand| self.on_trial(command, &trial).answer(&self.root());
        let mut below = onto.to_string();
        let mut forecast = Vec::new();
        for floor in floors {
            let Some(first) = floor.commits.first() else {
                forecast.push((floor.branch.clone(), Vec::new()));
                continue;
            };
            let (_, tree) = run(GitCommand::new([
                "merge-tree",
                "--write-tree",
                "-z",
                "--name-only",
                "--no-messages",
            ])
            .arg(format!("--merge-base={first}^"))
            .arg(&below)
            .arg(floor.was.to_string()))?;
            let mut fields = tree.split(|byte| *byte == 0);
            let tree = String::from_utf8_lossy(fields.next().unwrap_or_default()).into_owned();
            let files = fields.filter(|field| !field.is_empty());
            let files: Vec<_> = files
                .map(|path| String::from_utf8_lossy(path).into_owned())
                .collect();
            let stops = !files.is_empty();
            forecast.push((floor.branch.clone(), files));
            if stops {
                break;
            }
            let made = GitCommand::new(["commit-tree", "-m", "trial", "-p"])
                .arg(&below)
                .arg(tree.trim())
                .env("GIT_AUTHOR_NAME", "RGit")
                .env("GIT_AUTHOR_EMAIL", "trial")
                .env("GIT_COMMITTER_NAME", "RGit")
                .env("GIT_COMMITTER_EMAIL", "trial");
            let (_, made) = run(made)?;
            String::from_utf8_lossy(&made).trim().clone_into(&mut below);
        }
        Ok(forecast)
    }

    /// Whether everything in `tip` is in `trunk` already, perhaps as one single commit.
    pub fn is_contained(&self, trunk: ObjectId, tip: ObjectId) -> Result<bool> {
        let trial = Trial::new().map_err(read)?;
        let command = GitCommand::new(["merge-tree", "--write-tree", "-z", "--no-messages"])
            .arg(trunk.to_string())
            .arg(tip.to_string());
        let (is_clean, said) = self.on_trial(command, &trial).answer(&self.root())?;
        let tree = said.split(|byte| *byte == 0).next().unwrap_or_default();
        let repo = self.gix();
        let there = repo.find_commit(trunk).map_err(read)?;
        let there = there.tree_id().map_err(read)?.to_string();
        Ok(is_clean && String::from_utf8_lossy(tree).trim() == there)
    }

    fn links(&self) -> Result<HashMap<String, Known>> {
        let bytes = self.config()?;
        if !bytes.contains_str(PARENT) {
            return Ok(HashMap::new());
        }
        let config = gix::config::File::try_from(BStr::new(&bytes)).map_err(read)?;
        let mut known = HashMap::new();
        for section in config.sections_by_name("branch").into_iter().flatten() {
            let Some(name) = section.header().subsection_name() else {
                continue;
            };
            if let Some(parent) = section.value(PARENT) {
                let base = section.value(BASE);
                let base = base.and_then(|base| base.to_str_lossy().trim().parse().ok());
                let parent = parent.to_str_lossy().into_owned();
                known.insert(name.to_str_lossy().into_owned(), Known { parent, base });
            }
        }
        Ok(known)
    }

    /// Notes where the branches stand now, while that can still be seen. Belongs to every change,
    /// and does nothing in a repository without stacks.
    pub(crate) fn note_bases(&self) -> Result<()> {
        if self.progress().is_some() {
            return Ok(());
        }
        self.take_links()?;
        let known = self.links()?;
        if known.is_empty() {
            return Ok(());
        }
        for stack in self.stacks(&self.refs()?)? {
            for (ix, floor) in stack.floors.iter().enumerate() {
                let noted = known.get(&floor.branch).and_then(|link| link.base);
                if floor.stands && !floor.is_merged && noted != Some(floor.base) {
                    let link = Link {
                        branch: floor.branch.clone(),
                        on: Some(On {
                            parent: stack.below(ix).to_owned(),
                            base: floor.base,
                        }),
                    };
                    self.run_all(link.commands())?;
                }
            }
        }
        Ok(())
    }

    fn run_all(&self, commands: Vec<GitCommand>) -> Result<()> {
        for command in commands {
            command.run(&self.root())?;
        }
        Ok(())
    }

    /// Commands that keep the links right when a branch gets another name or goes.
    pub(crate) fn relink(&self, from: &str, to: Option<&str>) -> Result<Vec<GitCommand>> {
        let known = self.links()?;
        let gone = known.get(from);
        let above = known.iter().filter(|(_, link)| link.parent == from);
        let mut above: Vec<_> = above.collect();
        above.sort_by_key(|(name, _)| (*name).clone());
        let links = above.into_iter().map(|(name, link)| Link {
            branch: name.clone(),
            on: to
                .or_else(|| gone.map(|gone| &*gone.parent))
                .zip(link.base)
                .map(|(parent, base)| On {
                    parent: parent.to_owned(),
                    base,
                }),
        });
        Ok(links.flat_map(|link| link.commands()).collect())
    }

    /// The plan for one rebase that moves all these branches. It runs on whatever is checked out,
    /// and ends there: nobody has to switch, and what is not committed stays with its branch.
    /// `head` is the branch that is checked out when it begins.
    pub(crate) fn plan_restack(
        &self,
        floors: &[Moving],
        links: &[Link],
        head: Option<&str>,
    ) -> Result<()> {
        let refs = self.refs()?;
        let mut text = String::new();
        let end = match head.and_then(|head| refs.branch(head)) {
            Some(branch) => Some(branch.id),
            None => refs.head.id(),
        };
        let mut end = end.map(|id| id.to_string());
        let head = head.or_else(|| refs.head.branch());
        for floor in floors {
            let now = refs.branch(&floor.branch).ok_or(Error::Outdated)?;
            if now.id != floor.was {
                return Err(Error::Outdated);
            }
            if let Some(there) = refs.elsewhere(&floor.branch) {
                return Err(Error::OpenElsewhere {
                    branch: floor.branch.clone(),
                    path: there.path.clone(),
                });
            }
            if let Some(from) = floor.from {
                let _ = writeln!(text, "reset {from}");
            }
            for commit in &floor.commits {
                let _ = writeln!(text, "pick {commit}");
            }
            if head == Some(&floor.branch) {
                let _ = writeln!(text, "label rgit-here");
                end = Some("rgit-here".into());
            } else {
                let _ = writeln!(text, "update-ref refs/heads/{}", floor.branch);
            }
        }
        if let Some(end) = end {
            let _ = writeln!(text, "reset {end}");
        }
        let dir = self.gix().git_dir().to_owned();
        std::fs::create_dir_all(dir.join("rgit")).map_err(read)?;
        std::fs::write(dir.join(PLAN), text).map_err(read)?;
        // What an earlier attempt has left must not come into force with this one.
        self.forget_links()?;
        if !links.is_empty() {
            let lines = links.iter().filter_map(|link| {
                let on = link.on.as_ref()?;
                Some(format!("{}\t{}\n", link.branch, on.parent))
            });
            std::fs::write(dir.join(LINKS), lines.collect::<String>()).map_err(read)?;
        }
        Ok(())
    }

    pub(crate) fn forget_links(&self) -> Result<()> {
        match std::fs::remove_file(self.gix().git_dir().join(LINKS)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(read(error)),
            _ => Ok(()),
        }
    }

    /// The new order, once the branches stand that way. An abort in a terminal leaves them as they
    /// were, and then the old order goes on.
    fn take_links(&self) -> Result<()> {
        let Ok(text) = std::fs::read_to_string(self.gix().git_dir().join(LINKS)) else {
            return Ok(());
        };
        let refs = self.refs()?;
        let mut links = Vec::new();
        for line in text.lines() {
            let Some((branch, parent)) = line.split_once('\t') else {
                continue;
            };
            let Some(branch) = refs.branch(branch) else {
                continue;
            };
            let Some(base) = self.trunk(&refs, parent)? else {
                continue;
            };
            if self.leads_to(base, branch.id)? {
                links.push(Link {
                    branch: branch.name.clone(),
                    on: Some(On {
                        parent: parent.to_owned(),
                        base,
                    }),
                });
            }
        }
        self.forget_links()?;
        if links.len() == text.lines().count() {
            for link in links {
                self.run_all(link.commands())?;
            }
        }
        Ok(())
    }

    /// Branches of the stack that is checked out, by the commit they are at. They have to move
    /// when a commit below `HEAD` is rewritten.
    pub(crate) fn below_head(&self) -> Result<Vec<(ObjectId, String)>> {
        if self.links()?.is_empty() {
            return Ok(Vec::new());
        }
        let refs = self.refs()?;
        let Some(head) = refs.head.branch() else {
            return Ok(Vec::new());
        };
        for stack in self.stacks(&refs)? {
            if let Some(ix) = stack.position(head) {
                let below = stack.floors[..ix].iter();
                let below = below.filter(|floor| floor.elsewhere.is_none());
                return Ok(below
                    .map(|floor| (floor.id, floor.branch.clone()))
                    .collect());
            }
        }
        Ok(Vec::new())
    }
}
