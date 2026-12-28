//! Right repository detail pane — half of the content area, changes / branches / commits.

use gpui::{deferred, div, prelude::*, px, Context, Div, IntoElement, Styled, Window};

use crate::app::{BranchPromptKind, DetailsState, InspectorTab, RepoOp, VantageApp};
use crate::theme::Theme;
use crate::ui::DelayedTooltip;
use crate::ui::{
    accent_button, accent_button_with, checkbox, disabled_button, label_tooltip, secondary_button,
    secondary_button_with, spinner, Txt, HIT_TARGET_MIN,
};
use crate::ui::{icon, IconSize};

/// The commit bar belongs to the Changes tab. A clean tree normally hides it,
/// but amend must stay reachable because it can rewrite the message alone.
fn shows_commit_bar(tab: InspectorTab, amending: bool, changed_files: usize) -> bool {
    tab == InspectorTab::Changes && (amending || changed_files > 0)
}

impl VantageApp {
    pub fn render_inspector(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.settings.right_panel_open {
            return None;
        }
        let layout = self.dashboard_layout(window);
        let Some(repo) = self.selected_repo().cloned() else {
            return Some(self.render_empty_detail_panel(layout.inspector_width, cx));
        };
        let tab = self.inspector_tab;
        let expanded = self.expanded_file.clone();
        let theme = self.theme;

        let panel = div()
            .debug_selector(|| "repository-detail".to_string())
            .id("repository-detail")
            .flex()
            .flex_col()
            .w(px(layout.inspector_width))
            .min_w(px(crate::layout::INSPECTOR_MIN_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(theme.panel)
            .border_l_1()
            .border_color(theme.divider)
            .child(self.render_inspector_header(&repo, layout.compact_inspector(), cx))
            .child(self.render_inspector_tabs(&repo, cx))
            .when_some(self.render_detached_banner(&repo, cx), |panel, banner| {
                panel.child(banner)
            })
            .when_some(self.render_operation_banner(&repo, cx), |panel, banner| {
                panel.child(div().px(px(16.0)).pt(px(12.0)).child(banner))
            })
            .child({
                // A commit view owns its own scrolling: the file list and the
                // diff each scroll, the tab around them does not.
                let detail_open = tab == InspectorTab::Commits
                    && self
                        .commit_view
                        .as_ref()
                        .is_some_and(|view| view.repo_id == repo.id);
                let content = match tab {
                    InspectorTab::Changes => self
                        .render_changes_tab(&repo, expanded.as_deref(), cx)
                        .into_any_element(),
                    InspectorTab::Branches => {
                        self.render_branches_tab(&repo, cx).into_any_element()
                    }
                    InspectorTab::Commits => self
                        .render_commits_tab(&repo, window, cx)
                        .into_any_element(),
                };
                let body = div().flex_1().min_h(px(0.0)).id("inspector-body");
                if detail_open {
                    body.p(px(12.0)).child(content)
                } else {
                    body.overflow_y_scroll()
                        .px(px(24.0))
                        .py(px(16.0))
                        .child(content)
                }
            })
            // Pinned to the bottom of the pane, so a long file list never
            // scrolls the commit controls away. The undo strip sits directly
            // above them, while the commit it offers is still local.
            .when(
                tab == InspectorTab::Changes && self.undo_candidate(&repo).is_some(),
                |panel| panel.child(self.render_undo_strip(&repo, cx)),
            )
            .when(
                shows_commit_bar(tab, self.composer().amending, repo.uncommitted_files.len()),
                |panel| panel.child(self.render_commit_bar(&repo, window, cx)),
            );

        Some(panel.into_any_element())
    }

    fn render_empty_detail_panel(&self, width: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme;
        div()
            .id("repository-detail-empty")
            .flex()
            .flex_col()
            .w(px(width))
            .min_w(px(crate::layout::INSPECTOR_MIN_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(theme.panel)
            .border_l_1()
            .border_color(theme.divider)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(20.0))
                    .py(px(16.0))
                    .border_b_1()
                    .border_color(theme.divider)
                    .child(
                        div()
                            .display_sm()
                            .semibold()
                            .fg(theme.text_app)
                            .child("Repository Details"),
                    )
                    .child(
                        crate::ui::icon_button(
                            &theme,
                            "x",
                            "close-right-panel",
                            "Close details panel",
                        )
                        .on_click(cx.listener(|this, _e, _w, cx| this.close_right_panel(cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .flex_1()
                    .gap(px(6.0))
                    .child(icon("panel-right", IconSize::Xl, theme.text_dim))
                    .child(
                        div()
                            .sm()
                            .medium()
                            .fg(theme.text_body)
                            .child("Select a repository"),
                    )
                    .child(
                        div()
                            .xs()
                            .fg(theme.label_muted)
                            .child("Its changes, branches and commits will appear here."),
                    ),
            )
            .into_any_element()
    }

    fn render_inspector_header(
        &self,
        repo: &crate::model::Repository,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;

        // The group selector is repository metadata, so it belongs beside the
        // name rather than in the tab row below.
        let title = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .flex_shrink_1()
                    .min_w(px(0.0))
                    .display_lg()
                    .font_weight(crate::theme::W_MEDIUM)
                    .fg(theme.text_app)
                    .truncate()
                    .child(repo.name.clone()),
            )
            .child(self.render_group_dropdown(repo, self.group_menu_open, cx));

        // The branch is the only metadata under the name now that the full
        // path lives in the repository list and its tooltip.
        let branch_tip = repo.current_branch.clone();
        let branch = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .flex_shrink_1()
            .min_w(px(0.0))
            .child(icon("git-branch", IconSize::Xxs, theme.text_dim))
            .child(
                div()
                    .id("inspector-branch")
                    .min_w(px(0.0))
                    .text_size(crate::theme::scaled_px(
                        10.0,
                        crate::theme::TextArea::Interface,
                    ))
                    .line_height(px(14.0))
                    .font_family(crate::theme::FONT_MONO)
                    .fg(theme.label_muted)
                    .truncate()
                    .app_tooltip(move |_window, cx| {
                        cx.new(|_| crate::ui::TextTooltip::new(theme, branch_tip.clone()))
                            .into()
                    })
                    .child(repo.current_branch.clone()),
            );

        let meta = div()
            .debug_selector(|| "inspector-meta".to_string())
            .flex()
            .items_center()
            .gap(px(8.0))
            .w_full()
            .min_w(px(0.0))
            .xs()
            .fg(theme.label_muted)
            .child(branch);

        let menu = div()
            .debug_selector(|| "repo-menu".to_string())
            .id("repo-menu")
            .flex()
            .items_center()
            .justify_center()
            .w(px(30.0))
            .h(px(30.0))
            .flex_shrink_0()
            .rounded(px(8.0))
            .cursor_pointer()
            .hover(move |s| s.bg(theme.nav_hover_bg))
            .child(icon("more-horizontal", IconSize::Sm, theme.icon_idle))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener({
                    let menu_repo = repo.id.clone();
                    let menu_name = repo.name.clone();
                    let uncommitted = repo.uncommitted_files.len();
                    let stashes = repo.stash_count;
                    move |this, event: &gpui::MouseDownEvent, _w, cx| {
                        this.open_inspector_repo_menu(
                            &menu_repo,
                            &menu_name,
                            uncommitted,
                            stashes,
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                            cx,
                        );
                    }
                }),
            );

        // Closing the pane is a labelled row in the overflow menu; the header
        // itself no longer carries a bare ×.
        let actions = self.render_action_buttons(repo, compact, cx);

        let header = div()
            .debug_selector(|| "inspector-header".to_string())
            .flex()
            .flex_col()
            .px(px(16.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(theme.divider);

        if compact {
            // Two rows: identity and its group above (with the menu in the
            // corner), branch and compact git actions below. Nothing can paint
            // under the action buttons because they own their own column.
            return header
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .w_full()
                        .min_w(px(0.0))
                        .child(title)
                        .child(menu),
                )
                .child(
                    div()
                        .debug_selector(|| "inspector-actions".to_string())
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .w_full()
                        .min_w(px(0.0))
                        .child(meta.flex_1())
                        .child(actions),
                );
        }

        header
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(title)
                    .child(div().mt(px(4.0)).w_full().min_w(px(0.0)).child(meta)),
            )
            .child(
                div()
                    .debug_selector(|| "inspector-actions".to_string())
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .flex_shrink_0()
                    .child(menu)
                    .child(actions),
            )
    }

    fn render_group_dropdown(
        &self,
        repo: &crate::model::Repository,
        menu_open: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let repo_id = repo.id.clone();
        let current = repo.workspace.clone();
        let options = crate::app::group_choices_including(&self.groups, &current);

        let mut wrapper = div()
            .relative()
            .flex()
            .items_center()
            .flex_shrink_0()
            .child(
                div()
                    .id("group-dropdown")
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .h(px(HIT_TARGET_MIN))
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .xs()
                    .fg(theme.text_meta)
                    .whitespace_nowrap()
                    .hover(move |s| s.bg(theme.nav_hover_bg).fg(theme.text_soft))
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        this.group_menu_open = !this.group_menu_open;
                        cx.notify();
                    }))
                    .child(current.clone())
                    .child(icon("chevron-down", IconSize::Xs, theme.label_muted)),
            );

        if menu_open {
            let mut menu = div()
                .absolute()
                .top(px(HIT_TARGET_MIN + 2.0))
                .right(px(0.0))
                .min_w(px(160.0))
                .flex()
                .flex_col()
                .p(px(4.0))
                .bg(theme.panel)
                .border_1()
                .border_color(theme.divider)
                .rounded(px(8.0))
                .shadow_lg();
            for group in options {
                let group_id = repo_id.clone();
                let group_name = group.clone();
                let selected = group == current;
                menu = menu.child(
                    div()
                        .id(gpui::SharedString::from(format!("group-option-{}", group)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .px(px(8.0))
                        .py(px(8.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .xs()
                        .medium()
                        .fg(theme.text_soft)
                        .when(selected, |d| d.bg(theme.nav_active_bg))
                        .hover(move |s| s.bg(theme.row_hover_bg))
                        .on_click(cx.listener(move |this, _e, _w, cx| {
                            this.group_menu_open = false;
                            this.move_repo_group(&group_id, group_name.clone(), cx);
                        }))
                        .child(group.clone())
                        .when(selected, |d| {
                            d.child(icon("check", IconSize::Xs, theme.accent))
                        }),
                );
            }
            // Deferred so the menu paints above the body and its hitboxes win
            // over the controls it overlaps.
            wrapper = wrapper.child(deferred(menu));
        }

        wrapper
    }

    fn render_inspector_tabs(
        &self,
        repo: &crate::model::Repository,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let details_state = self.details_state(&repo.id);
        let details_label = |name: &str, count: usize| match details_state {
            DetailsState::Loading => format!("{name} (…)"),
            DetailsState::Error => format!("{name} (!)"),
            DetailsState::Ready => format!("{name} ({count})"),
        };
        let tabs = [
            (
                InspectorTab::Changes,
                format!("Changes ({})", repo.uncommitted_files.len()),
            ),
            (
                InspectorTab::Commits,
                details_label("Commits", repo.recent_commits.len()),
            ),
            (
                InspectorTab::Branches,
                details_label("Branches", repo.branches.len()),
            ),
        ];

        let mut tab_row = div().flex().items_center().gap(px(24.0)).min_w(px(0.0));
        for (tab, label) in tabs {
            let active = self.inspector_tab == tab;
            tab_row = tab_row.child(
                crate::ui::tab(&theme, label, active, ("inspector-tab", tab as u8 as usize))
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.inspector_tab = tab;
                        cx.notify();
                    })),
            );
        }

        // The tab row holds only tabs; the group selector moved up beside the
        // repository name, where it reads as repository metadata.
        div()
            .flex()
            .items_center()
            .gap(px(16.0))
            .px(px(24.0))
            .pt(px(12.0))
            .border_b_1()
            .border_color(theme.divider)
            .child(tab_row)
    }

    /// The clean-tree state: a calm status line, the actions worth taking next,
    /// and just enough repository context to orient without turning the mostly
    /// empty pane into a dashboard.
    fn render_clean_launchpad(
        &self,
        repo: &crate::model::Repository,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme;
        let editor_path = repo.local_path.clone();
        let terminal_path = repo.local_path.clone();

        let mut quick_actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(
                secondary_button(&theme, "Open in Editor", Some("folder-git-2"))
                    .id("clean-open-editor")
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.open_in_editor(editor_path.clone(), cx);
                    })),
            )
            .child(
                secondary_button(&theme, "Open in Terminal", Some("chevron-right"))
                    .id("clean-open-terminal")
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.open_in_terminal(terminal_path.clone(), cx);
                    })),
            );
        if !repo.is_detached {
            let branch_repo = repo.id.clone();
            let branch_base = repo.current_branch.clone();
            quick_actions = quick_actions.child(
                secondary_button(&theme, "New Branch", Some("plus"))
                    .id("clean-new-branch")
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.start_branch_prompt(
                            &branch_repo,
                            BranchPromptKind::Create {
                                base: branch_base.clone(),
                            },
                            cx,
                        );
                    })),
            );
        }
        if repo.has_remote {
            let remote_repo = repo.id.clone();
            quick_actions = quick_actions.child(
                secondary_button(&theme, "Open on Remote", Some("external-link"))
                    .id("clean-open-remote")
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.open_repo_remote(&remote_repo, cx);
                    })),
            );
        }

        let mut context = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .w_full()
            .min_w(px(0.0))
            .border_t_1()
            .border_color(theme.divider)
            .pt(px(12.0));

        if let Some(commit) = repo.recent_commits.first() {
            context = context.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .w_full()
                    .min_w(px(0.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .mono_xs()
                                    .flex_shrink_0()
                                    .fg(theme.text_body)
                                    .child(commit.sha.clone()),
                            )
                            .child(
                                div()
                                    .xs()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .fg(theme.text_soft)
                                    .child(commit.message.clone()),
                            ),
                    )
                    .child(
                        div()
                            .xs()
                            .truncate()
                            .fg(theme.label_muted)
                            .child(format!("{} · {}", commit.author, commit.relative_time)),
                    ),
            );
        }

        if let Some(sync) = sync_summary(repo) {
            context = context.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w(px(0.0))
                    .child(icon("git-branch", IconSize::Xxs, theme.text_dim))
                    .child(div().xs().truncate().fg(theme.text_meta).child(sync)),
            );
        }

        if repo.stash_count > 0 {
            context = context.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon("layers", IconSize::Xxs, theme.text_dim))
                    .child(
                        div()
                            .xs()
                            .fg(theme.text_meta)
                            .child(match repo.stash_count {
                                1 => "1 stash".to_string(),
                                count => format!("{count} stashes"),
                            }),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .w_full()
            .min_w(px(0.0))
            .py(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon("circle-check-big", IconSize::Sm, theme.status_green))
                    .child(
                        div()
                            .xs()
                            .fg(theme.text_meta)
                            .child("Working tree is clean on"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(theme.nav_active_bg)
                            .mono_xs()
                            .fg(theme.text_body)
                            .child(repo.current_branch.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(div().xs().fg(theme.label_muted).child("Quick actions"))
                    .child(quick_actions),
            )
            .child(context)
            .child(self.render_repo_extras(repo, cx))
    }

    /// Submodule entries and Git LFS status for the selected repository.
    fn render_repo_extras(&self, repo: &crate::model::Repository, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let mut extras = div().flex().flex_col().gap(px(8.0)).w_full();

        if !repo.submodules.is_empty() {
            let repo_id = repo.id.clone();
            let mut card = div()
                .debug_selector(|| "submodule-summary".to_string())
                .flex()
                .flex_col()
                .gap(px(6.0))
                .w_full()
                .p(px(10.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.divider)
                .bg(theme.panel)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .xs()
                                .medium()
                                .fg(theme.text_soft)
                                .child(format!("Submodules ({})", repo.submodules.len())),
                        )
                        .child(
                            secondary_button(&theme, "Update submodules", Some("refresh-cw"))
                                .id("update-submodules")
                                .on_click(cx.listener(move |this, _e, _w, cx| {
                                    this.update_submodules(&repo_id, cx);
                                })),
                        ),
                );
            for entry in &repo.submodules {
                let short: String = entry.sha.chars().take(7).collect();
                let state_color = if entry.conflicted {
                    theme.status_red
                } else if !entry.initialized || entry.modified {
                    theme.status_amber
                } else {
                    theme.label_muted
                };
                let mut line = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .xs()
                                    .medium()
                                    .fg(theme.text_body)
                                    .truncate()
                                    .child(entry.path.clone()),
                            )
                            .child(div().xs().fg(state_color).child(format!(
                                "{} · {}",
                                entry.state_label(),
                                short
                            ))),
                    );
                if let Some(url) = &entry.url {
                    line = line.child(
                        div()
                            .xs()
                            .flex_shrink_1()
                            .min_w(px(0.0))
                            .max_w(px(180.0))
                            .truncate()
                            .fg(theme.label_muted)
                            .child(url.clone()),
                    );
                }
                card = card.child(line);
            }
            extras = extras.child(card);
        }

        if repo.uses_lfs {
            let repo_id = repo.id.clone();
            let info = repo.lfs.as_ref();
            let needs_init = info.is_some_and(|info| info.needs_initialization());
            let message = match info {
                Some(info) if info.missing_tool() => {
                    "Git LFS is not installed, so LFS files cannot be checked out or pushed."
                        .to_string()
                }
                Some(info) if !info.initialized => format!(
                    "Git LFS is available ({} tracked) but is not initialized for this repository.",
                    info.tracked_files.len()
                ),
                Some(info) => format!(
                    "Git LFS is initialized ({} tracked).",
                    info.tracked_files.len()
                ),
                None => "This repository uses Git LFS.".to_string(),
            };
            let mut card = div()
                .debug_selector(|| "lfs-summary".to_string())
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .w_full()
                .p(px(10.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.divider)
                .bg(theme.panel)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w(px(0.0))
                        .child(div().xs().medium().fg(theme.text_soft).child("Git LFS"))
                        .child(div().xs().fg(theme.label_muted).child(message)),
                );
            if needs_init {
                card = card.child(
                    secondary_button(&theme, "Initialize LFS", Some("download"))
                        .id("initialize-lfs")
                        .on_click(cx.listener(move |this, _e, _w, cx| {
                            this.initialize_lfs_for_repo(&repo_id, cx);
                        })),
                );
            }
            extras = extras.child(card);
        }

        extras
    }

    fn render_changes_tab(
        &self,
        repo: &crate::model::Repository,
        expanded: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;

        if repo.uncommitted_files.is_empty() {
            return self.render_clean_launchpad(repo, cx);
        }

        // One control for the whole list: ticked means every file is staged, so
        // a click either fills or clears the index in a single git call.
        let staged_count = self.ticked_count(repo);
        let total = repo.uncommitted_files.len();
        let all_staged = staged_count == total;
        let select_label = if all_staged {
            format!("All {total} staged")
        } else if staged_count == 0 {
            format!("Select all {total} files")
        } else {
            format!("{staged_count} of {total} staged")
        };
        let all_repo_id = repo.id.clone();

        let mut list = div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(theme.divider)
            .rounded(px(8.0))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .w_full()
                    .px(px(14.0))
                    .py(px(4.0))
                    .bg(theme.table_head_bg)
                    .border_b_1()
                    .border_color(theme.row_border)
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener({
                            let menu_repo = repo.id.clone();
                            let menu_name = repo.name.clone();
                            let uncommitted = repo.uncommitted_files.len();
                            let stashes = repo.stash_count;
                            move |this, event: &gpui::MouseDownEvent, _w, cx| {
                                this.open_repo_menu(
                                    &menu_repo,
                                    &menu_name,
                                    uncommitted,
                                    stashes,
                                    true,
                                    f32::from(event.position.x),
                                    f32::from(event.position.y),
                                    cx,
                                );
                            }
                        }),
                    )
                    .child(
                        checkbox(&theme, all_staged)
                            .id("stage-all")
                            .on_click(cx.listener(move |this, _e, _w, cx| {
                                this.toggle_all_staged(&all_repo_id, cx);
                            })),
                    )
                    .child(
                        div().flex_1().min_w(px(0.0)).child(
                            div()
                                .xs()
                                .medium()
                                .fg(theme.text_soft)
                                .whitespace_nowrap()
                                .child(select_label),
                        ),
                    )
                    .when(self.composer().amending, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .xs()
                                        .medium()
                                        .fg(theme.accent_text)
                                        .whitespace_nowrap()
                                        .child("Amending the last commit"),
                                )
                                .child(
                                    div()
                                        .id("cancel-amend")
                                        .flex()
                                        .items_center()
                                        .h(px(HIT_TARGET_MIN))
                                        .px(px(8.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .xs()
                                        .medium()
                                        .fg(theme.text_meta)
                                        .when(crate::theme::link_underlines(), |d| d.underline())
                                        .hover(move |s| s.fg(theme.status_red).underline())
                                        .child("Cancel")
                                        .on_click(cx.listener(|this, _e, _w, cx| {
                                            this.cancel_amend(cx);
                                        })),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("changes-menu")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(HIT_TARGET_MIN))
                            .h(px(HIT_TARGET_MIN))
                            .rounded(px(5.0))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.nav_hover_bg))
                            .app_tooltip(label_tooltip(theme, "Changes actions"))
                            .child(icon("more-horizontal", IconSize::Sm, theme.label_muted))
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener({
                                    let menu_repo = repo.id.clone();
                                    let menu_name = repo.name.clone();
                                    let uncommitted = repo.uncommitted_files.len();
                                    let stashes = repo.stash_count;
                                    move |this, event: &gpui::MouseDownEvent, _w, cx| {
                                        this.open_repo_menu(
                                            &menu_repo,
                                            &menu_name,
                                            uncommitted,
                                            stashes,
                                            true,
                                            f32::from(event.position.x),
                                            f32::from(event.position.y),
                                            cx,
                                        );
                                    }
                                }),
                            ),
                    ),
            );

        for (index, file) in repo.uncommitted_files.iter().enumerate() {
            let status_color = match file.status {
                crate::model::FileChangeStatus::Modified => theme.status_amber,
                crate::model::FileChangeStatus::Added => theme.add_text,
                crate::model::FileChangeStatus::Deleted => theme.del_text,
                crate::model::FileChangeStatus::Untracked => theme.nav_idle_text,
                crate::model::FileChangeStatus::Conflicted => theme.del_text,
            };
            let is_expanded = expanded == Some(file.path.as_str());
            let repo_id = repo.id.clone();
            let file_path = file.path.clone();
            let preview_repo_id = repo.id.clone();
            let preview_file = file.clone();

            let mut row = div()
                .flex()
                .flex_col()
                .w_full()
                .bg(theme.panel)
                .when(index > 0, |d| d.border_t_1().border_color(theme.row_border))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .px(px(14.0))
                        .py(px(4.0))
                        .xs()
                        .hover(move |s| s.bg(theme.row_hover_bg))
                        .on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener({
                                let menu_repo = repo.id.clone();
                                let menu_path = file.path.clone();
                                move |this, event: &gpui::MouseDownEvent, _w, cx| {
                                    this.open_file_menu(
                                        &menu_repo,
                                        &menu_path,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                        cx,
                                    );
                                }
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .min_w(px(0.0))
                                .child(
                                    checkbox(&theme, file.staged)
                                        .id(gpui::SharedString::from(format!(
                                            "stage-{}",
                                            file.path
                                        )))
                                        .app_tooltip(label_tooltip(
                                            theme,
                                            if file.staged {
                                                "Unstage file"
                                            } else {
                                                "Stage file"
                                            },
                                        ))
                                        .on_click(cx.listener(move |this, _e, _w, cx| {
                                            this.toggle_file_stage(&repo_id, &file_path, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .w(px(16.0))
                                        .flex_shrink_0()
                                        .text_center()
                                        .mono_xs()
                                        .semibold()
                                        .fg(status_color)
                                        .child(crate::model::file_status_code(file.status)),
                                )
                                .child({
                                    let path = file.path.clone();
                                    // File name first (what you look for), its
                                    // folder second (where it lives).
                                    let (directory, name) = split_path(&file.path);
                                    let mut label = div()
                                        .id(gpui::SharedString::from(format!(
                                            "file-toggle-{}",
                                            file.path
                                        )))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .h(px(HIT_TARGET_MIN))
                                        .cursor_pointer()
                                        .when(crate::theme::link_underlines(), |d| d.underline())
                                        .hover(|s| s.underline())
                                        .on_click(cx.listener(move |this, _e, _w, cx| {
                                            let opening = this.expanded_file.as_deref()
                                                != Some(path.as_str());
                                            this.expanded_file =
                                                if opening { Some(path.clone()) } else { None };
                                            this.line_selection = None;
                                            if opening {
                                                this.request_file_preview(
                                                    preview_repo_id.clone(),
                                                    &preview_file,
                                                    cx,
                                                );
                                            }
                                            cx.notify();
                                        }));
                                    if !directory.is_empty() {
                                        label = label.child(
                                            div()
                                                .flex_shrink_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .mono_xs()
                                                .fg(theme.label_muted)
                                                .child(format!("{directory}/")),
                                        );
                                    }
                                    label
                                        .child(
                                            div()
                                                .flex_shrink_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .xs()
                                                .medium()
                                                .fg(theme.text_app)
                                                .child(name),
                                        )
                                        .when(file.lfs, |d| {
                                            d.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px(px(4.0))
                                                    .py(px(1.0))
                                                    .rounded(px(3.0))
                                                    .bg(theme.nav_active_bg)
                                                    .xs()
                                                    .fg(theme.text_meta)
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
                                                    .bg(theme.nav_active_bg)
                                                    .xs()
                                                    .fg(theme.text_meta)
                                                    .child("submodule"),
                                            )
                                        })
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.0))
                                .flex_shrink_0()
                                .font_family(crate::theme::FONT_MONO)
                                .text_size(crate::theme::scaled_px(
                                    crate::theme::TEXT_XS,
                                    crate::theme::TextArea::Interface,
                                ))
                                .line_height(crate::theme::LH_XS)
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
                );

            if is_expanded && is_image_path(&file.path) {
                // Pictures get a picture: git has no lines to show for them.
                let full = crate::app::expand_home(&repo.local_path).join(&file.path);
                row = row.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.0))
                        .w_full()
                        .px(px(14.0))
                        .py(px(12.0))
                        .bg(theme.diff_bg)
                        .border_t_1()
                        .border_color(theme.divider)
                        .child(
                            gpui::img(full)
                                .max_h(px(260.0))
                                .max_w(px(420.0))
                                .object_fit(gpui::ObjectFit::Contain),
                        )
                        .child(
                            div()
                                .xs()
                                .fg(theme.label_muted)
                                .child("Image changes have no line diff."),
                        ),
                );
            } else if is_expanded {
                let mut diff = div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .py(px(6.0))
                    .bg(theme.diff_bg)
                    .border_t_1()
                    .border_color(theme.divider)
                    .id(gpui::SharedString::from(format!("diff-{}", file.path)))
                    .overflow_x_scroll()
                    .mono_xs();

                let preview_for_pointer = self
                    .file_preview(&repo.id, file)
                    .map(|preview| preview.lines.as_slice())
                    .unwrap_or(file.diff_preview.as_slice());
                let submodule_pointer = preview_is_submodule_pointer(preview_for_pointer);
                let lfs_pointer = file.lfs || preview_is_lfs_pointer(preview_for_pointer);

                if submodule_pointer {
                    diff = diff.child(
                        div()
                            .debug_selector(|| "submodule-pointer-notice".to_string())
                            .px(px(12.0))
                            .py(px(4.0))
                            .xs()
                            .fg(theme.text_meta)
                            .child(
                                "Submodule pointer change — Git records only the submodule's \
                                 commit here; its files live in the submodule, not in this \
                                 repository.",
                            ),
                    );
                } else if lfs_pointer {
                    diff = diff.child(
                        div()
                            .debug_selector(|| "lfs-pointer-notice".to_string())
                            .px(px(12.0))
                            .py(px(4.0))
                            .xs()
                            .fg(theme.text_meta)
                            .child(
                                "Git LFS pointer file — the file's content is stored by Git LFS, \
                                 so only this small pointer is committed here.",
                            ),
                    );
                }

                let empty_message =
                    |theme: &crate::theme::Theme| {
                        div().px(px(12.0)).py(px(2.0)).fg(theme.text_meta).child(
                            match file.status {
                                crate::model::FileChangeStatus::Untracked => {
                                    "New file — nothing to diff against yet."
                                }
                                crate::model::FileChangeStatus::Conflicted => {
                                    "Conflicted file — resolve it in your editor to see a diff."
                                }
                                _ => "No textual changes.",
                            },
                        )
                    };

                if let Some(preview) = self.file_preview(&repo.id, file) {
                    if preview.error.is_some() {
                        diff = diff.child(
                            div()
                                .px(px(12.0))
                                .py(px(2.0))
                                .fg(theme.text_dim)
                                .child("Preview unavailable."),
                        );
                    } else if preview.lines.is_empty() {
                        diff = diff.child(empty_message(&theme));
                    } else {
                        for line in &preview.lines {
                            diff = diff.child(preview_row(&theme, line));
                        }
                        if preview.truncated {
                            diff = diff.child(
                                div()
                                    .px(px(10.0))
                                    .py(px(4.0))
                                    .xs()
                                    .fg(theme.label_muted)
                                    .child("Preview stops here — open the file for the rest."),
                            );
                        }
                    }
                } else if self.file_preview_pending(&repo.id, &file.path) {
                    diff = diff.child(
                        div()
                            .px(px(12.0))
                            .py(px(2.0))
                            .fg(theme.text_dim)
                            .child("Loading preview…"),
                    );
                } else if file.diff_preview.is_empty() {
                    diff = diff.child(empty_message(&theme));
                } else {
                    for line in &file.diff_preview {
                        diff = diff.child(preview_row(&theme, line));
                    }
                    if file.preview_truncated {
                        diff = diff.child(
                            div()
                                .px(px(10.0))
                                .py(px(4.0))
                                .xs()
                                .fg(theme.label_muted)
                                .child("Preview stops here — open the file for the rest."),
                        );
                    }
                }
                row = row.child(diff);
            }

            list = list.child(row);
        }

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .w_full()
            .child(self.render_repo_extras(repo, cx))
            .child(list)
    }

    /// Sticky commit footer: the message and its button.
    fn render_commit_bar(
        &self,
        repo: &crate::model::Repository,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let staged = self.ticked_count(repo);
        let running = self.repo_op(&repo.id);
        let committing = running == Some(RepoOp::Commit);
        let busy = running.is_some();
        let message_ready = !self.composer().message.value.trim().is_empty();
        let amending = self.composer().amending;
        let allow_empty = self.composer().allow_empty;
        // Amending can be message-only and an empty commit has no files, so
        // both are valid without a staged path.
        let can_commit = !busy && message_ready && (amending || staged > 0 || allow_empty);

        let label = if committing || amending && busy {
            if amending {
                RepoOp::Amend.in_progress_label().to_string()
            } else {
                RepoOp::Commit.in_progress_label().to_string()
            }
        } else if amending {
            if staged == 1 {
                "Amend 1 file".to_string()
            } else if staged > 1 {
                format!("Amend {staged} files")
            } else {
                "Amend commit".to_string()
            }
        } else if staged == 0 {
            if allow_empty {
                "Commit (empty)".to_string()
            } else {
                "Commit".to_string()
            }
        } else if staged == 1 {
            "Commit 1 file".to_string()
        } else {
            format!("Commit {staged} files")
        };

        // Three faces: running, available, unavailable. The unavailable one is
        // a flat muted chip rather than a faded blue button.
        let commit_button: gpui::AnyElement = if committing {
            accent_button_with(
                &theme,
                label,
                Some(
                    spinner(
                        format!("commit-{}", repo.id),
                        "refresh-cw",
                        IconSize::Sm,
                        theme.primary_text,
                    )
                    .into_any_element(),
                ),
            )
            .id("commit-staged")
            .into_any_element()
        } else if can_commit {
            accent_button(&theme, label)
                .id("commit-staged")
                .on_click(cx.listener(|this, _e, _w, cx| this.commit_selected(cx)))
                .into_any_element()
        } else {
            disabled_button(&theme, label)
                .id("commit-staged")
                .into_any_element()
        };

        // Left of the message field: the account this commit will be
        // attributed to. Hovering the tile names that account. Until the
        // lazy identity read lands, show a spinner rather than a misleading
        // "identity missing" warning.
        let identity: gpui::AnyElement = if self.details_state(&repo.id) == DetailsState::Loading {
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(crate::ui::AVATAR_SM))
                .h(px(crate::ui::AVATAR_SM))
                .flex_shrink_0()
                .child(spinner(
                    format!("commit-identity-{}", repo.id),
                    "refresh-cw",
                    IconSize::Xs,
                    theme.icon_idle,
                ))
                .into_any_element()
        } else {
            match &repo.author {
                Some(author) => {
                    let name = author.name.clone();
                    let email = author.email.clone();
                    crate::ui::avatar(
                        &theme,
                        &author.name,
                        &author.email,
                        self.avatar_for(&author.email),
                        crate::ui::AVATAR_SM,
                    )
                    .id("commit-author-avatar")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _event, _window, cx| this.open_author_prompt(cx)))
                    .app_tooltip(move |_window, cx| {
                        cx.new(|_| {
                            crate::ui::IdentityTooltip::new(theme, name.clone(), email.clone())
                        })
                        .into()
                    })
                    .into_any_element()
                }
                None => {
                    let warning = div()
                        .id("commit-identity-missing")
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(crate::ui::AVATAR_SM))
                        .h(px(crate::ui::AVATAR_SM))
                        .rounded(px(crate::ui::AVATAR_SM / 2.0))
                        .flex_shrink_0()
                        .bg(crate::theme::alpha(theme.status_amber, 0.15))
                        .child(icon("alert-triangle", IconSize::Xs, theme.status_amber));
                    match self.details_error(&repo.id) {
                        Some(error) => {
                            let error = error.to_string();
                            warning
                                .app_tooltip(move |_window, cx| {
                                    cx.new(|_| {
                                        crate::ui::TextTooltip::new(
                                            theme,
                                            format!("Could not load repository details: {error}"),
                                        )
                                    })
                                    .into()
                                })
                                .into_any_element()
                        }
                        None => warning.into_any_element(),
                    }
                }
            }
        };

        let bar = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w_full()
            .px(px(24.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme.divider)
            .bg(theme.table_head_bg)
            // Message row: who commits, what it says, and the button.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .w_full()
                    .child(identity)
                    .child(div().flex_1().min_w(px(0.0)).child(self.text_field(
                        crate::app::FieldId::CommitMessage,
                        "Commit message",
                        crate::ui::FieldVariant::Row,
                        window,
                        cx,
                    )))
                    .child(commit_button),
            )
            // Optional description, one quiet line under the summary.
            .child(div().flex().items_center().gap(px(10.0)).w_full().child(
                div().flex_1().min_w(px(0.0)).child(self.text_field(
                    crate::app::FieldId::CommitBody,
                    "Description (optional)",
                    crate::ui::FieldVariant::Row,
                    window,
                    cx,
                )),
            ))
            // Co-authors, sign-off, empty commit, auto-push and the author.
            .child(self.render_commit_extras(repo, window, cx));
        if self.settings.skip_commit_hooks {
            bar.child(
                div()
                    .id("commit-hooks-skipped")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon("alert-triangle", IconSize::Xs, theme.status_amber))
                    .child(
                        div()
                            .xs()
                            .fg(theme.status_amber)
                            .child("Commit hooks are skipped (--no-verify) in Settings → Git"),
                    ),
            )
        } else {
            bar
        }
    }

    fn render_undo_strip(
        &self,
        repo: &crate::model::Repository,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme;
        let Some(offer) = self.undo_candidate(repo) else {
            return div().into_any_element();
        };
        // "Committed just now" for our own commit, otherwise how many local
        // commits the remote does not have yet.
        let headline = if offer.just_now {
            "Committed just now".to_string()
        } else if offer.unpushed == 1 {
            "1 commit not pushed".to_string()
        } else {
            format!("{} commits not pushed", offer.unpushed)
        };
        let summary = offer.summary.clone();
        let busy = self.repo_op(&repo.id).is_some();

        let mut undo = secondary_button(&theme, "Undo", None).id("undo-commit");
        if busy {
            undo = undo.opacity(0.5);
        } else {
            undo = undo.on_click(cx.listener(|this, _e, _w, cx| {
                let Some(repo) = this.selected_repo().cloned() else {
                    return;
                };
                this.undo_last_commit(&repo, cx);
            }));
        }

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .w_full()
            .px(px(24.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme.divider)
            .bg(theme.panel)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .min_w(px(0.0))
                    .child(div().xs().fg(theme.text_meta).child(headline))
                    .child(
                        div()
                            .xs()
                            .medium()
                            .fg(theme.text_app)
                            .truncate()
                            .child(summary),
                    ),
            )
            .child(undo)
            .into_any_element()
    }

    /// One commit, opened: a thin header, one scrolling row of files, and the
    /// patch filling whatever height is left.
    pub(crate) fn render_commit_detail(
        &self,
        view: &crate::app::CommitView,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme;

        let back = div()
            .id("commit-back")
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .h(px(HIT_TARGET_MIN))
            .px(px(8.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .xs()
            .medium()
            .fg(theme.text_soft)
            .hover(move |s| s.bg(theme.nav_hover_bg))
            .child(icon("chevron-right", IconSize::Xs, theme.label_muted))
            .child("Commits")
            .on_click(cx.listener(|this, _e, _w, cx| this.close_commit_view(cx)));

        let header = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .w_full()
            .px(px(10.0))
            .py(px(8.0))
            .bg(theme.table_head_bg)
            .border_b_1()
            .border_color(theme.row_border)
            .child(back)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .xs()
                    .medium()
                    .fg(theme.text_app)
                    .child(view.subject.clone()),
            )
            .child(
                div()
                    .mono_xs()
                    .fg(theme.text_meta)
                    .flex_shrink_0()
                    .child(view.sha.clone()),
            )
            .when(!view.comparing && !view.range, |d| {
                d.child(crate::ui::avatar(
                    &theme,
                    &view.author,
                    &view.author_email,
                    self.avatar_for(&view.author_email),
                    16.0,
                ))
                .child(
                    div()
                        .flex_shrink_0()
                        .xs()
                        .fg(theme.text_meta)
                        .whitespace_nowrap()
                        .child(view.time.clone()),
                )
            })
            .when(view.files.get(view.selected).is_some(), |d| {
                let file = &view.files[view.selected];
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .mono_xs()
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
            })
            .child(
                div()
                    .id("commit-wide")
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(HIT_TARGET_MIN))
                    .h(px(HIT_TARGET_MIN))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .flex_shrink_0()
                    .hover(move |s| s.bg(theme.nav_hover_bg))
                    .app_tooltip(label_tooltip(theme, "Toggle wide commit view"))
                    .child(icon("panel-right", IconSize::Sm, theme.label_muted))
                    .on_click(cx.listener(|this, _e, _w, cx| this.toggle_commit_wide(cx))),
            );

        // Files on the left, diff on the right: the diff keeps the room and the
        // list stays a thin, scrollable column.
        let mut files = div()
            .id("commit-files")
            .flex()
            .flex_col()
            .w(px(196.0))
            .flex_shrink_0()
            .min_h(px(0.0))
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(theme.row_border);
        for (index, file) in view.files.iter().enumerate() {
            let selected = index == view.selected;
            let (_, name) = split_path(&file.path);
            // Same shell as a change row: status letter, then the file name.
            let added = file
                .lines
                .iter()
                .filter(|l| l.kind == crate::model::PreviewKind::Added)
                .count();
            let removed = file
                .lines
                .iter()
                .filter(|l| l.kind == crate::model::PreviewKind::Removed)
                .count();
            let (code, code_color) = if removed == 0 && added > 0 {
                ("A", theme.add_text)
            } else if added == 0 && removed > 0 {
                ("D", theme.del_text)
            } else {
                ("M", theme.status_amber)
            };
            let tooltip_path = file.path.clone();
            files = files.child(
                div()
                    .id(gpui::SharedString::from(format!("commit-file-{index}")))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(theme.accent_soft))
                    .when(!selected, |d| d.hover(move |s| s.bg(theme.row_hover_bg)))
                    // No room for the folder: it appears on hover.
                    .app_tooltip(move |_window, cx| {
                        cx.new(|_| crate::ui::TextTooltip::new(theme, tooltip_path.clone()))
                            .into()
                    })
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.select_commit_file(index, cx);
                    }))
                    .child(
                        div()
                            .w(px(12.0))
                            .flex_shrink_0()
                            .text_center()
                            .mono_xs()
                            .semibold()
                            .fg(code_color)
                            .child(code),
                    )
                    .child(
                        div()
                            .flex_shrink_1()
                            .min_w(px(0.0))
                            .truncate()
                            .xs()
                            .medium()
                            .fg(theme.text_app)
                            .child(name),
                    ),
            );
        }

        // Diff for the selected file.
        let body = match view.files.get(view.selected) {
            Some(file) => {
                let mut diff = div().flex().flex_col().w_full().py(px(4.0)).mono_xs();
                for line in &file.lines {
                    diff = diff.child(preview_row(&theme, line));
                }
                if file.truncated {
                    diff = diff.child(
                        div()
                            .px(px(10.0))
                            .py(px(4.0))
                            .xs()
                            .fg(theme.label_muted)
                            .child("Preview stops here — open the file for the rest."),
                    );
                }
                diff
            }
            None if view.loading => {
                let label = if view.comparing {
                    "Loading the comparison…"
                } else if view.range {
                    "Loading the changes…"
                } else {
                    "Loading the commit…"
                };
                div()
                    .py(px(24.0))
                    .w_full()
                    .flex()
                    .justify_center()
                    .xs()
                    .fg(theme.label_muted)
                    .child(label)
            }
            None if view.error.is_some() => {
                let label = if view.comparing {
                    "Could not load this comparison"
                } else if view.range {
                    "Could not load these changes"
                } else {
                    "Could not load this commit"
                };
                let error = view.error.as_deref().unwrap_or_default();
                div()
                    .px(px(12.0))
                    .py(px(24.0))
                    .w_full()
                    .xs()
                    .fg(theme.status_red)
                    .child(format!("{label}: {error}"))
            }
            None => div()
                .py(px(24.0))
                .w_full()
                .flex()
                .justify_center()
                .xs()
                .fg(theme.label_muted)
                .child(if view.range {
                    "These commits have no textual changes."
                } else {
                    "This commit has no textual changes."
                }),
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .border_1()
            .border_color(theme.divider)
            .rounded(px(8.0))
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .when(!view.files.is_empty(), |d| d.child(files))
                    .child(
                        div()
                            .id("commit-diff")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .bg(theme.diff_bg)
                            .overflow_scroll()
                            .child(body),
                    ),
            )
    }

    fn render_details_notice(
        &self,
        title: impl Into<String>,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = self.theme;
        let mut notice = div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .py(px(48.0))
            .child(
                div()
                    .sm()
                    .medium()
                    .text_center()
                    .fg(theme.text_body)
                    .child(title.into()),
            );
        if let Some(error) = error {
            notice = notice
                .child(
                    div()
                        .max_w(px(360.0))
                        .text_center()
                        .xs()
                        .fg(theme.label_muted)
                        .child(error.to_string()),
                )
                .child(
                    div()
                        .id("retry-details")
                        .mt(px(4.0))
                        .cursor_pointer()
                        .xs()
                        .medium()
                        .fg(theme.accent_text)
                        .when(crate::theme::link_underlines(), |d| d.underline())
                        .hover(move |style| style.underline())
                        .child("Retry")
                        .on_click(cx.listener(|this, _e, _w, cx| this.retry_details(cx))),
                );
        }
        notice
    }

    fn render_commits_tab(
        &self,
        repo: &crate::model::Repository,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme;

        // One commit opened: it takes the tab, and the diff takes the height.
        if let Some(view) = self
            .commit_view
            .as_ref()
            .filter(|view| view.repo_id == repo.id)
        {
            return self.render_commit_detail(view, cx).into_any_element();
        }

        match self.details_state(&repo.id) {
            DetailsState::Loading => {
                return self
                    .render_details_notice("Loading commits…", None, cx)
                    .into_any_element();
            }
            DetailsState::Error => {
                return self
                    .render_details_notice(
                        "Could not load commits",
                        self.details_error(&repo.id),
                        cx,
                    )
                    .into_any_element();
            }
            DetailsState::Ready if repo.recent_commits.is_empty() => {
                return self
                    .render_details_notice("No commits yet.", None, cx)
                    .into_any_element();
            }
            DetailsState::Ready => {}
        }

        let panel_width = self.dashboard_layout(window).inspector_width;
        let message_width =
            (px(panel_width) - px(24.0 * 2.0 + 16.0 * 2.0 + 16.0 + 12.0)).max(px(40.0));
        let local_only_count = repo.local_only_commits.len();
        let local_only_prefix = repo.local_only_prefix_len();
        // The count is the whole set; the divider only follows the leading run,
        // because a diverged history can put an upstream commit between two
        // local ones. Badges on the rows mark any local commit below it.
        let divider_label = match local_only_count {
            0 => String::new(),
            1 => "1 commit not pushed".to_string(),
            count => format!("{count} commits not pushed"),
        };
        let mut list = div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(theme.divider)
            .rounded(px(8.0))
            .overflow_hidden();

        for (index, commit) in repo.recent_commits.iter().enumerate() {
            let short_sha: String = commit.sha.chars().take(7).collect();
            let selected = self.commit_is_selected(repo, &commit.full_sha);
            let select_repo = repo.clone();
            let select_sha = commit.full_sha.clone();
            let toggle_repo = repo.clone();
            let toggle_sha = commit.full_sha.clone();
            let debug_sha = short_sha.clone();
            let message = crate::text::ellipsize(
                cx,
                &commit.message,
                crate::theme::FONT_SANS,
                crate::theme::W_MEDIUM,
                crate::theme::scale_size(crate::theme::TEXT_XS, crate::theme::TextArea::Commit),
                message_width,
            );

            let menu_repo = repo.id.clone();
            let menu_commit = commit.clone();
            list = list.child(
                div()
                    .id(gpui::SharedString::from(format!("commit-{}", commit.sha)))
                    .debug_selector(move || format!("inspector-commit-{debug_sha}"))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(16.0))
                    .py(px(12.0))
                    .w_full()
                    .bg(if selected {
                        theme.accent_soft
                    } else {
                        theme.panel
                    })
                    .on_mouse_down(
                        gpui::MouseButton::Right,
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
                    .when(index > 0, |d| d.border_t_1().border_color(theme.row_border))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.row_hover_bg))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _w, cx| {
                        this.select_commit(&select_repo, &select_sha, event.modifiers().shift, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(20.0))
                            .flex_shrink_0()
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |this, _e, _w, cx| {
                                    cx.stop_propagation();
                                    this.toggle_commit_selected(&toggle_repo, &toggle_sha, cx);
                                }),
                            )
                            .child(checkbox(&theme, selected)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .w(px(16.0))
                            .flex_shrink_0()
                            .child(icon("git-commit-horizontal", IconSize::Sm, theme.icon_idle)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.0))
                                    .w_full()
                                    .min_w(px(0.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .commit_subject()
                                            .medium()
                                            .fg(theme.text_app)
                                            .whitespace_nowrap()
                                            .child(message),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.0))
                                    .w_full()
                                    .min_w(px(0.0))
                                    .commit_xs()
                                    .fg(theme.text_meta)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .child(crate::ui::avatar(
                                                &theme,
                                                &commit.author,
                                                &commit.author_email,
                                                self.avatar_for(&commit.author_email),
                                                16.0,
                                            ))
                                            .child(div().truncate().child(commit.author.clone()))
                                            .child(
                                                div()
                                                    .commit_mono_xs()
                                                    .flex_shrink_0()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .bg(theme.subtle_bg)
                                                    .fg(theme.label_muted)
                                                    .child(short_sha.clone()),
                                            ),
                                    )
                                    .child({
                                        // The badge exists only on commits the
                                        // remote does not have; the times stay
                                        // flush right either way, because this
                                        // cluster is right-aligned by the row.
                                        let mut trailing = div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .flex_shrink_0();
                                        if repo.commit_is_local_only(commit) {
                                            // GitHub Desktop's marker: a quiet
                                            // round chip with an up arrow, sat
                                            // where the row's trailing controls
                                            // live.
                                            trailing = trailing.child(
                                                div()
                                                    .id(gpui::SharedString::from(format!(
                                                        "local-only-{index}"
                                                    )))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .w(px(22.0))
                                                    .h(px(22.0))
                                                    .rounded(px(11.0))
                                                    .flex_shrink_0()
                                                    .bg(crate::theme::alpha(
                                                        theme.label_muted,
                                                        0.16,
                                                    ))
                                                    .app_tooltip(label_tooltip(
                                                        theme,
                                                        "Not pushed to remote",
                                                    ))
                                                    .child(icon(
                                                        "arrow-up",
                                                        IconSize::Xs,
                                                        theme.text_body,
                                                    )),
                                            );
                                        }
                                        trailing.child(
                                            div()
                                                .whitespace_nowrap()
                                                .child(commit.relative_time.clone()),
                                        )
                                    }),
                            ),
                    ),
            );

            // The divider belongs at the boundary between the leading local
            // run and the history the upstream already has. Only the leading
            // run positions it; every row after it keeps its own badge.
            if local_only_prefix > 0 && index + 1 == local_only_prefix {
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .w_full()
                        .px(px(14.0))
                        .py(px(8.0))
                        .bg(theme.table_head_bg)
                        .border_t_1()
                        .border_color(theme.row_border)
                        .child(icon("arrow-up", IconSize::Xs, theme.status_blue))
                        .child(
                            div()
                                .commit_xs()
                                .medium()
                                .fg(theme.status_blue)
                                .child(divider_label.clone()),
                        ),
                );
            }
        }

        let mut container = div().flex().flex_col().w_full().gap(px(10.0));
        if let Some(bar) = self.render_commit_selection_bar(repo, cx) {
            container = container.child(bar);
        }
        container.child(list).into_any_element()
    }

    /// The branch list: every branch row carries its upstream, divergence and
    /// the actions that used to live only behind a right-click.
    fn render_branches_tab(
        &self,
        repo: &crate::model::Repository,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match self.details_state(&repo.id) {
            DetailsState::Loading => {
                return self
                    .render_details_notice("Loading branches…", None, cx)
                    .into_any_element();
            }
            DetailsState::Error => {
                return self
                    .render_details_notice(
                        "Could not load branches",
                        self.details_error(&repo.id),
                        cx,
                    )
                    .into_any_element();
            }
            DetailsState::Ready if repo.branches.is_empty() => {
                return self
                    .render_details_notice("No local branches yet.", None, cx)
                    .into_any_element();
            }
            DetailsState::Ready => {}
        }

        let theme = self.theme;

        if repo.branches.is_empty() {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .py(px(48.0))
                .child(icon("git-branch", IconSize::Xl, theme.text_dim))
                .child(
                    div()
                        .sm()
                        .medium()
                        .fg(theme.text_body)
                        .child("No branches yet"),
                )
                .child(
                    div()
                        .xs()
                        .fg(theme.label_muted)
                        .child("This repository gets its first branch when it has a commit."),
                )
                .into_any_element();
        }

        let mut list = div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(theme.divider)
            .rounded(px(8.0))
            .overflow_hidden();

        for (index, branch) in repo.branches.iter().enumerate() {
            let menu_repo = repo.id.clone();
            let menu_name = branch.name.clone();
            let menu_is_current = branch.is_current;
            let menu_is_default = branch.is_default;
            // Remote-tracking names are shown as `origin/name`; local branches
            // keep their own name. Nothing is rendered under the row.
            let display_name = branch
                .name
                .strip_prefix("remotes/")
                .map(str::to_string)
                .unwrap_or_else(|| branch.name.clone());
            let tooltip = branch_tooltip(branch);

            list = list.child(
                div()
                    .id(gpui::SharedString::from(format!(
                        "branch-row-{}",
                        branch.name
                    )))
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .px(px(16.0))
                    .py(px(12.0))
                    .w_full()
                    .bg(theme.panel)
                    .hover(move |s| s.bg(theme.row_hover_bg))
                    .app_tooltip(move |_window, cx| {
                        cx.new(|_| crate::ui::TextTooltip::new(theme, tooltip.clone()))
                            .into()
                    })
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _w, cx| {
                            this.open_branch_menu(
                                &menu_repo,
                                &menu_name,
                                menu_is_current,
                                menu_is_default,
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                                cx,
                            );
                        }),
                    )
                    .when(index > 0, |d| d.border_t_1().border_color(theme.row_border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w(px(0.0))
                            .child(icon("git-branch", IconSize::Sm, theme.icon_idle))
                            .child(
                                div()
                                    .mono_xs()
                                    .medium()
                                    .fg(if branch.is_current {
                                        theme.accent_text
                                    } else {
                                        theme.text_app
                                    })
                                    .truncate()
                                    .child(display_name),
                            ),
                    ),
            );
        }

        list.into_any_element()
    }

    /// The git actions for the repository, sized for the header band.
    ///
    /// In the compact header the buttons keep their icon and count but drop
    /// the words, so the branch line beside them keeps enough room to identify
    /// the repository. The tooltip still spells out the action, including why a
    /// disabled control cannot run.
    fn render_action_buttons(
        &self,
        repo: &crate::model::Repository,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let running = self.repo_op(&repo.id);
        let busy = running.is_some();
        let can_pull = !busy && repo.has_remote && repo.has_upstream && repo.behind_count > 0;
        let can_push = !busy
            && repo.push_blocked_reason().is_none()
            && repo.has_remote
            && (repo.ahead_count > 0 || !repo.has_upstream);
        let can_fetch = !busy && repo.has_remote;
        let ahead = repo.ahead_count;
        let behind = repo.behind_count;
        // The buttons name what they would move: commits waiting locally for a
        // push, and commits on the remote waiting for a pull.
        let push_label = if compact {
            if ahead > 0 {
                ahead.to_string()
            } else {
                String::new()
            }
        } else if ahead > 0 {
            format!("Push {ahead}")
        } else {
            "Push".to_string()
        };
        let pull_label = if compact {
            if behind > 0 {
                behind.to_string()
            } else {
                String::new()
            }
        } else if behind > 0 {
            format!("Pull {behind}")
        } else {
            "Pull".to_string()
        };
        let upstream_label = upstream_ref(repo).unwrap_or_else(|| "origin".to_string());
        let push_tip = if ahead > 0 {
            format!("Push {ahead} commits to {upstream_label}")
        } else {
            format!("Push to {upstream_label}")
        };
        let pull_tip = if behind > 0 {
            format!("Pull {behind} commits from {upstream_label}")
        } else {
            format!("Pull from {upstream_label}")
        };
        // A disabled control still has to explain itself: the tooltip says
        // exactly which precondition is missing instead of leaving a dead
        // button.
        let push_disabled_tip = if busy {
            "Wait for the current git operation to finish".to_string()
        } else if !repo.has_remote {
            "No remote — add an origin to push".to_string()
        } else if let Some(reason) = repo.push_blocked_reason() {
            reason.to_string()
        } else {
            format!("Nothing to push — 0 commits ahead of {upstream_label}")
        };
        let pull_disabled_tip = if busy {
            "Wait for the current git operation to finish".to_string()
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
        let push_tooltip = if can_push {
            push_tip.clone()
        } else {
            push_disabled_tip
        };
        let pull_tooltip = if can_pull {
            pull_tip.clone()
        } else {
            pull_disabled_tip
        };
        let fetch_tip = match self.last_fetch_at {
            Some(at) => format!("Fetch origin — Last fetched {}", relative_ago(at.elapsed())),
            None => "Fetch origin".to_string(),
        };
        let fetch_id = repo.id.clone();
        let editor_path = repo.local_path.clone();
        let terminal_path = repo.local_path.clone();
        let gap = if compact { 4.0 } else { 8.0 };

        let spinner_leading = |theme: &Theme, kind: RepoOp, id: &str| {
            spinner(
                format!("{id}-{kind:?}"),
                "refresh-cw",
                IconSize::Sm,
                theme.secondary_text,
            )
            .into_any_element()
        };

        let progress_label = |kind: RepoOp| {
            if compact {
                String::new()
            } else {
                kind.in_progress_label().to_string()
            }
        };

        div()
            .flex()
            .items_center()
            .gap(px(gap))
            .flex_shrink_0()
            .child(
                crate::ui::icon_button(&theme, "folder-git-2", "open-in-editor", "Open in Editor")
                    .debug_selector(|| "open-in-editor".to_string())
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.open_in_editor(editor_path.clone(), cx);
                    })),
            )
            .child(
                crate::ui::icon_button(
                    &theme,
                    "chevron-right",
                    "open-in-terminal",
                    "Open in Terminal",
                )
                .debug_selector(|| "open-in-terminal".to_string())
                .on_click(cx.listener(move |this, _e, _w, cx| {
                    this.open_in_terminal(terminal_path.clone(), cx);
                })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(gap))
                    .flex_shrink_0()
                    .child(if running == Some(RepoOp::Pull) {
                        secondary_button_with(
                            &theme,
                            progress_label(RepoOp::Pull),
                            Some(spinner_leading(&theme, RepoOp::Pull, &repo.id)),
                        )
                        .debug_selector(|| "pull-selected".to_string())
                        .id("pull-selected")
                        .app_tooltip(move |_window, cx| {
                            cx.new(|_| crate::ui::TextTooltip::new(theme, "Pulling…"))
                                .into()
                        })
                        .into_any_element()
                    } else if can_pull {
                        secondary_button(&theme, pull_label, Some("arrow-down"))
                            .debug_selector(|| "pull-selected".to_string())
                            .id("pull-selected")
                            .app_tooltip(move |_window, cx| {
                                cx.new(|_| crate::ui::TextTooltip::new(theme, pull_tooltip.clone()))
                                    .into()
                            })
                            .on_click(cx.listener(|this, _e, _w, cx| this.pull_selected(cx)))
                            .into_any_element()
                    } else {
                        // A disabled control uses the token-based face rather
                        // than dimming the enabled one, which would drop the
                        // label below AA contrast. The tooltip still explains
                        // why there is nothing to pull.
                        disabled_button(
                            &theme,
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(icon("arrow-down", IconSize::Sm, theme.disabled_text))
                                .child(pull_label),
                        )
                        .debug_selector(|| "pull-selected".to_string())
                        .id("pull-selected")
                        .h(px(HIT_TARGET_MIN))
                        .px(px(12.0))
                        .app_tooltip(move |_window, cx| {
                            cx.new(|_| crate::ui::TextTooltip::new(theme, pull_tooltip.clone()))
                                .into()
                        })
                        .into_any_element()
                    })
                    .child(if can_pull {
                        crate::ui::icon_button(
                            &theme,
                            "git-merge",
                            "pull-rebase-selected",
                            "Pull with rebase (⌘⌥P)",
                        )
                        .debug_selector(|| "pull-rebase-selected".to_string())
                        .on_click(
                            cx.listener(|this, _e, _w, cx| this.pull_selected_with_rebase(cx)),
                        )
                        .into_any_element()
                    } else {
                        div().into_any_element()
                    })
                    .child(if running == Some(RepoOp::Push) {
                        secondary_button_with(
                            &theme,
                            progress_label(RepoOp::Push),
                            Some(spinner_leading(&theme, RepoOp::Push, &repo.id)),
                        )
                        .debug_selector(|| "push-selected".to_string())
                        .id("push-selected")
                        .app_tooltip(move |_window, cx| {
                            cx.new(|_| crate::ui::TextTooltip::new(theme, "Pushing…"))
                                .into()
                        })
                        .into_any_element()
                    } else if can_push {
                        secondary_button(&theme, push_label, Some("arrow-up"))
                            .debug_selector(|| "push-selected".to_string())
                            .id("push-selected")
                            .app_tooltip(move |_window, cx| {
                                cx.new(|_| crate::ui::TextTooltip::new(theme, push_tooltip.clone()))
                                    .into()
                            })
                            .on_click(cx.listener(|this, _e, _w, cx| this.push_selected(cx)))
                            .into_any_element()
                    } else {
                        // Same disabled face as Pull, and the same explanation
                        // in the tooltip; never an opacity dim.
                        disabled_button(
                            &theme,
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(icon("arrow-up", IconSize::Sm, theme.disabled_text))
                                .child(push_label),
                        )
                        .debug_selector(|| "push-selected".to_string())
                        .id("push-selected")
                        .h(px(HIT_TARGET_MIN))
                        .px(px(12.0))
                        .app_tooltip(move |_window, cx| {
                            cx.new(|_| crate::ui::TextTooltip::new(theme, push_tooltip.clone()))
                                .into()
                        })
                        .into_any_element()
                    })
                    .child(if running == Some(RepoOp::Fetch) {
                        secondary_button_with(
                            &theme,
                            progress_label(RepoOp::Fetch),
                            Some(spinner_leading(&theme, RepoOp::Fetch, &repo.id)),
                        )
                        .debug_selector(|| "fetch-origin".to_string())
                        .id("fetch-origin")
                        .app_tooltip(move |_window, cx| {
                            cx.new(|_| crate::ui::TextTooltip::new(theme, "Fetching…"))
                                .into()
                        })
                        .into_any_element()
                    } else {
                        secondary_button(
                            &theme,
                            if compact {
                                String::new()
                            } else {
                                "Fetch Origin".to_string()
                            },
                            Some("refresh-cw"),
                        )
                        .debug_selector(|| "fetch-origin".to_string())
                        .id("fetch-origin")
                        .app_tooltip(move |_window, cx| {
                            cx.new(|_| crate::ui::TextTooltip::new(theme, fetch_tip.clone()))
                                .into()
                        })
                        .when(!can_fetch, |d| d.opacity(0.5))
                        .when(can_fetch, |d| {
                            d.on_click(cx.listener(move |this, _e, _w, cx| {
                                let Some(repo) =
                                    this.repos.iter().find(|r| r.id == fetch_id).cloned()
                                else {
                                    return;
                                };
                                this.fetch_repo(&repo, cx);
                            }))
                        })
                        .into_any_element()
                    }),
            )
    }
}

