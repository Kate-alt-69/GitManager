//! GitManager's GPUI Kit desktop surfaces.
//!
//! Main and Mini are presentation clients. Repository state, notifications,
//! preferences, and TaskManager operations remain owned by gitmanager.server.

pub mod activity_detail;
pub mod commit_viewer_detail;
mod icons;
mod setting_troubleshoot_detail;
pub mod main_view;
pub mod mini;
pub mod mini_config;
pub mod repo_cards;
pub mod repo_detail;
pub mod server;
