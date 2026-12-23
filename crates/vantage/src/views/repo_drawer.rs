//! Repository details drawer shown over the overview.
//!
//! This is the right-hand panel from the RepoGlance Overview design
//! (`screens/repoglance-v2/RepoglanceV2.html`): a floating card opened by a
//! tile click, with the repository header and a footer of repository actions.
//! The body puts local changes (file rows and commit composer) first when the
//! working tree is dirty, then the sync banner, then unpushed commits and
//! recent commits. Without local changes the sync banner leads.
//!
//! The drawer shell (scrim and placement) is drawn by the dashboard; this
//! only fills it. Every row is real git data: the design's pull request,
//! merged and CI sections are omitted because Vantage has no hosting-provider
//! data, and "Incoming from origin" is omitted because the model has no list
//! of incoming commits.

use gpui::{
    div, ease_out_quint, prelude::*, px, Animation, AnimationExt, AnyElement, Context, Div,
    ElementId, IntoElement, MouseButton, Rgba, SharedString, Stateful, Styled,
};

use crate::app::{FieldId, RepoDrawerMode, RepoOp, VantageApp};
use crate::icons::icon;
use crate::model::{
    file_status_code, BranchInfo, ChangedFile, CommitEntry, FileChangeStatus, RepoSyncState,
    Repository,
};
use crate::theme::{
    RepoglanceTokens, StatusPair, REPOGLANCE_FONT_MONO, REPOGLANCE_FONT_SANS, W_BOLD, W_MEDIUM,
    W_SEMIBOLD,
};
use crate::ui::{apply_field_key, spinner_at, FieldKey};

impl VantageApp {
    /// Render the contents of the repository details drawer for `repo_id`.
    ///
    /// The drawer shell (scrim and placement) is drawn by the dashboard; this
    /// only fills it.
    pub fn render_repo_drawer(&mut self, repo_id: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return drawer_missing(t);
        };

        let mut body = div()
            .id("repo-drawer-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .gap(px(20.0))
            .px(px(20.0))
            .pt(px(16.0))
            .pb(px(24.0));

        match self.repo_drawer_mode {
            RepoDrawerMode::Changes => {
                if repo.uncommitted_files.is_empty() {
                    body = body.child(
                        drawer_section(t, "LOCAL CHANGES".to_string()).child(
                            div()
                                .px(px(10.0))
                                .py(px(5.0))
                                .text_size(px(12.0))
                                .text_color(t.muted)
                                .child("No local changes"),
                        ),
                    );
                } else {
                    let count = repo.uncommitted_files.len();
                    let mut section = drawer_section(t, format!("LOCAL CHANGES · {count}"));
                    for file in &repo.uncommitted_files {
                        section = section.child(drawer_file_row(t, file));
                    }
                    section = section.child(self.drawer_composer(&repo, t, cx));
                    body = body.child(section);
                }
            }
            RepoDrawerMode::Branches => {
                let branch_total = repo.branches.len().max(repo.branch_count);
                if repo.branches.is_empty() {
                    body = body.child(
                        drawer_section(t, format!("BRANCHES · {branch_total}")).child(
                            div()
                                .px(px(10.0))
                                .py(px(5.0))
                                .text_size(px(12.0))
                                .text_color(t.muted)
                                .child(if branch_total > 0 {
                                    "Loading branches…"
                                } else {
                                    "No branches"
                                }),
                        ),
                    );
                } else {
                    body = body.child(render_branch_list(
                        t,
                        &repo.branches,
                        &repo.id,
                        "repo-drawer",
                        false,
                        cx,
                    ));
                }
            }
            RepoDrawerMode::Worktrees => {
                let total = repo.worktrees.len().max(repo.worktree_count);
                if repo.worktrees.is_empty() {
                    body = body.child(
                        drawer_section(t, format!("WORKTREES · {total}")).child(
                            div()
                                .px(px(10.0))
                                .py(px(5.0))
                                .text_size(px(12.0))
                                .text_color(t.muted)
                                .child(if total > 1 {
                                    "Loading worktrees…"
                                } else {
                                    "No linked worktrees"
                                }),
                        ),
                    );
                } else {
                    let mut worktrees = drawer_section(t, format!("WORKTREES · {}", total))
                        .flex()
                        .flex_col()
                        .gap(px(2.0));
                    for worktree in &repo.worktrees {
                        worktrees = worktrees.child(drawer_worktree_row(t, worktree, cx));
                    }
                    body = body.child(worktrees);
                }
            }
        }

        div()
            .debug_selector(|| "repo-drawer".to_string())
            .flex()
            .flex_col()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .overflow_hidden()
            .bg(t.tile)
            .text_color(t.text)
            .font_family(REPOGLANCE_FONT_SANS)
            .text_size(px(13.0))
            .child(self.drawer_header(&repo, t, cx))
            .child(body)
            .child(self.drawer_footer(&repo, t, cx))
            .into_any_element()
    }

