//! Repository workbench: the full-screen repository view.
//!
//! Opening a workspace swaps the viewport for this view: a single-line
//! toolbar (back to All Repos, the repo/branch crumb, the section tabs and the
//! git actions), then the selected tab's body. `Changes` pairs a 340px file
//! index and commit composer with the unified diff canvas; `Commits`,
//! `Branches` and `Pull Requests` fill the body directly.
//!
//! Everything here reads the state the inspector already uses, so the two
//! surfaces always agree about staging, previews and details.

use gpui::{
    div, point, prelude::*, px, AnyElement, BoxShadow, ClipboardItem, Context, Div, FontWeight,
    IntoElement, MouseButton, Rgba, SharedString, Stateful, Styled, StyledText, TextRun, Window,
};

use crate::app::{DetailsState, FieldId, InspectorTab, RepoOp, TagPromptKind, VantageApp};
use crate::model::{
    file_status_code, BranchInfo, ChangedFile, CommitEntry, DiffContext, DiffView,
    FileChangeStatus, NavSection, PreviewKind, PreviewLine, Repository,
};
use crate::theme::{
    alpha, scaled_px, RepoglanceTokens, StatusPair, TextArea, Theme, REPOGLANCE_FONT_MONO,
    REPOGLANCE_FONT_SANS, W_BOLD, W_MEDIUM, W_SEMIBOLD,
};
use crate::ui::DelayedTooltip;
use crate::ui::{icon, label_tooltip, spinner, FieldVariant, IconSize, Txt};
use crate::views::diff_search::{file_matches_filter, DiffMatch, Highlight};
use crate::views::diff_syntax::{highlighted_runs, Language, TokenKind};
use crate::views::diff_view::{expand_tabs, split_rows, SplitRow};
use crate::views::inspector::is_image_path;

// ---- design tokens -------------------------------------------------------

/// Width of the Changes tab's file index column. The review asks for 320px;
/// the column still gives way on narrow windows so the diff keeps usable
/// width. The review's 260-440px resizable range is omitted because this view
/// has no splitter.
const CHANGES_COLUMN_WIDTH: f32 = 320.0;
/// Height of the diff panel's file toolbar.
const DIFF_TOOLBAR_HEIGHT: f32 = 48.0;
/// Control radius: rows, buttons and compact chips.
const CONTROL_RADIUS: f32 = 8.0;
/// Dialog panel radius: the RepoGlance v3 card corner.
const CARD_RADIUS: f32 = 14.0;
/// Bordered list container radius.
const LIST_RADIUS: f32 = 10.0;
/// Height of the workbench toolbar (the design's 52px detail header).
const TOOLBAR_HEIGHT: f32 = 52.0;
/// Below this viewport width the toolbar drops its word labels so every
/// control still fits on one line.
const COMPACT_TOOLBAR_WIDTH: f32 = 1100.0;
/// Width of each line-number gutter in the diff view (design `48px`).
const GUTTER_WIDTH: f32 = 48.0;
/// Width of the diff sign column (design `24px`).
const SIGN_WIDTH: f32 = 24.0;
/// Radius of the toolbar's grouped buttons (review: `8px`).
const TOOL_RADIUS: f32 = 8.0;
/// Radius of the active tab chip inside the segmented control (review: `6px`).
const SEGMENT_RADIUS: f32 = 6.0;
/// Height of the toolbar controls and the fetch/pull/push pill.
const TOOLBAR_CONTROL_HEIGHT: f32 = 30.0;
/// Height of one file row in the changes index.
const FILE_ROW_HEIGHT: f32 = 32.0;
/// Painted size of the file-row checkbox.
const FILE_CHECKBOX_SIZE: f32 = 14.0;
/// Painted size of the file-status badge.
const FILE_BADGE_SIZE: f32 = 18.0;
/// Type steps between the shared 12/14/16/20 scale.
const TEXT_13: f32 = 13.0;
const TEXT_12_5: f32 = 12.5;
const TEXT_11_5: f32 = 11.5;
const TEXT_11: f32 = 11.0;
const TEXT_10_5: f32 = 10.5;

/// The four sections of the repository dialog.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkbenchTab {
    Changes,
    Commits,
    Branches,
    PullRequests,
}

