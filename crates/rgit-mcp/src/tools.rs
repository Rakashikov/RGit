//! What an assistant can ask for.

use std::panic::{AssertUnwindSafe, catch_unwind};

use rgit_core::{Repo, hide_secrets};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::{
    Edits, House, door,
    logs::{self, Watched},
    plan::Wish,
    read::{self, About, Compared, Logged, Opened, Said, Searched, Tried, Used},
};

const READING: [&str; 10] = [
    "projects",
    "status",
    "history",
    "changes",
    "file",
    "search",
    "usages",
    "conflicts",
    "stacks",
    "pipelines",
];
const CHANGING: [&str; 12] = [
    "stage",
    "unstage",
    "commit",
    "create_branch",
    "switch_branch",
    "stash",
    "cherry_pick",
    "revert",
    "add_to_commit",
    "fetch",
    "push",
    "undo",
];

fn text(about: &str) -> Value {
    json!({ "type": "string", "description": about })
}

fn flag(about: &str) -> Value {
    json!({ "type": "boolean", "description": about })
}

fn number(about: &str) -> Value {
    json!({ "type": "integer", "minimum": 0, "description": about })
}

fn list(about: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": about })
}

/// `needs` are the fields that cannot be left out.
fn tool(name: &str, title: &str, about: &str, fields: Value, needs: &[&str]) -> Value {
    let mut fields = fields;
    if name != "projects" {
        fields["project"] = text(
            "The folder of the project, or its name. Can be left out when only one is allowed.",
        );
    }
    let reads = READING.contains(&name);
    let is_far = ["pipelines", "fetch", "push"].contains(&name);
    json!({
        "name": name,
        "title": title,
        "description": about,
        "inputSchema": {
            "type": "object",
            "properties": fields,
            "required": needs,
            "additionalProperties": false,
        },
        "annotations": {
            "title": title,
            "readOnlyHint": reads,
            // Everything can be undone in RGit, but what was pushed was seen.
            "destructiveHint": name == "push",
            "idempotentHint": reads,
            "openWorldHint": is_far,
        },
    })
}

