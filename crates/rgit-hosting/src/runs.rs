//! What a service builds and tests by itself: runs, their jobs, and what the jobs printed.
//!
//! GitHub calls a run a workflow run, GitLab a pipeline.

use std::io::Read as _;

use serde_json::{Value, json};

use crate::{Client, Error, Project, Result, Service, project::encode, review::seconds};

/// So many runs are listed. Older ones are on the page of the service.
const LISTED: usize = 50;
/// Jobs come in pages of a hundred. Nobody looks through more than this.
const PAGES: usize = 5;
/// Pipelines that a pipeline has started, and whose jobs are shown among its own.
const CHILDREN: usize = 8;
/// So much of a log is kept. What went wrong stands at its end.
const LOG_KEPT: usize = 4 * 1024 * 1024;
/// More than this is not even read.
const LOG_READ: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RunState {
    /// For a machine, or for another job.
    Waiting,
    Running,
    Passed,
    Failed,
    Cancelled,
    Skipped,
    /// Somebody has to start or allow it.
    Manual,
}

impl RunState {
    /// It can still change by itself.
    pub fn is_going(self) -> bool {
        matches!(self, Self::Waiting | Self::Running)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub id: u64,
    /// The one people see.
    pub number: u64,
    /// Empty when the service has none. Then the commit says what it was about.
    pub title: String,
    /// Which of the workflows of the repository. GitLab has only one.
    pub workflow: String,
    /// The branch or tag.
    pub branch: String,
    pub commit: String,
    /// Empty when the list does not tell.
    pub author: String,
    pub state: RunState,
    /// In seconds since 1970, like all times here.
    pub began: i64,
    pub ended: Option<i64>,
    pub page: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub id: u64,
    pub name: String,
    /// Jobs of one stage run side by side. Empty at GitHub.
    pub stage: String,
    pub state: RunState,
    /// The run passes also when this one fails.
    pub may_fail: bool,
    pub began: Option<i64>,
    pub ended: Option<i64>,
    pub page: String,
    pub steps: Vec<Step>,
    /// Where the service keeps it: a pipeline can start one in another project.
    pub home: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub number: u64,
    pub name: String,
    pub state: RunState,
    pub began: Option<i64>,
    pub ended: Option<i64>,
}

/// Which runs are listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Runs {
    #[default]
    All,
    Failed,
    Branch(String),
    Commit(String),
    /// Those of a pull request, by its number and its newest commit.
    Request(u64, String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Log {
    /// As it was printed, with colours.
    pub text: Vec<u8>,
    /// Only the end is here.
    pub is_cut: bool,
}

/// How a commit went: the newest run of every workflow counts, and the worst of them.
pub fn state_of<'a>(runs: impl IntoIterator<Item = &'a Run>) -> Option<RunState> {
    let mut newest: Vec<&Run> = Vec::new();
    for run in runs {
        match newest.iter_mut().find(|one| one.workflow == run.workflow) {
            Some(one) if (one.began, one.id) < (run.began, run.id) => *one = run,
            Some(_) => {}
            None => newest.push(run),
        }
    }
    let rank = |state| match state {
        RunState::Skipped => 0,
        RunState::Cancelled => 1,
        RunState::Passed => 2,
        RunState::Manual => 3,
        RunState::Waiting => 4,
        RunState::Running => 5,
        RunState::Failed => 6,
    };
    newest
        .into_iter()
        .map(|run| run.state)
        .max_by_key(|state| rank(*state))
}

impl Service {
    /// Whether [`Client`] can tell about runs here.
    pub fn has_runs(self) -> bool {
        matches!(self, Self::GitHub | Self::GitLab)
    }

    /// What this service calls a run.
    pub fn run(self) -> &'static str {
        match self {
            Self::GitLab => "pipeline",
            _ => "run",
        }
    }
}

impl Client {
    /// The runs of a repository, newest first.
    pub fn runs(&self, project: &Project, which: &Runs) -> Result<Vec<Run>> {
        self.read_runs(project, which)
            .map_err(|error| self.explained(error, "Read"))
    }