impl VantageApp {
    pub fn render_workbench(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(repo) = self.selected_repo().cloned() else {
            return div().into_any_element();
        };
        let theme = self.theme;
        let t = theme.repoglance;
        let tab = self.active_workbench_tab();
        let compact = f32::from(window.viewport_size().width) < COMPACT_TOOLBAR_WIDTH;
        // macOS traffic lights sit at (20, 14) inside the 52px header; keep
        // the toolbar's first control clear of them just like the dashboard.
        // The workbench is full-bleed now, so this is the whole clearance.
        let toolbar_left_pad = if cfg!(target_os = "macos") && !window.is_fullscreen() {
            px(84.0)
        } else {
            px(16.0)
        };
        let operation_banner = self.render_operation_banner(&repo, cx);
        div()
            .debug_selector(|| "workbench".to_string())
            .flex()
            .flex_col()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .overflow_hidden()
            .bg(t.win)
            .child(self.render_workbench_toolbar(&repo, tab, compact, toolbar_left_pad, cx))
            .when_some(self.render_detached_banner(&repo, cx), |this, banner| {
                this.child(banner)
            })
            .when_some(operation_banner, |shell, banner| {
                shell.child(div().px(px(12.0)).pt(px(10.0)).child(banner))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(match tab {
                        WorkbenchTab::Changes => self
                            .render_changes_workbench(&repo, window, cx)
                            .into_any_element(),
                        WorkbenchTab::Commits => self.render_commits_panel(&repo, cx),
                        WorkbenchTab::Branches => self.render_branches_panel(&repo, window, cx),
                        WorkbenchTab::PullRequests => self.render_pull_requests_panel(),
                    }),
            )
            .into_any_element()
    }

    fn active_workbench_tab(&self) -> WorkbenchTab {
        if self.workbench_prs_tab {
            return WorkbenchTab::PullRequests;
        }
        match self.inspector_tab {
            InspectorTab::Changes => WorkbenchTab::Changes,
            InspectorTab::Commits => WorkbenchTab::Commits,
            InspectorTab::Branches => WorkbenchTab::Branches,
        }
    }

    fn select_workbench_tab(&mut self, tab: WorkbenchTab, cx: &mut Context<Self>) {
        self.workbench_prs_tab = tab == WorkbenchTab::PullRequests;
        self.inspector_tab = match tab {
            WorkbenchTab::Changes | WorkbenchTab::PullRequests => InspectorTab::Changes,
            WorkbenchTab::Commits => InspectorTab::Commits,
            WorkbenchTab::Branches => InspectorTab::Branches,
        };
        cx.notify();
    }

    // ---- toolbar ---------------------------------------------------------

    fn render_workbench_toolbar(
        &mut self,
        repo: &Repository,
        tab: WorkbenchTab,
        compact: bool,
        left_pad: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let t = theme.repoglance;

        // Left: back to the dashboard, in the review's toolbar button style.
        let back = div()
            .id("workbench-back")
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(7.0))
            .h(px(TOOLBAR_CONTROL_HEIGHT))
            .px(px(10.0))
            .rounded(px(TOOL_RADIUS))
            .border_1()
            .border_color(t.border_default)
            .bg(t.tile)
            .cursor_pointer()
            .scaled_fam(
                REPOGLANCE_FONT_SANS,
                TEXT_12_5,
                px(18.0),
                TextArea::Interface,
            )
            .medium()
            .fg(t.text_primary)
            .hover(move |s| s.bg(t.hover))
            .app_tooltip(label_tooltip(theme, "Back to all repositories (Esc)"))
            .on_click(cx.listener(|this, _e, _w, cx| {
                this.workbench_prs_tab = false;
                this.select_section(NavSection::Overview, cx);
            }))
            .child(icon("arrow-left", IconSize::Sm, t.text_secondary))
            .when(!compact, |d| d.child("All Repos"))
            .child(
                div()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(t.border_default)
                    .bg(t.surface_subtle)
                    .scaled_fam(
                        REPOGLANCE_FONT_MONO,
                        TEXT_10_5,
                        px(14.0),
                        TextArea::Interface,
                    )
                    .medium()
                    .fg(t.text_secondary)
                    .child("Esc"),
            );

        // Repo / branch selector. Clicking opens the checked-out branch's
        // existing context menu.
        let crumb_id = repo.id.clone();
        let crumb_branch = repo.current_branch.clone();
        let crumb_is_detached = repo.is_detached;
        let crumb_is_default = repo
            .branches
            .iter()
            .find(|branch| branch.is_current)
            .is_some_and(|branch| branch.is_default);
        let crumb_tooltip = if crumb_is_detached {
            "Detached HEAD".to_string()
        } else {
            format!("Branch: {} — click for branch actions", repo.current_branch)
        };

        let crumb = div()
            .id("workbench-crumb")
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(TOOLBAR_CONTROL_HEIGHT))
            .px(px(10.0))
            .rounded(px(TOOL_RADIUS))
            .border_1()
            .border_color(t.border_default)
            .bg(t.tile)
            .min_w(px(0.0))
            .max_w(px(340.0))
            .when(!crumb_is_detached, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(t.hover))
                    .app_tooltip(move |_window, cx| {
                        cx.new(|_| crate::ui::TextTooltip::new(theme, crumb_tooltip.clone()))
                            .into()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _w, cx| {
                            this.open_branch_menu(
                                &crumb_id,
                                &crumb_branch,
                                true,
                                crumb_is_default,
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                                cx,
                            );
                        }),
                    )
            })
            .child(icon("folder-git-2", IconSize::Sm, t.text_secondary))
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .scaled_fam(
                        REPOGLANCE_FONT_SANS,
                        TEXT_12_5,
                        px(18.0),
                        TextArea::Interface,
                    )
                    .semibold()
                    .fg(t.text_primary)
                    .child(repo.name.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .scaled_fam(REPOGLANCE_FONT_SANS, 12.0, px(18.0), TextArea::Interface)
                    .fg(t.text_placeholder)
                    .child("/"),
            )
            .child(icon("git-branch", IconSize::Sm, t.text_secondary))
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .scaled_fam(
                        REPOGLANCE_FONT_MONO,
                        TEXT_11_5,
                        px(18.0),
                        TextArea::Interface,
                    )
                    .medium()
                    .fg(t.text_secondary)
                    .child(repo.current_branch.clone()),
            )
            .child(icon("chevron-down", IconSize::Xs, t.text_secondary));

        // Center: section tabs with their live counts.
        let details = self.details_state(&repo.id);
        let commits_count = match details {
            DetailsState::Loading => "…".to_string(),
            DetailsState::Error => "!".to_string(),
            DetailsState::Ready => repo.recent_commits.len().to_string(),
        };
        let branches_count = match details {
            DetailsState::Loading => "…".to_string(),
            DetailsState::Error => "!".to_string(),
            DetailsState::Ready => repo.branches.len().to_string(),
        };

        let nav = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .flex_shrink_0()
            .p(px(3.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(t.border_subtle)
            .bg(t.sidebar)
            .child(self.render_workbench_tab(
                WorkbenchTab::Changes,
                "file-text",
                "Changes",
                repo.uncommitted_files.len().to_string(),
                tab == WorkbenchTab::Changes,
                compact,
                cx,
            ))
            .child(self.render_workbench_tab(
                WorkbenchTab::Commits,
                "git-commit",
                "Commits",
                commits_count,
                tab == WorkbenchTab::Commits,
                compact,
                cx,
            ))
            .child(self.render_workbench_tab(
                WorkbenchTab::Branches,
                "git-branch",
                "Branches",
                branches_count,
                tab == WorkbenchTab::Branches,
                compact,
                cx,
            ))
            .child(self.render_workbench_tab(
                WorkbenchTab::PullRequests,
                "git-pull-request",
                "PRs",
                "0".to_string(),
                tab == WorkbenchTab::PullRequests,
                compact,
                cx,
            ));

        // Right: fetch / pull / push, terminal, github and the overflow menu.
        let running = self.repo_op(&repo.id);
        let busy = running.is_some();
        let can_fetch = !busy && repo.has_remote;
        let can_pull = !busy && repo.has_remote && repo.has_upstream && repo.behind_count > 0;
        let can_push = !busy
            && repo.push_blocked_reason().is_none()
            && repo.has_remote
            && (repo.ahead_count > 0 || !repo.has_upstream);
        let upstream_label = repo
            .branches
            .iter()
            .find(|branch| branch.is_current)
            .and_then(|branch| branch.upstream.clone())
            .unwrap_or_else(|| format!("origin/{}", repo.current_branch));
        let behind = repo.behind_count.max(0);
        let ahead = repo.ahead_count.max(0);

        let mut fetch = div()
            .id("workbench-fetch")
            .flex()
            .items_center()
            .gap(px(5.0))
            .h(px(28.0))
            .px(px(9.0))
            .rounded(px(SEGMENT_RADIUS))
            .scaled_fam(
                REPOGLANCE_FONT_SANS,
                TEXT_12_5,
                px(18.0),
                TextArea::Interface,
            )
            .medium()
            .fg(t.text_primary)
            .when(running == Some(RepoOp::Fetch), |d| {
                d.child(spinner(
                    format!("workbench-fetch-{}", repo.id),
                    "refresh-cw",
                    IconSize::Xs,
                    t.text_secondary,
                ))
                .when(!compact, |d| d.child("Fetching…"))
            })
            .when(running != Some(RepoOp::Fetch), |d| {
                d.child(icon("refresh-cw", IconSize::Xs, t.text_secondary))
                    .when(!compact, |d| d.child("Fetch"))
            });
        if can_fetch {
            fetch = fetch
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover))
                .app_tooltip(label_tooltip(theme, "Fetch origin"))
                .on_click(cx.listener(|this, _e, _w, cx| this.fetch_selected(cx)));
        } else {
            fetch = fetch
                .opacity(if running == Some(RepoOp::Fetch) {
                    1.0
                } else {
                    0.55
                })
                .app_tooltip(label_tooltip(theme, "Fetch origin"));
        }

        let pull_color = if behind > 0 {
            t.accent_primary
        } else {
            t.text_secondary
        };
        let pull_tip = if can_pull {
            format!("Pull {behind} commits from {upstream_label}")
        } else if !repo.has_remote {
            "No remote — add an origin to pull".to_string()
        } else if !repo.has_upstream {
            format!(
                "Nothing to pull — {} has no upstream yet",
                repo.current_branch
            )
        } else {
            format!("Nothing to pull — up to date with {upstream_label}")
        };
        let mut pull = div()
            .id("workbench-pull")
            .flex()
            .items_center()
            .gap(px(5.0))
            .h(px(28.0))
            .px(px(9.0))
            .rounded(px(SEGMENT_RADIUS))
            .fg(pull_color)
            .when(can_pull, |d| d.semibold())
            .when(running == Some(RepoOp::Pull), |d| {
                d.child(spinner(
                    format!("workbench-pull-{}", repo.id),
                    "refresh-cw",
                    IconSize::Xs,
                    t.text_secondary,
                ))
            })
            .when(running != Some(RepoOp::Pull), |d| {
                d.child(icon("arrow-down", IconSize::Sm, pull_color))
            })
            .child(
                div()
                    .scaled_fam(
                        REPOGLANCE_FONT_MONO,
                        TEXT_11_5,
                        px(18.0),
                        TextArea::Interface,
                    )
                    .medium()
                    .child(behind.to_string()),
            );
        if can_pull {
            pull = pull
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover))
                .app_tooltip(move |_window, cx| {
                    cx.new(|_| crate::ui::TextTooltip::new(theme, pull_tip.clone()))
                        .into()
                })
                .on_click(cx.listener(|this, _e, _w, cx| this.pull_selected(cx)));
        } else {
            pull = pull.app_tooltip(move |_window, cx| {
                cx.new(|_| crate::ui::TextTooltip::new(theme, pull_tip.clone()))
                    .into()
            });
        }

        let push_color = if ahead > 0 {
            t.diff_add_fg
        } else {
            t.text_secondary
        };
        let push_tip = if can_push {
            format!("Push {ahead} commits to {upstream_label}")
        } else if !repo.has_remote {
            "No remote — add an origin to push".to_string()
        } else if let Some(reason) = repo.push_blocked_reason() {
            reason.to_string()
        } else {
            format!("Nothing to push — 0 commits ahead of {upstream_label}")
        };
        let mut push = div()
            .id("workbench-push")
            .flex()
            .items_center()
            .gap(px(5.0))
            .h(px(28.0))
            .px(px(9.0))
            .rounded(px(SEGMENT_RADIUS))
            .fg(push_color)
            .when(can_push, |d| d.semibold())
            .when(running == Some(RepoOp::Push), |d| {
                d.child(spinner(
                    format!("workbench-push-{}", repo.id),
                    "refresh-cw",
                    IconSize::Xs,
                    t.text_secondary,
                ))
            })
            .when(running != Some(RepoOp::Push), |d| {
                d.child(icon("arrow-up", IconSize::Sm, push_color))
            })
            .child(
                div()
                    .scaled_fam(
                        REPOGLANCE_FONT_MONO,
                        TEXT_11_5,
                        px(18.0),
                        TextArea::Interface,
                    )
                    .medium()
                    .child(ahead.to_string()),
            );
        if can_push {
            push = push
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover))
                .app_tooltip(move |_window, cx| {
                    cx.new(|_| crate::ui::TextTooltip::new(theme, push_tip.clone()))
                        .into()
                })
                .on_click(cx.listener(|this, _e, _w, cx| this.push_selected(cx)));
        } else {
            push = push.app_tooltip(move |_window, cx| {
                cx.new(|_| crate::ui::TextTooltip::new(theme, push_tip.clone()))
                    .into()
            });
        }

        let pull_rebase = can_pull.then(|| {
            div()
                .id("workbench-pull-rebase")
                .debug_selector(|| "workbench-pull-rebase".to_string())
                .flex()
                .items_center()
                .justify_center()
                .w(px(24.0))
                .h(px(24.0))
                .rounded(px(SEGMENT_RADIUS))
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover))
                .app_tooltip(label_tooltip(theme, "Pull with rebase (⌘⌥P)"))
                .child(icon("git-merge", IconSize::Xs, t.text_secondary))
                .on_click(cx.listener(|this, _e, _w, cx| this.pull_selected_with_rebase(cx)))
        });

        let mut seg = div()
            .flex()
            .items_center()
            .h(px(TOOLBAR_CONTROL_HEIGHT))
            .px(px(2.0))
            .flex_shrink_0()
            .rounded(px(TOOL_RADIUS))
            .border_1()
            .border_color(t.border_default)
            .bg(t.tile)
            .child(fetch)
            .child(segment_separator(t))
            .child(pull);
        if let Some(pull_rebase) = pull_rebase {
            seg = seg.child(pull_rebase);
        }
        seg = seg.child(segment_separator(t)).child(push);

        let terminal_path = repo.local_path.clone();
        let terminal =
            topbar_icon_button(&theme, "terminal", "workbench-terminal", "Open Terminal").on_click(
                cx.listener(move |this, _e, _w, cx| {
                    this.open_in_terminal(terminal_path.clone(), cx)
                }),
            );

        let github_id = repo.id.clone();
        let github = topbar_icon_button(
            &theme,
            "external-link",
            "workbench-github",
            "Open remote in browser",
        )
        .on_click(cx.listener(move |this, _e, _w, cx| {
            this.open_repo_remote(&github_id, cx);
        }));

        let menu_repo = repo.id.clone();
        let menu_name = repo.name.clone();
        let menu_uncommitted = repo.uncommitted_files.len();
        let menu_stashes = repo.stash_count;
        let more = topbar_icon_button(
            &theme,
            "more-horizontal",
            "workbench-more",
            "Repository actions",
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _w, cx| {
                this.open_repo_menu(
                    &menu_repo,
                    &menu_name,
                    menu_uncommitted,
                    menu_stashes,
                    menu_uncommitted > 0,
                    f32::from(event.position.x),
                    f32::from(event.position.y),
                    cx,
                );
            }),
        );

        let update = self.update_state.update_tooltip().map(|tooltip| {
            div()
                .id("workbench-update")
                .debug_selector(|| "workbench-update".to_string())
                .flex()
                .items_center()
                .justify_center()
                .w(px(30.0))
                .h(px(30.0))
                .rounded(px(7.0))
                .flex_shrink_0()
                .cursor_pointer()
                .hover(move |s| s.bg(t.sidebar))
                .app_tooltip(crate::ui::text_tooltip(theme, tooltip))
                .on_click(cx.listener(|this, _e, _w, cx| this.open_update_dialog(cx)))
                .child(icon("download", IconSize::Sm, t.text_secondary))
        });

        div()
            .debug_selector(|| "workbench-toolbar".to_string())
            .relative()
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(TOOLBAR_HEIGHT))
            .flex_shrink_0()
            .pl(left_pad)
            .pr(px(14.0))
            .bg(t.toolbar)
            .border_b_1()
            .border_color(t.border_default)
            // Painted first so every control above wins the pointer; empty
            // stretches of the toolbar drag the window like the app header.
            .child(
                div()
                    .id("workbench-toolbar-drag")
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .w_full()
                    .h_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, e: &gpui::MouseDownEvent, window, _| {
                            if e.click_count == 2 {
                                window.titlebar_double_click();
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(|_, e: &gpui::MouseMoveEvent, window, _cx| {
                        if e.dragging() && !window.is_fullscreen() {
                            crate::chrome::start_window_drag();
                        }
                    })),
            )
            .child(back)
            .child(crumb)
            .child(div().flex_1().min_w(px(8.0)))
            .child(nav)
            .child(div().flex_1().min_w(px(8.0)))
            .child(seg)
            .when_some(update, |toolbar, update| toolbar.child(update))
            .child(terminal)
            .child(github)
            .child(more)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_workbench_tab(
        &self,
        tab: WorkbenchTab,
        icon_name: &'static str,
        label: &'static str,
        count: String,
        active: bool,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme.repoglance;
        let chip = div()
            .id(SharedString::from(format!("workbench-tab-{}", label)))
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(26.0))
            .px(px(10.0))
            .rounded(px(SEGMENT_RADIUS))
            .cursor_pointer()
            .whitespace_nowrap()
            .scaled_fam(
                REPOGLANCE_FONT_SANS,
                TEXT_12_5,
                px(18.0),
                TextArea::Interface,
            )
            .medium()
            .fg(if active {
                t.tab_active_fg
            } else {
                t.text_secondary
            })
            .when(active, |d| d.bg(t.tab_active_bg))
            .when(!active, move |d| {
                d.hover(move |s| s.bg(t.surface_subtle).fg(t.text_primary))
            })
            .on_click(cx.listener(move |this, _e, _w, cx| this.select_workbench_tab(tab, cx)))
            .child(icon(
                icon_name,
                IconSize::Xs,
                if active {
                    t.tab_active_fg
                } else {
                    t.text_secondary
                },
            ))
            .when(!compact, |d| d.child(label));
        if active {
            chip.child(
                div()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(999.0))
                    .bg(t.tab_active_badge)
                    .scaled_fam(REPOGLANCE_FONT_MONO, TEXT_11, px(16.0), TextArea::Interface)
                    .fg(t.tab_active_badge_fg)
                    .child(count),
            )
        } else {
            chip.child(
                div()
                    .scaled_fam(REPOGLANCE_FONT_MONO, TEXT_11, px(16.0), TextArea::Interface)
                    .fg(t.text_placeholder)
                    .child(count),
            )
        }
    }

    // ---- Changes tab -----------------------------------------------------

    fn render_changes_workbench(
        &mut self,
        repo: &Repository,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .child(self.render_file_column(repo, window, cx))
            .child(self.render_diff_panel(repo, window, cx))
    }

    /// Left column: the staged/unstaged file index over the commit composer.
    fn render_file_column(
        &mut self,
        repo: &Repository,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme.repoglance;
        let total = repo.uncommitted_files.len();
        // The design is desktop-only: keep the 340px index on a roomy window
        // and let it give way on narrow ones so the diff keeps usable width.
        let viewport = f32::from(window.viewport_size().width);
        let column_width = (viewport * 0.4).clamp(260.0, CHANGES_COLUMN_WIDTH);

        let filter = self.changes_filter.value.trim().to_string();
        let filter_focused = self.field_focus(FieldId::ChangesFilter).is_focused(window);
        let filter_field = composer_field_style(
            self.text_field(
                FieldId::ChangesFilter,
                "Filter files",
                FieldVariant::Search,
                window,
                cx,
            ),
            filter_focused,
            t,
        );
        let filter_bar = div()
            .debug_selector(|| "changes-filter-field".to_string())
            .flex()
            .items_center()
            .gap(px(4.0))
            .px(px(8.0))
            .pt(px(10.0))
            .pb(px(2.0))
            .child(filter_field)
            .when(!filter.is_empty(), |d| {
                d.child(
                    div()
                        .debug_selector(|| "changes-filter-clear".to_string())
                        .id("changes-filter-clear")
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(22.0))
                        .h(px(22.0))
                        .flex_shrink_0()
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.surface_subtle))
                        .app_tooltip(label_tooltip(self.theme, "Clear filter"))
                        .child(icon("x", IconSize::Xs, t.text_secondary))
                        .on_click(cx.listener(|this, _e, _w, cx| this.clear_changes_filter(cx))),
                )
            });

        let matching = repo
            .uncommitted_files
            .iter()
            .filter(|file| file_matches_filter(file, &filter))
            .count();

        let mut list = div().flex().flex_col().w_full();
        if !filter.is_empty() && matching == 0 {
            list = list.child(
                div()
                    .debug_selector(|| "changes-filter-empty".to_string())
                    .px(px(12.0))
                    .py(px(10.0))
                    .text_size(px(TEXT_12_5))
                    .font_weight(W_MEDIUM)
                    .text_color(t.text_placeholder)
                    .child("No files match"),
            );
        }
        if total == 0 {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .mx(px(12.0))
                    .mb(px(12.0))
                    .px(px(12.0))
                    .py(px(14.0))
                    .border_1()
                    .border_dashed()
                    .border_color(t.border_default)
                    .rounded(px(8.0))
                    .bg(t.composer)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(36.0))
                            .h(px(36.0))
                            .rounded(px(10.0))
                            .bg(t.ok.bg)
                            .child(icon("circle-check-big", IconSize::Md, t.ok.fg)),
                    )
                    .child(
                        div()
                            .scaled_fam(
                                REPOGLANCE_FONT_SANS,
                                TEXT_12_5,
                                px(20.0),
                                TextArea::Interface,
                            )
                            .medium()
                            .fg(t.text_primary)
                            .child("Working tree is clean"),
                    )
                    .child(
                        div()
                            .scaled_fam(REPOGLANCE_FONT_SANS, 12.0, px(18.0), TextArea::Interface)
                            .fg(t.text_placeholder)
                            .child(format!("on {}", repo.current_branch)),
                    ),
            );
        } else {
            list = list
                .child(self.render_file_group(repo, true, cx))
                .child(self.render_file_group(repo, false, cx));
        }

        div()
            .debug_selector(|| "workbench-changes".to_string())
            .flex()
            .flex_col()
            .w(px(column_width))
            .flex_shrink_0()
            .bg(t.sidebar)
            .border_r_1()
            .border_color(t.border_default)
            .child(filter_bar)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .id("workbench-file-list")
                    .overflow_y_scroll()
                    .px(px(8.0))
                    .pt(px(12.0))
                    .pb(px(8.0))
                    .child(list),
            )
            .child(self.render_commit_composer(repo, window, cx))
    }

    fn render_file_group(
        &mut self,
        repo: &Repository,
        staged: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme.repoglance;
        let filter = self.changes_filter.value.clone();
        let files: Vec<ChangedFile> = repo
            .uncommitted_files
            .iter()
            .filter(|file| file.staged == staged)
            .filter(|file| file_matches_filter(file, &filter))
            .cloned()
            .collect();
        if !filter.trim().is_empty() && files.is_empty() {
            // A filtered-out group shows nothing at all; the column already
            // says "No files match" when both groups are empty.
            return div();
        }
        let count = files.len();
        let all_staged = !repo.uncommitted_files.is_empty()
            && repo.uncommitted_files.iter().all(|file| file.staged);
        let title = if staged { "Staged" } else { "Unstaged" };
        // One control moves every file; it is shown on the group it would act on.
        let action = if staged {
            all_staged.then_some("Unstage all")
        } else {
            (!all_staged).then_some("Stage all")
        };
        let repo_id = repo.id.clone();

        let mut header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(4.0))
            .pb(px(6.0))
            .text_size(px(TEXT_11))
            .font_weight(W_SEMIBOLD)
            .text_color(t.text_secondary)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(title.to_uppercase())
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(999.0))
                            .bg(t.surface_subtle)
                            .text_size(px(TEXT_10_5))
                            .font_weight(W_MEDIUM)
                            .text_color(t.chip_text)
                            .child(count.to_string()),
                    ),
            );
        if let Some(label) = action {
            header = header.child(
                div()
                    .id(SharedString::from(format!("workbench-stage-all-{staged}")))
                    .cursor_pointer()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .text_size(px(TEXT_11_5))
                    .font_weight(W_SEMIBOLD)
                    .fg(t.text_accent)
                    .hover(move |s| s.bg(t.row_selected))
                    .child(label)
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.toggle_all_staged(&repo_id, cx);
                    })),
            );
        }

        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .w_full()
            .mb(px(14.0))
            .child(header);
        if count == 0 {
            section = section.child(
                div()
                    .mx(px(12.0))
                    .mb(px(12.0))
                    .px(px(12.0))
                    .py(px(14.0))
                    .border_1()
                    .border_dashed()
                    .border_color(t.border_default)
                    .rounded(px(8.0))
                    .bg(t.composer)
                    .text_size(px(TEXT_12_5))
                    .font_weight(W_MEDIUM)
                    .text_color(t.text_placeholder)
                    .child(if staged {
                        "Nothing staged yet"
                    } else {
                        "No unstaged files"
                    }),
            );
        }
        for file in &files {
            section = section.child(self.render_file_row(repo, file, cx));
        }
        section
    }

    fn render_file_row(
        &mut self,
        repo: &Repository,
        file: &ChangedFile,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let selected = self.expanded_file.as_deref() == Some(file.path.as_str());
        let pair = file_pair(&t, file.status);
        let (directory, name) = split_path(&file.path);
        let tail_dir = tail_directory(&directory);

        let repo_id = repo.id.clone();
        let file_path = file.path.clone();
        let open_repo_id = repo.id.clone();
        let open_path = file.path.clone();
        let preview_repo = repo.id.clone();
        let preview_file = file.clone();
        let select_path = file.path.clone();
        let debug_path = file.path.clone();
        let row_id = file.path.clone();
        let tooltip_path = file.path.clone();

        div()
            .id(SharedString::from(format!("workbench-file-row-{}", row_id)))
            .debug_selector(move || format!("workbench-file-{debug_path}"))
            .relative()
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(FILE_ROW_HEIGHT))
            .mx(px(4.0))
            .pl(px(12.0))
            .pr(px(12.0))
            .rounded(px(6.0))
            .overflow_hidden()
            .bg(if selected {
                t.row_selected
            } else {
                alpha(t.tile, 0.0)
            })
            .when(!selected, move |d| d.hover(move |s| s.bg(t.row_hover)))
            .cursor_pointer()
            .app_tooltip(move |_window, cx| {
                cx.new(|_| crate::ui::TextTooltip::new(theme, tooltip_path.clone()))
                    .into()
            })
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _w, cx| {
                // Double-click is the shortcut for "edit this file"; the first
                // click already selected it, so keep single clicks as preview.
                if event.click_count() == 2 {
                    this.open_repo_file_in_editor(&open_repo_id, &open_path, false, cx);
                    return;
                }
                if this.expanded_file.as_deref() != Some(select_path.as_str()) {
                    this.expanded_file = Some(select_path.clone());
                    this.diff_search_current = 0;
                    this.diff_scroll.set_offset(point(px(0.0), px(0.0)));
                    this.line_selection = None;
                    this.request_file_preview(preview_repo.clone(), &preview_file, cx);
                }
                cx.notify();
            }))
            .when(selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .bottom(px(0.0))
                        .w(px(2.0))
                        .bg(t.accent_primary),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(FILE_CHECKBOX_SIZE))
                    .h(px(FILE_ROW_HEIGHT))
                    .flex_shrink_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            cx.stop_propagation();
                            this.toggle_file_stage(&repo_id, &file_path, cx);
                        }),
                    )
                    .child(workbench_checkbox(&theme, file.staged)),
            )
            .child(status_badge(pair, file.status))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .scaled_fam(
                                REPOGLANCE_FONT_SANS,
                                TEXT_12_5,
                                px(18.0),
                                TextArea::Interface,
                            )
                            .medium()
                            .fg(t.text_primary)
                            .child(name),
                    )
                    .when(file.lfs, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .px(px(4.0))
                                .py(px(1.0))
                                .rounded(px(3.0))
                                .bg(t.surface_subtle)
                                .scaled_fam(
                                    REPOGLANCE_FONT_SANS,
                                    TEXT_11_5,
                                    px(16.0),
                                    TextArea::Interface,
                                )
                                .fg(t.text_muted)
                                .child("LFS"),
                        )
                    })
                    .when(file.submodule, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .px(px(4.0))
                                .py(px(1.0))
                                .rounded(px(3.0))
                                .bg(t.surface_subtle)
                                .scaled_fam(
                                    REPOGLANCE_FONT_SANS,
                                    TEXT_11_5,
                                    px(16.0),
                                    TextArea::Interface,
                                )
                                .fg(t.text_muted)
                                .child("submodule"),
                        )
                    })
                    .when(!tail_dir.is_empty(), move |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .truncate()
                                .scaled_fam(
                                    REPOGLANCE_FONT_MONO,
                                    TEXT_11_5,
                                    px(16.0),
                                    TextArea::Interface,
                                )
                                .fg(t.text_muted)
                                .child(tail_dir.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .ml(px(2.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .scaled_fam(
                        REPOGLANCE_FONT_MONO,
                        TEXT_11_5,
                        px(16.0),
                        TextArea::Interface,
                    )
                    .medium()
                    .child(
                        div()
                            .fg(if file.additions == 0 {
                                theme.text_dim
                            } else {
                                t.diff_add_fg
                            })
                            .child(format!("+{}", file.additions)),
                    )
                    .child(
                        div()
                            .fg(if file.deletions == 0 {
                                theme.text_dim
                            } else {
                                t.diff_del_fg
                            })
                            .child(format!("−{}", file.deletions)),
                    ),
            )
    }

    /// Composer pinned to the bottom of the index column.
    fn render_commit_composer(
        &mut self,
        repo: &Repository,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let staged = self.ticked_count(repo);
        let running = self.repo_op(&repo.id);
        let busy = running.is_some();
        let committing = matches!(running, Some(RepoOp::Commit) | Some(RepoOp::Amend));
        let message_ready = !self.composer().message.value.trim().is_empty();
        let amending = self.composer().amending;
        let allow_empty = self.composer().allow_empty;
        let can_commit = !busy && message_ready && (amending || staged > 0 || allow_empty);
        let dirty = !repo.uncommitted_files.is_empty();
        let conflicts = repo.conflict_count();

        let label = if committing {
            if amending {
                RepoOp::Amend.in_progress_label()
            } else {
                RepoOp::Commit.in_progress_label()
            }
            .to_string()
        } else if amending {
            if staged == 0 {
                "Amend commit".to_string()
            } else if staged == 1 {
                "Amend 1 staged file".to_string()
            } else {
                format!("Amend {staged} staged files")
            }
        } else if staged == 0 {
            if allow_empty {
                "Commit (empty)".to_string()
            } else {
                "Commit".to_string()
            }
        } else if staged == 1 {
            "Commit 1 staged file".to_string()
        } else {
            format!("Commit {staged} staged files")
        };

        let commit_shadow = BoxShadow {
            color: alpha(t.accent_primary, 0.28).into(),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(2.0),
            spread_radius: px(0.0),
            inset: false,
        };
        let mut button = div()
            .id("workbench-commit")
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .h(px(32.0))
            .px(px(16.0))
            .rounded(px(7.0))
            .border_1()
            .flex_shrink_0()
            .scaled_fam(
                REPOGLANCE_FONT_SANS,
                TEXT_12_5,
                px(18.0),
                TextArea::Interface,
            )
            .semibold();
        if committing {
            button = button
                .bg(t.accent_primary)
                .border_color(t.accent_primary)
                .text_color(t.on_accent)
                .child(spinner(
                    format!("workbench-commit-{}", repo.id),
                    "refresh-cw",
                    IconSize::Xs,
                    t.on_accent,
                ));
        } else if can_commit {
            button = button
                .bg(t.accent_primary)
                .border_color(t.accent_primary)
                .text_color(t.on_accent)
                .shadow(vec![commit_shadow])
                .cursor_pointer()
                .hover(move |s| s.bg(t.accent_hover).border_color(t.accent_hover))
                .on_click(cx.listener(|this, _e, _w, cx| this.commit_selected(cx)));
        } else {
            button = button
                .bg(t.surface_subtle)
                .border_color(t.border_default)
                .text_color(t.text_placeholder);
        }
        button = button.child(label);

        let cancel_amend = div()
            .id("workbench-cancel-amend")
            .flex()
            .items_center()
            .scaled_fam(REPOGLANCE_FONT_SANS, 12.0, px(18.0), TextArea::Interface)
            .medium()
            .fg(t.text_muted)
            .cursor_pointer()
            .when(crate::theme::link_underlines(), |d| d.underline())
            .hover(move |s| s.fg(t.diverged.fg).underline())
            .child("Cancel")
            .on_click(cx.listener(|this, _e, _w, cx| this.cancel_amend(cx)));

        let hint: AnyElement = if conflicts > 0 {
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(icon("alert-triangle", IconSize::Xs, t.diverged.fg))
                .child(
                    div()
                        .scaled_fam(
                            REPOGLANCE_FONT_SANS,
                            TEXT_11_5,
                            px(18.0),
                            TextArea::Interface,
                        )
                        .fg(t.diverged.fg)
                        .child(format!(
                            "Resolve {conflicts} conflict{} before committing",
                            if conflicts == 1 { "" } else { "s" }
                        )),
                )
                .into_any_element()
        } else if !dirty && !amending {
            div()
                .scaled_fam(
                    REPOGLANCE_FONT_SANS,
                    TEXT_11_5,
                    px(18.0),
                    TextArea::Interface,
                )
                .fg(t.text_secondary)
                .child("Working tree clean")
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(keycap("⌘", t))
                .child(keycap("↩", t))
                .child(
                    div()
                        .ml(px(2.0))
                        .scaled_fam(
                            REPOGLANCE_FONT_SANS,
                            TEXT_11_5,
                            px(18.0),
                            TextArea::Interface,
                        )
                        .fg(t.text_placeholder)
                        .child("to commit"),
                )
                .into_any_element()
        };
        let summary_placeholder = if dirty {
            "Commit summary"
        } else {
            "Nothing to commit"
        };

        let summary_focused = self.field_focus(FieldId::CommitMessage).is_focused(window);
        let body_focused = self.field_focus(FieldId::CommitBody).is_focused(window);
        let summary_field = composer_field_style(
            self.text_field(
                FieldId::CommitMessage,
                summary_placeholder,
                FieldVariant::Row,
                window,
                cx,
            )
            .h(px(34.0)),
            summary_focused,
            t,
        );
        let body_field = composer_field_style(
            self.text_field(
                FieldId::CommitBody,
                "Optional description",
                FieldVariant::Row,
                window,
                cx,
            )
            .h(px(58.0)),
            body_focused,
            t,
        );

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .flex_shrink_0()
            .p(px(12.0))
            .border_t_1()
            .border_color(t.border_default)
            .bg(t.composer)
            .when(amending, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .scaled_fam(
                                    REPOGLANCE_FONT_SANS,
                                    12.0,
                                    px(18.0),
                                    TextArea::Interface,
                                )
                                .medium()
                                .fg(t.text_accent)
                                .child("Amending the last commit"),
                        )
                        .child(cancel_amend),
                )
            })
            .child(div().w_full().child(summary_field))
            .child(div().w_full().child(body_field))
            .child(self.render_commit_extras(repo, window, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(hint)
                    .child(button),
            )
    }

    // ---- diff canvas -----------------------------------------------------

    fn render_diff_panel(
        &mut self,
        repo: &Repository,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let selected = self.expanded_file.as_deref().and_then(|path| {
            repo.uncommitted_files
                .iter()
                .find(|file| file.path == path)
                .cloned()
        });

        let Some(file) = selected else {
            return self.render_empty_canvas(repo, cx);
        };

        let staged = file.staged;
        let pair = file_pair(&t, file.status);
        let (directory, name) = split_path(&file.path);
        let full_path = crate::app::expand_home(&repo.local_path).join(&file.path);
        let editor_path = full_path.to_string_lossy().to_string();

        // Toolbar: badge, path, copy, open in editor, line counts, stage, menu.
        let copy_path = file.path.clone();
        let copy = toolbar_icon_button(&theme, "copy", "workbench-copy-path", "Copy path")
            .on_click(cx.listener(move |this, _e, _w, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                this.show_toast("Copied path", cx);
            }));
        let editor_target = editor_path.clone();
        let editor = toolbar_icon_button(
            &theme,
            "external-link",
            "workbench-open-editor",
            "Open in editor",
        )
        .on_click(cx.listener(move |this, _e, _w, cx| {
            this.open_in_editor(editor_target.clone(), cx);
        }));

        let stage_repo = repo.id.clone();
        let stage_path = file.path.clone();
        let stage_chip = div()
            .id("workbench-stage-toggle")
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(t.border_default)
            .bg(t.tile)
            .cursor_pointer()
            .scaled_fam(
                REPOGLANCE_FONT_SANS,
                TEXT_12_5,
                px(18.0),
                TextArea::Interface,
            )
            .medium()
            .fg(if staged {
                t.text_accent
            } else {
                t.text_secondary
            })
            .hover(move |s| s.bg(t.hover))
            .app_tooltip(label_tooltip(
                theme,
                if staged { "Unstage file" } else { "Stage file" },
            ))
            .on_click(cx.listener(move |this, _e, _w, cx| {
                this.toggle_file_stage(&stage_repo, &stage_path, cx);
            }))
            .child(icon(
                if staged { "circle-check-big" } else { "plus" },
                IconSize::Xs,
                if staged {
                    t.accent_primary
                } else {
                    t.text_secondary
                },
            ))
            .child(if staged { "Unstage" } else { "Stage" });

        let menu_repo = repo.id.clone();
        let menu_path = file.path.clone();
        let file_menu = toolbar_icon_button(
            &theme,
            "more-horizontal",
            "workbench-file-menu",
            "File actions",
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _w, cx| {
                this.open_file_menu(
                    &menu_repo,
                    &menu_path,
                    f32::from(event.position.x),
                    f32::from(event.position.y),
                    cx,
                );
            }),
        );

        let selection_count = self
            .line_selection_for(&repo.id, &file.path, staged)
            .map(|selection| selection.count())
            .unwrap_or(0);
        let has_selectable = self
            .expanded_preview_lines(&repo.id, &file)
            .iter()
            .any(crate::partial::is_selectable);
        let line_tools = self.render_line_tools(&file, selection_count, has_selectable, cx);

        let toolbar = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(DIFF_TOOLBAR_HEIGHT))
            .flex_shrink_0()
            .pl(px(20.0))
            .pr(px(12.0))
            .bg(t.toolbar)
            .border_b_1()
            .border_color(t.border_default)
            .child(status_badge(pair, file.status))
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w(px(0.0))
                    .scaled_fam(
                        REPOGLANCE_FONT_MONO,
                        TEXT_12_5,
                        px(18.0),
                        TextArea::Interface,
                    )
                    .when(!directory.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_shrink_1()
                                .min_w(px(0.0))
                                .truncate()
                                .fg(t.text_muted)
                                .child(format!("{directory}/")),
                        )
                    })
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .semibold()
                            .fg(t.text_primary)
                            .child(name),
                    ),
            )
            .child(copy)
            .child(editor)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .scaled_fam(
                        REPOGLANCE_FONT_MONO,
                        TEXT_11_5,
                        px(18.0),
                        TextArea::Interface,
                    )
                    .medium()
                    .child(
                        div()
                            .fg(if file.additions == 0 {
                                theme.text_dim
                            } else {
                                t.diff_add_fg
                            })
                            .child(format!("+{}", file.additions)),
                    )
                    .child(
                        div()
                            .fg(if file.deletions == 0 {
                                theme.text_dim
                            } else {
                                t.diff_del_fg
                            })
                            .child(format!("−{}", file.deletions)),
                    ),
            )
            .child(div().flex_1())
            .child(line_tools)
            .child(stage_chip)
            .child(file_menu);

        div()
            .debug_selector(|| "workbench-canvas".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(t.canvas)
            .child(toolbar)
            .child(self.render_diff_controls(&file, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .id("workbench-diff-scroll")
                    .overflow_y_scroll()
                    .overflow_x_scroll()
                    .track_scroll(&self.diff_scroll)
                    .pt(px(16.0))
                    .px(px(20.0))
                    .pb(px(28.0))
                    .child(
                        div()
                            .id("workbench-diff-card")
                            .flex()
                            .flex_col()
                            .w_full()
                            .min_w(px(0.0))
                            .rounded(px(LIST_RADIUS))
                            .border_1()
                            .border_color(t.border_default)
                            .bg(t.tile)
                            .overflow_x_scroll()
                            .child(self.render_preview_body(repo, &file, &full_path, cx)),
                    ),
            )
            .into_any_element()
    }

    /// Slim second toolbar under the file toolbar: whitespace and context
    /// toggles, then the in-diff search with its count and step buttons.
    fn render_diff_controls(
        &mut self,
        file: &ChangedFile,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme;
        let t = theme.repoglance;
        let options = self.diff_options();
        let current_view = self.settings.diff_view;

        let view_chips = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(
                diff_chip(
                    t,
                    "diff-view-unified",
                    "Unified",
                    current_view == DiffView::Unified,
                )
                .app_tooltip(label_tooltip(theme, "One-column unified diff"))
                .on_click(
                    cx.listener(|this, _e, _w, cx| this.set_diff_view(DiffView::Unified, cx)),
                ),
            )
            .child(
                diff_chip(
                    t,
                    "diff-view-split",
                    "Split",
                    current_view == DiffView::Split,
                )
                .app_tooltip(label_tooltip(theme, "Side-by-side split diff"))
                .on_click(cx.listener(|this, _e, _w, cx| this.set_diff_view(DiffView::Split, cx))),
            );

        let whitespace = diff_chip(
            t,
            "diff-whitespace-toggle",
            "Whitespace",
            options.ignore_whitespace,
        )
        .app_tooltip(label_tooltip(theme, "Ignore whitespace-only changes (-w)"))
        .on_click(cx.listener(|this, _e, _w, cx| this.toggle_diff_ignore_whitespace(cx)));

        let mut context_chips = div().flex().items_center().gap(px(2.0));
        for context in DiffContext::ALL {
            let chip = diff_chip(
                t,
                context_debug_id(context),
                context.label(),
                options.context == context,
            )
            .app_tooltip(label_tooltip(theme, context_tooltip(context)))
            .on_click(cx.listener(move |this, _e, _w, cx| this.set_diff_context(context, cx)));
            context_chips = context_chips.child(chip);
        }

        let mut bar = div()
            .debug_selector(|| "diff-controls".to_string())
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(40.0))
            .flex_shrink_0()
            .px(px(14.0))
            .bg(t.toolbar)
            .border_b_1()
            .border_color(t.border_default)
            .child(view_chips)
            .child(
                div()
                    .w(px(1.0))
                    .h(px(16.0))
                    .flex_shrink_0()
                    .bg(t.border_subtle),
            )
            .child(whitespace)
            .child(
                div()
                    .w(px(1.0))
                    .h(px(16.0))
                    .flex_shrink_0()
                    .bg(t.border_subtle),
            )
            .child(context_chips);

        // A binary file has no lines to find; its picture is the whole diff.
        if !is_image_path(&file.path) {
            let matches = self.diff_matches();
            let current = self.diff_search_current;
            let query = self.diff_search.value.clone();
            let count = if query.trim().is_empty() {
                String::new()
            } else if matches.is_empty() {
                "No matches".to_string()
            } else {
                let shown = if current < matches.len() { current } else { 0 };
                format!("{}/{}", shown + 1, matches.len())
            };

            let search_focused = self.field_focus(FieldId::DiffSearch).is_focused(window);
            let search = composer_field_style(
                self.text_field(
                    FieldId::DiffSearch,
                    "Find in diff",
                    FieldVariant::Search,
                    window,
                    cx,
                ),
                search_focused,
                t,
            )
            .w(px(220.0))
            .flex_shrink_0();
            let prev = diff_step_button(&theme, "chevron-up", "diff-search-prev", "Previous match")
                .on_click(cx.listener(|this, _e, _w, cx| this.step_diff_search(false, cx)));
            let next = diff_step_button(&theme, "chevron-down", "diff-search-next", "Next match")
                .on_click(cx.listener(|this, _e, _w, cx| this.step_diff_search(true, cx)));

            bar = bar
                .child(div().flex_1())
                .child(
                    div()
                        .debug_selector(|| "diff-search-field".to_string())
                        .child(search),
                )
                .child(
                    div()
                        .debug_selector(|| "diff-search-count".to_string())
                        .min_w(px(64.0))
                        .text_size(px(TEXT_11))
                        .font_weight(W_MEDIUM)
                        .text_color(t.text_muted)
                        .child(count),
                )
                .child(prev)
                .child(next);
        }

        bar
    }

    /// The no-file-selected state: the design's clean card, or a quieter
    /// prompt when the working tree still has files to pick from.
    fn render_empty_canvas(&self, repo: &Repository, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.repoglance;
        let clean = repo.uncommitted_files.is_empty();
        let branch = if repo.is_detached {
            "detached HEAD".to_string()
        } else if repo.current_branch.trim().is_empty() {
            "no branch".to_string()
        } else {
            repo.current_branch.clone()
        };

        let disc = div()
            .flex()
            .items_center()
            .justify_center()
            .w(px(52.0))
            .h(px(52.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(t.border_subtle)
            .bg(t.sidebar)
            .child(crate::icons::icon(
                if clean {
                    "circle-check-big"
                } else {
                    "file-diff"
                },
                22.0,
                if clean { t.ok.fg } else { t.text_secondary },
            ));

        let history_shadow = BoxShadow {
            color: alpha(t.text_primary, 0.05).into(),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(2.0),
            spread_radius: px(0.0),
            inset: false,
        };

        div()
            .debug_selector(|| "workbench-empty-canvas".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(t.canvas)
            .p(px(40.0))
            .text_center()
            .child(disc)
            .child(
                div()
                    .mt(px(14.0))
                    .scaled_fam(REPOGLANCE_FONT_SANS, 16.0, px(24.0), TextArea::Interface)
                    .semibold()
                    .fg(t.text_primary)
                    .child(if clean {
                        "Working tree clean"
                    } else {
                        "Select a file to view diff"
                    }),
            )
            .child(
                div()
                    .mt(px(4.0))
                    .max_w(px(360.0))
                    .scaled_fam(REPOGLANCE_FONT_SANS, TEXT_13, px(20.0), TextArea::Interface)
                    .fg(t.text_secondary)
                    .child(if clean {
                        format!("Nothing to commit on {branch}.")
                    } else {
                        "Its patch appears here, line by line.".to_string()
                    }),
            )
            .child(
                div()
                    .id("workbench-view-history")
                    .mt(px(16.0))
                    .flex()
                    .items_center()
                    .h(px(32.0))
                    .px(px(14.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(t.border_default)
                    .bg(t.tile)
                    .shadow(vec![history_shadow])
                    .cursor_pointer()
                    .scaled_fam(
                        REPOGLANCE_FONT_SANS,
                        TEXT_12_5,
                        px(18.0),
                        TextArea::Interface,
                    )
                    .medium()
                    .fg(t.text_primary)
                    .hover(move |s| s.bg(t.composer).border_color(t.border_hover))
                    .child("View history")
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        this.select_workbench_tab(WorkbenchTab::Commits, cx);
                    })),
            )
            .into_any_element()
    }

    /// Matches of the current query in `lines`, plus the active one.
    fn diff_search_marks(&self, lines: &[PreviewLine]) -> (Vec<DiffMatch>, Option<DiffMatch>) {
        let matches = crate::views::diff_search::find_diff_matches_expanded(
            lines,
            &self.diff_search.value,
            self.settings.diff_tab_width,
        );
        let active = matches.get(self.diff_search_current).copied();
        (matches, active)
    }

    /// The patch body, from the on-demand preview when it has landed and from
    /// the scan's own preview otherwise. Image files get the picture itself.
    fn render_preview_body(
        &mut self,
        repo: &Repository,
        file: &ChangedFile,
        full_path: &std::path::Path,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;

        if is_image_path(&file.path) {
            return div()
                .flex()
                .flex_col()
                .w_full()
                .min_h(px(0.0))
                .items_center()
                .gap(px(8.0))
                .p(px(24.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(12.0))
                        .rounded(px(LIST_RADIUS))
                        .border_1()
                        .border_color(t.border_subtle)
                        .bg(t.composer)
                        .child(
                            gpui::img(full_path.to_path_buf())
                                .max_h(px(360.0))
                                .max_w(px(560.0))
                                .object_fit(gpui::ObjectFit::Contain),
                        ),
                )
                .child(
                    div()
                        .scaled_fam(REPOGLANCE_FONT_SANS, 12.0, px(18.0), TextArea::Interface)
                        .fg(t.text_muted)
                        .child("Image changes have no line diff."),
                )
                .into_any_element();
        }

        // Clone the preview (or the fallback lines) so the immutable borrow of
        // the cache ends before rendering needs `cx`.
        let preview = self.file_preview(&repo.id, file).cloned();
        if let Some(preview) = preview {
            if preview.error.is_some() {
                return preview_notice(&theme, "Preview unavailable.");
            }
            if preview.lines.is_empty() {
                return preview_notice(
                    &theme,
                    if self.settings.diff_ignore_whitespace {
                        "No changes after ignoring whitespace."
                    } else {
                        "No textual changes."
                    },
                );
            }
            let mut body = div().flex().flex_col().w_full();
            if crate::views::inspector::preview_is_submodule_pointer(&preview.lines) {
                body = body.child(preview_notice(
                    &theme,
                    "Submodule pointer change — Git records only the submodule's commit here; \
                     its files live in the submodule.",
                ));
            } else if file.lfs || crate::views::inspector::preview_is_lfs_pointer(&preview.lines) {
                body = body.child(preview_notice(
                    &theme,
                    "Git LFS pointer file — the file's content is stored by Git LFS.",
                ));
            }
            let (matches, active) = self.diff_search_marks(&preview.lines);
            let selection = self.line_selection_for(&repo.id, &file.path, file.staged);
            body = body.child(self.render_diff_lines(
                &preview.lines,
                &matches,
                active,
                selection,
                &file.path,
                cx,
            ));
            if preview.truncated {
                body = body.child(preview_truncated_notice(&theme));
            }
            return body.into_any_element();
        }

        if self.file_preview_pending(&repo.id, &file.path) {
            return div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(16.0))
                .py(px(12.0))
                .child(spinner(
                    "workbench-preview-loading",
                    "refresh-cw",
                    IconSize::Xs,
                    t.text_muted,
                ))
                .child(
                    div()
                        .scaled_fam(REPOGLANCE_FONT_SANS, TEXT_13, px(20.0), TextArea::Interface)
                        .fg(t.text_muted)
                        .child("Loading preview…"),
                )
                .into_any_element();
        }

        if file.diff_preview.is_empty() {
            return preview_notice(
                &theme,
                match file.status {
                    FileChangeStatus::Untracked => "New file — nothing to diff against yet.",
                    FileChangeStatus::Conflicted => {
                        "Conflicted file — resolve it in your editor to see a diff."
                    }
                    _ => "No textual changes.",
                },
            );
        }

        let (matches, active) = self.diff_search_marks(&file.diff_preview);
        let selection = self.line_selection_for(&repo.id, &file.path, file.staged);
        let mut body = self.render_diff_lines(
            &file.diff_preview,
            &matches,
            active,
            selection,
            &file.path,
            cx,
        );
        if file.preview_truncated {
            body = body.child(preview_truncated_notice(&theme));
        }
        body.into_any_element()
    }

    /// The diff toolbar's line tools: how many lines are selected and what can
    /// be done with them, or a hint that changed lines are clickable.
    fn render_line_tools(
        &self,
        file: &ChangedFile,
        selection_count: usize,
        has_selectable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let mut tools = div().flex().items_center().gap(px(4.0)).flex_shrink_0();

        if selection_count == 0 {
            if has_selectable {
                tools = tools.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(SEGMENT_RADIUS))
                        .scaled_fam(
                            REPOGLANCE_FONT_SANS,
                            TEXT_11_5,
                            px(16.0),
                            TextArea::Interface,
                        )
                        .fg(t.text_placeholder)
                        .child(icon("file-diff", IconSize::Xs, t.text_placeholder))
                        .child("Click lines to select"),
                );
            }
            return tools.into_any_element();
        }

        let count_label = format!(
            "{selection_count} line{}",
            if selection_count == 1 { "" } else { "s" }
        );
        tools = tools.child(
            div()
                .debug_selector(|| "workbench-lines-count".to_string())
                .flex()
                .items_center()
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(SEGMENT_RADIUS))
                .bg(t.surface_subtle)
                .scaled_fam(
                    REPOGLANCE_FONT_MONO,
                    TEXT_11_5,
                    px(16.0),
                    TextArea::Interface,
                )
                .medium()
                .fg(t.text_secondary)
                .child(count_label),
        );

        let (apply_icon, apply_label, apply_color) = if file.staged {
            ("rotate-ccw", "Unstage", t.text_accent)
        } else {
            ("plus", "Stage", t.diff_add_fg)
        };
        tools = tools.child(
            div()
                .id("workbench-lines-apply")
                .debug_selector(|| "workbench-lines-apply".to_string())
                .flex()
                .items_center()
                .gap(px(5.0))
                .h(px(28.0))
                .px(px(9.0))
                .rounded(px(SEGMENT_RADIUS))
                .border_1()
                .border_color(t.border_default)
                .bg(t.tile)
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover))
                .scaled_fam(
                    REPOGLANCE_FONT_SANS,
                    TEXT_11_5,
                    px(16.0),
                    TextArea::Interface,
                )
                .medium()
                .fg(apply_color)
                .app_tooltip(label_tooltip(
                    theme,
                    if file.staged {
                        "Unstage the selected lines"
                    } else {
                        "Stage the selected lines"
                    },
                ))
                .on_click(cx.listener(|this, _e, _w, cx| this.apply_selected_lines(cx)))
                .child(icon(apply_icon, IconSize::Xs, apply_color))
                .child(apply_label),
        );

        if !file.staged {
            tools = tools.child(
                div()
                    .id("workbench-lines-discard")
                    .debug_selector(|| "workbench-lines-discard".to_string())
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(28.0))
                    .px(px(9.0))
                    .rounded(px(SEGMENT_RADIUS))
                    .border_1()
                    .border_color(t.border_default)
                    .bg(t.tile)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.diverged.bg))
                    .scaled_fam(
                        REPOGLANCE_FONT_SANS,
                        TEXT_11_5,
                        px(16.0),
                        TextArea::Interface,
                    )
                    .medium()
                    .fg(t.diverged.fg)
                    .app_tooltip(label_tooltip(theme, "Discard the selected lines"))
                    .on_click(cx.listener(|this, _e, _w, cx| this.ask_discard_selected_lines(cx)))
                    .child(icon("circle-x", IconSize::Xs, t.diverged.fg))
                    .child("Discard"),
            );
        }

        tools = tools.child(
            div()
                .id("workbench-lines-clear")
                .debug_selector(|| "workbench-lines-clear".to_string())
                .flex()
                .items_center()
                .justify_center()
                .w(px(24.0))
                .h(px(28.0))
                .rounded(px(SEGMENT_RADIUS))
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover))
                .app_tooltip(label_tooltip(theme, "Clear the selection"))
                .on_click(cx.listener(|this, _e, _w, cx| this.clear_line_selection(cx)))
                .child(icon("x", IconSize::Xs, t.text_muted)),
        );

        tools.into_any_element()
    }

    /// The diff body: unified rows or side-by-side split pairs, with search
    /// hits, syntax colours, tab expansion and partial-line selection.
    fn render_diff_lines(
        &self,
        lines: &[PreviewLine],
        matches: &[DiffMatch],
        active: Option<DiffMatch>,
        selection: Option<&crate::partial::LineSelection>,
        path: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme;
        let t = theme.repoglance;
        let view = self.settings.diff_view;
        let tab_width = self.settings.diff_tab_width;
        let language = Language::from_path(path);
        let mut body = div()
            .flex()
            .flex_col()
            .w_full()
            .min_w(px(0.0))
            .fg(t.text_primary)
            .scaled_fam(REPOGLANCE_FONT_MONO, TEXT_12_5, px(22.0), TextArea::Code)
            .debug_selector(move || {
                match view {
                    DiffView::Unified => "diff-body-unified",
                    DiffView::Split => "diff-body-split",
                }
                .to_string()
            });
        match view {
            DiffView::Unified => {
                for (index, line) in lines.iter().enumerate() {
                    let line_matches: Vec<DiffMatch> = matches
                        .iter()
                        .filter(|found| found.line == index)
                        .copied()
                        .collect();
                    body = body.child(self.render_diff_line(
                        index,
                        line,
                        &line_matches,
                        active,
                        selection,
                        language,
                        tab_width,
                        cx,
                    ));
                }
            }
            DiffView::Split => {
                for row in split_rows(lines) {
                    body = match row {
                        SplitRow::Hunk(index) => {
                            body.child(self.render_diff_hunk_row(index, &lines[index].text, cx))
                        }
                        SplitRow::Context(index) => body.child(self.render_split_context_row(
                            &lines[index],
                            index,
                            matches,
                            active,
                            selection,
                            language,
                            tab_width,
                            cx,
                        )),
                        SplitRow::Change { left, right } => {
                            body.child(self.render_split_change_row(
                                lines, left, right, matches, active, selection, language,
                                tab_width, cx,
                            ))
                        }
                    };
                }
            }
        }
        body
    }

    #[allow(clippy::too_many_arguments)]
    fn render_diff_line(
        &self,
        index: usize,
        line: &PreviewLine,
        matches: &[DiffMatch],
        active: Option<DiffMatch>,
        selection: Option<&crate::partial::LineSelection>,
        language: Language,
        tab_width: u32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;

        if line.kind == PreviewKind::Hunk {
            return self.render_diff_hunk_row(index, &line.text, cx);
        }

        let (background, foreground, sign) = match line.kind {
            PreviewKind::Added => (Some(t.diff_add_bg), t.diff_add_fg, "+"),
            PreviewKind::Removed => (Some(t.diff_del_bg), t.diff_del_fg, "−"),
            _ => (None, t.text_secondary, ""),
        };
        let tint = background.map(|_| alpha(foreground, 0.10));
        let row_height = f32::from(scaled_px(22.0, TextArea::Code));
        let selectable = crate::partial::is_selectable(line);
        let selected = selectable && selection.is_some_and(|selection| selection.contains(index));

        let mut row = div()
            .id(SharedString::from(format!("workbench-diff-line-{index}")))
            .debug_selector(move || format!("workbench-diff-line-{index}"))
            .flex()
            .items_center()
            .w_full()
            .h(px(row_height))
            .whitespace_nowrap()
            .when_some(background, |d, background| d.bg(background))
            .when(selected, move |d| {
                d.bg(alpha(t.accent_primary, 0.24))
                    .border_l_2()
                    .border_color(t.accent_primary)
            })
            .when(selectable && !selected, move |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(alpha(t.accent_primary, 0.10)))
            });
        if selectable {
            row = row.on_click(cx.listener(move |this, event: &gpui::ClickEvent, _w, cx| {
                this.click_diff_line(index, event.modifiers(), cx)
            }));
        }
        row.child(diff_gutter(&theme, line.old_line, row_height, tint))
            .child(diff_gutter(&theme, line.new_line, row_height, tint))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(SIGN_WIDTH))
                    .h(px(row_height))
                    .flex_shrink_0()
                    .font_weight(W_SEMIBOLD)
                    .fg(foreground)
                    .child(sign),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .pr(px(28.0))
                    .fg(t.text_primary)
                    .child(highlighted_text(
                        &theme, &line.text, matches, active, language, tab_width,
                    )),
            )
            .into_any_element()
    }

    fn render_diff_hunk_row(&self, index: usize, text: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let (head, context) = split_hunk(text);
        div()
            .id(SharedString::from(format!("workbench-diff-hunk-{index}")))
            .debug_selector(move || format!("workbench-diff-hunk-{index}"))
            .flex()
            .items_center()
            .gap(px(10.0))
            .w_full()
            .h(px(32.0))
            .px(px(14.0))
            .bg(alpha(t.accent_primary, 0.10))
            .border_b_1()
            .border_color(t.border_subtle)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(move |s| s.bg(alpha(t.accent_primary, 0.18)))
            .app_tooltip(label_tooltip(theme, "Select this hunk's changed lines"))
            .on_click(cx.listener(move |this, _e, _w, cx| this.click_diff_hunk(index, cx)))
            .child(
                div()
                    .flex_shrink_0()
                    .scaled_fam(REPOGLANCE_FONT_MONO, 12.0, px(18.0), TextArea::Code)
                    .medium()
                    .fg(t.accent_primary)
                    .child(head),
            )
            .when_some(context, |d, context| {
                d.child(
                    div()
                        .min_w(px(0.0))
                        .truncate()
                        .scaled_fam(REPOGLANCE_FONT_MONO, 12.0, px(18.0), TextArea::Code)
                        .fg(t.text_secondary)
                        .child(context),
                )
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_split_context_row(
        &self,
        line: &PreviewLine,
        index: usize,
        matches: &[DiffMatch],
        active: Option<DiffMatch>,
        selection: Option<&crate::partial::LineSelection>,
        language: Language,
        tab_width: u32,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme;
        let t = theme.repoglance;
        let row_height = f32::from(scaled_px(22.0, TextArea::Code));
        let line_matches: Vec<DiffMatch> = matches
            .iter()
            .filter(|found| found.line == index)
            .copied()
            .collect();
        div()
            .flex()
            .items_center()
            .w_full()
            .h(px(row_height))
            .whitespace_nowrap()
            .child(self.render_split_cell(
                Some((line, index)),
                true,
                &line_matches,
                active,
                selection,
                language,
                tab_width,
                row_height,
                cx,
            ))
            .child(split_divider(t, row_height))
            .child(self.render_split_cell(
                Some((line, index)),
                false,
                &line_matches,
                active,
                selection,
                language,
                tab_width,
                row_height,
                cx,
            ))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_split_change_row(
        &self,
        lines: &[PreviewLine],
        left: Option<usize>,
        right: Option<usize>,
        matches: &[DiffMatch],
        active: Option<DiffMatch>,
        selection: Option<&crate::partial::LineSelection>,
        language: Language,
        tab_width: u32,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme;
        let t = theme.repoglance;
        let row_height = f32::from(scaled_px(22.0, TextArea::Code));
        let left_line = left.map(|index| (&lines[index], index));
        let right_line = right.map(|index| (&lines[index], index));
        let left_matches: Vec<DiffMatch> = left
            .map(|index| {
                matches
                    .iter()
                    .filter(|found| found.line == index)
                    .copied()
                    .collect()
            })
            .unwrap_or_default();
        let right_matches: Vec<DiffMatch> = right
            .map(|index| {
                matches
                    .iter()
                    .filter(|found| found.line == index)
                    .copied()
                    .collect()
            })
            .unwrap_or_default();
        div()
            .flex()
            .items_center()
            .w_full()
            .h(px(row_height))
            .whitespace_nowrap()
            .child(self.render_split_cell(
                left_line,
                true,
                &left_matches,
                active,
                selection,
                language,
                tab_width,
                row_height,
                cx,
            ))
            .child(split_divider(t, row_height))
            .child(self.render_split_cell(
                right_line,
                false,
                &right_matches,
                active,
                selection,
                language,
                tab_width,
                row_height,
                cx,
            ))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_split_cell(
        &self,
        line: Option<(&PreviewLine, usize)>,
        left: bool,
        matches: &[DiffMatch],
        active: Option<DiffMatch>,
        selection: Option<&crate::partial::LineSelection>,
        language: Language,
        tab_width: u32,
        row_height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let (background, foreground, sign, tint) = match line {
            Some((line, _)) => match line.kind {
                PreviewKind::Added => (
                    Some(t.diff_add_bg),
                    t.diff_add_fg,
                    "+",
                    Some(alpha(t.diff_add_fg, 0.10)),
                ),
                PreviewKind::Removed => (
                    Some(t.diff_del_bg),
                    t.diff_del_fg,
                    "−",
                    Some(alpha(t.diff_del_fg, 0.10)),
                ),
                _ => (None, t.text_secondary, "", None),
            },
            None => (Some(t.surface_subtle), t.text_secondary, "", None),
        };
        let gutter = match line {
            Some((line, _)) if left => line.old_line,
            Some((line, _)) => line.new_line,
            None => None,
        };
        let content: AnyElement = match line {
            Some((line, _)) => {
                highlighted_text(&theme, &line.text, matches, active, language, tab_width)
            }
            None => div().into_any_element(),
        };
        let selectable = line.is_some_and(|(line, _)| crate::partial::is_selectable(line));
        let line_index = line.map(|(_, index)| index);
        let selected = selectable
            && line_index
                .is_some_and(|index| selection.is_some_and(|selection| selection.contains(index)));

        let mut cell = div()
            .id(SharedString::from(format!(
                "workbench-diff-split-{}-{line_index:?}",
                if left { "left" } else { "right" }
            )))
            .flex()
            .items_center()
            .flex_1()
            .min_w(px(0.0))
            .h(px(row_height))
            .whitespace_nowrap()
            .when_some(background, |d, background| d.bg(background))
            .when(selected, move |d| {
                d.bg(alpha(t.accent_primary, 0.24))
                    .border_l_2()
                    .border_color(t.accent_primary)
            })
            .when(selectable && !selected, move |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(alpha(t.accent_primary, 0.10)))
            });
        if selectable {
            if let Some(index) = line_index {
                cell = cell.on_click(cx.listener(move |this, event: &gpui::ClickEvent, _w, cx| {
                    this.click_diff_line(index, event.modifiers(), cx)
                }));
            }
        }
        cell.child(diff_gutter(&theme, gutter, row_height, tint))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(SIGN_WIDTH))
                    .h(px(row_height))
                    .flex_shrink_0()
                    .font_weight(W_SEMIBOLD)
                    .fg(foreground)
                    .child(sign),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .pr(px(12.0))
                    .fg(t.text_primary)
                    .child(content),
            )
            .into_any_element()
    }

    // ---- Commits / Branches / Pull Requests ------------------------------

    fn render_commits_panel(&mut self, repo: &Repository, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.repoglance;
        if let Some(view) = self
            .commit_view
            .as_ref()
            .filter(|view| view.repo_id == repo.id)
            .cloned()
        {
            return div()
                .debug_selector(|| "workbench-commit-detail".to_string())
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .w_full()
                .bg(t.win)
                .p(px(20.0))
                .child(self.render_commit_detail(&view, cx))
                .into_any_element();
        }
        match self.details_state(&repo.id) {
            DetailsState::Loading => {
                return self
                    .render_workbench_notice("Loading commits…", None, cx)
                    .into_any_element();
            }
            DetailsState::Error => {
                return self
                    .render_workbench_notice(
                        "Could not load commits",
                        self.details_error(&repo.id),
                        cx,
                    )
                    .into_any_element();
            }
            DetailsState::Ready if repo.recent_commits.is_empty() => {
                return self
                    .render_workbench_notice("No commits yet.", None, cx)
                    .into_any_element();
            }
            DetailsState::Ready => {}
        }

        let local: Vec<&CommitEntry> = repo
            .recent_commits
            .iter()
            .filter(|commit| repo.commit_is_local_only(commit))
            .collect();
        let pushed: Vec<&CommitEntry> = repo
            .recent_commits
            .iter()
            .filter(|commit| !repo.commit_is_local_only(commit))
            .collect();

        let busy = self.repo_op(&repo.id).is_some();
        let can_push = !busy
            && repo.push_blocked_reason().is_none()
            && repo.has_remote
            && (repo.ahead_count > 0 || !repo.has_upstream);

        let mut groups = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(920.0))
            .mx_auto()
            .gap(px(22.0));

        if !local.is_empty() {
            let push_count = repo.ahead_count.max(local.len() as i32).max(0);
            let action = can_push.then(|| {
                div()
                    .id("workbench-commits-push")
                    .cursor_pointer()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .text_size(px(TEXT_11_5))
                    .font_weight(W_SEMIBOLD)
                    .fg(t.text_accent)
                    .hover(move |s| s.bg(t.row_selected))
                    .child(format!("Push {push_count}"))
                    .on_click(cx.listener(|this, _e, _w, cx| this.push_selected(cx)))
                    .into_any_element()
            });
            groups = groups.child(self.render_commit_group(repo, "Not pushed", &local, action, cx));
        }
        if !pushed.is_empty() {
            groups = groups.child(self.render_commit_group(repo, "History", &pushed, None, cx));
        }

        let mut content = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(920.0))
            .mx_auto()
            .gap(px(16.0));
        if let Some(bar) = self.render_commit_selection_bar(repo, cx) {
            content = content.child(bar);
        }
        content = content.child(groups);

        div()
            .debug_selector(|| "workbench-commits".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .id("workbench-commits-scroll")
            .overflow_y_scroll()
            .bg(t.win)
            .pt(px(20.0))
            .px(px(24.0))
            .pb(px(32.0))
            .child(content)
            .into_any_element()
    }

    fn render_commit_group(
        &mut self,
        repo: &Repository,
        title: &'static str,
        commits: &[&CommitEntry],
        action: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme;
        let t = theme.repoglance;

        let mut header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .text_size(px(TEXT_11_5))
                    .font_weight(W_SEMIBOLD)
                    .text_color(t.text_secondary)
                    .child(title)
                    .child(
                        div()
                            .ml(px(4.0))
                            .opacity(0.8)
                            .child(commits.len().to_string()),
                    ),
            );
        if let Some(action) = action {
            header = header.child(action);
        }

        let mut card = div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(t.border_default)
            .rounded(px(12.0))
            .bg(t.tile)
            .overflow_hidden();

        for (index, commit) in commits.iter().enumerate() {
            let short_sha: String = commit.sha.chars().take(7).collect();
            let selected = self.commit_is_selected(repo, &commit.full_sha);
            let select_repo = repo.clone();
            let select_sha = commit.full_sha.clone();
            let toggle_repo = repo.clone();
            let toggle_sha = commit.full_sha.clone();
            let menu_repo = repo.id.clone();
            let menu_commit = (*commit).clone();
            let is_local = repo.commit_is_local_only(commit);
            let avatar = crate::ui::avatar(
                &theme,
                &commit.author,
                &commit.author_email,
                self.avatar_for(&commit.author_email),
                26.0,
            );
            let debug_sha = commit.sha.clone();

            let mut row = div()
                .id(SharedString::from(format!(
                    "workbench-commit-{}",
                    commit.sha
                )))
                .debug_selector(move || format!("workbench-commit-{debug_sha}"))
                .flex()
                .items_center()
                .gap(px(12.0))
                .min_h(px(56.0))
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .when(index > 0, |d| d.border_t_1().border_color(t.border_subtle))
                .when(selected, |d| d.bg(t.row_selected))
                .hover(move |s| s.bg(t.row_hover))
                .cursor_pointer()
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _w, cx| {
                    this.select_commit(&select_repo, &select_sha, event.modifiers().shift, cx);
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _w, cx| {
                        this.open_commit_menu(
                            &menu_repo,
                            &menu_commit,
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                            cx,
                        );
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(22.0))
                        .h(px(30.0))
                        .flex_shrink_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, _w, cx| {
                                cx.stop_propagation();
                                this.toggle_commit_selected(&toggle_repo, &toggle_sha, cx);
                            }),
                        )
                        .child(crate::ui::checkbox(&theme, selected)),
                )
                .child(avatar)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            div()
                                .truncate()
                                .scaled_fam(
                                    REPOGLANCE_FONT_SANS,
                                    TEXT_13,
                                    px(20.0),
                                    TextArea::Interface,
                                )
                                .fg(t.text_primary)
                                .child(commit.message.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .scaled_fam(
                                    REPOGLANCE_FONT_SANS,
                                    12.0,
                                    px(18.0),
                                    TextArea::Interface,
                                )
                                .fg(t.text_muted)
                                .child(format!("{} · {}", commit.author, commit.relative_time)),
                        ),
                );

            if is_local {
                row = row.child(
                    div()
                        .flex_shrink_0()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .bg(t.ahead.bg)
                        .text_color(t.ahead.fg)
                        .text_size(px(TEXT_11_5))
                        .font_weight(W_SEMIBOLD)
                        .child("Local"),
                );
            }

            // Tags sit next to the Local badge: two names at most, then a +N
            // chip, so a heavily tagged commit cannot push the row apart.
            let commit_tags = repo.tags_for_commit(&commit.full_sha);
            for tag in commit_tags.iter().take(2) {
                row = row.child(tag_chip(t, &tag.name));
            }
            if commit_tags.len() > 2 {
                row = row.child(
                    div()
                        .flex_shrink_0()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .bg(t.surface_subtle)
                        .text_color(t.text_muted)
                        .text_size(px(TEXT_10_5))
                        .font_weight(W_MEDIUM)
                        .child(format!("+{}", commit_tags.len() - 2)),
                );
            }

            card = card.child(
                row.child(
                    div()
                        .flex_shrink_0()
                        .scaled_fam(REPOGLANCE_FONT_MONO, 11.0, px(16.0), TextArea::Interface)
                        .fg(t.text_muted)
                        .child(short_sha),
                ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header)
            .child(card)
    }

    fn render_branches_panel(
        &mut self,
        repo: &Repository,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        match self.details_state(&repo.id) {
            DetailsState::Loading => {
                return self
                    .render_workbench_notice("Loading branches…", None, cx)
                    .into_any_element();
            }
            DetailsState::Error => {
                return self
                    .render_workbench_notice(
                        "Could not load branches",
                        self.details_error(&repo.id),
                        cx,
                    )
                    .into_any_element();
            }
            DetailsState::Ready => {}
        }

        let mut card = div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(t.border_default)
            .rounded(px(12.0))
            .bg(t.tile)
            .overflow_hidden();

        if repo.branches.is_empty() {
            card = card.child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(16.0))
                    .text_size(px(13.0))
                    .text_color(t.text_muted)
                    .child("No local branches yet."),
            );
        }

        for (index, branch) in repo.branches.iter().enumerate() {
            let display_name = branch
                .name
                .strip_prefix("remotes/")
                .map(str::to_string)
                .unwrap_or_else(|| branch.name.clone());
            let is_remote = branch.name.starts_with("remotes/");
            let meta = branch_meta(branch);
            let counts = branch_counts(&t, branch);

            let menu_repo = repo.id.clone();
            let menu_name = branch.name.clone();
            let menu_current = branch.is_current;
            let menu_default = branch.is_default;

            let mut row = div()
                .id(SharedString::from(format!(
                    "workbench-branch-{}",
                    branch.name
                )))
                .flex()
                .items_center()
                .gap(px(12.0))
                .min_h(px(56.0))
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .when(index > 0, |d| d.border_t_1().border_color(t.border_subtle))
                .hover(move |s| s.bg(t.row_hover))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _w, cx| {
                        this.open_branch_menu(
                            &menu_repo,
                            &menu_name,
                            menu_current,
                            menu_default,
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                            cx,
                        );
                    }),
                )
                .child(icon(
                    "git-branch",
                    IconSize::Md,
                    if branch.is_current {
                        t.accent_primary
                    } else {
                        t.text_secondary
                    },
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .min_w(px(0.0))
                                .child(
                                    div()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .scaled_fam(
                                            REPOGLANCE_FONT_MONO,
                                            TEXT_13,
                                            px(20.0),
                                            TextArea::Interface,
                                        )
                                        .semibold()
                                        .fg(if branch.is_current {
                                            t.text_primary
                                        } else {
                                            t.text_secondary
                                        })
                                        .child(display_name.clone()),
                                )
                                .when(branch.is_current, |d| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(7.0))
                                            .py(px(1.0))
                                            .rounded(px(6.0))
                                            .bg(t.accent_primary)
                                            .text_color(t.on_accent)
                                            .text_size(px(11.0))
                                            .font_weight(W_SEMIBOLD)
                                            .child("Current"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .truncate()
                                .scaled_fam(
                                    REPOGLANCE_FONT_SANS,
                                    12.0,
                                    px(18.0),
                                    TextArea::Interface,
                                )
                                .fg(t.text_muted)
                                .child(meta),
                        ),
                )
                .child(counts);

            if !branch.is_current && !is_remote {
                let switch_repo = repo.id.clone();
                let switch_branch = branch.name.clone();
                let checkout_tip = format!("Check out {display_name}");
                row = row
                    .cursor_pointer()
                    .app_tooltip(move |_window, cx| {
                        cx.new(|_| crate::ui::TextTooltip::new(theme, checkout_tip.clone()))
                            .into()
                    })
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.switch_branch(&switch_repo, &switch_branch, cx);
                    }));
            }
            card = card.child(row);
        }

        let branches_section = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .text_size(px(TEXT_11_5))
                    .font_weight(W_SEMIBOLD)
                    .text_color(t.text_secondary)
                    .child("Local & remote branches")
                    .child(
                        div()
                            .ml(px(4.0))
                            .opacity(0.8)
                            .child(repo.branches.len().to_string()),
                    ),
            )
            .child(card);

        // ---- tags ----
        let busy = self.repo_op(&repo.id).is_some();
        let new_tag_repo = repo.id.clone();
        let push_all_repo = repo.id.clone();

        let mut new_tag = div()
            .id("workbench-tag-new")
            .debug_selector(|| "workbench-tag-new".to_string())
            .flex()
            .items_center()
            .gap(px(4.0))
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(5.0))
            .text_size(px(TEXT_11_5))
            .font_weight(W_SEMIBOLD)
            .fg(t.text_accent)
            .child(icon("plus", IconSize::Xs, t.text_accent))
            .child("Tag");
        if busy {
            new_tag = new_tag.opacity(0.55);
        } else {
            new_tag = new_tag
                .cursor_pointer()
                .hover(move |s| s.bg(t.row_selected))
                .on_click(cx.listener(move |this, _e, _w, cx| {
                    this.start_tag_prompt(
                        &new_tag_repo,
                        TagPromptKind::Create { target: None },
                        cx,
                    );
                }));
        }

        let mut tag_actions = div().flex().items_center().gap(px(6.0)).child(new_tag);
        if repo.has_remote && !repo.tags.is_empty() {
            let mut push_all = div()
                .id("workbench-tags-push-all")
                .debug_selector(|| "workbench-tags-push-all".to_string())
                .flex()
                .items_center()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .text_size(px(TEXT_11_5))
                .font_weight(W_SEMIBOLD)
                .fg(t.text_secondary)
                .child("Push all");
            if busy {
                push_all = push_all.opacity(0.55);
            } else {
                push_all = push_all
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.row_hover))
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.push_all_tags(&push_all_repo, cx);
                    }));
            }
            tag_actions = tag_actions.child(push_all);
        }

        let tag_header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .text_size(px(TEXT_11_5))
                    .font_weight(W_SEMIBOLD)
                    .text_color(t.text_secondary)
                    .child("Tags")
                    .child(
                        div()
                            .ml(px(4.0))
                            .opacity(0.8)
                            .child(repo.tags.len().to_string()),
                    ),
            )
            .child(tag_actions);

        let mut tag_card = div()
            .debug_selector(|| "workbench-tags".to_string())
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(t.border_default)
            .rounded(px(12.0))
            .bg(t.tile)
            .overflow_hidden();

        if repo.tags.is_empty() {
            tag_card = tag_card.child(
                div()
                    .flex()
                    .items_center()
                    .px(px(14.0))
                    .py(px(18.0))
                    .text_size(px(TEXT_12_5))
                    .text_color(t.text_muted)
                    .child("No tags yet."),
            );
        }

        for (index, tag) in repo.tags.iter().enumerate() {
            let menu_repo = repo.id.clone();
            let menu_name = tag.name.clone();
            let menu_has_remote = repo.has_remote;
            let debug_name = tag.name.clone();
            let short_target: String = tag.target.chars().take(7).collect();
            let meta = match &tag.message {
                Some(message) => format!("{short_target} · {message}"),
                None => short_target,
            };
            let date = tag
                .date
                .as_deref()
                .map(|date| date.chars().take(10).collect::<String>())
                .filter(|date| !date.is_empty());

            let row = div()
                .id(SharedString::from(format!(
                    "workbench-tag-row-{}",
                    tag.name
                )))
                .debug_selector(move || format!("workbench-tag-{debug_name}"))
                .flex()
                .items_center()
                .gap(px(12.0))
                .min_h(px(56.0))
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .when(index > 0, |d| d.border_t_1().border_color(t.border_subtle))
                .hover(move |s| s.bg(t.row_hover))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _w, cx| {
                        this.open_tag_menu(
                            &menu_repo,
                            &menu_name,
                            menu_has_remote,
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                            cx,
                        );
                    }),
                )
                .child(icon("git-tag", IconSize::Md, t.text_secondary))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .min_w(px(0.0))
                                .child(
                                    div()
                                        .min_w(px(0.0))
                                        .truncate()
                                        .scaled_fam(
                                            REPOGLANCE_FONT_MONO,
                                            TEXT_13,
                                            px(20.0),
                                            TextArea::Interface,
                                        )
                                        .semibold()
                                        .fg(t.text_primary)
                                        .child(tag.name.clone()),
                                )
                                .when(tag.annotated, |d| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(7.0))
                                            .py(px(1.0))
                                            .rounded(px(6.0))
                                            .border_1()
                                            .border_color(t.border_default)
                                            .bg(t.surface_subtle)
                                            .text_color(t.text_secondary)
                                            .text_size(px(11.0))
                                            .font_weight(W_SEMIBOLD)
                                            .child("Annotated"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .truncate()
                                .scaled_fam(
                                    REPOGLANCE_FONT_SANS,
                                    12.0,
                                    px(18.0),
                                    TextArea::Interface,
                                )
                                .fg(t.text_muted)
                                .child(meta),
                        ),
                )
                .when_some(date, |d, date| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .scaled_fam(
                                REPOGLANCE_FONT_SANS,
                                TEXT_11_5,
                                px(16.0),
                                TextArea::Interface,
                            )
                            .fg(t.text_muted)
                            .child(date),
                    )
                });
            tag_card = tag_card.child(row);
        }

        div()
            .debug_selector(|| "workbench-branches".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .id("workbench-branches-scroll")
            .overflow_y_scroll()
            .bg(t.win)
            .pt(px(20.0))
            .px(px(24.0))
            .pb(px(32.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(px(920.0))
                    .mx_auto()
                    .gap(px(20.0))
                    .when(!repo.branches.is_empty(), move |d| {
                        d.child(branches_section)
                    })
                    .child(self.render_worktrees_section(repo, window, cx))
                    .child(tag_header)
                    .child(tag_card),
            )
            .into_any_element()
    }

    /// Worktrees sharing this repository: create, open, remove and prune.
    fn render_worktrees_section(
        &mut self,
        repo: &Repository,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme;
        let t = theme.repoglance;

        let visible = filter_worktrees(&repo.worktrees, &self.worktree_filter.value);
        let has_stale = repo.worktrees.iter().any(|wt| wt.prunable || wt.missing);

        let mut header = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .text_size(px(TEXT_11_5))
                    .font_weight(W_SEMIBOLD)
                    .text_color(t.text_secondary)
                    .child("Worktrees")
                    .child(
                        div()
                            .ml(px(4.0))
                            .opacity(0.8)
                            .child(repo.worktrees.len().to_string()),
                    ),
            )
            .child(div().flex_1());

        header = header.child(
            div()
                .id("refresh-worktrees")
                .debug_selector(|| "refresh-worktrees".to_string())
                .flex()
                .items_center()
                .justify_center()
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover))
                .on_click(cx.listener(|this, _e, _w, cx| this.refresh_worktrees(cx)))
                .child(icon("refresh-cw", IconSize::Xs, t.text_secondary)),
        );

        let new_repo = repo.id.clone();
        header = header.child(
            div()
                .id("new-worktree")
                .debug_selector(|| "new-worktree".to_string())
                .flex()
                .items_center()
                .gap(px(5.0))
                .h(px(26.0))
                .px(px(9.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(t.border_default)
                .bg(t.tile)
                .cursor_pointer()
                .hover(move |s| s.bg(t.hover))
                .text_size(px(11.5))
                .font_weight(W_MEDIUM)
                .text_color(t.text_secondary)
                .child(icon("plus", IconSize::Xs, t.text_secondary))
                .child("New worktree")
                .on_click(
                    cx.listener(move |this, _e, _w, cx| this.open_worktree_dialog(&new_repo, cx)),
                ),
        );

        if has_stale {
            let prune_repo = repo.id.clone();
            header = header.child(
                div()
                    .id("prune-worktrees")
                    .debug_selector(|| "prune-worktrees".to_string())
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(26.0))
                    .px(px(9.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(alpha(t.diverged.fg, 0.35))
                    .bg(t.diverged.bg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(alpha(t.diverged.fg, 0.18)))
                    .text_size(px(11.5))
                    .font_weight(W_MEDIUM)
                    .text_color(t.diverged.fg)
                    .child(icon("alert-triangle", IconSize::Xs, t.diverged.fg))
                    .child("Prune missing")
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.ask_prune_worktrees(&prune_repo, cx)
                    })),
            );
        }

        let mut card = div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(t.border_default)
            .rounded(px(12.0))
            .bg(t.tile)
            .overflow_hidden();

        if visible.is_empty() {
            card = card.child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(16.0))
                    .text_size(px(13.0))
                    .text_color(t.text_muted)
                    .child(if repo.worktrees.is_empty() {
                        "No worktree information for this repository."
                    } else {
                        "No worktrees match the filter."
                    }),
            );
        }

        for (index, wt) in visible.iter().enumerate() {
            let registered = self.registered_repo_at(&wt.path).cloned();
            let is_current = registered
                .as_ref()
                .is_some_and(|repo| self.selected_repo_id.as_deref() == Some(repo.id.as_str()));

            let mut badges = div().flex().items_center().gap(px(6.0)).flex_shrink_0();
            if wt.is_main {
                badges = badges.child(worktree_badge("Main", t.accent_primary, t.on_accent));
            }
            if wt.is_locked {
                badges = badges.child(worktree_badge("Locked", t.surface_subtle, t.text_secondary));
            }
            if wt.missing {
                badges = badges.child(
                    div()
                        .debug_selector(move || format!("worktree-missing-{index}"))
                        .child(worktree_badge(
                            "Folder missing",
                            t.diverged.bg,
                            t.diverged.fg,
                        )),
                );
            } else if wt.prunable {
                badges = badges.child(worktree_badge("Prunable", t.diverged.bg, t.diverged.fg));
            }
            if registered.is_some() && !is_current {
                badges = badges.child(worktree_badge(
                    "In workspace",
                    t.surface_subtle,
                    t.text_secondary,
                ));
            }

            let mut actions = div().flex().items_center().gap(px(6.0)).flex_shrink_0();
            if !wt.missing && !is_current {
                let open_path = wt.path.clone();
                let label = if registered.is_some() {
                    "Switch"
                } else {
                    "Open"
                };
                actions = actions.child(
                    div()
                        .id(SharedString::from(format!("worktree-open-{index}")))
                        .debug_selector(move || format!("worktree-open-{index}"))
                        .flex()
                        .items_center()
                        .h(px(26.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(t.border_default)
                        .bg(t.tile)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.hover))
                        .text_size(px(11.5))
                        .font_weight(W_MEDIUM)
                        .text_color(t.text_secondary)
                        .child(label)
                        .on_click(
                            cx.listener(move |this, _e, _w, cx| this.open_worktree(&open_path, cx)),
                        ),
                );
            }
            // The checkout Vantage is running from cannot be removed under
            // itself; git would refuse, so the row does not offer it.
            if !wt.is_main && !wt.missing && !is_current {
                let remove_repo = repo.id.clone();
                let remove_path = wt.path.clone();
                actions = actions.child(
                    div()
                        .id(SharedString::from(format!("worktree-remove-{index}")))
                        .debug_selector(move || format!("worktree-remove-{index}"))
                        .flex()
                        .items_center()
                        .h(px(26.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.diverged.bg))
                        .text_size(px(11.5))
                        .font_weight(W_MEDIUM)
                        .text_color(t.diverged.fg)
                        .child("Remove")
                        .on_click(cx.listener(move |this, _e, _w, cx| {
                            this.ask_remove_worktree(&remove_repo, &remove_path, cx)
                        })),
                );
            }

            card = card.child(
                div()
                    .id(SharedString::from(format!("worktree-row-{index}")))
                    .debug_selector(move || format!("worktree-row-{index}"))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .min_h(px(56.0))
                    .w_full()
                    .px(px(14.0))
                    .py(px(8.0))
                    .when(index > 0, |d| d.border_t_1().border_color(t.border_subtle))
                    .hover(move |s| s.bg(t.row_hover))
                    .child(icon(
                        if wt.is_main { "folder" } else { "git-branch" },
                        IconSize::Md,
                        if wt.is_main {
                            t.text_secondary
                        } else {
                            t.accent_primary
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w(px(0.0))
                                    .child(
                                        div()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .scaled_fam(
                                                REPOGLANCE_FONT_MONO,
                                                TEXT_13,
                                                px(20.0),
                                                TextArea::Interface,
                                            )
                                            .semibold()
                                            .fg(t.text_primary)
                                            .child(wt.display_branch()),
                                    )
                                    .child(badges),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .scaled_fam(
                                        REPOGLANCE_FONT_SANS,
                                        12.0,
                                        px(18.0),
                                        TextArea::Interface,
                                    )
                                    .fg(t.text_muted)
                                    .child(crate::path::contract(std::path::Path::new(&wt.path))),
                            ),
                    )
                    .child(actions),
            );
        }

        let mut section = div().flex().flex_col().w_full().gap(px(8.0)).child(header);
        if self.worktree_filter_visible() {
            section = section.child(
                div()
                    .debug_selector(|| "worktree-filter".to_string())
                    .child(self.text_field(
                        FieldId::WorktreeFilter,
                        "Filter worktrees by branch or folder",
                        crate::ui::FieldVariant::Search,
                        window,
                        cx,
                    )),
            );
        }
        section
            .debug_selector(|| "worktrees-section".to_string())
            .child(card)
    }

    /// Pull requests have no data source in Vantage yet: the tab is an honest
    /// empty state rather than invented rows.
    fn render_pull_requests_panel(&self) -> AnyElement {
        let t = self.theme.repoglance;
        div()
            .debug_selector(|| "workbench-prs".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .id("workbench-prs-scroll")
            .overflow_y_scroll()
            .bg(t.win)
            .pt(px(20.0))
            .px(px(24.0))
            .pb(px(32.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(px(920.0))
                    .mx_auto()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .text_size(px(TEXT_11_5))
                            .font_weight(W_SEMIBOLD)
                            .text_color(t.text_secondary)
                            .child("Open pull requests"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w_full()
                            .px(px(16.0))
                            .py(px(48.0))
                            .border_1()
                            .border_dashed()
                            .border_color(t.border_default)
                            .rounded(px(CARD_RADIUS))
                            .text_center()
                            .scaled_fam(
                                REPOGLANCE_FONT_SANS,
                                13.5,
                                px(20.0),
                                TextArea::Interface,
                            )
                            .fg(t.text_muted)
                            .child(
                                "Vantage doesn't connect to a hosting provider yet, so this repository has no pull requests to list.",
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Loading / error / empty state for the details-backed panels, mirroring
    /// the inspector's notice including its Retry action.
    fn render_workbench_notice(
        &self,
        title: impl Into<String>,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme.repoglance;
        let title = title.into();
        let mut card = div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .w_full()
            .max_w(px(560.0))
            .px(px(16.0))
            .py(px(48.0))
            .border_1()
            .border_dashed()
            .border_color(t.border_default)
            .rounded(px(CARD_RADIUS));

        if let Some(error) = error {
            card = card
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(48.0))
                        .h(px(48.0))
                        .rounded(px(LIST_RADIUS))
                        .bg(t.diverged.bg)
                        .child(icon("alert-triangle", IconSize::Md, t.diverged.fg)),
                )
                .child(
                    div()
                        .text_center()
                        .scaled_fam(REPOGLANCE_FONT_SANS, 14.0, px(20.0), TextArea::Interface)
                        .medium()
                        .fg(t.text_primary)
                        .child(title),
                )
                .child(
                    div()
                        .max_w(px(420.0))
                        .text_center()
                        .scaled_fam(REPOGLANCE_FONT_SANS, TEXT_13, px(20.0), TextArea::Interface)
                        .fg(t.text_muted)
                        .child(error.to_string()),
                )
                .child(
                    div()
                        .id("workbench-retry-details")
                        .mt(px(4.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .h(px(32.0))
                        .px(px(12.0))
                        .rounded(px(CONTROL_RADIUS))
                        .border_1()
                        .border_color(t.border_default)
                        .bg(t.tile)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.surface_subtle))
                        .scaled_fam(REPOGLANCE_FONT_SANS, TEXT_13, px(18.0), TextArea::Interface)
                        .medium()
                        .fg(t.text_primary)
                        .on_click(cx.listener(|this, _e, _w, cx| this.retry_details(cx)))
                        .child(icon("refresh-cw", IconSize::Xs, t.text_secondary))
                        .child("Retry"),
                );
        } else {
            card = card.child(
                div()
                    .text_center()
                    .scaled_fam(REPOGLANCE_FONT_SANS, 14.0, px(20.0), TextArea::Interface)
                    .fg(t.text_muted)
                    .child(title),
            );
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .items_center()
            .justify_center()
            .bg(t.win)
            .p(px(24.0))
            .child(card)
    }
}

// ---- view helpers --------------------------------------------------------

/// Bordered square icon button used in the dialog's top bar.
fn topbar_icon_button(
    theme: &Theme,
    name: &'static str,
    id: &'static str,
    label: &'static str,
) -> Stateful<Div> {
    let theme = *theme;
    let t = theme.repoglance;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(30.0))
        .h(px(30.0))
        .rounded(px(7.0))
        .flex_shrink_0()
        .cursor_pointer()
        .hover(move |s| s.bg(t.sidebar))
        .app_tooltip(label_tooltip(theme, label))
        .child(icon(name, IconSize::Sm, t.text_secondary))
}

/// Compact, borderless icon button used in the diff toolbar.
fn toolbar_icon_button(
    theme: &Theme,
    name: &'static str,
    id: &'static str,
    label: &'static str,
) -> Stateful<Div> {
    let theme = *theme;
    let t = theme.repoglance;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(28.0))
        .h(px(28.0))
        .flex_shrink_0()
        .rounded(px(7.0))
        .cursor_pointer()
        .hover(move |s| s.bg(t.surface_subtle))
        .app_tooltip(label_tooltip(theme, label))
        .child(icon(name, IconSize::Sm, t.text_secondary))
}

/// The 1px rule the design draws between the grouped toolbar buttons.
fn segment_separator(t: RepoglanceTokens) -> Div {
    div()
        .w(px(1.0))
        .h(px(16.0))
        .flex_shrink_0()
        .bg(t.border_subtle)
}

/// Small pill naming a tag on a commit row.
fn tag_chip(t: RepoglanceTokens, name: &str) -> Div {
    let debug = name.to_string();
    div()
        .debug_selector(move || format!("workbench-commit-tag-{debug}"))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(4.0))
        .max_w(px(150.0))
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(t.border_default)
        .bg(t.surface_subtle)
        .text_color(t.text_secondary)
        .text_size(px(TEXT_10_5))
        .font_weight(W_MEDIUM)
        .child(icon("git-tag", IconSize::Xs, t.text_secondary))
        .child(div().min_w(px(0.0)).truncate().child(name.to_string()))
}

/// Small keycap for keyboard hints (`Esc`, `⌘`, `↩`).
fn keycap(label: &'static str, t: RepoglanceTokens) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .px(px(4.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(t.border_default)
        .bg(t.tile)
        .scaled_fam(
            REPOGLANCE_FONT_MONO,
            TEXT_10_5,
            px(14.0),
            TextArea::Interface,
        )
        .fg(t.text_secondary)
        .child(label)
}

/// Small toggle chip in the diff controls bar.
fn diff_chip(
    t: RepoglanceTokens,
    id: &'static str,
    label: &'static str,
    active: bool,
) -> Stateful<Div> {
    div()
        .debug_selector(move || id.to_string())
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(SEGMENT_RADIUS))
        .border_1()
        .border_color(if active {
            t.accent_primary
        } else {
            t.border_default
        })
        .bg(if active { t.tab_active_bg } else { t.tile })
        .cursor_pointer()
        .scaled_fam(
            REPOGLANCE_FONT_SANS,
            TEXT_11_5,
            px(16.0),
            TextArea::Interface,
        )
        .medium()
        .fg(if active {
            t.tab_active_fg
        } else {
            t.text_secondary
        })
        .hover(move |s| s.bg(t.surface_subtle).fg(t.text_primary))
        .child(label)
}

