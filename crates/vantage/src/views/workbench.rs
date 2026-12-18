//! Repository workbench — the full-screen repository dialog.
//!
//! Opening a workspace swaps the viewport for this dialog: a single-line
//! toolbar (back to All Repos, the repo/branch crumb, the section tabs and the
//! git actions), then the selected tab's body. `Changes` pairs a 288px file
//! index and commit composer with the unified diff canvas; `Commits`,
//! `Branches` and `Pull Requests` fill the body directly.
//!
//! Everything here reads the state the inspector already uses, so the two
//! surfaces always agree about staging, previews and details.

use gpui::{
    div, prelude::*, px, AnyElement, ClipboardItem, Context, Div, IntoElement, MouseButton, Rgba,
    SharedString, Stateful, Styled, Window,
};

use crate::app::{DetailsState, FieldId, InspectorTab, RepoOp, VantageApp};
use crate::model::{
    file_status_code, BranchInfo, ChangedFile, FileChangeStatus, NavSection, PreviewKind,
    PreviewLine, Repository,
};
use crate::theme::{
    alpha, scaled_px, TextArea, Theme, DESIGN_HEADER_HEIGHT, FONT_MONO, FONT_SANS, TEXT_BASE,
    TEXT_LG, TEXT_SM, TEXT_XS,
};
use crate::ui::{checkbox, icon, label_tooltip, spinner, FieldVariant, IconSize, Txt};
use crate::views::inspector::is_image_path;

// ---- design tokens -------------------------------------------------------