    /// Identity block: workspace line, repository name, branch and a real
    /// working-tree state, with the close button on the right.
    fn drawer_header(
        &mut self,
        repo: &Repository,
        t: RepoglanceTokens,
        cx: &mut Context<Self>,
    ) -> Div {
        let branch = branch_label(repo);
        let (status, word) = header_status(repo, &t);

        div()
            .flex()
            .items_start()
            .gap(px(10.0))
            .pt(px(16.0))
            .pr(px(16.0))
            .pb(px(14.0))
            .pl(px(20.0))
            .bg(t.tile)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(t.muted)
                            .truncate()
                            .child(repo.workspace.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(18.0))
                            .font_weight(W_BOLD)
                            .text_color(t.text)
                            .truncate()
                            .child(repo.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .text_size(px(12.0))
                            .text_color(t.muted)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .min_w(px(0.0))
                                    .child(icon("git-branch", 13.0, t.muted))
                                    .child(
                                        div()
                                            .font_family(REPOGLANCE_FONT_SANS)
                                            .text_size(px(11.5))
                                            .truncate()
                                            .child(branch),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_color(status.fg)
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .w(px(7.0))
                                            .h(px(7.0))
                                            .rounded_full()
                                            .bg(status.fg),
                                    )
                                    .child(word),
                            ),
                    ),
            )
            .child(
                div()
                    .id("repo-drawer-close")
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .w(px(30.0))
                    .h(px(30.0))
                    .rounded(px(8.0))
                    .text_color(t.text2)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.hover))
                    .on_click(cx.listener(|this, _event, _window, cx| this.close_repo_drawer(cx)))
                    .child(icon("x", 16.0, t.text2)),
            )
    }

    /// Remote-sync summary with the Pull / Push actions that really apply.
    #[allow(dead_code)]
    fn drawer_sync_banner(
        &mut self,
        repo: &Repository,
        t: RepoglanceTokens,
        cx: &mut Context<Self>,
    ) -> Div {
        let sync = DrawerSync::of(repo);
        let pair = sync.pair(&t);
        let op = self.repo_op(&repo.id);

        let mut actions = div().flex().items_center().gap(px(6.0));
        if repo.has_remote && repo.behind_count > 0 {
            let target = repo.clone();
            let leading: AnyElement = if op == Some(RepoOp::Pull) {
                spinner_at(
                    format!("repo-drawer-pull-{}", repo.id),
                    "refresh-cw",
                    15.0,
                    t.on_accent,
                )
                .into_any_element()
            } else {
                icon("arrow-down", 15.0, t.on_accent).into_any_element()
            };
            actions = actions.child(
                drawer_sync_button(
                    &t,
                    "repo-drawer-pull",
                    leading,
                    format!("Pull {}", repo.behind_count),
                    t.behind.fg,
                )
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    if this.repo_op(&target.id).is_some() {
                        return;
                    }
                    this.pull_repo(&target, cx);
                })),
            );
        }
        if repo.has_remote && repo.ahead_count > 0 {
            let target = repo.clone();
            let leading: AnyElement = if op == Some(RepoOp::Push) {
                spinner_at(
                    format!("repo-drawer-push-{}", repo.id),
                    "refresh-cw",
                    15.0,
                    t.on_accent,
                )
                .into_any_element()
            } else {
                icon("arrow-up", 15.0, t.on_accent).into_any_element()
            };
            actions = actions.child(
                drawer_sync_button(
                    &t,
                    "repo-drawer-push",
                    leading,
                    format!("Push {}", repo.ahead_count),
                    t.ahead.fg,
                )
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    if this.repo_op(&target.id).is_some() {
                        return;
                    }
                    this.push_repo(&target, cx);
                })),
            );
        }

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .min_h(px(52.0))
            .py(px(10.0))
            .pl(px(14.0))
            .pr(px(10.0))
            .rounded(px(12.0))
            .bg(pair.bg)
            .text_color(pair.fg)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .min_w(px(0.0))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(W_BOLD)
                            .child(sync.word()),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .opacity(0.85)
                            .child(sync.line(repo)),
                    ),
            )
            .child(actions)
    }

    /// Commit message field plus the commit action under the changed files.
    fn drawer_composer(
        &mut self,
        repo: &Repository,
        t: RepoglanceTokens,
        cx: &mut Context<Self>,
    ) -> Div {
        let message = self.field_state(FieldId::CommitMessage).clone();
        let focus = self.field_focus(FieldId::CommitMessage);
        let count = repo.uncommitted_files.len();
        let placeholder = format!("Update {}", plural(count as i32, "file"));
        let accent = t.accent;

        let message_field = div()
            .id("repo-drawer-message")
            .flex()
            .flex_col()
            .w_full()
            .min_h(px(64.0))
            .px(px(10.0))
            .py(px(9.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(t.line)
            .bg(t.field)
            .text_color(t.text)
            .text_size(px(13.0))
            .cursor_text()
            .track_focus(&focus)
            .focus(move |s| s.border_color(accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _event, window, cx| {
                    // This press belongs to the field, so the root handler
                    // must not blur it again.
                    this.text_click_claimed = true;
                    window.focus(&this.field_focus(FieldId::CommitMessage), cx);
                    this.field_state_mut(FieldId::CommitMessage).end();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, event, _window, cx| {
                let outcome = {
                    let state = this.field_state_mut(FieldId::CommitMessage);
                    apply_field_key(state, event, cx)
                };
                match outcome {
                    FieldKey::Ignored => return,
                    FieldKey::Changed => cx.notify(),
                    FieldKey::Submit => this.commit_selected(cx),
                    FieldKey::Cancel => this.close_repo_drawer(cx),
                }
                cx.stop_propagation();
            }))
            .child(if message.value.is_empty() {
                div()
                    .text_color(t.muted)
                    .child(placeholder)
                    .into_any_element()
            } else {
                div().child(message.value.clone()).into_any_element()
            });

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .mt(px(8.0))
            .child(message_field)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(t.muted)
                            .child("⌘↩ to commit"),
                    )
                    .child(
                        div()
                            .id("repo-drawer-commit")
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(32.0))
                            .px(px(14.0))
                            .rounded(px(8.0))
                            .bg(t.accent)
                            .text_color(t.on_accent)
                            .text_size(px(13.0))
                            .font_weight(W_SEMIBOLD)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                            .on_click(
                                cx.listener(|this, _event, _window, cx| this.commit_selected(cx)),
                            )
                            .child(format!("Commit {}", plural(count as i32, "file"))),
                    ),
            )
    }

    /// Footer: fetch freshness on the left, the real repository actions right.
    fn drawer_footer(
        &mut self,
        repo: &Repository,
        t: RepoglanceTokens,
        cx: &mut Context<Self>,
    ) -> Div {
        let op = self.repo_op(&repo.id);
        let fetched = self
            .repo_fetch_age(&repo.id)
            .unwrap_or_else(|| fetched_label(repo));
        let mut footer = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .py(px(12.0))
            .pl(px(20.0))
            .pr(px(16.0))
            .border_t_1()
            .border_color(t.line)
            .bg(t.tool)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(t.muted)
                    .child(format!("Fetched {fetched}")),
            );

        let fetch_target = repo.clone();
        let fetch_leading: AnyElement = if op == Some(RepoOp::Fetch) {
            spinner_at(
                format!("repo-drawer-fetch-{}", repo.id),
                "refresh-cw",
                14.0,
                t.text2,
            )
            .into_any_element()
        } else {
            icon("refresh-cw", 14.0, t.text2).into_any_element()
        };
        footer = footer.child(
            drawer_chip(t, "repo-drawer-fetch", fetch_leading, "Fetch").on_click(cx.listener(
                move |this, _event, _window, cx| {
                    if this.repo_op(&fetch_target.id).is_some() {
                        return;
                    }
                    this.fetch_repo(&fetch_target, cx);
                },
            )),
        );

        let recover_id = repo.id.clone();
        footer = footer.child(
            drawer_chip(
                t,
                "repo-drawer-recover",
                icon("rotate-ccw", 14.0, t.text2).into_any_element(),
                "Recover",
            )
            .on_click(cx.listener(move |this, _event, _window, cx| {
                this.open_recovery_modal(&recover_id, cx);
            })),
        );

        let terminal_id = repo.id.clone();
        footer = footer.child(
            drawer_chip(
                t,
                "repo-drawer-terminal",
                icon("terminal", 14.0, t.text2).into_any_element(),
                "Terminal",
            )
            .on_click(cx.listener(move |this, _event, _window, cx| {
                this.open_repo_terminal(&terminal_id, cx)
            })),
        );

        if repo.has_remote {
            let github_id = repo.id.clone();
            footer = footer.child(
                drawer_chip(
                    t,
                    "repo-drawer-github",
                    icon("external-link", 14.0, t.text2).into_any_element(),
                    "GitHub",
                )
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    this.open_repo_remote(&github_id, cx);
                })),
            );
        }

        footer
    }
}