/// Previous/next match button beside the diff search field.
fn diff_step_button(
    theme: &Theme,
    name: &'static str,
    debug: &'static str,
    label: &'static str,
) -> Stateful<Div> {
    let theme = *theme;
    let t = theme.repoglance;
    div()
        .debug_selector(move || debug.to_string())
        .id(debug)
        .flex()
        .items_center()
        .justify_center()
        .w(px(24.0))
        .h(px(24.0))
        .flex_shrink_0()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(t.surface_subtle))
        .app_tooltip(label_tooltip(theme, label))
        .child(icon(name, IconSize::Xs, t.text_secondary))
}

fn context_debug_id(context: DiffContext) -> &'static str {
    match context {
        DiffContext::Standard => "diff-context-3",
        DiffContext::Expanded => "diff-context-10",
        DiffContext::WholeFile => "diff-context-all",
    }
}

fn context_tooltip(context: DiffContext) -> &'static str {
    match context {
        DiffContext::Standard => "Show 3 unchanged lines around each change",
        DiffContext::Expanded => "Show 10 unchanged lines around each change",
        DiffContext::WholeFile => "Show the whole file around each change",
    }
}

/// Chrome for the composer's text fields: a bordered input on the composer
/// surface, a stronger border on hover and the review's blue focus ring.
fn composer_field_style(field: Stateful<Div>, focused: bool, t: RepoglanceTokens) -> Stateful<Div> {
    let field = field
        .rounded(px(7.0))
        .bg(t.input)
        .border_1()
        .border_color(if focused {
            t.border_focus
        } else {
            t.border_default
        })
        .hover(move |s| s.border_color(t.border_hover));
    if focused {
        let ring = BoxShadow {
            color: alpha(t.border_focus, 0.14).into(),
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(0.0),
            spread_radius: px(3.0),
            inset: false,
        };
        field.shadow(vec![ring])
    } else {
        field
    }
}

