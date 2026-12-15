//! GitManager's GPUI Kit desktop surfaces.
//!
//! Main and Mini are presentation clients. Repository state, notifications,
//! preferences, and TaskManager operations remain owned by gitmanager.server.

pub mod account_token_mini;
pub mod action_notif_mini;
pub mod action_run_mini;
pub mod git_files_mini;
pub mod activity_detail;
pub mod commit_mini;
pub mod commit_viewer_detail;
pub mod icons;
mod setting_accounts_detail;
mod setting_troubleshoot_detail;
pub mod main_view;
pub mod mini;
pub mod mini_config;
pub mod repo_cards;
pub mod repo_detail;
pub mod server;
pub mod setup_mini;
pub mod syntax;