// ---- pure helpers --------------------------------------------------------

/// Which remote-sync state the banner paints.
///
/// [`RepoSyncState`] has no diverged variant, so divergence is derived from
/// the two real counts; a repository without a remote or upstream never
/// claims to be in sync with an `origin` it does not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrawerSync {
    Synced,
    Behind,
    Ahead,
    Diverged,
    NoUpstream,
    LocalOnly,
}

impl DrawerSync {
    fn of(repo: &Repository) -> Self {
        if !repo.has_remote {
            return Self::LocalOnly;
        }
        if repo.ahead_count > 0 && repo.behind_count > 0 {
            return Self::Diverged;
        }
        if repo.behind_count > 0 || repo.sync_state == RepoSyncState::Behind {
            return Self::Behind;
        }
        if repo.ahead_count > 0 || repo.sync_state == RepoSyncState::Ahead {
            return Self::Ahead;
        }
        if !repo.has_upstream || repo.is_detached {
            return Self::NoUpstream;
        }
        Self::Synced
    }

    fn pair(self, t: &RepoglanceTokens) -> StatusPair {
        match self {
            Self::Synced => t.ok,
            Self::Behind => t.behind,
            Self::Ahead => t.ahead,
            Self::Diverged => t.diverged,
            Self::NoUpstream => t.clean,
            Self::LocalOnly => t.clean,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Synced => "Synced",
            Self::Behind => "Behind",
            Self::Ahead => "Ahead",
            Self::Diverged => "Diverged",
            Self::NoUpstream => "Local",
            Self::LocalOnly => "Local",
        }
    }

