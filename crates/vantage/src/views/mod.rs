//! Dashboard views rendered inside the viewport and inspector.
//!
//! Every module here adds `impl VantageApp` methods; the root view composes
//! them without reaching across view modules directly.

pub mod add_repo_modal;
pub mod commit_extras;
pub mod dashboard;
pub mod diff_search;
pub mod diff_syntax;
pub mod diff_view;
#[allow(dead_code)]
pub mod inspector;
#[allow(dead_code)]
pub mod pending_changes;
#[allow(dead_code)]
pub mod rail;
pub mod repo_drawer;
#[allow(dead_code)]
pub mod repo_table;
pub mod settings;
#[allow(dead_code)]
pub mod sidebar;
#[allow(dead_code)]
pub mod status_bar;
#[allow(dead_code)]
pub mod topbar;
#[allow(dead_code)]
pub mod viewport;
pub mod workbench;
