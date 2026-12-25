//! The RGit application: windows and views over `rgit-core`.
//!
//! State flows one way. A view sends an action, [`workspace`] hands it to the [`project`] on the
//! screen, [`repository`] runs it in the background and publishes the result, and the views draw
//! what they find there.

mod about;
pub mod actions;
pub mod activity;
mod additions;
mod ansi;
pub mod authors;
mod chart;
pub mod choices;
mod clashes;
mod command_history;
pub mod commands;
pub mod completion;
mod conflict;
pub mod connect;
mod controls;
mod dialogs;
pub mod diff;
pub mod discussion;
mod doubts;
mod effects;
pub mod explorer;
pub mod files;
mod graph;
pub mod history;
mod hosting;
mod hunt;
pub mod inbox;
mod lettering;
mod logo;
pub mod lost;
pub mod merge;
mod mine;
pub mod motion;
mod overview;
mod palette;
mod panorama;
pub mod project;
mod push;
pub mod rail;
pub mod repository;
pub mod runs;
pub mod search;
mod services;
pub mod session;
mod settings;
mod sidebar;
mod spotlight;
pub mod stacks;
mod stage;
mod start;
pub mod state;
pub mod summary;
mod syntax;
pub mod terminal;
pub mod theme;
mod time;
mod trail;
pub mod update;
pub mod workspace;
mod worktrees;
