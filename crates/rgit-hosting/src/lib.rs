//! The services where repositories live. Knows their addresses and their pull requests.
//!
//! No UI, no Git and no secrets of its own: a token comes in, and is never stored or shown.

mod azure;
mod bitbucket;
mod client;
mod draft;
mod mine;
mod project;
mod review;
mod runs;
mod stack;

pub use client::{Checks, Client, Error, Listed, Request, Result, detect, detect_at};
pub use draft::{Decision, Draft, Passage, Proposal, Sent, passages, suggestion};
pub use mine::{Matter, Role, Verdict};
pub use project::{Project, Service, host_of};
pub use review::{Place, Remark, Review, Thread, seconds};
pub use runs::{Job, Log, Run, RunState, Runs, Step, state_of};
pub use stack::{Merged, Stacked};