/// The 14px file-row checkbox: a crisp 1.5px control border when unchecked and
/// the accent fill with a check glyph when checked.
fn workbench_checkbox(theme: &Theme, checked: bool) -> Div {
    let t = theme.repoglance;
    let base = div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(FILE_CHECKBOX_SIZE))
        .h(px(FILE_CHECKBOX_SIZE))
        .rounded(px(4.0))
        .border(px(1.5));
    if checked {
        base.bg(t.accent_primary)
            .border_color(t.accent_primary)
            .child(icon("check", IconSize::Xxs, t.on_accent))
    } else {
        base.bg(t.input).border_color(t.border_control)
    }
}

/// The 18px file-status square: status colour pair, 10.5px bold monogram and a
/// tinted border in the same hue.
fn status_badge(pair: StatusPair, status: FileChangeStatus) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(FILE_BADGE_SIZE))
        .h(px(FILE_BADGE_SIZE))
        .flex_shrink_0()
        .rounded(px(4.0))
        .border_1()
        .border_color(alpha(pair.fg, 0.45))
        .bg(pair.bg)
        .text_color(pair.fg)
        .text_size(px(TEXT_10_5))
        .font_weight(W_BOLD)
        .child(file_status_code(status))
}

/// The quiet second line of a branch row: upstream and last movement.
/// Worktrees matching a case-insensitive filter on branch or folder.
fn filter_worktrees(
    worktrees: &[vantage_core::git::worktrees::WorktreeInfo],
    filter: &str,
) -> Vec<vantage_core::git::worktrees::WorktreeInfo> {
    let filter = filter.trim().to_lowercase();
    worktrees
        .iter()
        .filter(|wt| {
            filter.is_empty()
                || wt.path.to_lowercase().contains(&filter)
                || wt.display_branch().to_lowercase().contains(&filter)
        })
        .cloned()
        .collect()
}