    fn line(self, repo: &Repository) -> String {
        match self {
            Self::Synced => format!("Up to date with origin/{}", repo.current_branch),
            Self::Behind => {
                let commits = plural(repo.behind_count, "commit");
                if repo.has_upstream && !repo.is_detached {
                    format!("{commits} on origin/{}", repo.current_branch)
                } else {
                    format!("{commits} on the remote")
                }
            }
            Self::Ahead => format!("{} to push", plural(repo.ahead_count, "local commit")),
            Self::Diverged => format!(
                "{} to pull, {} to push",
                plural(repo.behind_count, "commit"),
                repo.ahead_count.max(0)
            ),
            Self::NoUpstream => "No upstream branch".to_string(),
            Self::LocalOnly => "No remote configured".to_string(),
        }
    }
}

/// The dot and word in the header: a real working-tree state, never a CI
/// result Vantage does not have.
fn header_status(repo: &Repository, t: &RepoglanceTokens) -> (StatusPair, &'static str) {
    if repo.sync_state == RepoSyncState::Conflict {
        return (t.diverged, "Conflicts");
    }
    if repo.ahead_count > 0 && repo.behind_count > 0 {
        return (t.diverged, "Diverged");
    }
    if repo.behind_count > 0 || repo.sync_state == RepoSyncState::Behind {
        return (t.behind, "Behind remote");
    }
    if !repo.uncommitted_files.is_empty() || repo.sync_state == RepoSyncState::Modified {
        return (t.dirty, "Local changes");
    }
    if repo.ahead_count > 0 || repo.sync_state == RepoSyncState::Ahead {
        return (t.ahead, "Ahead of remote");
    }
    if !repo.has_remote {
        return (t.clean, "Local only");
    }
    if !repo.has_upstream || repo.is_detached {
        return (t.clean, "No upstream");
    }
    (t.ok, "Up to date")
}