/// Extensions git renders as "Binary files differ"; we show the picture itself.
pub(crate) fn is_image_path(path: &str) -> bool {
    matches!(
        path.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()),
        Some(ext) if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
    )
}

/// Repo-relative path split into `(folder, file name)` for the row label.
fn split_path(path: &str) -> (String, String) {
    match path.rsplit_once('/') {
        Some((directory, name)) => (directory.to_string(), name.to_string()),
        None => (String::new(), path.to_string()),
    }
}

/// One rendered patch line: gutter numbers, sign and content.
///
/// Colour carries the meaning (added / removed / hunk) and a faint tint marks
/// the changed rows, so the block reads the same in light and dark mode instead
/// of being a single dark slab.
pub(crate) fn preview_row(theme: &Theme, line: &crate::model::PreviewLine) -> Div {
    use crate::model::PreviewKind;

    let (sign, color, background) = match line.kind {
        PreviewKind::Added => (
            "+",
            theme.diff_add,
            Some(crate::theme::alpha(theme.diff_add, 0.12)),
        ),
        PreviewKind::Removed => (
            "-",
            theme.diff_del,
            Some(crate::theme::alpha(theme.diff_del, 0.12)),
        ),
        PreviewKind::Hunk => (
            "",
            theme.diff_hunk,
            Some(crate::theme::alpha(theme.diff_hunk, 0.10)),
        ),
        PreviewKind::Context => (" ", theme.text_body, None),
    };

    let mut row = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .w_full()
        .px(px(10.0))
        .whitespace_nowrap()
        .flex_shrink_0();
    if let Some(background) = background {
        row = row.bg(background);
    }

    // A hunk header spans the row; it has no line on either side.
    if line.kind == PreviewKind::Hunk {
        return row.child(div().flex_1().fg(color).child(line.text.clone()));
    }

    let gutter = |number: Option<u32>| {
        div()
            .w(px(34.0))
            .flex_shrink_0()
            .text_right()
            .fg(theme.diff_meta)
            .child(number.map(|n| n.to_string()).unwrap_or_default())
    };

    row.child(gutter(line.old_line))
        .child(gutter(line.new_line))
        .child(
            div()
                .w(px(6.0))
                .flex_shrink_0()
                .text_center()
                .fg(color)
                .when(crate::theme::diff_markers(), |d| d.child(sign)),
        )
        .child(div().flex_1().fg(color).child(line.text.clone()))
}