/// Small state chip in a worktree row (Main, Locked, Folder missing, …).
fn worktree_badge(label: &'static str, bg: Rgba, fg: Rgba) -> Div {
    div()
        .flex_shrink_0()
        .px(px(7.0))
        .py(px(1.0))
        .rounded(px(6.0))
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.0))
        .font_weight(W_SEMIBOLD)
        .child(label)
}

fn branch_meta(branch: &BranchInfo) -> String {
    let time = branch.last_commit_time.trim();
    match (branch.upstream.as_deref(), time.is_empty()) {
        (Some(upstream), false) => format!("{upstream} · {time}"),
        (Some(upstream), true) => upstream.to_string(),
        (None, false) => format!("No upstream · {time}"),
        (None, true) => "No upstream".to_string(),
    }
}

/// The right-hand divergence counts, only when git actually reported them.
fn branch_counts(t: &RepoglanceTokens, branch: &BranchInfo) -> Div {
    let mut counts = div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(10.0))
        .scaled_fam(REPOGLANCE_FONT_MONO, 12.0, px(18.0), TextArea::Interface)
        .fg(t.text_muted);
    if let Some(behind) = branch.behind {
        counts = counts.child(format!("↓ {behind}"));
    }
    if let Some(ahead) = branch.ahead {
        counts = counts.child(format!("↑ {ahead}"));
    }
    counts
}