fn branch_label(repo: &Repository) -> String {
    if repo.is_detached {
        "detached HEAD".to_string()
    } else if repo.current_branch.trim().is_empty() {
        "no branch".to_string()
    } else {
        repo.current_branch.clone()
    }
}

fn plural(count: i32, noun: &str) -> String {
    let count = count.max(0);
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

/// The footer's freshness label, from the snapshot the overview already has.
fn fetched_label(repo: &Repository) -> String {
    let candidates = [
        Some(repo.last_activity_label.as_str()),
        repo.recent_commits
            .first()
            .map(|commit| commit.relative_time.as_str()),
    ];
    for raw in candidates.into_iter().flatten() {
        let raw = raw.trim();
        if !raw.is_empty() && raw != "-" && !raw.eq_ignore_ascii_case("no commits") {
            return raw.to_string();
        }
    }
    "recently".to_string()
}

fn drawer_missing(t: RepoglanceTokens) -> AnyElement {
    div()
        .debug_selector(|| "repo-drawer-missing".to_string())
        .flex()
        .items_center()
        .justify_center()
        .size_full()
        .bg(t.tile)
        .text_color(t.muted)
        .font_family(REPOGLANCE_FONT_SANS)
        .text_size(px(13.0))
        .child("This repository is no longer in the workspace.")
        .into_any_element()
}

fn drawer_section(t: RepoglanceTokens, title: String) -> Div {
    div().flex().flex_col().gap(px(4.0)).child(
        div()
            .mb(px(4.0))
            .text_size(px(11.5))
            .font_weight(W_SEMIBOLD)
            .text_color(t.muted)
            .child(title),
    )
}

/// Stack commit rows in one bordered card with a thin divider between rows.
#[allow(dead_code)]
fn drawer_commit_list(t: RepoglanceTokens, rows: impl Iterator<Item = Div>) -> Div {
    let mut list = div()
        .flex()
        .flex_col()
        .rounded(px(10.0))
        .border_1()
        .border_color(t.line)
        .bg(t.tile)
        .overflow_hidden();
    for (index, row) in rows.enumerate() {
        if index > 0 {
            list = list.child(div().h(px(1.0)).flex_shrink_0().bg(t.line));
        }
        list = list.child(row);
    }
    list
}

/// Shared branch list used by both the drawer and the card's branch menu.
pub(crate) fn render_branch_list(
    t: RepoglanceTokens,
    branches: &[BranchInfo],
    repo_id: &str,
    id_prefix: &str,
    in_menu: bool,
    cx: &mut Context<VantageApp>,
) -> AnyElement {
    let default_branch = branches.iter().find(|branch| branch.is_default);
    let rest: Vec<&BranchInfo> = branches
        .iter()
        .filter(|branch| !branch.is_default)
        .collect();
    let recent_count = rest.len().min(5);
    let (recent, other) = rest.split_at(recent_count);

    let mut groups = div().flex().flex_col().gap(px(14.0));
    if let Some(branch) = default_branch {
        groups = groups.child(drawer_branch_group(
            t,
            "Default Branch",
            std::iter::once(branch),
            repo_id,
            id_prefix,
            in_menu,
            cx,
        ));
    }
    if !recent.is_empty() {
        groups = groups.child(drawer_branch_group(
            t,
            "Recent Branches",
            recent.iter().copied(),
            repo_id,
            id_prefix,
            in_menu,
            cx,
        ));
    }
    if !other.is_empty() {
        groups = groups.child(drawer_branch_group(
            t,
            "Other Branches",
            other.iter().copied(),
            repo_id,
            id_prefix,
            in_menu,
            cx,
        ));
    }
    if in_menu {
        groups.into_any_element()
    } else {
        div()
            .child(groups)
            .with_animation(
                ElementId::Name(SharedString::from(format!("{id_prefix}-branches-anim"))),
                Animation::new(std::time::Duration::from_millis(if cfg!(test) {
                    1
                } else {
                    160
                }))
                .with_easing(ease_out_quint()),
                |el, delta| el.opacity(if cfg!(test) { 1.0 } else { delta }),
            )
            .into_any_element()
    }
}

/// One titled group of branches ("Default Branch", "Recent Branches", ...).
#[allow(clippy::too_many_arguments)]
fn drawer_branch_group<'a>(
    t: RepoglanceTokens,
    title: &'static str,
    branches: impl Iterator<Item = &'a BranchInfo>,
    repo_id: &str,
    id_prefix: &str,
    in_menu: bool,
    cx: &mut Context<VantageApp>,
) -> Div {
    let mut group = div().flex().flex_col().gap(px(2.0)).child(
        div()
            .mb(px(4.0))
            .px(px(10.0))
            .text_size(px(13.0))
            .font_weight(W_BOLD)
            .text_color(t.text)
            .child(title),
    );
    for branch in branches {
        group = group.child(drawer_branch_row(
            t, branch, repo_id, id_prefix, in_menu, cx,
        ));
    }
    group
}

