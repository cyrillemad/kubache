//! Kubache alpha launcher: local state and logic.

pub mod api;
pub mod app;
pub mod baked;
pub mod game;
pub mod installed;
pub mod keyfile;
pub mod messages;
pub mod paths;
pub mod pin;
pub mod proxy;
pub mod selfupdate;
pub mod ui;
pub mod update;
pub mod worker;

pub use paths::DataDirs;
