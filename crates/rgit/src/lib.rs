//! The RGit application: windows and views over `rgit-core`.
//!
//! State flows one way. A view sends an action, [`workspace`] hands it to the [`project`] on the
//! screen, [`repository`] runs it in the background and publishes the result, and the views draw
//! what they find there.

pub mod actions;
pub mod controls;
mod dialogs;
pub mod diff;
pub mod files;
mod graph;
pub mod history;
mod hosting;
mod lettering;
pub mod merge;
mod motion;
mod overview;
mod palette;
mod panorama;
pub mod project;
mod push;
pub mod repository;
pub mod session;
mod sidebar;
mod stage;
mod start;
mod syntax;
pub mod theme;
mod time;
pub mod workspace;