/// Local branch row: check when checked out, branch icon otherwise, age right.
/// Clicking another branch switches to it.
fn drawer_branch_row(
    t: RepoglanceTokens,
    branch: &BranchInfo,
    repo_id: &str,
    id_prefix: &str,
    in_menu: bool,
    cx: &mut Context<VantageApp>,
) -> Stateful<Div> {
    let icon_color = if branch.is_current { t.text } else { t.text2 };
    let mut row = div()
        .id(gpui::SharedString::from(format!(
            "{id_prefix}-branch-{repo_id}-{}",
            branch.name
        )))
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .when(branch.is_current, move |row| row.bg(t.hover))
        .hover(move |s| s.bg(t.hover))
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .w(px(18.0))
                .h(px(18.0))
                .child(icon(
                    if branch.is_current {
                        "check"
                    } else {
                        "git-branch"
                    },
                    15.0,
                    icon_color,
                )),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .font_family(REPOGLANCE_FONT_SANS)
                .text_size(px(13.0))
                .font_weight(W_MEDIUM)
                .text_color(t.text)
                .truncate()
                .child(branch.name.clone()),
        )
        .when(!branch.last_commit_time.trim().is_empty(), |row| {
            row.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.5))
                    .text_color(t.muted)
                    .child(branch.last_commit_time.clone()),
            )
        });
    if !branch.is_current {
        let switch_repo = repo_id.to_string();
        let switch_branch = branch.name.clone();
        row = row
            .cursor_pointer()
            .on_click(cx.listener(move |this, _e, _w, cx| {
                if in_menu {
                    this.close_file_menu(cx);
                }
                this.switch_branch(&switch_repo, &switch_branch, cx);
            }));
    }
    row
}