/// Width of the Changes tab's file index column (`w-72`).
const CHANGES_COLUMN_WIDTH: f32 = 288.0;
/// Height of the diff panel's file toolbar (`h-10`).
const DIFF_TOOLBAR_HEIGHT: f32 = 40.0;
/// Control radius (`rounded-md`): inputs, buttons and compact chips.
const CONTROL_RADIUS: f32 = 6.0;
/// Dialog panel radius (`rounded-xl`): 16 px in the app's visual language.
const CARD_RADIUS: f32 = 16.0;
/// Segmented tab track and raised active pill radii.
const SEGMENT_TRACK_RADIUS: f32 = 10.0;
const SEGMENT_PILL_RADIUS: f32 = 8.0;
/// Bordered list container radius.
const LIST_RADIUS: f32 = 12.0;
/// Gap between the full-screen page edge and the dialog card (`p-md`).
const PAGE_PADDING: f32 = 16.0;
/// Below this viewport width the toolbar drops its word labels so every
/// control still fits on one line.
const COMPACT_TOOLBAR_WIDTH: f32 = 1100.0;
/// Width of each line-number gutter in the diff view.
const GUTTER_WIDTH: f32 = 40.0;
/// Type steps between the shared 12/14/16/20 scale.
const TEXT_13: f32 = 13.0;
const TEXT_17: f32 = 17.0;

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
        let tab = self.active_workbench_tab();
        let compact = f32::from(window.viewport_size().width) < COMPACT_TOOLBAR_WIDTH;
        // macOS traffic lights sit at (20, 14) inside the 48px header; keep
        // the toolbar's first control clear of them just like the dashboard.
        let toolbar_left_pad = if cfg!(target_os = "macos") && !window.is_fullscreen() {
            px(84.0 - PAGE_PADDING)
        } else {
            px(PAGE_PADDING)
        };

        div()
            .debug_selector(|| "workbench".to_string())
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .p(px(PAGE_PADDING))
            .bg(theme.bg_app)
            // Painted first: the empty page padding around the card still
            // drags the window; the card above owns its own toolbar drag strip.
            .child(
                div()
                    .id("workbench-page-drag")
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .size_full()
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
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w_full()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .rounded(px(CARD_RADIUS))
                    .border_1()
                    .border_color(theme.divider)
                    .bg(theme.panel)
                    .shadow_lg()
                    .child(self.render_workbench_toolbar(&repo, tab, compact, toolbar_left_pad, cx))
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
                                WorkbenchTab::Branches => self.render_branches_panel(&repo, cx),
                                WorkbenchTab::PullRequests => self.render_pull_requests_panel(),
                            }),
                    ),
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

        // Left: back to the dashboard.
        let back = div()
            .id("workbench-back")
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(theme.divider)
            .bg(theme.panel)
            .cursor_pointer()
            .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
            .medium()
            .fg(theme.text_app)
            .hover(move |s| s.bg(theme.nav_active_bg))
            .tooltip(label_tooltip(theme, "Back to all repositories (Esc)"))
            .on_click(cx.listener(|this, _e, _w, cx| {
                this.workbench_prs_tab = false;
                this.select_section(NavSection::Overview, cx);
            }))
            .child(icon("arrow-left", IconSize::Xs, theme.text_meta))
            .child("All Repos")
            .child(
                div()
                    .ml(px(2.0))
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(theme.divider)
                    .bg(theme.bg_app)
                    .scaled_fam(FONT_MONO, 11.0, px(14.0), TextArea::Interface)
                    .fg(theme.text_meta)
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
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(theme.divider)
            .bg(theme.panel)
            .min_w(px(0.0))
            .when(!crumb_is_detached, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(theme.nav_active_bg))
                    .tooltip(move |_window, cx| {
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
            .child(icon("folder-git-2", IconSize::Sm, theme.text_meta))
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
                    .semibold()
                    .fg(theme.text_app)
                    .child(repo.name.clone()),
            )
            .child(
                div()
                    .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
                    .fg(theme.text_meta)
                    .child("/"),
            )
            .child(icon("git-branch", IconSize::Xs, theme.text_meta))
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .scaled_fam(FONT_MONO, TEXT_XS, px(18.0), TextArea::Interface)
                    .medium()
                    .fg(theme.text_body)
                    .child(repo.current_branch.clone()),
            )
            .child(icon("chevron-down", IconSize::Xs, theme.text_meta));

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
            .p(px(3.0))
            .rounded(px(SEGMENT_TRACK_RADIUS))
            .border_1()
            .border_color(theme.divider)
            .bg(theme.nav_active_bg)
            .flex_shrink_0()
            .child(self.render_workbench_tab(
                WorkbenchTab::Changes,
                "file-diff",
                "Changes",
                repo.uncommitted_files.len().to_string(),
                tab == WorkbenchTab::Changes,
                compact,
                cx,
            ))
            .child(self.render_workbench_tab(
                WorkbenchTab::Commits,
                "git-commit-horizontal",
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

        // Right: fetch / pull / push, terminal, overflow.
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
            .gap(px(4.0))
            .h(px(26.0))
            .px(px(8.0))
            .rounded(px(4.0))
            .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
            .medium()
            .fg(theme.text_app)
            .when(running == Some(RepoOp::Fetch), |d| {
                d.child(spinner(
                    format!("workbench-fetch-{}", repo.id),
                    "refresh-cw",
                    IconSize::Xs,
                    theme.text_meta,
                ))
                .when(!compact, |d| d.child("Fetching…"))
            })
            .when(running != Some(RepoOp::Fetch), |d| {
                d.child(icon("refresh-cw", IconSize::Xs, theme.text_meta))
                    .when(!compact, |d| d.child("Fetch"))
            });
        if can_fetch {
            fetch = fetch
                .cursor_pointer()
                .hover(move |s| s.bg(theme.nav_active_bg))
                .tooltip(label_tooltip(theme, "Fetch origin"))
                .on_click(cx.listener(|this, _e, _w, cx| this.fetch_selected(cx)));
        } else {
            fetch = fetch
                .opacity(if running == Some(RepoOp::Fetch) {
                    1.0
                } else {
                    0.55
                })
                .tooltip(label_tooltip(theme, "Fetch origin"));
        }

        let pull_color = if can_pull {
            theme.accent_text
        } else {
            theme.text_dim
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
            .gap(px(3.0))
            .h(px(26.0))
            .px(px(6.0))
            .rounded(px(4.0))
            .fg(pull_color)
            .when(running == Some(RepoOp::Pull), |d| {
                d.child(spinner(
                    format!("workbench-pull-{}", repo.id),
                    "refresh-cw",
                    IconSize::Xs,
                    theme.text_meta,
                ))
            })
            .when(running != Some(RepoOp::Pull), |d| {
                d.child(icon("arrow-down", IconSize::Xs, pull_color))
            })
            .child(
                div()
                    .scaled_fam(FONT_MONO, TEXT_XS, px(18.0), TextArea::Interface)
                    .medium()
                    .child(behind.to_string()),
            );
        if can_pull {
            pull = pull
                .cursor_pointer()
                .hover(move |s| s.bg(theme.nav_active_bg))
                .tooltip(move |_window, cx| {
                    cx.new(|_| crate::ui::TextTooltip::new(theme, pull_tip.clone()))
                        .into()
                })
                .on_click(cx.listener(|this, _e, _w, cx| this.pull_selected(cx)));
        } else {
            pull = pull.tooltip(move |_window, cx| {
                cx.new(|_| crate::ui::TextTooltip::new(theme, pull_tip.clone()))
                    .into()
            });
        }

        let push_color = if can_push {
            theme.text_app
        } else {
            theme.text_dim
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
            .gap(px(3.0))
            .h(px(26.0))
            .px(px(6.0))
            .rounded(px(4.0))
            .fg(push_color)
            .when(running == Some(RepoOp::Push), |d| {
                d.child(spinner(
                    format!("workbench-push-{}", repo.id),
                    "refresh-cw",
                    IconSize::Xs,
                    theme.text_meta,
                ))
            })
            .when(running != Some(RepoOp::Push), |d| {
                d.child(icon("arrow-up", IconSize::Xs, push_color))
            })
            .child(
                div()
                    .scaled_fam(FONT_MONO, TEXT_XS, px(18.0), TextArea::Interface)
                    .medium()
                    .child(ahead.to_string()),
            );
        if can_push {
            push = push
                .cursor_pointer()
                .hover(move |s| s.bg(theme.nav_active_bg))
                .tooltip(move |_window, cx| {
                    cx.new(|_| crate::ui::TextTooltip::new(theme, push_tip.clone()))
                        .into()
                })
                .on_click(cx.listener(|this, _e, _w, cx| this.push_selected(cx)));
        } else {
            push = push.tooltip(move |_window, cx| {
                cx.new(|_| crate::ui::TextTooltip::new(theme, push_tip.clone()))
                    .into()
            });
        }

        let terminal_path = repo.local_path.clone();
        let terminal =
            topbar_icon_button(&theme, "terminal", "workbench-terminal", "Open Terminal").on_click(
                cx.listener(move |this, _e, _w, cx| {
                    this.open_in_terminal(terminal_path.clone(), cx)
                }),
            );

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

        div()
            .debug_selector(|| "workbench-toolbar".to_string())
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .h(DESIGN_HEADER_HEIGHT)
            .flex_shrink_0()
            .pl(left_pad)
            .pr(px(PAGE_PADDING))
            .bg(theme.bg_app)
            .border_b_1()
            .border_color(theme.divider)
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .child(back)
                    .child(
                        div()
                            .w(px(1.0))
                            .h(px(16.0))
                            .flex_shrink_0()
                            .bg(theme.divider),
                    )
                    .child(crumb),
            )
            .child(nav)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .p(px(2.0))
                            .rounded(px(CONTROL_RADIUS))
                            .border_1()
                            .border_color(theme.divider)
                            .bg(theme.panel)
                            .child(fetch)
                            .child(div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(theme.divider))
                            .child(pull)
                            .child(push),
                    )
                    .child(terminal)
                    .child(more),
            )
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
        let theme = self.theme;
        div()
            .id(SharedString::from(format!("workbench-tab-{}", label)))
            .flex()
            .items_center()
            .gap(px(5.0))
            .h(px(26.0))
            .px(px(9.0))
            .rounded(px(SEGMENT_PILL_RADIUS))
            .border_1()
            .border_color(if active {
                theme.divider
            } else {
                alpha(theme.divider, 0.0)
            })
            .when(active, move |d| d.bg(theme.panel).shadow_sm())
            .when(!active, move |d| d.bg(alpha(theme.panel, 0.0)))
            .cursor_pointer()
            .whitespace_nowrap()
            .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
            .medium()
            .fg(if active {
                theme.text_app
            } else {
                theme.text_body
            })
            .when(!active, move |d| {
                d.hover(move |s| s.bg(alpha(theme.panel, 0.65)).fg(theme.text_app))
            })
            .on_click(cx.listener(move |this, _e, _w, cx| this.select_workbench_tab(tab, cx)))
            .child(icon(
                icon_name,
                IconSize::Xs,
                if active {
                    theme.text_app
                } else {
                    theme.text_meta
                },
            ))
            .when(!compact, |d| d.child(label))
            .child(
                div()
                    .scaled_fam(FONT_MONO, TEXT_XS, px(18.0), TextArea::Interface)
                    .fg(if active {
                        theme.text_body
                    } else {
                        theme.text_meta
                    })
                    .child(count),
            )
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
            .child(self.render_diff_panel(repo, cx))
    }

    /// Left column: the staged/unstaged file index over the commit composer.
    fn render_file_column(
        &mut self,
        repo: &Repository,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let total = repo.uncommitted_files.len();

        let mut list = div().flex().flex_col().gap(px(16.0)).w_full().p(px(16.0));
        if total == 0 {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .py(px(32.0))
                    .px(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(36.0))
                            .h(px(36.0))
                            .rounded(px(10.0))
                            .bg(alpha(theme.add_text, 0.10))
                            .child(icon("circle-check-big", IconSize::Md, theme.status_green)),
                    )
                    .child(
                        div()
                            .scaled_fam(FONT_SANS, TEXT_13, px(20.0), TextArea::Interface)
                            .medium()
                            .fg(theme.text_app)
                            .child("Working tree is clean"),
                    )
                    .child(
                        div()
                            .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
                            .fg(theme.text_meta)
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
            .w(px(CHANGES_COLUMN_WIDTH))
            .flex_shrink_0()
            .bg(theme.bg_app)
            .border_r_1()
            .border_color(theme.divider)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .id("workbench-file-list")
                    .overflow_y_scroll()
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
        let theme = self.theme;
        let files: Vec<ChangedFile> = repo
            .uncommitted_files
            .iter()
            .filter(|file| file.staged == staged)
            .cloned()
            .collect();
        let count = files.len();
        let all_staged = !repo.uncommitted_files.is_empty()
            && repo.uncommitted_files.iter().all(|file| file.staged);
        let title = if staged {
            format!("Staged ({count})")
        } else {
            format!("Unstaged ({count})")
        };
        // One control moves every file; it is shown on the group it would act on.
        let action = if staged {
            all_staged.then_some("unstage all")
        } else {
            (!all_staged).then_some("stage all")
        };
        let repo_id = repo.id.clone();

        let mut header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(2.0))
            .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
            .semibold()
            .fg(theme.text_body)
            .child(title.to_uppercase());
        if let Some(label) = action {
            header = header.child(
                div()
                    .id(SharedString::from(format!("workbench-stage-all-{staged}")))
                    .cursor_pointer()
                    .font_weight(crate::theme::W_REGULAR)
                    .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
                    .fg(theme.text_body)
                    .hover(move |s| s.fg(theme.text_app).underline())
                    .child(label)
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.toggle_all_staged(&repo_id, cx);
                    })),
            );
        }

        let mut section = div().flex().flex_col().gap(px(4.0)).w_full().child(header);
        if count == 0 {
            section = section.child(
                div()
                    .px(px(2.0))
                    .py(px(2.0))
                    .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
                    .fg(theme.text_meta)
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
        let selected = self.expanded_file.as_deref() == Some(file.path.as_str());
        let status_color = match file.status {
            FileChangeStatus::Modified => theme.accent,
            FileChangeStatus::Added => theme.status_green,
            FileChangeStatus::Deleted => theme.status_red,
            FileChangeStatus::Untracked => theme.text_body,
            FileChangeStatus::Conflicted => theme.status_amber,
        };
        let (_, name) = split_path(&file.path);

        let repo_id = repo.id.clone();
        let file_path = file.path.clone();
        let preview_repo = repo.id.clone();
        let preview_file = file.clone();
        let select_path = file.path.clone();
        let debug_path = file.path.clone();
        let row_id = file.path.clone();
        let tooltip_path = file.path.clone();

        div()
            .id(SharedString::from(format!("workbench-file-row-{}", row_id)))
            .debug_selector(move || format!("workbench-file-{debug_path}"))
            .flex()
            .items_center()
            .gap(px(6.0))
            .w_full()
            .min_h(px(34.0))
            .pl(px(2.0))
            .pr(px(8.0))
            .py(px(1.0))
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(if selected {
                theme.primary_bg
            } else {
                alpha(theme.divider, 0.0)
            })
            .bg(if selected {
                theme.panel
            } else {
                alpha(theme.panel, 0.0)
            })
            .when(!selected, move |d| {
                d.hover(move |s| s.bg(theme.panel).border_color(theme.divider))
            })
            .cursor_pointer()
            .tooltip(move |_window, cx| {
                cx.new(|_| crate::ui::TextTooltip::new(theme, tooltip_path.clone()))
                    .into()
            })
            .on_click(cx.listener(move |this, _e, _w, cx| {
                if this.expanded_file.as_deref() != Some(select_path.as_str()) {
                    this.expanded_file = Some(select_path.clone());
                    this.request_file_preview(preview_repo.clone(), &preview_file, cx);
                }
                cx.notify();
            }))
            .child(
                div()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            cx.stop_propagation();
                            this.toggle_file_stage(&repo_id, &file_path, cx);
                        }),
                    )
                    .child(
                        checkbox(&theme, file.staged)
                            .id(SharedString::from(format!("wb-stage-{}", file.path))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(16.0))
                    .h(px(16.0))
                    .flex_shrink_0()
                    .rounded(px(4.0))
                    .bg(alpha(status_color, 0.12))
                    .scaled_fam(FONT_MONO, TEXT_XS, px(16.0), TextArea::Interface)
                    .medium()
                    .fg(status_color)
                    .child(file_status_code(file.status)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .scaled_fam(FONT_MONO, TEXT_XS, px(18.0), TextArea::Interface)
                    .when(selected, |d| d.medium())
                    .fg(theme.text_app)
                    .child(name),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .scaled_fam(FONT_MONO, TEXT_XS, px(18.0), TextArea::Interface)
                    .child(
                        div()
                            .fg(theme.add_text)
                            .child(format!("+{}", file.additions)),
                    )
                    .child(
                        div()
                            .fg(theme.del_text)
                            .child(format!("-{}", file.deletions)),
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
        let staged = self.ticked_count(repo);
        let running = self.repo_op(&repo.id);
        let busy = running.is_some();
        let committing = matches!(running, Some(RepoOp::Commit) | Some(RepoOp::Amend));
        let message_ready = !self.composer().message.value.trim().is_empty();
        let amending = self.composer().amending;
        let can_commit = !busy && message_ready && (amending || staged > 0);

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
            "Commit".to_string()
        } else if staged == 1 {
            "Commit 1 staged file".to_string()
        } else {
            format!("Commit {staged} staged files")
        };

        let mut button = div()
            .id("workbench-commit")
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .w_full()
            .h(px(36.0))
            .rounded(px(CONTROL_RADIUS))
            .flex_shrink_0()
            .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
            .medium();
        if committing {
            button = button
                .bg(theme.primary_bg)
                .fg(theme.primary_text)
                .child(spinner(
                    format!("workbench-commit-{}", repo.id),
                    "refresh-cw",
                    IconSize::Xs,
                    theme.primary_text,
                ))
                .child(label);
        } else if can_commit {
            button = button
                .bg(theme.primary_bg)
                .fg(theme.primary_text)
                .cursor_pointer()
                .hover(move |s| s.bg(theme.primary_bg_hover))
                .on_click(cx.listener(|this, _e, _w, cx| this.commit_selected(cx)))
                .child(label);
        } else {
            button = button
                .bg(theme.disabled_bg)
                .fg(theme.disabled_text)
                .child(label);
        }

        let cancel_amend = div()
            .id("workbench-cancel-amend")
            .flex()
            .items_center()
            .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
            .medium()
            .fg(theme.text_meta)
            .cursor_pointer()
            .hover(move |s| s.fg(theme.status_red).underline())
            .child("Cancel")
            .on_click(cx.listener(|this, _e, _w, cx| this.cancel_amend(cx)));

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .flex_shrink_0()
            .p(px(16.0))
            .border_t_1()
            .border_color(theme.divider)
            .bg(theme.panel)
            .when(amending, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
                                .medium()
                                .fg(theme.accent_text)
                                .child("Amending the last commit"),
                        )
                        .child(cancel_amend),
                )
            })
            .child(div().w_full().child(self.text_field(
                FieldId::CommitMessage,
                "Commit summary",
                FieldVariant::Row,
                window,
                cx,
            )))
            .child(div().w_full().child(self.text_field(
                FieldId::CommitBody,
                "Optional description",
                FieldVariant::Row,
                window,
                cx,
            )))
            .child(button)
    }

    // ---- diff canvas -----------------------------------------------------

    fn render_diff_panel(&mut self, repo: &Repository, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let selected = self.expanded_file.as_deref().and_then(|path| {
            repo.uncommitted_files
                .iter()
                .find(|file| file.path == path)
                .cloned()
        });

        let Some(file) = selected else {
            return div()
                .debug_selector(|| "workbench-empty-canvas".to_string())
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .gap(px(10.0))
                .bg(theme.panel)
                .p(px(24.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(56.0))
                        .h(px(56.0))
                        .rounded(px(16.0))
                        .border_1()
                        .border_color(theme.divider)
                        .bg(theme.bg_app)
                        .child(icon("file-diff", IconSize::Xl, theme.text_dim)),
                )
                .child(
                    div()
                        .scaled_fam(FONT_SANS, TEXT_17, px(24.0), TextArea::Interface)
                        .medium()
                        .fg(theme.text_body)
                        .child("Select a file to view diff"),
                )
                .child(
                    div()
                        .scaled_fam(FONT_SANS, TEXT_13, px(20.0), TextArea::Interface)
                        .fg(theme.text_meta)
                        .child("Its patch appears here, line by line."),
                )
                .into_any_element();
        };

        let staged = file.staged;
        let full_path = crate::app::expand_home(&repo.local_path).join(&file.path);
        let editor_path = full_path.to_string_lossy().to_string();

        // Toolbar: path, copy, open in editor, line counts, stage toggle, menu.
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
            .gap(px(5.0))
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(theme.divider)
            .bg(theme.panel)
            .cursor_pointer()
            .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
            .medium()
            .fg(if staged {
                theme.accent_text
            } else {
                theme.text_body
            })
            .hover(move |s| s.bg(theme.nav_active_bg))
            .tooltip(label_tooltip(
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
                    theme.accent_text
                } else {
                    theme.text_meta
                },
            ))
            .child(if staged { "Staged" } else { "Stage" });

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

        let toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .h(px(DIFF_TOOLBAR_HEIGHT))
            .flex_shrink_0()
            .px(px(16.0))
            .bg(theme.bg_app)
            .border_b_1()
            .border_color(theme.divider)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .min_w(px(0.0))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .scaled_fam(FONT_MONO, TEXT_XS, px(18.0), TextArea::Interface)
                            .medium()
                            .fg(theme.text_app)
                            .child(file.path.clone()),
                    )
                    .child(copy)
                    .child(editor)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .ml(px(4.0))
                            .flex_shrink_0()
                            .scaled_fam(FONT_MONO, TEXT_XS, px(18.0), TextArea::Interface)
                            .medium()
                            .child(
                                div()
                                    .fg(theme.add_text)
                                    .child(format!("+{}", file.additions)),
                            )
                            .child(
                                div()
                                    .fg(theme.del_text)
                                    .child(format!("-{}", file.deletions)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .child(stage_chip)
                    .child(file_menu),
            );

        div()
            .debug_selector(|| "workbench-canvas".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(theme.panel)
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .id("workbench-diff-scroll")
                    .overflow_y_scroll()
                    .overflow_x_scroll()
                    .child(self.render_preview_body(repo, &file, &full_path)),
            )
            .into_any_element()
    }

    /// The patch body, from the on-demand preview when it has landed and from
    /// the scan's own preview otherwise. Image files get the picture itself.
    fn render_preview_body(
        &self,
        repo: &Repository,
        file: &ChangedFile,
        full_path: &std::path::Path,
    ) -> AnyElement {
        let theme = self.theme;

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
                        .border_color(theme.divider)
                        .bg(theme.bg_app)
                        .child(
                            gpui::img(full_path.to_path_buf())
                                .max_h(px(360.0))
                                .max_w(px(560.0))
                                .object_fit(gpui::ObjectFit::Contain),
                        ),
                )
                .child(
                    div()
                        .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
                        .fg(theme.text_meta)
                        .child("Image changes have no line diff."),
                )
                .into_any_element();
        }

        if let Some(preview) = self.file_preview(&repo.id, file) {
            if preview.error.is_some() {
                return preview_notice(&theme, "Preview unavailable.");
            }
            if preview.lines.is_empty() {
                return preview_notice(&theme, "No textual changes.");
            }
            let mut body = diff_lines(&theme, &preview.lines);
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
                    theme.text_meta,
                ))
                .child(
                    div()
                        .scaled_fam(FONT_SANS, TEXT_13, px(20.0), TextArea::Interface)
                        .fg(theme.text_meta)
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

        let mut body = diff_lines(&theme, &file.diff_preview);
        if file.preview_truncated {
            body = body.child(preview_truncated_notice(&theme));
        }
        body.into_any_element()
    }

    // ---- Commits / Branches / Pull Requests ------------------------------

    fn render_commits_panel(&mut self, repo: &Repository, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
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

        let mut list = div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(theme.divider)
            .rounded(px(LIST_RADIUS))
            .overflow_hidden()
            .bg(theme.panel);

        for (index, commit) in repo.recent_commits.iter().enumerate() {
            let short_sha: String = commit.sha.chars().take(7).collect();
            let menu_repo = repo.id.clone();
            let menu_short = commit.sha.clone();
            let menu_subject = commit.message.clone();
            let menu_body = commit.body.clone();
            let is_tip = index == 0 && repo.commit_is_local_only(commit);

            list = list.child(
                div()
                    .id(SharedString::from(format!(
                        "workbench-commit-{}",
                        commit.sha
                    )))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.0))
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .bg(theme.panel)
                    .when(index > 0, |d| d.border_t_1().border_color(theme.row_border))
                    .hover(move |s| s.bg(theme.row_hover_bg))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _w, cx| {
                            this.open_commit_menu(
                                &menu_repo,
                                &menu_short,
                                &menu_subject,
                                &menu_body,
                                is_tip,
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .items_center()
                            .gap(px(12.0))
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(CONTROL_RADIUS))
                                    .bg(theme.nav_active_bg)
                                    .scaled_fam(FONT_MONO, TEXT_XS, px(18.0), TextArea::Interface)
                                    .medium()
                                    .fg(theme.text_app)
                                    .child(short_sha),
                            )
                            .child(
                                div()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .scaled_fam(FONT_SANS, TEXT_SM, px(21.0), TextArea::Interface)
                                    .medium()
                                    .fg(theme.text_app)
                                    .child(commit.message.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
                            .fg(theme.text_meta)
                            .child(format!("{} · {}", commit.author, commit.relative_time)),
                    ),
            );
        }

        div()
            .debug_selector(|| "workbench-commits".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .id("workbench-commits-scroll")
            .overflow_y_scroll()
            .bg(theme.panel)
            .p(px(24.0))
            .child(panel_header(
                &theme,
                "Commit History",
                Some(format!("on {}", repo.current_branch)),
            ))
            .child(list)
            .into_any_element()
    }

    fn render_branches_panel(&mut self, repo: &Repository, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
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
            DetailsState::Ready if repo.branches.is_empty() => {
                return self
                    .render_workbench_notice("No local branches yet.", None, cx)
                    .into_any_element();
            }
            DetailsState::Ready => {}
        }

        let mut list = div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(theme.divider)
            .rounded(px(LIST_RADIUS))
            .overflow_hidden()
            .bg(theme.panel);

        for (index, branch) in repo.branches.iter().enumerate() {
            let display_name = branch
                .name
                .strip_prefix("remotes/")
                .map(str::to_string)
                .unwrap_or_else(|| branch.name.clone());
            let is_remote = branch.name.starts_with("remotes/");
            let (sync_text, sync_color) = branch_sync(&theme, branch);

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
                .justify_between()
                .gap(px(16.0))
                .w_full()
                .px(px(16.0))
                .py(px(12.0))
                .bg(theme.panel)
                .when(index > 0, |d| d.border_t_1().border_color(theme.row_border))
                .hover(move |s| s.bg(theme.row_hover_bg))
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
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .child(icon(
                            "git-branch",
                            IconSize::Sm,
                            if branch.is_current {
                                theme.accent_text
                            } else {
                                theme.text_meta
                            },
                        ))
                        .child(
                            div()
                                .min_w(px(0.0))
                                .truncate()
                                .scaled_fam(FONT_MONO, TEXT_13, px(20.0), TextArea::Interface)
                                .when(branch.is_current, |d| d.semibold())
                                .fg(if branch.is_current {
                                    theme.text_app
                                } else {
                                    theme.text_body
                                })
                                .child(display_name.clone()),
                        )
                        .when(branch.is_current, |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .whitespace_nowrap()
                                    .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
                                    .fg(theme.text_meta)
                                    .child("(checked out)"),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
                        .fg(sync_color)
                        .child(sync_text),
                );

            if !branch.is_current && !is_remote {
                let switch_repo = repo.id.clone();
                let switch_branch = branch.name.clone();
                let checkout_tip = format!("Check out {display_name}");
                row = row
                    .cursor_pointer()
                    .tooltip(move |_window, cx| {
                        cx.new(|_| crate::ui::TextTooltip::new(theme, checkout_tip.clone()))
                            .into()
                    })
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.switch_branch(&switch_repo, &switch_branch, cx);
                    }));
            }
            list = list.child(row);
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
            .bg(theme.panel)
            .p(px(24.0))
            .child(panel_header(
                &theme,
                &format!("Local & Remote Branches ({})", repo.branches.len()),
                None,
            ))
            .child(list)
            .into_any_element()
    }

    /// Pull requests have no data source in Vantage yet: the tab is an honest
    /// empty state rather than invented rows.
    fn render_pull_requests_panel(&self) -> AnyElement {
        let theme = self.theme;
        div()
            .debug_selector(|| "workbench-prs".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .min_h(px(0.0))
            .gap(px(10.0))
            .bg(theme.panel)
            .p(px(32.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(56.0))
                    .h(px(56.0))
                    .rounded(px(16.0))
                    .border_1()
                    .border_color(theme.divider)
                    .bg(theme.bg_app)
                    .child(icon("git-pull-request", IconSize::Xl, theme.text_dim)),
            )
            .child(
                div()
                    .scaled_fam(FONT_SANS, TEXT_17, px(24.0), TextArea::Interface)
                    .medium()
                    .fg(theme.text_app)
                    .child("Pull requests aren't available"),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .text_center()
                    .scaled_fam(FONT_SANS, TEXT_13, px(20.0), TextArea::Interface)
                    .fg(theme.text_meta)
                    .child(
                        "Vantage doesn't connect to a hosting provider yet, so this repository has no pull requests to list.",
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
        let theme = self.theme;
        let title = title.into();
        let mut notice = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .bg(theme.panel)
            .px(px(32.0))
            .py(px(48.0));

        if let Some(error) = error {
            notice = notice
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(48.0))
                        .h(px(48.0))
                        .rounded(px(LIST_RADIUS))
                        .border_1()
                        .border_color(theme.error_border)
                        .bg(theme.error_bg)
                        .child(icon("alert-triangle", IconSize::Md, theme.error_text)),
                )
                .child(
                    div()
                        .text_center()
                        .scaled_fam(FONT_SANS, TEXT_BASE, px(24.0), TextArea::Interface)
                        .medium()
                        .fg(theme.text_app)
                        .child(title),
                )
                .child(
                    div()
                        .max_w(px(420.0))
                        .text_center()
                        .scaled_fam(FONT_SANS, TEXT_13, px(20.0), TextArea::Interface)
                        .fg(theme.text_meta)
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
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(theme.divider)
                        .bg(theme.panel)
                        .cursor_pointer()
                        .hover(move |s| s.bg(theme.nav_active_bg))
                        .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
                        .medium()
                        .fg(theme.text_app)
                        .on_click(cx.listener(|this, _e, _w, cx| this.retry_details(cx)))
                        .child(icon("refresh-cw", IconSize::Xs, theme.text_meta))
                        .child("Retry"),
                );
        } else {
            notice = notice.child(
                div()
                    .text_center()
                    .scaled_fam(FONT_SANS, TEXT_BASE, px(24.0), TextArea::Interface)
                    .medium()
                    .fg(theme.text_body)
                    .child(title),
            );
        }
        notice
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
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(28.0))
        .h(px(28.0))
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(theme.divider)
        .bg(theme.panel)
        .cursor_pointer()
        .hover(move |s| s.bg(theme.nav_active_bg))
        .tooltip(label_tooltip(theme, label))
        .child(icon(name, IconSize::Sm, theme.text_body))
}