pub fn all() -> Vec<Value> {
    let paths = "Files or folders, relative to the root of the project.";
    let at = "A branch, a tag, a commit or something like HEAD~2. The newest commit when left out.";
    vec![
        tool(
            "projects",
            "Allowed projects",
            "Lists the projects the user has opened to assistants, and what may be done there.",
            json!({}),
            &[],
        ),
        tool(
            "status",
            "Status",
            "The current branch, how far it is from the server, uncommitted files, and an unfinished merge or rebase.",
            json!({}),
            &[],
        ),
        tool(
            "history",
            "History",
            "Commits, newest first. Everything that is given has to fit.",
            json!({
                "from": text(at),
                "author": text("A part of the name or email address."),
                "message": text("A part of the message."),
                "code": text("Only commits that add or remove this text. Finds when something appeared or went."),
                "path": text("Only commits that changed this file or folder."),
                "skip": number("Leaves out so many of the newest ones."),
                "limit": number("30 when left out, 200 at most."),
            }),
            &[],
        ),
        tool(
            "changes",
            "Changes",
            "A diff: of the uncommitted files when nothing is given, of one commit, or of what “to” has changed since it left “from”, as in a pull request.",
            json!({
                "commit": text("Shows this commit with its message."),
                "from": text("The branch it goes into, such as main."),
                "to": text("The branch with the changes. The current one when left out."),
                "paths": list(paths),
                "ignore_spaces": flag("Leaves out changes that are only about spaces."),
                "only_names": flag("Lists the files without their lines."),
            }),
            &[],
        ),
        tool(
            "file",
            "File",
            "A file as it is on the disk now, or as it was in a commit, with line numbers.",
            json!({
                "path": text("Relative to the root of the project."),
                "at": text("A branch, a tag or a commit. The file on the disk when left out."),
                "from_line": number("The first line, from 1."),
                "to_line": number("The last line."),
            }),
            &["path"],
        ),
        tool(
            "search",
            "Search",
            "Searches a version of the project: its text, the names of classes and functions, or the names of files. What is uncommitted is not searched.",
            json!({
                "text": text("What to look for. For names UC finds UserController."),
                "in": { "type": "string", "enum": ["text", "names", "files"], "description": "text when left out." },
                "at": text(at),
                "path": text("Only in this folder."),
                "match_case": flag("Only for text."),
                "whole_word": flag("Only for text."),
                "regex": flag("Only for text: “text” is a pattern."),
                "limit": number("60 when left out, 300 at most."),
            }),
            &["text"],
        ),
        tool(
            "usages",
            "Usages",
            "Where a class, function or variable is defined and used. It understands imports and types, so it does not mix up things with the same name as a search would.",
            json!({
                "path": text("The file with the name in it."),
                "line": number("The line with the name in it, from 1."),
                "name": text("The name itself."),
                "at": text(at),
            }),
            &["path", "line", "name"],
        ),
        tool(
            "conflicts",
            "Conflicts ahead",
            "Tries merges without doing them: which branches would conflict, in which files, and who changed them last. Also tells when somebody else has changed the files that are uncommitted here.",
            json!({
                "branch": text("The branch to merge into. The current one when left out."),
                "with": list("The branches to try. When left out, the first 30."),
            }),
            &[],
        ),
        tool(
            "stacks",
            "Stacks of branches",
            "Branches that stand on each other: their order, their commits, and which of them have to be moved.",
            json!({}),
            &[],
        ),
        tool(
            "pipelines",
            "Pipelines",
            "Runs of GitHub Actions and GitLab CI. With a run: its jobs, and the log of the failed one around the first error.",
            json!({
                "branch": text("Only runs of this branch."),
                "only_failed": flag("Only failed runs."),
                "run": number("The id of a run from the list."),
                "job": number("The id of a job of that run, to read its log."),
            }),
            &[],
        ),
        tool(
            "stage",
            "Stage",
            "Puts the changes of files into the next commit.",
            json!({ "paths": list(paths) }),
            &["paths"],
        ),
        tool(
            "unstage",
            "Unstage",
            "Takes the changes of files out of the next commit. The files stay as they are.",
            json!({ "paths": list(paths) }),
            &["paths"],
        ),
        tool(
            "commit",
            "Commit",
            "Makes a commit. With “paths” of exactly these files, and nothing has to be staged before. Without, of what is staged. RGit looks for passwords, debugging code and conflicts first.",
            json!({
                "message": text("The first line is the subject. Then an empty line and the details, if there are any."),
                "paths": list(paths),
            }),
            &["message"],
        ),
        tool(
            "create_branch",
            "Create a branch",
            "Creates a branch and switches to it.",
            json!({
                "name": text("The name of the new branch."),
                "at": text(at),
                "stay": flag("Creates it without switching."),
            }),
            &["name"],
        ),
        tool(
            "switch_branch",
            "Switch branch",
            "Switches to a branch. One like origin/topic gets a local branch.",
            json!({ "name": text("The branch.") }),
            &["name"],
        ),
        tool(
            "stash",
            "Stash",
            "Puts all uncommitted changes aside.",
            json!({ "message": text("What it is about.") }),
            &[],
        ),
        tool(
            "cherry_pick",
            "Cherry-pick",
            "Copies a commit onto the current branch.",
            json!({ "commit": text("The commit.") }),
            &["commit"],
        ),
        tool(
            "revert",
            "Revert",
            "Makes a new commit that takes back an older one.",
            json!({ "commit": text("The commit.") }),
            &["commit"],
        ),
        tool(
            "add_to_commit",
            "Add to an older commit",
            "Makes uncommitted changes a part of an earlier commit of the current branch. The commits after it are built anew.",
            json!({
                "commit": text("The commit."),
                "paths": list("These files. What is staged when left out."),
            }),
            &["commit"],
        ),
        tool(
            "fetch",
            "Fetch",
            "Gets what is new on the servers. No branch or file of the user changes.",
            json!({}),
            &[],
        ),
        tool(
            "push",
            "Push",
            "Sends the current branch to its server. Never forces. The user is always asked.",
            json!({}),
            &[],
        ),
        tool(
            "undo",
            "Undo",
            "Takes back the last step in RGit, whoever made it. The user is always asked.",
            json!({}),
            &[],
        ),
    ]
}