#[allow(dead_code)]
/// Worktree row with its branch, path and status badges.
fn drawer_worktree_row(
    t: RepoglanceTokens,
    worktree: &vantage_core::git::worktrees::WorktreeInfo,
    cx: &mut Context<VantageApp>,
) -> Stateful<Div> {
    let branch = worktree.display_branch();
    let open_path = worktree.path.clone();
    let mut row = div()
        .id(SharedString::from(format!(
            "repo-drawer-worktree-{}",
            worktree.path
        )))
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .hover(move |s| s.bg(t.hover))
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .w(px(18.0))
                .h(px(18.0))
                .child(icon(
                    if worktree.is_main {
                        "folder"
                    } else {
                        "git-branch"
                    },
                    15.0,
                    if worktree.is_main { t.text2 } else { t.accent },
                )),
        )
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
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .font_family(REPOGLANCE_FONT_SANS)
                                .text_size(px(13.0))
                                .font_weight(W_MEDIUM)
                                .text_color(t.text)
                                .truncate()
                                .child(branch),
                        )
                        .when(worktree.is_main, |row| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(t.behind.bg)
                                    .text_color(t.behind.fg)
                                    .text_size(px(10.0))
                                    .font_weight(W_SEMIBOLD)
                                    .child("Main"),
                            )
                        })
                        .when(worktree.missing, |row| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(t.diverged.bg)
                                    .text_color(t.diverged.fg)
                                    .text_size(px(10.0))
                                    .font_weight(W_SEMIBOLD)
                                    .child("Folder missing"),
                            )
                        }),
                )
                .child(
                    div()
                        .font_family(REPOGLANCE_FONT_MONO)
                        .text_size(px(11.0))
                        .text_color(t.muted)
                        .truncate()
                        .child(worktree.path.clone()),
                ),
        );
    if !worktree.missing {
        row = row
            .cursor_pointer()
            .on_click(cx.listener(move |this, _e, _w, cx| {
                this.open_worktree(&open_path, cx);
            }));
    }
    row
}

#[allow(dead_code)]
fn drawer_commit_row(
    t: RepoglanceTokens,
    icon_name: &'static str,
    icon_color: Rgba,
    commit: &CommitEntry,
) -> Div {
    let author = commit.author.trim().to_string();

    div()
        .flex()
        .items_start()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(10.0))
        .hover(move |s| s.bg(t.hover))
        .child(
            div()
                .flex_shrink_0()
                .mt(px(1.0))
                .child(icon(icon_name, 14.0, icon_color)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(13.0))
                                .font_weight(W_SEMIBOLD)
                                .text_color(t.text)
                                .truncate()
                                .child(commit.message.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.5))
                                .text_color(t.muted)
                                .child(commit.relative_time.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w(px(0.0))
                        .text_size(px(11.5))
                        .text_color(t.muted)
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(REPOGLANCE_FONT_MONO)
                                .text_size(px(11.0))
                                .child(commit.sha.clone()),
                        )
                        .when(!author.is_empty(), |line| {
                            line.child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(3.0))
                                    .h(px(3.0))
                                    .rounded_full()
                                    .bg(t.text_muted),
                            )
                            .child(div().min_w(px(0.0)).truncate().child(author.clone()))
                        }),
                ),
        )
}

fn drawer_file_row(t: RepoglanceTokens, file: &ChangedFile) -> Div {
    let pair = file_pair(&t, file.status);
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .hover(move |s| s.bg(t.hover))
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(5.0))
                .bg(pair.bg)
                .text_color(pair.fg)
                .text_size(px(11.0))
                .font_weight(W_BOLD)
                .child(file_status_code(file.status)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .font_family(REPOGLANCE_FONT_MONO)
                .text_size(px(12.0))
                .truncate()
                .child(file.path.clone()),
        )
        .when(file.lfs, |d| {
            d.child(
                div()
                    .flex_shrink_0()
                    .px(px(4.0))
                    .py(px(1.0))
                    .rounded(px(3.0))
                    .bg(t.surface_subtle)
                    .text_size(px(10.5))
                    .text_color(t.text_muted)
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
                    .text_size(px(10.5))
                    .text_color(t.text_muted)
                    .child("submodule"),
            )
        })
}

fn file_pair(t: &RepoglanceTokens, status: FileChangeStatus) -> StatusPair {
    match status {
        FileChangeStatus::Modified => t.dirty,
        FileChangeStatus::Added => t.ok,
        FileChangeStatus::Deleted => t.diverged,
        FileChangeStatus::Untracked => t.clean,
        FileChangeStatus::Conflicted => t.diverged,
    }
}