    fn read_runs(&self, project: &Project, which: &Runs) -> Result<Vec<Run>> {
        let is_gitlab = self.runs_service()? == Service::GitLab;
        let chosen = match (which, is_gitlab) {
            (Runs::All, _) => String::new(),
            (Runs::Failed, true) => "&status=failed".into(),
            (Runs::Failed, false) => "&status=failure".into(),
            (Runs::Branch(name), true) => format!("&ref={}", encode(name, false)),
            (Runs::Branch(name), false) => format!("&branch={}", encode(name, false)),
            (Runs::Commit(id), true) => format!("&sha={}", encode(id, false)),
            (Runs::Commit(id) | Runs::Request(_, id), false) => {
                format!("&head_sha={}", encode(id, false))
            }
            // They may run on a commit that only the service knows: merged for a try.
            (Runs::Request(number, _), true) => {
                let home = home(project);
                let path = format!("{home}/merge_requests/{number}/pipelines?per_page={LISTED}");
                let found = self.get(&path)?;
                let found = found.as_array().ok_or_else(|| self.unexpected())?;
                return Ok(found.iter().filter_map(pipeline).collect());
            }
        };
        if is_gitlab {
            let home = home(project);
            let found = self.get(&format!("{home}/pipelines?per_page={LISTED}{chosen}"))?;
            let found = found.as_array().ok_or_else(|| self.unexpected())?;
            return Ok(found.iter().filter_map(pipeline).collect());
        }
        let path = &project.path;
        let found = self.get(&format!(
            "/repos/{path}/actions/runs?per_page={LISTED}&exclude_pull_requests=true{chosen}"
        ))?;
        let found = found.get("workflow_runs").and_then(Value::as_array);
        let found = found.ok_or_else(|| self.unexpected())?;
        Ok(found.iter().filter_map(workflow_run).collect())
    }

    /// One run as it is now, and its jobs in the order they run.
    pub fn run(&self, project: &Project, id: u64) -> Result<(Run, Vec<Job>)> {
        if self.runs_service()? == Service::GitLab {
            let home = home(project);
            let found = self.get(&format!("{home}/pipelines/{id}"))?;
            let run = pipeline(&found).ok_or_else(|| self.unexpected())?;
            return Ok((run, self.pipeline_jobs(&home, id)?));
        }
        let home = format!("/repos/{}/actions", project.path);
        let found = self.get(&format!("{home}/runs/{id}"))?;
        let run = workflow_run(&found).ok_or_else(|| self.unexpected())?;
        let mut jobs = Vec::new();
        for page in 1..=PAGES {
            let path = format!("{home}/runs/{id}/jobs?per_page=100&page={page}");
            let found = self.get(&path)?;
            let found = found.get("jobs").and_then(Value::as_array);
            let found = found.ok_or_else(|| self.unexpected())?;
            jobs.extend(found.iter().filter_map(|job| workflow_job(job, &home)));
            if found.len() < 100 {
                break;
            }
        }
        Ok((run, jobs))
    }