/// One child row of the diff canvas.
fn preview_notice(theme: &Theme, message: &str) -> AnyElement {
    let t = theme.repoglance;
    div()
        .px(px(16.0))
        .py(px(12.0))
        .scaled_fam(REPOGLANCE_FONT_SANS, TEXT_13, px(20.0), TextArea::Interface)
        .fg(t.text_muted)
        .child(message.to_string())
        .into_any_element()
}

fn preview_truncated_notice(theme: &Theme) -> Div {
    let t = theme.repoglance;
    div()
        .px(px(16.0))
        .py(px(8.0))
        .border_t_1()
        .border_color(t.border_subtle)
        .bg(t.toolbar)
        .scaled_fam(REPOGLANCE_FONT_SANS, 12.0, px(18.0), TextArea::Interface)
        .fg(t.text_muted)
        .child("Preview stops here — open the file for the rest.")
}

fn split_divider(t: RepoglanceTokens, row_height: f32) -> Div {
    div()
        .w(px(1.0))
        .h(px(row_height))
        .flex_shrink_0()
        .bg(t.border_subtle)
}

/// One diff line's text: syntax-coloured runs with search hits layered as
/// run backgrounds, and tabs expanded to the configured width.
fn highlighted_text(
    theme: &Theme,
    text: &str,
    matches: &[DiffMatch],
    active: Option<DiffMatch>,
    language: Language,
    tab_width: u32,
) -> AnyElement {
    let expanded = expand_tabs(text, tab_width);
    if expanded.is_empty() {
        return div().into_any_element();
    }

    let t = theme.repoglance;
    let font = crate::text::font(REPOGLANCE_FONT_MONO, FontWeight::NORMAL);
    let runs: Vec<TextRun> = highlighted_runs(&expanded, language, matches, active)
        .into_iter()
        .map(|run| TextRun {
            len: run.range.len(),
            font: font.clone(),
            color: token_color(t, run.token).into(),
            background_color: match run.highlight {
                Some(Highlight::Match) => Some(alpha(t.accent_primary, 0.22).into()),
                Some(Highlight::ActiveMatch) => Some(alpha(t.accent_primary, 0.45).into()),
                Some(Highlight::Plain) | None => None,
            },
            underline: None,
            strikethrough: None,
        })
        .collect();
    StyledText::new(expanded).with_runs(runs).into_any_element()
}

