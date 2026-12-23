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
    let (mut first, mut commits, mut width) = (None, 0, 0);
    repo.read_history(&refs, refs.tips(), |page| {
        first.get_or_insert_with(|| history.elapsed());
        commits += page.commits.len();
        width = width.max(page.graph.width());
        ControlFlow::Continue(())
    })?;
    println!("first page     {:>9.1?}", first.unwrap_or_default());
    println!(
        "whole history  {:>9.1?}  ({commits} commits, {width} lanes)",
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
    Ok(())
}