    fn pipeline_jobs(&self, home: &str, id: u64) -> Result<Vec<Job>> {
        let mut jobs = self.own_jobs(home, id)?;
        // Servers before 19.2 know them by their old name. Neither is worth failing for.
        let started = self
            .get(&format!("{home}/pipelines/{id}/trigger_jobs?per_page=100"))
            .or_else(|_| self.get(&format!("{home}/pipelines/{id}/bridges?per_page=100")));
        let started = started.unwrap_or_default();
        let started = started.as_array().map(Vec::as_slice).unwrap_or_default();
        for bridge in started.iter().rev().take(CHILDREN) {
            let child = bridge.get("downstream_pipeline");
            let number = |key: &str| child?.get(key)?.as_u64();
            let mut inner = match (number("project_id"), number("id")) {
                (Some(project), Some(id)) => self
                    .own_jobs(&format!("/projects/{project}"), id)
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            let name = bridge.get("name").and_then(Value::as_str);
            for job in &mut inner {
                job.stage = format!("{}: {}", name.unwrap_or_default(), job.stage);
            }
            if inner.is_empty() {
                // Not started yet, or in a project that is not ours to see.
                inner.extend(pipeline_job(bridge, home));
            }
            jobs.extend(inner);
        }
        Ok(jobs)
    }

    /// GitLab lists the newest first: the other way round they stand as they run.
    fn own_jobs(&self, home: &str, id: u64) -> Result<Vec<Job>> {
        let mut jobs = Vec::new();
        for page in 1..=PAGES {
            let path = format!("{home}/pipelines/{id}/jobs?per_page=100&page={page}");
            let found = self.get(&path)?;
            let found = found.as_array().ok_or_else(|| self.unexpected())?;
            jobs.extend(found.iter().filter_map(|job| pipeline_job(job, home)));
            if found.len() < 100 {
                break;
            }
        }
        jobs.reverse();
        Ok(jobs)
    }

    /// What a job has printed. `None` when there is nothing: GitHub has it only after the end, and
    /// services delete old ones.
    pub fn log(&self, job: &Job) -> Result<Option<Log>> {
        let path = if self.runs_service()? == Service::GitLab {
            format!("{}/jobs/{}/trace", job.home, job.id)
        } else {
            format!("{}/jobs/{}/logs", job.home, job.id)
        };
        let Some(body) = self.download(&path)? else {
            return Ok(None);
        };
        let host = || self.unexpected();
        end_of(body.take(LOG_READ), LOG_KEPT)
            .map(Some)
            .map_err(|_| host())
    }

    /// Runs the jobs again that did not pass, or all of them. GitLab knows only the first.
    pub fn run_again(&self, project: &Project, id: u64, only_failed: bool) -> Result<()> {
        let path = if self.runs_service()? == Service::GitLab {
            format!("{}/pipelines/{id}/retry", home(project))
        } else {
            let what = if only_failed {
                "rerun-failed-jobs"
            } else {
                "rerun"
            };
            format!("/repos/{}/actions/runs/{id}/{what}", project.path)
        };
        self.change(&path)
    }

    pub fn cancel_run(&self, project: &Project, id: u64) -> Result<()> {
        let path = if self.runs_service()? == Service::GitLab {
            format!("{}/pipelines/{id}/cancel", home(project))
        } else {
            format!("/repos/{}/actions/runs/{id}/cancel", project.path)
        };
        self.change(&path)
    }

    /// Starts a job that waits for a person. Only GitLab has such jobs.
    pub fn start_job(&self, job: &Job) -> Result<()> {
        if self.runs_service()? != Service::GitLab {
            return Err(self.unexpected());
        }
        self.change(&format!("{}/jobs/{}/play", job.home, job.id))
    }

    fn change(&self, path: &str) -> Result<()> {
        self.post(path, &json!({}))
            .map_err(|error| self.explained(error, "Read and write"))
    }

    /// Says which right is missing. The services only say that one is.
    fn explained(&self, error: Error, actions: &str) -> Error {
        let Error::Forbidden { said } = error else {
            return error;
        };
        let right = match self.service {
            Service::GitLab => {
                "the scope api, and your role in the project must allow it".to_owned()
            }
            _ => format!("the scope repo, or Actions: {actions} if it is a fine-grained one"),
        };
        Error::Refused {
            said: format!("{}. The token needs {right}.", said.trim_end_matches('.')),
        }
    }

    fn runs_service(&self) -> Result<Service> {
        if self.service.has_runs() {
            Ok(self.service)
        } else {
            Err(self.unexpected())
        }
    }
}

fn home(project: &Project) -> String {
    format!("/projects/{}", encode(&project.path, false))
}

/// Reads everything and keeps the last `kept` bytes, from the beginning of a line.
fn end_of(mut from: impl std::io::Read, kept: usize) -> std::io::Result<Log> {
    let mut log = Log::default();
    let mut piece = vec![0; 64 * 1024];
    loop {
        let count = from.read(&mut piece)?;
        if count == 0 {
            break;
        }
        log.text.extend_from_slice(&piece[..count]);
        // Moving the rest costs time, so it waits until there is enough to throw away.
        if log.text.len() > 2 * kept {
            log.text.drain(..log.text.len() - kept);
            log.is_cut = true;
        }
    }
    if log.text.len() > kept {
        log.text.drain(..log.text.len() - kept);
        log.is_cut = true;
    }
    if log.is_cut
        && let Some(end) = log.text.iter().position(|byte| *byte == b'\n')
    {
        log.text.drain(..=end);
    }
    Ok(log)
}

fn text(value: &Value, path: &str) -> String {
    let text = value.pointer(path).and_then(Value::as_str);
    text.unwrap_or_default().to_owned()
}

fn moment(value: &Value, key: &str) -> Option<i64> {
    seconds(value.get(key)?.as_str()?)
}

fn state(word: &str) -> RunState {
    match word {
        "success" | "neutral" => RunState::Passed,
        "failure" | "failed" | "timed_out" | "startup_failure" => RunState::Failed,
        "cancelled" | "canceled" | "stale" => RunState::Cancelled,
        "skipped" => RunState::Skipped,
        "manual" | "action_required" | "waiting" => RunState::Manual,
        "running" | "in_progress" | "canceling" => RunState::Running,
        _ => RunState::Waiting,
    }
}

/// GitHub says apart whether it is over and how it ended.
fn ending(value: &Value) -> RunState {
    let word = value.get("conclusion").and_then(Value::as_str);
    match word.filter(|word| !word.is_empty()) {
        Some(word) => state(word),
        None => state(&text(value, "/status")),
    }
}

fn workflow_run(value: &Value) -> Option<Run> {
    let state = ending(value);
    let began = moment(value, "run_started_at").or_else(|| moment(value, "created_at"))?;
    Some(Run {
        id: value.get("id")?.as_u64()?,
        number: value.get("run_number")?.as_u64()?,
        title: text(value, "/display_title"),
        workflow: text(value, "/name"),
        branch: text(value, "/head_branch"),
        commit: value.get("head_sha")?.as_str()?.to_owned(),
        author: text(value, "/actor/login"),
        state,
        began,
        ended: moment(value, "updated_at").filter(|_| !state.is_going()),
        page: text(value, "/html_url"),
    })
}

fn workflow_job(value: &Value, home: &str) -> Option<Job> {
    let steps = value.get("steps").and_then(Value::as_array);
    let steps = steps.into_iter().flatten().filter_map(|step| {
        Some(Step {
            number: step.get("number")?.as_u64()?,
            name: text(step, "/name"),
            state: ending(step),
            began: moment(step, "started_at"),
            ended: moment(step, "completed_at"),
        })
    });
    Some(Job {
        id: value.get("id")?.as_u64()?,
        name: text(value, "/name"),
        stage: String::new(),
        state: ending(value),
        may_fail: false,
        began: moment(value, "started_at"),
        ended: moment(value, "completed_at"),
        page: text(value, "/html_url"),
        steps: steps.collect(),
        home: home.to_owned(),
    })
}

fn pipeline(value: &Value) -> Option<Run> {
    let id = value.get("id")?.as_u64()?;
    let state = state(value.get("status")?.as_str()?);
    // The list has only when something was changed last.
    let ended = moment(value, "finished_at").or_else(|| moment(value, "updated_at"));
    let branch = text(value, "/ref");
    // The pipeline of a merge request runs on a name that nobody has given.
    let branch = match branch.strip_prefix("refs/merge-requests/") {
        Some(rest) => format!("!{}", rest.split('/').next().unwrap_or(rest)),
        None => branch,
    };
    Some(Run {
        id,
        number: id,
        title: text(value, "/name"),
        workflow: String::new(),
        branch,
        commit: value.get("sha")?.as_str()?.to_owned(),
        author: text(value, "/user/username"),
        state,
        // The list of a merge request may leave the times out.
        began: moment(value, "started_at")
            .or_else(|| moment(value, "created_at"))
            .unwrap_or_default(),
        ended: ended.filter(|_| !state.is_going()),
        page: text(value, "/web_url"),
    })
}

fn pipeline_job(value: &Value, home: &str) -> Option<Job> {
    Some(Job {
        id: value.get("id")?.as_u64()?,
        name: text(value, "/name"),
        stage: text(value, "/stage"),
        state: state(value.get("status")?.as_str()?),
        may_fail: value.get("allow_failure").and_then(Value::as_bool) == Some(true),
        began: moment(value, "started_at"),
        ended: moment(value, "finished_at"),
        page: text(value, "/web_url"),
        steps: Vec::new(),
        home: home.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_log_is_kept_from_its_end() {
        let text = "one\ntwo\nthree\nfour\n";
        let log = end_of(text.as_bytes(), 10).unwrap_or_default();
        assert!(log.is_cut);
        assert_eq!(log.text, b"four\n");
        let log = end_of(text.as_bytes(), 100).unwrap_or_default();
        assert_eq!((log.text.as_slice(), log.is_cut), (text.as_bytes(), false));
    }

    #[test]
    fn the_newest_run_of_every_workflow_counts() {
        let run = |id: u64, workflow: &str, state| Run {
            id,
            number: id,
            title: String::new(),
            workflow: workflow.into(),
            branch: "main".into(),
            commit: "a".into(),
            author: String::new(),
            state,
            began: i64::try_from(id).unwrap_or_default(),
            ended: None,
            page: String::new(),
        };
        let first = run(1, "test", RunState::Failed);
        let again = run(2, "test", RunState::Passed);
        let other = run(3, "docs", RunState::Skipped);
        assert_eq!(
            state_of([&other, &again, &first]),
            Some(RunState::Passed),
            "it was repaired"
        );
        assert_eq!(state_of([&first, &other]), Some(RunState::Failed));
        assert_eq!(state_of([]), None);
    }
}