#[allow(dead_code)]
fn drawer_sync_button(
    t: &RepoglanceTokens,
    id: &'static str,
    leading: AnyElement,
    label: String,
    background: Rgba,
) -> Stateful<Div> {
    let on_fill = t.on_accent;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(5.0))
        .h(px(32.0))
        .pl(px(10.0))
        .pr(px(12.0))
        .rounded(px(8.0))
        .bg(background)
        .text_color(on_fill)
        .text_size(px(13.0))
        .font_weight(W_SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .child(leading)
        .child(label)
}

fn drawer_chip(
    t: RepoglanceTokens,
    id: &'static str,
    leading: AnyElement,
    label: &'static str,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(30.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .bg(t.tile)
        .text_color(t.text2)
        .border_1()
        .border_color(t.line)
        .text_size(px(12.5))
        .font_weight(W_MEDIUM)
        .cursor_pointer()
        .hover(move |s| s.bg(t.hover))
        .child(leading)
        .child(label)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::theme::Theme;

    fn repo() -> Repository {
        Repository {
            id: "repo-1".to_string(),
            name: "vantage".to_string(),
            alias: None,
            workspace: "Projects".to_string(),
            local_path: "/tmp/vantage".to_string(),
            head_sha: None,
            has_remote: true,
            stash_count: 0,
            current_branch: "main".to_string(),
            branch_count: 0,
            worktree_count: 0,
            author: None,
            sync_state: RepoSyncState::Clean,
            operation: None,
            ahead_count: 0,
            behind_count: 0,
            has_upstream: true,
            is_detached: false,
            last_activity_label: "2m ago".to_string(),
            last_activity_minutes: 2,
            last_opened_minutes: None,
            uncommitted_files: Vec::new(),
            branches: Vec::new(),
            recent_commits: Vec::new(),
            tags: Vec::new(),
            worktrees: Vec::new(),
            uses_lfs: false,
            lfs: None,
            submodules: Vec::new(),
            local_only_commits: HashSet::new(),
        }
    }

    #[test]
    fn counts_read_naturally_and_never_go_negative() {
        assert_eq!(plural(1, "file"), "1 file");
        assert_eq!(plural(3, "commit"), "3 commits");
        assert_eq!(plural(0, "commit"), "0 commits");
        assert_eq!(plural(-2, "commit"), "0 commits");
    }

    #[test]
    fn divergence_is_derived_from_the_real_counts() {
        let t = Theme::light().repoglance;
        let mut row = repo();
        row.ahead_count = 1;
        row.behind_count = 2;

        assert_eq!(DrawerSync::of(&row), DrawerSync::Diverged);
        assert_eq!(DrawerSync::Diverged.word(), "Diverged");
        assert_eq!(
            DrawerSync::Diverged.line(&row),
            "2 commits to pull, 1 to push"
        );
        assert_eq!(DrawerSync::Diverged.pair(&t), t.diverged);
        assert_eq!(header_status(&row, &t).1, "Diverged");
    }

    #[test]
    fn a_repository_without_a_remote_never_claims_origin() {
        let t = Theme::light().repoglance;
        let mut row = repo();
        row.has_remote = false;

        assert_eq!(DrawerSync::of(&row), DrawerSync::LocalOnly);
        assert_eq!(DrawerSync::LocalOnly.line(&row), "No remote configured");
        assert_eq!(header_status(&row, &t).1, "Local only");
    }

    #[test]
    fn a_branch_without_an_upstream_is_not_called_synced() {
        let t = Theme::light().repoglance;
        let mut row = repo();
        row.has_upstream = false;

        assert_eq!(DrawerSync::of(&row), DrawerSync::NoUpstream);
        assert_eq!(DrawerSync::NoUpstream.line(&row), "No upstream branch");
        assert_eq!(header_status(&row, &t).1, "No upstream");
    }

    #[test]
    fn the_fetch_label_falls_back_instead_of_showing_an_empty_stamp() {
        let mut row = repo();
        row.last_activity_label = " ".to_string();
        assert_eq!(fetched_label(&row), "recently");

        row.last_activity_label = "no commits".to_string();
        assert_eq!(fetched_label(&row), "recently");

        row.last_activity_label = "5m ago".to_string();
        assert_eq!(fetched_label(&row), "5m ago");
    }
}