/// Extra branch information for the hover card. The row itself stays a single
/// branch name, while upstream, divergence and activity remain discoverable.
fn branch_tooltip(branch: &crate::model::BranchInfo) -> String {
    let mut lines = Vec::new();
    if let Some(upstream) = &branch.upstream {
        let state = match (branch.ahead, branch.behind) {
            (Some(0), Some(0)) => "up to date".to_string(),
            (Some(ahead), Some(behind)) => format!("{ahead} ahead, {behind} behind"),
            _ => "upstream gone".to_string(),
        };
        lines.push(format!("{upstream} · {state}"));
    } else {
        lines.push("No upstream".to_string());
    }
    if branch.is_current {
        lines.push("Current branch".to_string());
    }
    if branch.is_default {
        lines.push("Default branch".to_string());
    }
    if !branch.last_commit_time.is_empty() {
        lines.push(format!("Last commit {}", branch.last_commit_time));
    }
    lines.join("\n")
}

/// The remote-tracking ref the checked-out branch follows, when the model
/// knows it. Details carry the exact name; the overview snapshot only knows
/// that an upstream exists, so it falls back to the usual `origin/<branch>`.
fn upstream_ref(repo: &crate::model::Repository) -> Option<String> {
    if !repo.has_upstream || repo.is_detached {
        return None;
    }
    repo.branches
        .iter()
        .find(|branch| branch.is_current)
        .and_then(|branch| branch.upstream.clone())
        .or_else(|| Some(format!("origin/{}", repo.current_branch)))
}