/// Compact, borderless icon button used in the diff toolbar.
fn toolbar_icon_button(
    theme: &Theme,
    name: &'static str,
    id: &'static str,
    label: &'static str,
) -> Stateful<Div> {
    let theme = *theme;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(CONTROL_RADIUS))
        .cursor_pointer()
        .hover(move |s| s.bg(theme.nav_active_bg))
        .tooltip(label_tooltip(theme, label))
        .child(icon(name, IconSize::Sm, theme.text_meta))
}

/// Panel heading: a 20 px semibold title with an optional quiet subtitle.
fn panel_header(theme: &Theme, title: &str, subtitle: Option<String>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .pb(px(16.0))
        .child(
            div()
                .scaled_fam(FONT_SANS, TEXT_LG, px(26.0), TextArea::Interface)
                .semibold()
                .fg(theme.text_app)
                .child(title.to_string()),
        )
        .when_some(subtitle, |d, subtitle| {
            d.child(
                div()
                    .scaled_fam(FONT_SANS, TEXT_13, px(20.0), TextArea::Interface)
                    .fg(theme.text_meta)
                    .child(subtitle),
            )
        })
}

/// One child row of the diff canvas.
fn preview_notice(theme: &Theme, message: &str) -> AnyElement {
    div()
        .px(px(16.0))
        .py(px(12.0))
        .scaled_fam(FONT_SANS, TEXT_13, px(20.0), TextArea::Interface)
        .fg(theme.text_meta)
        .child(message.to_string())
        .into_any_element()
}