fn token_color(t: RepoglanceTokens, token: TokenKind) -> Rgba {
    match token {
        TokenKind::Plain => t.text_primary,
        TokenKind::Keyword => t.syntax_keyword,
        TokenKind::String => t.syntax_string,
        TokenKind::Number => t.syntax_number,
        TokenKind::Comment => t.syntax_comment,
        TokenKind::Type => t.syntax_type,
    }
}

fn diff_gutter(theme: &Theme, number: Option<u32>, row_height: f32, tint: Option<Rgba>) -> Div {
    let t = theme.repoglance;
    div()
        .flex()
        .items_center()
        .justify_end()
        .w(px(GUTTER_WIDTH))
        .h(px(row_height))
        .flex_shrink_0()
        .pr(px(10.0))
        .when_some(tint, |d, tint| d.bg(tint))
        .scaled_fam(REPOGLANCE_FONT_MONO, TEXT_12_5, px(16.0), TextArea::Code)
        .fg(t.text_muted)
        .child(number.map(|n| n.to_string()).unwrap_or_default())
}

/// Split `@@ -a,b +c,d @@ context` into the header and its trailing context.
fn split_hunk(text: &str) -> (String, Option<String>) {
    if let Some(first) = text.find("@@") {
        if let Some(closing) = text[first + 2..].find("@@") {
            let end = first + 2 + closing + 2;
            let head = text[..end].to_string();
            let context = text[end..].trim();
            return (head, (!context.is_empty()).then(|| context.to_string()));
        }
    }
    (text.to_string(), None)
}