/// How the branch stands relative to its upstream, in one calm line.
fn sync_summary(repo: &crate::model::Repository) -> Option<String> {
    if repo.is_detached {
        return Some("HEAD is detached".to_string());
    }
    let Some(upstream) = upstream_ref(repo) else {
        return Some(if repo.has_remote {
            "No upstream yet — push to publish the branch".to_string()
        } else {
            "No remote".to_string()
        });
    };
    Some(match (repo.ahead_count.max(0), repo.behind_count.max(0)) {
        (0, 0) => format!("Up to date with {upstream}"),
        (ahead, 0) => format!("{ahead} ahead of {upstream}"),
        (0, behind) => format!("{behind} behind {upstream}"),
        (ahead, behind) => format!("{ahead} ahead, {behind} behind {upstream}"),
    })
}

/// Whether a patch preview is only submodule commit pointers.
pub(crate) fn preview_is_submodule_pointer(lines: &[crate::model::PreviewLine]) -> bool {
    let mut saw_pointer = false;
    for line in lines {
        let text = line.text.trim_start_matches(['+', '-', ' ']).trim();
        if text.is_empty() || text.starts_with("@@") {
            continue;
        }
        if text.starts_with("Subproject commit ") {
            saw_pointer = true;
        } else {
            return false;
        }
    }
    saw_pointer
}

