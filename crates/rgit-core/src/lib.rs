//! The engine of RGit: everything that can be done to a repository, without a window.
//!
//! - [`Repo`] reads: [`Refs`], [`Status`] and history, in pages that are already laid out.
//! - [`Operation`] describes a change as plain data. [`Repo::risks`] says what it would destroy,
//!   [`Repo::perform`] runs it, and the returned [`Step`] takes it back.
//! - [`Journal`] is the undo and redo history made of those steps.
//!
//! Every function that takes a [`Repo`] may block: call it from a background task.
//! The reasoning is in `docs/architecture.md`.

mod aligned;
mod asked;
mod bisect;
mod command;
mod conflict;
mod content;
mod credential;
mod details;
mod diff;
mod editor;
mod error;
mod forecast;
mod headway;
mod hex;
mod history;
mod ignore;
mod index;
mod inspect;
mod journal;
mod large;
mod lost;
mod modules;
mod navigate;
mod operation;
mod overlap;
mod passage;
mod people;
mod proposal;
mod refs;
mod repo;
mod risk;
mod search;
mod since;
mod snapshot;
mod split;
mod stack;
mod stash;
mod statistics;
mod status;
mod suggestion;
mod tree;
mod typed;
mod undo;
mod wording;

/// Seconds east of UTC on this computer, now.
pub fn local_offset() -> i32 {
    gix::date::Time::now_local_or_utc().offset
}

pub use aligned::{Aligned, Numbered};
pub use asked::{LogEntry, LogFilter, hide_secrets, is_private};
pub use bisect::{Bisect, Verdict};
pub use command::{GitCommand, Stop};
pub use conflict::{Choice, Conflicts, Part, Seen, Side, shown};
pub use content::{Content, Contents};
pub use credential::{credential, forget_token, keep_token, token};
pub use details::{BlameLine, Details, FileVersion};
pub use diff::{Comparison, FileChange, FileDiff, Hunk, Line, LineKind};
pub use editor::Editor;
pub use error::{Error, Result};
pub use forecast::{Clash, Forecast, Touch};
pub use gix::ObjectId;
pub use headway::{Headway, News, Stage, Watch};
pub use history::{Commit, PAGE_ROWS, Page};
pub use ignore::pattern_for;
pub use inspect::{Finding, Rules, Trouble};
pub use journal::{Journal, Step};
pub use lost::{Left, Lost};
pub use modules::Module;
pub use navigate::{Index, Look, Meaning, Target, Version};
pub use operation::{
    Operation, Planned, PlannedAction, Progress, ResetMode, StageLines, WorktreeFrom,
};
pub use overlap::Overlap;
pub use passage::Story;
pub use people::{Identity, Unsent};
pub use proposal::propose;
pub use refs::{Branch, Head, Refs, RemoteBranch, Tag, Upstream, Worktree};
pub use repo::{Divergence, Outcome, Repo};
pub use rgit_symbols::Kind;
pub use risk::Risk;
pub use search::{Found, Search, Sought};
pub use since::Since;
pub use snapshot::Snapshot;
pub use split::{Piece, Portion, Share};
pub use stack::{Floor, Link, Moving, On, Outlook, Own, Sending, Sent, Stack};
pub use stash::Stash;
pub use statistics::{
    Big, Bucket, Day, Digest, Fact, Person, Ranked, SIZES, Slice, Span, Statistics, TREND, Totals,
    Touched, WEEKS,
};
pub use status::{Change, Counts, FileStatus, Status};
pub use suggestion::Suggestion;
pub use tree::{FileBody, FileContent, Node, NodeKind, Tree, TwoSides};
pub use typed::{Answer, Refusal, Typed};
pub use wording::{Colleague, issue_of};