/// The file-status badge mapping: modified is amber, added green,
/// deleted red, untracked neutral and a conflict red.
fn file_pair(t: &RepoglanceTokens, status: FileChangeStatus) -> StatusPair {
    match status {
        FileChangeStatus::Modified => StatusPair {
            fg: t.status_mod_fg,
            bg: t.status_mod_bg,
        },
        FileChangeStatus::Added => StatusPair {
            fg: t.status_add_fg,
            bg: t.status_add_bg,
        },
        FileChangeStatus::Deleted => StatusPair {
            fg: t.status_del_fg,
            bg: t.status_del_bg,
        },
        FileChangeStatus::Untracked => t.clean,
        FileChangeStatus::Conflicted => t.diverged,
    }
}

fn split_path(path: &str) -> (String, String) {
    match path.rsplit_once('/') {
        Some((directory, name)) => (directory.to_string(), name.to_string()),
        None => (String::new(), path.to_string()),
    }
}

/// The last two folders of a path, so a row reads `src/ui/` instead of
/// repeating the whole crate path on every file.
fn tail_directory(directory: &str) -> String {
    if directory.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = directory.split('/').collect();
    let start = parts.len().saturating_sub(2);
    format!("{}/", parts[start..].join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vantage_core::git::worktrees::WorktreeInfo;

    fn worktree(path: &str, branch: &str) -> WorktreeInfo {
        WorktreeInfo {
            path: path.to_string(),
            branch: Some(branch.to_string()),
            ..WorktreeInfo::default()
        }
    }

    #[test]
    fn worktree_filter_matches_branch_or_path_case_insensitively() {
        let list = vec![
            worktree("/tmp/app", "main"),
            worktree("/tmp/app-feature", "feature/login"),
            worktree("/tmp/other", "bugfix"),
        ];
        assert_eq!(filter_worktrees(&list, "").len(), 3);
        assert_eq!(filter_worktrees(&list, "FEATURE").len(), 1);
        assert_eq!(
            filter_worktrees(&list, "other").len(),
            1,
            "the folder is searchable too"
        );
        assert!(filter_worktrees(&list, "nope").is_empty());
    }
}
