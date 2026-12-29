//! RGit for AI assistants: a server that speaks MCP over stdin and stdout.
//!
//! `rgit --mcp` runs [`run`], without a window. It reads repositories by itself. What changes
//! something goes through the [`door`] to the open window, where the user is asked and where the
//! undo lives.
//!
//! Only projects the user has allowed are open, and [`Access`] is read again for every call.

mod access;
pub mod door;
mod house;
mod logs;
mod plan;
mod protocol;
mod read;
mod tools;
mod words;

use std::{io, path::PathBuf, sync::Arc};

pub use access::{Access, Account, Allowed, Assistants, Edits};
pub use house::House;
pub use plan::{Plan, plan};
pub use protocol::serve;

/// Answers the assistant that has started this program, until it goes. `session` is the file
/// with the settings of RGit.
///
/// # Errors
///
/// When the assistant cannot be read or written to.
pub fn run(session: PathBuf) -> io::Result<()> {
    serve(
        io::stdin().lock(),
        io::stdout(),
        Arc::new(House::new(session)),
    )
}