/// Whether a patch preview shows the text of an LFS pointer file.
pub(crate) fn preview_is_lfs_pointer(lines: &[crate::model::PreviewLine]) -> bool {
    let mut pointer_lines: Vec<&str> = Vec::new();
    for line in lines {
        if matches!(line.kind, crate::model::PreviewKind::Hunk) {
            continue;
        }
        let text = line.text.trim_start_matches(['+', '-', ' ']).trim();
        if text.is_empty() || text.starts_with("@@") {
            continue;
        }
        pointer_lines.push(text);
    }
    if pointer_lines.is_empty() {
        return false;
    }
    vantage_core::git::lfs::is_lfs_pointer_text(&pointer_lines.join("\n"))
}

/// A short, human relative time for tooltips ("4m ago", "2h ago").
fn relative_ago(elapsed: std::time::Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        "just now".to_string()
    } else if seconds < 3_600 {
        format!("{}m ago", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h ago", seconds / 3_600)
    } else {
        format!("{}d ago", seconds / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::{relative_ago, shows_commit_bar, split_path};
    use crate::app::InspectorTab;
    use std::time::Duration;

    #[test]
    fn pointer_only_previews_are_recognised() {
        use crate::model::{PreviewKind, PreviewLine};
        let line = |text: &str| PreviewLine {
            kind: PreviewKind::Context,
            old_line: None,
            new_line: None,
            text: text.to_string(),
        };
        let submodule = vec![
            line("-Subproject commit 1111111111111111111111111111111111111111"),
            line("+Subproject commit 2222222222222222222222222222222222222222"),
        ];
        assert!(super::preview_is_submodule_pointer(&submodule));
        assert!(!super::preview_is_lfs_pointer(&submodule));
        assert!(!super::preview_is_submodule_pointer(&[line(
            "+fn main() {}"
        )]));

        let lfs = vec![
            line("+version https://git-lfs.github.com/spec/v1"),
            line("+oid sha256:abc123"),
            line("+size 42"),
        ];
        assert!(super::preview_is_lfs_pointer(&lfs));
        assert!(!super::preview_is_submodule_pointer(&lfs));

        let mut hunk = vec![PreviewLine {
            kind: PreviewKind::Hunk,
            old_line: None,
            new_line: None,
            text: "@@ -1,3 +1,3 @@".to_string(),
        }];
        hunk.extend(lfs.clone());
        assert!(
            super::preview_is_lfs_pointer(&hunk),
            "the hunk header must not hide an LFS pointer preview"
        );
        assert!(!super::preview_is_submodule_pointer(&hunk));
    }

    #[test]
    fn relative_fetch_times_stay_short() {
        assert_eq!(relative_ago(Duration::from_secs(20)), "just now");
        assert_eq!(relative_ago(Duration::from_secs(4 * 60)), "4m ago");
        assert_eq!(relative_ago(Duration::from_secs(3 * 3_600)), "3h ago");
        assert_eq!(relative_ago(Duration::from_secs(2 * 86_400)), "2d ago");
    }

    #[test]
    fn split_path_keeps_the_file_name() {
        assert_eq!(
            split_path("src/views/inspector.rs"),
            ("src/views".to_string(), "inspector.rs".to_string())
        );
        assert_eq!(
            split_path("README.md"),
            (String::new(), "README.md".to_string())
        );
    }

    #[test]
    fn the_commit_bar_stays_visible_for_a_clean_tree_amend() {
        assert!(shows_commit_bar(InspectorTab::Changes, true, 0));
        assert!(shows_commit_bar(InspectorTab::Changes, false, 1));
        assert!(!shows_commit_bar(InspectorTab::Changes, false, 0));
        assert!(!shows_commit_bar(InspectorTab::Commits, true, 0));
    }
}
