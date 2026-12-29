//! Pipelines of a service, and what a failed job has printed.

use rgit_core::{Repo, hide_secrets};
use rgit_hosting::{Client, Job, Project, Run, RunState, Runs};
use serde::Deserialize;

use crate::{
    House,
    read::{About, Said, told},
    words::{Answer, count, date},
};

const RUNS: usize = 20;
/// Lines around the first error.
const BEFORE: usize = 60;
const AFTER: usize = 200;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Watched {
    project: Option<String>,
    branch: Option<String>,
    only_failed: bool,
    run: Option<u64>,
    job: Option<u64>,
}

impl About for Watched {
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

pub fn pipelines(repo: &Repo, asked: &Watched, house: &House) -> Said {
    let (client, project) = service(repo, house)?;
    let said = |error: rgit_hosting::Error| error.to_string();
    let Some(id) = asked.run else {
        if asked.job.is_some() {
            return Err("Say to which run the job belongs.".into());
        }
        let which = match (&asked.branch, asked.only_failed) {
            (Some(branch), _) => Runs::Branch(branch.clone()),
            (None, true) => Runs::Failed,
            (None, false) => Runs::All,
        };
        let runs = client.runs(&project, &which).map_err(said)?;
        let runs = runs.iter();
        let runs = runs.filter(|run| !asked.only_failed || run.state == RunState::Failed);
        let mut answer = Answer::default();
        for run in runs.take(RUNS) {
            answer.line(described(run));
        }
        let text = answer.end("Ask for one branch.");
        return Ok(if text.is_empty() {
            "There is no run.".into()
        } else {
            text
        });
    };
    let (run, jobs) = client.run(&project, id).map_err(said)?;
    let mut answer = Answer::default();
    let chosen = match asked.job {
        Some(id) => Some(
            jobs.iter()
                .find(|job| job.id == id)
                .ok_or("This run has no such job.")?,
        ),
        None => {
            answer.line(described(&run));
            answer.line(format!("{}:", count(jobs.len(), "job")));
            for job in &jobs {
                answer.line(format!(
                    "- job {}: {} {}, {:?}",
                    job.id, job.stage, job.name, job.state
                ));
                for step in job
                    .steps
                    .iter()
                    .filter(|step| step.state == RunState::Failed)
                {
                    answer.line(format!("    failed at the step “{}”", step.name));
                }
            }
            // What everybody asks next.
            let failed = |may_fail| {
                move |job: &&Job| job.state == RunState::Failed && job.may_fail == may_fail
            };
            let hard = jobs.iter().find(failed(false));
            hard.or_else(|| jobs.iter().find(failed(true)))
        }
    };
    if let Some(job) = chosen {
        answer.line(format!("\nLog of “{}” around the first error:", job.name));
        match client.log(job).map_err(said)? {
            Some(log) => {
                let text = plain(&String::from_utf8_lossy(&log.text));
                for line in excerpt(&hide_secrets(&text)) {
                    if !answer.line(line) {
                        break;
                    }
                }
            }
            None => {
                answer.line("There is no log yet, or it was deleted.");
            }
        }
    }
    Ok(answer.end("Ask for one job."))
}

fn described(run: &Run) -> String {
    format!(
        "run {}: {:?}, {} on {}, “{}” by {}, {}",
        run.id,
        run.state,
        run.workflow,
        run.branch,
        run.title,
        run.author,
        date(run.began)
    )
}

/// The account for the first remote that has one, `origin` before all others.
fn service(repo: &Repo, house: &House) -> Result<(Client, Project), String> {
    let accounts = house.access().accounts;
    let known = |host: &str| {
        let mut accounts = accounts.iter();
        accounts
            .find(|one| one.host.eq_ignore_ascii_case(host))
            .map(|one| one.service)
    };
    let mut remotes = told(repo.remotes())?;
    remotes.sort_by_key(|(name, _)| name != "origin");
    let project = remotes
        .iter()
        .find_map(|(_, url)| Project::of_known_remote(url, known))
        .ok_or("This project has no remote on a service RGit knows.")?;
    if !project.service.has_runs() {
        return Err(format!(
            "RGit cannot read pipelines of {} yet.",
            project.service.name()
        ));
    }
    let account = accounts
        .iter()
        .find(|one| one.host.eq_ignore_ascii_case(&project.host));
    let account = account.ok_or_else(|| {
        format!("No account for {} is connected. The user can do that in RGit, in the settings, under Accounts.", project.host)
    })?;
    Ok((house.connect(account)?, project))
}

/// Without colours and what else moves the cursor.
fn plain(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        match letter {
            '\u{1b}' => {
                if letters.next_if_eq(&'[').is_some() {
                    while letters.next_if(|one| !('@'..='~').contains(one)).is_some() {}
                    letters.next();
                }
            }
            '\r' if letters.peek() == Some(&'\n') => {}
            // A line that was written over again and again.
            '\r' => clean.push('\n'),
            letter => clean.push(letter),
        }
    }
    clean
}

/// The lines around the first error, or the last ones.
fn excerpt(text: &str) -> Vec<&str> {
    let lines: Vec<_> = text.lines().collect();
    let is_error = |line: &&str| {
        let line = line.to_ascii_lowercase();
        let marks = [
            "##[error]",
            "error:",
            "error[",
            "failed",
            "fatal:",
            "panicked at",
            "exception",
        ];
        // A summary such as "0 failed" is good news.
        marks.iter().any(|mark| line.contains(mark)) && !line.contains(" 0 failed")
    };
    let Some(first) = lines.iter().position(is_error) else {
        let from = lines.len().saturating_sub(AFTER);
        return lines[from..].to_vec();
    };
    let from = first.saturating_sub(BEFORE);
    let to = lines.len().min(first + AFTER);
    let mut shown = lines[from..to].to_vec();
    // How it ended is worth knowing, too.
    let rest = to.max(lines.len().saturating_sub(20));
    if rest > to {
        shown.push("[…]");
    }
    shown.extend(&lines[rest..]);
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_is_shown_around_its_error() {
        let mut lines: Vec<_> = (0..1000).map(|line| format!("line {line}")).collect();
        lines[500] = "\u{1b}[31merror: it broke\u{1b}[0m".into();
        lines[100] = "ok: 3 passed, 0 failed".into();
        let text = plain(&lines.join("\r\n"));
        let shown = excerpt(&text);
        assert_eq!(shown[0], "line 440");
        assert_eq!(shown[60], "error: it broke");
        assert_eq!(shown.last(), Some(&"line 999"));
        assert!(shown.contains(&"[…]"));
        assert_eq!(excerpt("a\nb"), ["a", "b"]);
    }
}