fn preview_truncated_notice(theme: &Theme) -> Div {
    div()
        .px(px(16.0))
        .py(px(8.0))
        .border_t_1()
        .border_color(theme.divider)
        .bg(theme.bg_app)
        .scaled_fam(FONT_SANS, TEXT_XS, px(18.0), TextArea::Interface)
        .fg(theme.text_meta)
        .child("Preview stops here — open the file for the rest.")
}

/// Unified diff body: hunk headers plus lines with dual gutters.
fn diff_lines(theme: &Theme, lines: &[PreviewLine]) -> Div {
    let mut body = div().flex().flex_col().w_full().min_w(px(0.0)).scaled_fam(
        FONT_MONO,
        TEXT_13,
        px(20.0),
        TextArea::Code,
    );
    for line in lines {
        body = body.child(diff_line(theme, line));
    }
    body
}

fn diff_line(theme: &Theme, line: &PreviewLine) -> Div {
    if line.kind == PreviewKind::Hunk {
        return div()
            .flex()
            .items_center()
            .w_full()
            .min_h(px(30.0))
            .px(px(16.0))
            .py(px(6.0))
            .bg(theme.nav_active_bg)
            .border_b_1()
            .border_color(theme.divider)
            .whitespace_nowrap()
            .child(
                div()
                    .flex_1()
                    .scaled_fam(FONT_MONO, TEXT_XS, px(18.0), TextArea::Code)
                    .medium()
                    .fg(theme.text_body)
                    .child(line.text.clone()),
            );
    }

    let (background, foreground, sign) = match line.kind {
        PreviewKind::Added => (Some(alpha(theme.diff_add, 0.10)), theme.diff_add, "+"),
        PreviewKind::Removed => (Some(alpha(theme.diff_del, 0.10)), theme.diff_del, "-"),
        _ => (None, theme.text_body, " "),
    };
    let row_height = f32::from(scaled_px(22.0, TextArea::Code));

    let mut row = div()
        .flex()
        .items_center()
        .w_full()
        .h(px(row_height))
        .whitespace_nowrap()
        .when_some(background, |d, background| d.bg(background));
    row = row
        .child(diff_gutter(theme, line.old_line, row_height))
        .child(diff_gutter(theme, line.new_line, row_height))
        .child(
            div()
                .w(px(16.0))
                .flex_shrink_0()
                .text_center()
                .fg(foreground)
                .child(sign),
        )
        .child(
            div()
                .flex_1()
                .pl(px(2.0))
                .pr(px(16.0))
                .fg(foreground)
                .child(line.text.clone()),
        );
    row
}

