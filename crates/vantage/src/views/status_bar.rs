//! Window status bar — the 24 px strip under the workbench.
//!
//! This strip reports workspace-wide health, not the selected repository:
//! its branch, dirty flag and sync counts already appear in the header, the
//! sidebar rows and the inspector, so repeating them here was noise. Instead
//! the bar answers "does anything need me across the whole workspace?", how
//! fresh the last fetch is, and which Vantage build is running.

use std::time::Duration;

use gpui::{div, prelude::*, px, Context, Div, Styled};

use crate::app::VantageApp;
use crate::model::RepoSyncState;
use crate::theme::{TextArea, Theme, FONT_MONO};
use crate::ui::{icon, IconSize, Txt};

pub const STATUS_BAR_HEIGHT: f32 = 24.0;

impl VantageApp {
    pub fn render_status_bar(&mut self, _cx: &mut Context<Self>) -> Div {
        let theme = self.theme;

        let fallback = self.repos.is_empty();
        let dirty = self
            .repos
            .iter()
            .filter(|repo| !repo.uncommitted_files.is_empty())
            .count();
        let unpushed = self
            .repos
            .iter()
            .filter(|repo| repo.ahead_count > 0)
            .count();
        let behind = self
            .repos
            .iter()
            .filter(|repo| repo.behind_count > 0 || repo.sync_state == RepoSyncState::Conflict)
            .count();
        let attention = self
            .repos
            .iter()
            .filter(|repo| repo.needs_attention() || repo.ahead_count > 0)
            .count();

        let mut left = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w(px(0.0))
            .text_size(px(10.0));

        if fallback {
            left = left.child(div().fg(theme.text_meta).child("No workspace selected"));
        } else if attention == 0 {
            left = left
                .child(icon("circle-check-big", IconSize::Xs, theme.status_green))
                .child(
                    div()
                        .medium()
                        .fg(theme.text_app)
                        .child("All repositories in sync"),
                );
        } else {
            let noun = if attention == 1 { "repo" } else { "repos" };
            let verb = if attention == 1 { "needs" } else { "need" };
            left = left
                .child(icon("alert-triangle", IconSize::Xs, theme.status_amber))
                .child(
                    div()
                        .medium()
                        .fg(theme.text_app)
                        .child(format!("{attention} {noun} {verb} attention")),
                )
                .child(div().fg(theme.text_dim).child("·"))
                .child(
                    div()
                        .min_w(px(0.0))
                        .truncate()
                        .fg(theme.text_meta)
                        .child(breakdown(dirty, unpushed, behind)),
                );
        }

        // No repositories means no fetch to date; the stamp only describes the
        // workspace that is actually open.
        if let Some(fetched_at) = self.last_fetch_at.filter(|_| !fallback) {
            left = left.child(div().fg(theme.text_dim).child("·")).child(
                div().flex_shrink_0().fg(theme.text_meta).child(format!(
                    "Last fetched: {}",
                    relative_age(fetched_at.elapsed())
                )),
            );
        }

        status_shell(&theme).child(left).child(
            div()
                .flex_shrink_0()
                .scaled_fam(FONT_MONO, 9.5, px(13.0), TextArea::Interface)
                .medium()
                .fg(theme.text_app)
                .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
        )
    }
}

/// The shared chrome: one 24 px row, never taller than the strip it lives in.
fn status_shell(theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .h(px(STATUS_BAR_HEIGHT))
        .flex_shrink_0()
        .px(px(12.0))
        .bg(theme.panel)
        .border_t_1()
        .border_color(theme.divider)
}

/// What is wrong, in the order a user usually fixes it. Only the non-zero
/// parts are shown so an all-clean workspace stays a single short line.
fn breakdown(dirty: usize, unpushed: usize, behind: usize) -> String {
    let mut parts = Vec::new();
    if dirty > 0 {
        parts.push(format!("{dirty} with changes"));
    }
    if unpushed > 0 {
        parts.push(format!("{unpushed} to push"));
    }
    if behind > 0 {
        parts.push(format!("{behind} behind"));
    }
    parts.join(" · ")
}

/// Coarse age for the last-fetch stamp: precise enough to trust, stable
/// enough that it does not need its own repaint timer.
fn relative_age(elapsed: Duration) -> String {
    let minutes = elapsed.as_secs() / 60;
    match minutes {
        0 => "just now".to_string(),
        1..=59 => format!("{minutes}m ago"),
        60..=1_439 => format!("{}h ago", minutes / 60),
        _ => format!("{}d ago", minutes / 1_440),
    }
}

#[cfg(test)]
mod tests {
    use super::relative_age;
    use std::time::Duration;

    #[test]
    fn relative_age_coarsens_with_distance() {
        assert_eq!(relative_age(Duration::from_secs(0)), "just now");
        assert_eq!(relative_age(Duration::from_secs(59)), "just now");
        assert_eq!(relative_age(Duration::from_secs(4 * 60)), "4m ago");
        assert_eq!(relative_age(Duration::from_secs(59 * 60)), "59m ago");
        assert_eq!(relative_age(Duration::from_secs(60 * 60)), "1h ago");
        assert_eq!(relative_age(Duration::from_secs(23 * 3_600)), "23h ago");
        assert_eq!(relative_age(Duration::from_secs(24 * 3_600)), "1d ago");
        assert_eq!(relative_age(Duration::from_secs(48 * 3_600)), "2d ago");
    }
}