/// As the protocol wants it. A mistake is told to the assistant, so that it can do better.
pub fn content(said: Said) -> Value {
    let is_error = said.is_err();
    let text = match said {
        Ok(text) | Err(text) => text,
    };
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

/// `None` when there is no such tool.
pub fn call(params: &Value, house: &House) -> Option<Said> {
    let name = params["name"].as_str()?;
    if !READING.contains(&name) && !CHANGING.contains(&name) {
        return None;
    }
    let fields = match &params["arguments"] {
        Value::Null => json!({}),
        fields => fields.clone(),
    };
    // One strange file must not end the whole conversation.
    let said = catch_unwind(AssertUnwindSafe(|| {
        if READING.contains(&name) {
            look(name, fields, house)
        } else {
            change(name, fields, params, house)
        }
    }));
    let said =
        said.unwrap_or_else(|_| Err("RGit stumbled over this. It is a mistake in RGit.".into()));
    // Whatever it was put together from.
    Some(match said {
        Ok(text) => Ok(hide_secrets(&text)),
        Err(text) => Err(hide_secrets(&text)),
    })
}

fn understood<T: DeserializeOwned>(fields: Value) -> Result<T, String> {
    serde_json::from_value(fields).map_err(|error| format!("The arguments do not fit: {error}"))
}

fn look(name: &str, fields: Value, house: &House) -> Said {
    fn with<T: DeserializeOwned + About>(
        fields: Value,
        house: &House,
        look: impl FnOnce(&Repo, T) -> Said,
    ) -> Said {
        let asked: T = understood(fields)?;
        let access = house.access();
        look(&access.find(asked.project())?.open()?, asked)
    }
    match name {
        "projects" => projects(house),
        "history" => with(fields, house, |repo, asked: Logged| {
            read::history(repo, asked)
        }),
        "changes" => with(fields, house, |repo, asked: Compared| {
            read::changes(repo, &asked)
        }),
        "file" => with(fields, house, |repo, asked: Opened| {
            read::file(repo, &asked)
        }),
        "search" => with(fields, house, |repo, asked: Searched| {
            read::search(repo, &asked, house)
        }),
        "usages" => with(fields, house, |repo, asked: Used| {
            read::usages(repo, &asked, house)
        }),
        "conflicts" => with(fields, house, |repo, asked: Tried| {
            read::conflicts(repo, &asked)
        }),
        "pipelines" => with(fields, house, |repo, asked: Watched| {
            logs::pipelines(repo, &asked, house)
        }),
        "stacks" => with(fields, house, |repo, _: Only| read::stacks(repo)),
        _ => with(fields, house, |repo, _: Only| read::status(repo)),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Only {
    #[serde(default)]
    project: Option<String>,
}

impl About for Only {
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

fn projects(house: &House) -> Said {
    let access = house.access();
    if access.projects().is_empty() {
        // Says what the user has to do.
        access.find(None)?;
    }
    let lines = access.projects().iter().map(|one| {
        let edits = match one.edits {
            Edits::Never => "only reading",
            Edits::AskAlways => "changes, the user is asked about each",
            Edits::AskWhenRisky => "changes, the user is asked when something may be lost",
        };
        format!("{} ({edits})", one.path.display())
    });
    Ok(lines.collect::<Vec<_>>().join("\n"))
}

fn change(name: &str, mut fields: Value, params: &Value, house: &House) -> Said {
    let access = house.access();
    let project = fields
        .as_object_mut()
        .and_then(|fields| fields.remove("project"));
    let allowed = access.find(project.as_ref().and_then(Value::as_str))?;
    if allowed.edits == Edits::Never {
        return Err(
            "The user lets you only read this project. That can be changed in the settings of \
                    RGit, under AI Assistants."
                .into(),
        );
    }
    let Some(object) = fields.as_object_mut() else {
        return Err("The arguments are an object.".into());
    };
    object.insert("tool".into(), json!(name));
    let wish: Wish = understood(fields)?;
    let done = door::knock(house.session(), &allowed.path, house.guest(params), wish)?;
    // What one would ask next.
    let now = allowed.open().and_then(|repo| read::status(&repo));
    Ok(now.map_or(done.clone(), |now| format!("{done}\n\n{now}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_described_and_known() {
        let all = all();
        let names: Vec<_> = all.iter().filter_map(|one| one["name"].as_str()).collect();
        let known: Vec<_> = READING.into_iter().chain(CHANGING).collect();
        assert_eq!(names, known);
        for one in &all {
            for need in one["inputSchema"]["required"]
                .as_array()
                .into_iter()
                .flatten()
            {
                assert!(
                    need.as_str()
                        .is_some_and(|need| one["inputSchema"]["properties"].get(need).is_some())
                );
            }
        }
    }
}