fn diff_gutter(theme: &Theme, number: Option<u32>, row_height: f32) -> Div {
    div()
        .flex()
        .items_center()
        .justify_end()
        .w(px(GUTTER_WIDTH))
        .h(px(row_height))
        .flex_shrink_0()
        .px(px(6.0))
        .bg(alpha(theme.bg_app, 0.65))
        .border_r_1()
        .border_color(alpha(theme.divider, 0.8))
        .scaled_fam(FONT_MONO, TEXT_XS, px(16.0), TextArea::Code)
        .fg(theme.diff_meta)
        .child(number.map(|n| n.to_string()).unwrap_or_default())
}

/// The right-hand sync label for one branch row: arrow counts against the
/// upstream when git reported them, "Synced" when there is nothing to move.
fn branch_sync(theme: &Theme, branch: &BranchInfo) -> (String, Rgba) {
    match (branch.upstream.as_deref(), branch.ahead, branch.behind) {
        (Some(upstream), Some(0), Some(0)) => (format!("Synced · {upstream}"), theme.accent_text),
        (Some(upstream), Some(ahead), Some(behind)) => (
            format!("↑ {ahead} ↓ {behind} · {upstream}"),
            theme.text_body,
        ),
        (Some(upstream), _, _) => (format!("{upstream} · unavailable"), theme.text_meta),
        (None, _, _) => ("No upstream".to_string(), theme.text_meta),
    }
}

fn split_path(path: &str) -> (String, String) {
    match path.rsplit_once('/') {
        Some((directory, name)) => (directory.to_string(), name.to_string()),
        None => (String::new(), path.to_string()),
    }
}
