//! `just measure <path>`: how long the parts of opening a repository take.
#![allow(clippy::print_stdout, reason = "it is a command line tool")]

use std::{ops::ControlFlow, time::Instant};

use rgit_core::Repo;

fn main() -> rgit_core::Result<()> {
    let path = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let start = Instant::now();
    let repo = Repo::discover(path)?;
    let refs = repo.refs()?;
    println!(
        "refs           {:>9.1?}  ({} names)",
        start.elapsed(),
        refs.tips().len()
    );

    let status = Instant::now();
    let files = repo.status()?.files.len();
    println!("status         {:>9.1?}  ({files} files)", status.elapsed());

    let history = Instant::now();
    let (mut first, mut commits, mut width, mut unsent) = (None, 0, 0, 0);
    repo.read_history(&refs, refs.tips(), |page| {
        first.get_or_insert_with(|| history.elapsed());
        commits += page.commits.len();
        unsent += page.commits.iter().filter(|one| !one.is_published).count();
        width = width.max(page.graph.width());
        ControlFlow::Continue(())
    })?;
    println!("first page     {:>9.1?}", first.unwrap_or_default());
    println!(
        "whole history  {:>9.1?}  ({commits} commits, {unsent} not published, {width} lanes)",
        history.elapsed()
    );

    let Some(head) = refs.head.id() else {
        return Ok(());
    };
    let files = Instant::now();
    let tree = repo.tree(head, None)?.unwrap_or_default();
    println!(
        "all files      {:>9.1?}  ({} files)",
        files.elapsed(),
        tree.files()
    );
    let search = Instant::now();
    let found = tree.search("file rs 77", 500).len();
    println!("search         {:>9.1?}  ({found} found)", search.elapsed());
    let last = Instant::now();
    let names = repo.last_changes(head, "")?.len();
    println!("last changes   {:>9.1?}  ({names} names)", last.elapsed());

    println!("-- after opening, in the background");
    let part = |name: &str, begin: Instant, count: usize| {
        println!("{name:<14} {:>9.1?}  ({count})", begin.elapsed());
    };
    let begin = Instant::now();
    let mut count = 0;
    for branch in &refs.branches {
        count += usize::from(repo.divergence(branch)?.is_some());
    }
    part("divergence", begin, count);
    let begin = Instant::now();
    let main = repo.main_branch(&refs);
    part("main branch", begin, main.iter().count());
    if let (Some(current), Some(main)) = (refs.head.branch(), &main) {
        let begin = Instant::now();
        let chain = repo.chain(&refs, current, main).map_or(0, |one| one.len());
        part("chain", begin, chain);
    }
    let begin = Instant::now();
    let count = repo.stacks(&refs)?.len();
    part("stacks", begin, count);
    let begin = Instant::now();
    let count = repo.remotes()?.len() + repo.modules()?.len();
    let _ = (repo.identity(), repo.progress(), repo.stopped_at());
    let count = count + repo.bisect()?.iter().count();
    part("small things", begin, count);
    let tips: Vec<_> = refs
        .branches
        .iter()
        .map(|branch| branch.id)
        .take(8)
        .collect();
    let begin = Instant::now();
    let count = repo.forecast(head, &tips)?.len();
    part("forecast of 8", begin, count);
    let paths: Vec<_> = repo
        .status()?
        .files
        .iter()
        .map(|file| file.name())
        .collect();
    let begin = Instant::now();
    let count = repo.overlaps(&refs, &paths)?.len();
    part("overlaps", begin, count);
    let begin = Instant::now();
    let count = repo.sizes(5_000)?.len();
    part("sizes", begin, count);
    Ok(())
}
