//! The services where repositories live. Knows their addresses and their pull requests.
//!
//! No UI, no Git and no secrets of its own: a token comes in, and is never stored or shown.

mod client;
mod project;

pub use client::{Checks, Client, Error, Listed, Request, Result};
pub use project::{Project, Service};
