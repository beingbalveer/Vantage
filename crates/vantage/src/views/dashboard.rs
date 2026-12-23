//! Repository overview, restyled to the RepoGlance Overview v2 design.
//!
//! The page is a native window: the design's outer desk and window frame map
//! onto the real macOS window (real traffic lights, no fake inset), so the
//! header is a full-bleed 52 px tool bar and the body is one scrolling column.
//!
//! - Header: the inventory search (same
//!   `repo_search` state and ⌘K focus target as before), a live indicator,
//!   refresh, add repository, settings and account.
//! - Body: the group filter row (backed by real repository state), a live
//!   summary with a batch pull action, and the responsive tile grid.
//! - Tile: identity + branch with the sync pill (status and real pull/push
//!   actions) in the top-right corner, real signal chips (changes, stashes), a
//!   detail line and the action footer. Clicking a tile opens the full-screen workbench; the footer's
//!   panel icon opens the repository drawer, whose shell (scrim + card) is
//!   painted by this view around `render_repo_drawer`.
//!
//! Everything is driven by [`Repository`] data; PR, CI and review slots from
//! the mockup are omitted because Vantage has no hosting-provider connection.

use std::cmp::Ordering;
use std::time::Duration;

use gpui::{
    div, ease_out_quint, point, prelude::*, px, Animation, AnimationExt, AnyElement, BoxShadow,
    ClickEvent, Context, Div, ElementId, FontWeight, IntoElement, MouseButton, Render, Rgba,
    SharedString, Stateful, Styled, Window,
};

use crate::app::{recent_key, FieldId, RepoOp, SummaryFilter, VantageApp, TEXT_FIELD_KEY_CONTEXT};
use crate::icons::icon as glyph;
use crate::model::{FileChangeStatus, RepoSyncState, Repository};
use crate::settings::SortOrder;
use crate::theme::{
    alpha, RepoglanceTokens, Theme, REPOGLANCE_FONT_SANS, W_MEDIUM, W_REGULAR, W_SEMIBOLD,
};
use crate::ui::DelayedTooltip;
use crate::ui::{label_tooltip, spinner_at, FieldState, FieldVariant, Txt};

/// Window left inset that keeps the header clear of the macOS traffic lights.
const MACOS_TRAFFIC_LIGHT_CLEARANCE: f32 = 84.0;
const HEADER_PAD_X: f32 = 16.0;
const HEADER_GAP: f32 = 14.0;
const HEADER_MIN_HEIGHT: f32 = 52.0;
const BODY_PAD_X: f32 = 24.0;
const BODY_PAD_TOP: f32 = 12.0;
const BODY_PAD_BOTTOM: f32 = 16.0;
const BODY_GAP: f32 = 14.0;
const GRID_GAP: f32 = 12.0;
const MIN_TILE_WIDTH: f32 = 290.0;
const TILE_RADIUS: f32 = 14.0;
const TILE_PADDING: f32 = 12.0;
const TILE_BORDER: f32 = 1.0;
const TILE_HEADER_GAP: f32 = 10.0;
const TILE_GAP: f32 = 8.0;
const TILE_SYNC_SLOT: f32 = 112.0;
const TILE_NAME_SIZE: f32 = 15.0;
const TILE_HEADER_MIN_HEIGHT: f32 = 39.0;
const SYNC_STRIP_RADIUS: f32 = 8.0;
const SYNC_STRIP_HEIGHT: f32 = TILE_HEADER_MIN_HEIGHT;
const SYNC_ACTION_HEIGHT: f32 = 26.0;
const TILE_DIVIDER_HEIGHT: f32 = 1.0;
const SIGNAL_CHIP_HEIGHT: f32 = 24.0;
const DETAIL_MIN_HEIGHT: f32 = 16.0;
const FOOTER_PAD_TOP: f32 = 6.0;
const ACTION_HEIGHT: f32 = 28.0;
const ACTION_RADIUS: f32 = 8.0;

/// Every overview card uses this fixed height; extra rows scroll vertically.
const TILE_FIXED_HEIGHT: f32 = 184.0;
const DRAWER_MAX_WIDTH: f32 = 440.0;

/// Payload for dragging a repository card in the overview grid.
#[derive(Clone)]
struct RepoDrag {
    id: String,
    repo: Repository,
    tile_width: f32,
}

/// Full-size card that follows the pointer from the exact grab point while a
/// repository tile is dragged.
struct RepoDragPreview {
    repo: Repository,
    theme: Theme,
    tile_width: f32,
}

impl Render for RepoDragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let g = self.theme.repoglance;
        let repo = &self.repo;
        let kind = sync_kind(repo);
        let pair = sync_pair(g, kind);
        let (sync_icon, sync_word) = sync_icon_word(kind);
        let branch = if repo.is_detached {
            "detached HEAD".to_string()
        } else {
            repo.current_branch.clone()
        };

        let mut signal_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .min_h(px(SIGNAL_CHIP_HEIGHT));
        let files = repo.uncommitted_files.len();
        if files > 0 {
            signal_row = signal_row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(SIGNAL_CHIP_HEIGHT))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(g.dirty.bg)
                    .fg(g.dirty.fg)
                    .text_size(px(12.5))
                    .font_weight(W_SEMIBOLD)
                    .child(glyph("file-text", 14.0, g.dirty.fg))
                    .child(files.to_string()),
            );
        }
        if repo.branch_count > 0 {
            signal_row = signal_row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(SIGNAL_CHIP_HEIGHT))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(g.behind.bg)
                    .fg(g.behind.fg)
                    .text_size(px(12.5))
                    .font_weight(W_SEMIBOLD)
                    .child(glyph("git-branch", 14.0, g.behind.fg))
                    .child(repo.branch_count.to_string()),
            );
        }
        if repo.worktree_count > 1 {
            signal_row = signal_row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(SIGNAL_CHIP_HEIGHT))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(g.merged.bg)
                    .fg(g.merged.fg)
                    .text_size(px(12.5))
                    .font_weight(W_SEMIBOLD)
                    .child(glyph("layers", 14.0, g.merged.fg))
                    .child(repo.worktree_count.to_string()),
            );
        }

        let mut footer_actions = div().flex().items_center().gap(px(2.0));
        for icon_name in ["refresh-cw", "terminal"] {
            footer_actions = footer_actions.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(ACTION_HEIGHT))
                    .h(px(ACTION_HEIGHT))
                    .rounded(px(7.0))
                    .child(glyph(icon_name, 16.0, g.muted)),
            );
        }
        if repo.has_remote {
            footer_actions = footer_actions.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(ACTION_HEIGHT))
                    .h(px(ACTION_HEIGHT))
                    .rounded(px(7.0))
                    .child(glyph("external-link", 16.0, g.muted)),
            );
        }
        footer_actions = footer_actions.child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(ACTION_HEIGHT))
                .h(px(ACTION_HEIGHT))
                .rounded(px(7.0))
                .child(glyph("panel-right", 16.0, g.muted)),
        );

        div()
            .flex()
            .flex_col()
            .gap(px(TILE_GAP))
            .w(px(self.tile_width))
            .h(px(TILE_FIXED_HEIGHT))
            .p(px(TILE_PADDING))
            .rounded(px(TILE_RADIUS))
            .border_1()
            .border_color(g.accent)
            .bg(g.tile)
            .shadow_sm()
            .overflow_hidden()
            .font_family(REPOGLANCE_FONT_SANS)
            .text_size(px(13.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(TILE_HEADER_GAP))
                    .min_w(px(0.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .text_size(px(TILE_NAME_SIZE))
                                    .line_height(px(19.0))
                                    .font_weight(W_SEMIBOLD)
                                    .fg(g.text)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .child(repo.name.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w(px(0.0))
                                    .child(glyph("git-branch", 13.0, g.text2))
                                    .child(
                                        sans(12.5, W_MEDIUM, g.text2)
                                            .min_w(px(0.0))
                                            .truncate()
                                            .child(branch),
                                    )
                                    .child(glyph("chevron-down", 12.0, g.muted)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .h(px(SYNC_STRIP_HEIGHT))
                            .flex_shrink_0()
                            .px(px(8.0))
                            .rounded(px(SYNC_STRIP_RADIUS))
                            .bg(pair.bg)
                            .fg(pair.fg)
                            .child(glyph(sync_icon, 16.0, pair.fg))
                            .child(
                                sans(12.5, W_SEMIBOLD, pair.fg)
                                    .whitespace_nowrap()
                                    .child(sync_word),
                            ),
                    ),
            )
            .child(div().w_full().h(px(TILE_DIVIDER_HEIGHT)).bg(g.line))
            .when(
                files > 0 || repo.branch_count > 0 || repo.worktree_count > 1,
                |card| card.child(signal_row),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_h(px(DETAIL_MIN_HEIGHT))
                    .flex_1()
                    .child(
                        sans(12.5, W_REGULAR, g.text2)
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .child(tile_detail(repo)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .mt_auto()
                    .pt(px(FOOTER_PAD_TOP))
                    .border_t_1()
                    .border_color(g.line)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w(px(140.0))
                            .child(glyph("clock", 13.0, g.muted))
                            .child(sans(12.0, W_REGULAR, g.muted).child("Dragging to reorder")),
                    )
                    .child(footer_actions),
            )
            .into_any_element()
    }
}

/// Open/close animation for the repository drawer. Tests use a tiny duration
/// and force the final frame so geometry assertions see the settled drawer.
pub(crate) const DRAWER_ANIM_MS: u64 = if cfg!(test) { 1 } else { 220 };

impl VantageApp {
    /// Render the repository overview: header, scrolling body and, when open,
    /// the repository drawer painted above both.
    pub fn render_repo_tiles_dashboard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let g = theme.repoglance;
        let header = self.render_overview_header(theme, window, cx);
        let body = self.render_overview_body(theme, window, cx);
        let window_width = f32::from(window.bounds().size.width);
        let drawer = self.render_repo_drawer_overlay(theme, window_width, cx);

        div()
            .debug_selector(|| "repo-tiles-dashboard".to_string())
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(g.win)
            .fg(g.text)
            .font_family(REPOGLANCE_FONT_SANS)
            .text_size(px(13.0))
            .child(header)
            .child(body)
            .when_some(drawer, |dashboard, drawer| dashboard.child(drawer))
    }

    // ---- Header ----------------------------------------------------------

    fn render_overview_header(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> Div {
        let g = theme.repoglance;
        let left_pad = header_pad_left(window);

        // Empty stretches of the header drag the window, like the old top bar.
        // Painted first so every control above it wins the pointer.
        let drag_layer = div()
            .id("overview-header-drag")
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
            }));

        let search = self.render_overview_search(theme, window, cx);
        let spacer = div().flex_1().min_w(px(0.0));

        let mut actions = div().flex().items_center().gap(px(2.0)).flex_shrink_0();
        if let Some(live) = live_indicator(self, g) {
            actions = actions.child(live);
        }
        if let Some(tooltip) = self.update_state.update_tooltip() {
            actions = actions.child(
                icon_action(
                    "overview-update",
                    "download",
                    17.0,
                    g.accent,
                    32.0,
                    30.0,
                    g.hover,
                    cx,
                    |this, _e, _w, cx| this.open_update_dialog(cx),
                )
                .debug_selector(|| "overview-update".to_string())
                .app_tooltip(crate::ui::text_tooltip(theme, tooltip)),
            );
        }
        actions = actions
            .child(
                icon_action(
                    "overview-refresh",
                    "refresh-cw",
                    17.0,
                    g.text2,
                    32.0,
                    30.0,
                    g.hover,
                    cx,
                    |this, _e, _w, cx| this.fetch_all_quiet(cx),
                )
                .app_tooltip(label_tooltip(theme, "Fetch all repositories now")),
            )
            .child(
                icon_action(
                    "overview-add-repo",
                    "plus",
                    17.0,
                    g.text2,
                    32.0,
                    30.0,
                    g.hover,
                    cx,
                    |this, _e, window, cx| {
                        this.open_add_modal(cx);
                        window.focus(&this.field_focus(FieldId::ModalPath), cx);
                    },
                )
                .app_tooltip(label_tooltip(theme, "Add repository (⌘O)")),
            )
            .child(
                icon_action(
                    "overview-settings",
                    "settings",
                    17.0,
                    g.text2,
                    32.0,
                    30.0,
                    g.hover,
                    cx,
                    |this, _e, _w, cx| this.open_settings(cx),
                )
                .app_tooltip(label_tooltip(theme, "Settings (⌘,)")),
            );

        div()
            .relative()
            .w_full()
            .flex_shrink_0()
            .bg(g.tool)
            .border_b_1()
            .border_color(g.line)
            .child(drag_layer)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(HEADER_GAP))
                    .w_full()
                    .min_w(px(0.0))
                    .min_h(px(HEADER_MIN_HEIGHT))
                    .pl(px(left_pad))
                    .pr(px(HEADER_PAD_X))
                    .py(px(8.0))
                    .child(search)
                    .child(spacer)
                    .child(actions),
            )
    }

    /// The inventory search, restyled to the mockup's 32 px field while still
    /// editing `repo_search` through the same focus handle and key handling.
    fn render_overview_search(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let g = theme.repoglance;
        let focus = self.field_focus(FieldId::RepoSearch);
        let focused = focus.is_focused(window);
        let state = &self.repo_search;

        if focused {
            state
                .scroll_handle()
                .scroll_to_item(search_caret_index(state));
        } else {
            state.scroll_handle().set_offset(point(px(0.0), px(0.0)));
        }

        let caret = || div().w(px(1.0)).h(px(15.0)).flex_shrink_0().bg(g.text);
        let span = |text: String| div().flex_shrink_0().whitespace_nowrap().child(text);

        let mut text_row = div()
            .id("overview-search-text")
            .flex()
            .items_center()
            .flex_1()
            .min_w(px(0.0))
            .overflow_x_scroll()
            .track_scroll(state.scroll_handle())
            .fg(if state.value.is_empty() && !focused {
                g.muted
            } else {
                g.text
            });

        if state.value.is_empty() {
            let placeholder = || {
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .fg(g.muted)
                    .child("Search repos, branches, accounts")
            };
            text_row = if focused {
                text_row.child(caret()).child(placeholder())
            } else {
                text_row.child(placeholder())
            };
        } else if !focused {
            text_row = text_row.child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .child(state.value.clone()),
            );
        } else if let (Some((start, _)), Some((head, selected, tail))) =
            (state.selection(), state.split_selection())
        {
            if state.caret == start {
                text_row = text_row.child(caret());
            }
            text_row = text_row
                .child(span(head))
                .child(span(selected).rounded(px(2.0)).bg(alpha(g.accent, 0.20)));
            if state.caret != start {
                text_row = text_row.child(caret());
            }
            text_row = text_row.child(span(tail));
        } else {
            let (before, after) = state.split();
            text_row = text_row
                .child(span(before))
                .child(caret())
                .child(span(after));
        }

        div()
            .id("overview-search")
            .flex()
            .items_center()
            .gap(px(8.0))
            .flex_grow_1()
            .flex_shrink_1()
            .flex_basis(px(260.0))
            .min_w(px(0.0))
            .max_w(px(420.0))
            .ml(px(12.0))
            .h(px(32.0))
            .px(px(10.0))
            .rounded(px(9.0))
            .bg(g.field)
            .fg(g.muted)
            .font_family(REPOGLANCE_FONT_SANS)
            .text_size(px(13.5))
            .child(glyph("search", 16.0, g.muted))
            .child(text_row)
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(5.0))
                    .bg(g.hover)
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(px(11.5))
                    .font_weight(W_MEDIUM)
                    .fg(g.muted)
                    .child("⌘K"),
            )
            .track_focus(&focus)
            .key_context(TEXT_FIELD_KEY_CONTEXT)
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    // This press belongs to a text field, so the window-level
                    // handler must leave focus alone.
                    this.text_click_claimed = true;
                    window.focus(&this.field_focus(FieldId::RepoSearch), cx);
                    let state = this.field_state_mut(FieldId::RepoSearch);
                    if event.click_count >= 2 {
                        state.select_all();
                    } else {
                        state.end();
                    }
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                // Enter jumps into the results instead of submitting.
                if event.keystroke.key == "enter" {
                    this.focus_repo_list(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if this.handle_field_key(FieldId::RepoSearch, event, window, cx) {
                    cx.stop_propagation();
                }
            }))
    }

    // ---- Body ------------------------------------------------------------

    fn render_overview_body(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let window_width = f32::from(window.bounds().size.width);
        let cols = grid_cols_for(window_width);
        let query = self.repo_search.value.trim().to_lowercase();
        let counts = overview_counts_in_group(&self.repos, &self.active_group);
        let mut visible =
            visible_repos(&self.repos, &query, self.summary_filter, &self.active_group);
        sort_tiles(&mut visible, self.settings.sort);

        let filter_row = self.render_overview_filters(theme, counts, window, cx);
        let content: Div = if self.repos.is_empty() {
            self.render_overview_empty(theme, cx)
        } else if visible.is_empty() {
            render_overview_no_matches(theme, &self.repo_search.value)
        } else {
            let selected_id = self.selected_repo_id.clone();
            let mut grid = div()
                .debug_selector(|| "repo-tile-grid".to_string())
                .grid()
                .grid_cols(cols)
                .gap(px(GRID_GAP))
                .w_full()
                .min_w(px(0.0));
            let tile_width =
                (window_width - 2.0 * BODY_PAD_X - f32::from(cols.saturating_sub(1)) * GRID_GAP)
                    / f32::from(cols.max(1));
            for repo in visible {
                let selected = selected_id.as_deref() == Some(repo.id.as_str());
                grid = grid.child(self.render_repo_tile(theme, repo, selected, tile_width, cx));
            }
            grid
        };

        div()
            .debug_selector(|| "repo-tiles-scroll".to_string())
            .id("repo-tiles-scroll")
            .flex_1()
            .w_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&self.repo_list_scroll)
            .on_drop(cx.listener(|this, _dragged: &RepoDrag, _window, cx| {
                this.drag_over_repo = None;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(BODY_GAP))
                    .w_full()
                    .px(px(BODY_PAD_X))
                    .pt(px(BODY_PAD_TOP))
                    .pb(px(BODY_PAD_BOTTOM))
                    .child(filter_row)
                    .child(content),
            )
    }

    fn render_overview_filters(
        &self,
        theme: Theme,
        counts: OverviewCounts,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let g = theme.repoglance;
        let mut nav = div().flex().flex_wrap().items_center().gap(px(8.0));

        let groups = filter_groups(&self.groups, &self.repos);
        let all_groups_count = self
            .repos
            .iter()
            .filter(|repo| tile_matches(repo, "", self.summary_filter))
            .count();
        nav = nav.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(sans(12.0, W_MEDIUM, g.muted).child("Groups")),
        );
        nav = nav.child(self.render_overview_group_chip(
            theme,
            "all".to_string(),
            "tile-filter-all-groups".to_string(),
            Some("layers"),
            "All groups".to_string(),
            all_groups_count,
            self.active_group == "All",
            "All".to_string(),
            "Show repositories from every group".to_string(),
            cx,
        ));
        for group in groups {
            let count = self
                .repos
                .iter()
                .filter(|repo| {
                    repo.workspace == group && tile_matches(repo, "", self.summary_filter)
                })
                .count();
            let debug = format!("tile-filter-group-{group}");
            let tooltip = format!("Show only {group} repositories");
            nav = nav.child(self.render_overview_group_chip(
                theme,
                group.clone(),
                debug,
                None,
                group.clone(),
                count,
                self.active_group == group,
                group,
                tooltip,
                cx,
            ));
        }
        nav = nav.child(
            div()
                .debug_selector(|| "tile-filter-add-group".to_string())
                .id("overview-add-group")
                .flex()
                .items_center()
                .justify_center()
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(999.0))
                .border_1()
                .border_color(if self.is_adding_group {
                    g.accent
                } else {
                    g.line
                })
                .bg(if self.is_adding_group {
                    g.accent
                } else {
                    g.tile
                })
                .cursor_pointer()
                .hover(move |style| style.bg(g.hover))
                .app_tooltip(label_tooltip(theme, "New group"))
                .on_click(cx.listener(|this, _e, _w, cx| this.toggle_new_group(cx)))
                .child(glyph(
                    "plus",
                    14.0,
                    if self.is_adding_group {
                        g.on_accent
                    } else {
                        g.text2
                    },
                )),
        );
        if self.is_adding_group {
            nav = nav.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(div().w(px(150.0)).child(self.text_field(
                        FieldId::NewGroup,
                        "Group name…",
                        FieldVariant::Small,
                        window,
                        cx,
                    )))
                    .child(
                        div()
                            .id("overview-new-group-submit")
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(32.0))
                            .px(px(12.0))
                            .rounded(px(999.0))
                            .bg(g.accent)
                            .fg(g.on_accent)
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .font_weight(W_MEDIUM)
                            .hover(move |style| style.bg(g.accent))
                            .on_click(cx.listener(|this, _e, _w, cx| {
                                let name = this.group_field.value.clone();
                                this.group_field.clear();
                                this.is_adding_group = false;
                                this.create_group(name, cx);
                            }))
                            .child("Add"),
                    ),
            );
        }

        let behind_repos = self
            .repos
            .iter()
            .filter(|repo| repo.behind_count > 0)
            .count();
        let mut right =
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(sans(13.0, W_REGULAR, g.muted).child(if counts.all == 0 {
                    "No repositories".to_string()
                } else {
                    format!("{} of {} need action", counts.attention, counts.all)
                }));
        if behind_repos > 1 {
            right = right.child(
                div()
                    .debug_selector(|| "overview-pull-all".to_string())
                    .id("overview-pull-all")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(ACTION_HEIGHT))
                    .pl(px(10.0))
                    .pr(px(12.0))
                    .rounded(px(ACTION_RADIUS))
                    .bg(g.accent)
                    .fg(g.on_accent)
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(px(13.0))
                    .font_weight(W_SEMIBOLD)
                    .cursor_pointer()
                    .app_tooltip(label_tooltip(theme, "Pull every repository that is behind"))
                    .on_click(cx.listener(|this, _e, _w, cx| this.pull_all_repos(cx)))
                    .child(glyph("arrow-down", 15.0, g.on_accent))
                    .child(format!("Pull all {behind_repos}")),
            );
        }

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .w_full()
            .child(nav)
            .child(right)
    }

    /// One group filter pill in the overview filter row. Groups intersect with
    /// the status filter and the inventory search rather than replacing them.
    #[allow(clippy::too_many_arguments)]
    fn render_overview_group_chip(
        &self,
        theme: Theme,
        id: String,
        debug: String,
        icon_name: Option<&'static str>,
        label: String,
        count: usize,
        active: bool,
        target_group: String,
        tooltip: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let g = theme.repoglance;
        let mut element = div()
            .debug_selector(move || debug.clone())
            .id(SharedString::from(format!("overview-group-chip-{id}")))
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(32.0))
            .px(px(12.0))
            .rounded(px(999.0))
            .font_family(REPOGLANCE_FONT_SANS)
            .text_size(px(13.0))
            .font_weight(W_MEDIUM)
            .cursor_pointer()
            .whitespace_nowrap()
            .bg(if active { g.accent } else { g.tile })
            .fg(if active { g.on_accent } else { g.text2 })
            .border_1()
            .border_color(if active { g.accent } else { g.line })
            .hover(move |style| {
                if active {
                    style.bg(g.accent)
                } else {
                    style.bg(g.hover)
                }
            })
            .app_tooltip(move |_window, cx| {
                cx.new(|_| crate::ui::TextTooltip::new(theme, tooltip.clone()))
                    .into()
            })
            .on_click(cx.listener(move |this, _e, _w, cx| {
                this.select_group(target_group.clone(), cx);
            }));
        if let Some(icon_name) = icon_name {
            element = element.child(glyph(
                icon_name,
                14.0,
                if active { g.on_accent } else { g.text2 },
            ));
        }
        element
            .child(div().child(label))
            .child(div().child(count.to_string()).opacity(0.75))
    }

    fn render_overview_empty(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let g = theme.repoglance;
        let card = div()
            .debug_selector(|| "repo-tiles-empty".to_string())
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .w_full()
            .px(px(16.0))
            .py(px(48.0))
            .border_1()
            .border_dashed()
            .border_color(g.line)
            .rounded(px(14.0));

        if self.is_scanning {
            return card.child(sans(14.0, W_REGULAR, g.muted).child("Scanning repositories…"));
        }

        card.child(sans(14.0, W_REGULAR, g.muted).child("No repositories yet."))
            .child(
                div()
                    .id("tiles-empty-add-repository")
                    .mt(px(14.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .h(px(ACTION_HEIGHT))
                    .px(px(12.0))
                    .rounded(px(ACTION_RADIUS))
                    .bg(g.accent)
                    .fg(g.on_accent)
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(px(13.0))
                    .font_weight(W_SEMIBOLD)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _e, _w, cx| this.open_add_modal(cx)))
                    .child(glyph("plus", 15.0, g.on_accent))
                    .child("Add repository"),
            )
    }

    // ---- Tile ------------------------------------------------------------

    fn render_repo_tile(
        &self,
        theme: Theme,
        repo: &Repository,
        selected: bool,
        tile_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let g = theme.repoglance;
        let tile_anim_id = SharedString::from(format!("repo-tile-anim-{}", repo.id));
        let op = self.repo_op(&repo.id);

        let menu_repo = repo.id.clone();
        let menu_name = repo.name.clone();
        let menu_uncommitted = repo.uncommitted_files.len();
        let menu_stashes = repo.stash_count;

        let name = tile_name(cx, &repo.name, tile_width);
        let name_repo_id = repo.id.clone();
        let name_debug = format!("repo-tile-name-{}", repo.id);
        let name_text_debug = format!("repo-tile-name-text-{}", repo.id);
        let name_button = div()
            .debug_selector(move || name_debug)
            .id(SharedString::from(format!("repo-tile-name-{}", repo.id)))
            .min_w(px(0.0))
            .cursor_pointer()
            .fg(g.text)
            .hover(move |style| style.text_color(g.accent))
            .on_click(cx.listener(move |this, _e, _w, cx| {
                this.open_workspace(name_repo_id.clone(), cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .debug_selector(move || name_text_debug)
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(px(TILE_NAME_SIZE))
                    .line_height(px(19.0))
                    .font_weight(W_SEMIBOLD)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(name),
            );

        let branch = if repo.is_detached {
            "detached HEAD".to_string()
        } else {
            repo.current_branch.clone()
        };

        // The name opens the workbench; the branch line opens a branch picker.
        let identity_debug = format!("repo-tile-identity-{}", repo.id);
        let branch_repo_id = repo.id.clone();
        let branch_debug = format!("repo-tile-branch-{}", repo.id);
        let header_row = div()
            .flex()
            .items_center()
            .gap(px(TILE_HEADER_GAP))
            .min_w(px(0.0))
            .child(
                div()
                    .debug_selector(move || identity_debug)
                    .id(SharedString::from(format!(
                        "repo-tile-identity-{}",
                        repo.id
                    )))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .child(name_button)
                    .child(
                        div()
                            .debug_selector(move || branch_debug)
                            .id(SharedString::from(format!("repo-tile-branch-{}", repo.id)))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w(px(0.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(move |style| style.text_color(g.text))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &gpui::MouseDownEvent, _w, cx| {
                                    this.open_card_branch_menu(
                                        &branch_repo_id,
                                        f32::from(event.position.x),
                                        f32::from(event.position.y),
                                        cx,
                                    );
                                    cx.stop_propagation();
                                }),
                            )
                            .child(glyph("git-branch", 13.0, g.text2))
                            .child(
                                sans(12.5, W_MEDIUM, g.text2)
                                    .min_w(px(0.0))
                                    .truncate()
                                    .child(branch),
                            )
                            .child(glyph("chevron-down", 12.0, g.muted)),
                    ),
            )
            .child(self.render_sync_strip(theme, repo, op, cx));

        let selection_ring = BoxShadow {
            color: g.text2.into(),
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(0.0),
            spread_radius: px(1.0),
            inset: false,
        };
        let signal_row = self.render_signal_row(theme, repo, cx);

        div()
            .debug_selector({
                let id = format!("repo-tile-{}", repo.id);
                move || id.clone()
            })
            .id(SharedString::from(format!("repo-tile-{}", repo.id)))
            .flex()
            .flex_col()
            .gap(px(TILE_GAP))
            .w_full()
            .min_w(px(0.0))
            .p(px(TILE_PADDING))
            .rounded(px(TILE_RADIUS))
            .border_1()
            .border_color(g.line)
            .bg(g.tile)
            .h(px(TILE_FIXED_HEIGHT))
            .overflow_hidden()
            .when(selected, move |tile| tile.shadow(vec![selection_ring]))
            .on_mouse_down(
                MouseButton::Right,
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
                    cx.stop_propagation();
                }),
            )
            .on_drag(
                RepoDrag {
                    id: repo.id.clone(),
                    repo: repo.clone(),
                    tile_width,
                },
                move |dragged, _offset, _window, cx| {
                    let repo = dragged.repo.clone();
                    let width = dragged.tile_width;
                    cx.new(|_| RepoDragPreview {
                        repo,
                        theme,
                        tile_width: width,
                    })
                },
            )
            .on_drag_move(cx.listener({
                let target_id = repo.id.clone();
                move |this, event: &gpui::DragMoveEvent<RepoDrag>, _window, cx| {
                    if event.bounds.contains(&event.event.position)
                        && event.drag(cx).id != target_id
                        && this.drag_over_repo.as_deref() != Some(target_id.as_str())
                    {
                        let dragged_id = event.drag(cx).id.clone();
                        this.drag_over_repo = Some(target_id.clone());
                        this.reorder_repo(&dragged_id, &target_id, cx);
                    }
                }
            }))
            .on_drop(cx.listener({
                let target_id = repo.id.clone();
                move |this, dragged: &RepoDrag, _window, cx| {
                    // Fallback for a very fast drag released before a move
                    // event after the drag became active.
                    if this.drag_over_repo.is_none() {
                        this.reorder_repo(&dragged.id, &target_id, cx);
                    }
                    this.drag_over_repo = None;
                    cx.stop_propagation();
                }
            }))
            .child(header_row)
            .child(
                div()
                    .debug_selector({
                        let id = format!("repo-tile-divider-{}", repo.id);
                        move || id.clone()
                    })
                    .w_full()
                    .h(px(TILE_DIVIDER_HEIGHT))
                    .bg(g.line),
            )
            .when_some(signal_row, |tile, row| tile.child(row))
            .child(self.render_detail_row(theme, repo, cx))
            .child(self.render_tile_footer(theme, repo, op, cx))
            .with_animation(
                tile_anim_id,
                Animation::new(Duration::from_millis(if cfg!(test) { 1 } else { 180 }))
                    .with_easing(ease_out_quint()),
                |tile, delta| tile.opacity(if cfg!(test) { 1.0 } else { delta }),
            )
            .into_any_element()
    }

    /// The compact top-right sync pill: state word plus the pull/push actions
    /// that actually apply. It sits in the tile header beside the identity.
    fn render_sync_strip(
        &self,
        theme: Theme,
        repo: &Repository,
        op: Option<RepoOp>,
        cx: &mut Context<Self>,
    ) -> Div {
        let g = theme.repoglance;
        let kind = sync_kind(repo);
        let pair = sync_pair(g, kind);
        let (icon, word) = sync_icon_word(kind);
        let behind = repo.behind_count.max(0);
        let ahead = repo.ahead_count.max(0);
        let pulling = op == Some(RepoOp::Pull);
        let pushing = op == Some(RepoOp::Push);
        let pull_repo = repo.clone();
        let push_repo = repo.clone();
        let pull_id = format!("repo-tile-pull-{}", repo.id);
        let push_id = format!("repo-tile-push-{}", repo.id);

        let mut actions = div().flex().items_center().gap(px(6.0)).flex_shrink_0();
        if behind > 0 {
            actions = actions.child(
                div()
                    .id(SharedString::from(pull_id))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(SYNC_ACTION_HEIGHT))
                    .pl(px(6.0))
                    .pr(px(7.0))
                    .rounded(px(6.0))
                    .bg(g.behind.fg)
                    .fg(g.on_accent)
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(px(12.0))
                    .font_weight(W_SEMIBOLD)
                    .cursor_pointer()
                    .app_tooltip(label_tooltip(theme, "Pull from remote"))
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        cx.stop_propagation();
                        if this.repo_op(&pull_repo.id).is_some() {
                            return;
                        }
                        this.pull_repo(&pull_repo, cx);
                    }))
                    .child(if pulling {
                        spinner_at(
                            format!("repo-tile-pull-{}", repo.id),
                            "refresh-cw",
                            13.0,
                            g.on_accent,
                        )
                        .into_any_element()
                    } else {
                        glyph("arrow-down", 13.0, g.on_accent).into_any_element()
                    })
                    .child(behind.to_string()),
            );
        }
        if ahead > 0 {
            actions = actions.child(
                div()
                    .id(SharedString::from(push_id))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(SYNC_ACTION_HEIGHT))
                    .pl(px(6.0))
                    .pr(px(7.0))
                    .rounded(px(6.0))
                    .bg(g.ahead.fg)
                    .fg(g.on_accent)
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(px(12.0))
                    .font_weight(W_SEMIBOLD)
                    .cursor_pointer()
                    .app_tooltip(label_tooltip(theme, "Push to remote"))
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        cx.stop_propagation();
                        if this.repo_op(&push_repo.id).is_some() {
                            return;
                        }
                        this.push_repo(&push_repo, cx);
                    }))
                    .child(if pushing {
                        spinner_at(
                            format!("repo-tile-push-{}", repo.id),
                            "refresh-cw",
                            13.0,
                            g.on_accent,
                        )
                        .into_any_element()
                    } else {
                        glyph("arrow-up", 13.0, g.on_accent).into_any_element()
                    })
                    .child(ahead.to_string()),
            );
        }

        let has_actions = behind > 0 || ahead > 0;
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(SYNC_STRIP_HEIGHT))
            .flex_shrink_0()
            .pl(px(8.0))
            .pr(px(if has_actions { 4.0 } else { 8.0 }))
            .rounded(px(SYNC_STRIP_RADIUS))
            .bg(pair.bg)
            .fg(pair.fg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .min_w(px(0.0))
                    .child(glyph(icon, 16.0, pair.fg))
                    .child(
                        sans(12.5, W_SEMIBOLD, pair.fg)
                            .whitespace_nowrap()
                            .child(word),
                    ),
            )
            .when(has_actions, |pill| pill.child(actions))
    }

    fn render_signal_row(
        &self,
        theme: Theme,
        repo: &Repository,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let files = repo.uncommitted_files.len();
        if files == 0 && repo.branch_count == 0 && repo.worktree_count <= 1 {
            return None;
        }
        let g = theme.repoglance;
        let mut row = div()
            .debug_selector({
                let id = format!("repo-tile-signals-{}", repo.id);
                move || id.clone()
            })
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .min_h(px(SIGNAL_CHIP_HEIGHT));

        if files > 0 {
            let repo_id = repo.id.clone();
            row = row.child(
                div()
                    .id(SharedString::from(format!("repo-tile-dirty-{}", repo.id)))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(SIGNAL_CHIP_HEIGHT))
                    .pl(px(7.0))
                    .pr(px(9.0))
                    .rounded(px(7.0))
                    .bg(g.dirty.bg)
                    .fg(g.dirty.fg)
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(px(12.5))
                    .font_weight(W_SEMIBOLD)
                    .cursor_pointer()
                    .app_tooltip(label_tooltip(theme, "Review changed files"))
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.open_repo_drawer(repo_id.clone(), cx);
                        cx.stop_propagation();
                    }))
                    .child(glyph("file-text", 14.0, g.dirty.fg))
                    .child(files.to_string()),
            );
        }

        if repo.branch_count > 0 {
            let repo_id = repo.id.clone();
            row = row.child(
                div()
                    .id(SharedString::from(format!(
                        "repo-tile-branches-{}",
                        repo.id
                    )))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(SIGNAL_CHIP_HEIGHT))
                    .pl(px(7.0))
                    .pr(px(9.0))
                    .rounded(px(7.0))
                    .bg(g.behind.bg)
                    .fg(g.behind.fg)
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(px(12.5))
                    .font_weight(W_SEMIBOLD)
                    .cursor_pointer()
                    .app_tooltip(label_tooltip(theme, "Browse branches"))
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.open_repo_branches(repo_id.clone(), cx);
                        cx.stop_propagation();
                    }))
                    .child(glyph("git-branch", 14.0, g.behind.fg))
                    .child(repo.branch_count.to_string()),
            );
        }

        if repo.worktree_count > 1 {
            let repo_id = repo.id.clone();
            row = row.child(
                div()
                    .id(SharedString::from(format!(
                        "repo-tile-worktrees-{}",
                        repo.id
                    )))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(SIGNAL_CHIP_HEIGHT))
                    .pl(px(7.0))
                    .pr(px(9.0))
                    .rounded(px(7.0))
                    .bg(g.ahead.bg)
                    .fg(g.ahead.fg)
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(px(12.5))
                    .font_weight(W_SEMIBOLD)
                    .cursor_pointer()
                    .app_tooltip(label_tooltip(theme, "Show worktrees"))
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.open_repo_worktrees(repo_id.clone(), cx);
                        cx.stop_propagation();
                    }))
                    .child(glyph("folder-git-2", 14.0, g.ahead.fg))
                    .child(repo.worktree_count.to_string()),
            );
        }

        Some(
            row.with_animation(
                SharedString::from(format!("repo-tile-signals-anim-{}", repo.id)),
                Animation::new(Duration::from_millis(if cfg!(test) { 1 } else { 160 }))
                    .with_easing(ease_out_quint()),
                |row, delta| row.opacity(if cfg!(test) { 1.0 } else { delta }),
            )
            .into_any_element(),
        )
    }

    fn render_detail_row(&self, theme: Theme, repo: &Repository, cx: &mut Context<Self>) -> Div {
        let g = theme.repoglance;
        let mut row = div()
            .debug_selector({
                let id = format!("repo-tile-detail-{}", repo.id);
                move || id.clone()
            })
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_h(px(DETAIL_MIN_HEIGHT))
            .flex_1()
            .child(
                sans(12.5, W_REGULAR, g.text2)
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .child(tile_detail(repo)),
            );

        if let Some(error) = self.fetch_errors.get(&repo.id).cloned() {
            let name = repo.name.clone();
            let tip = "Fetch failed — click to view".to_string();
            let debug_id = format!("repo-tile-fetch-error-{}", repo.id);
            row = row.child(
                div()
                    .debug_selector(move || debug_id.clone())
                    .id(SharedString::from(format!(
                        "repo-tile-fetch-error-{}",
                        repo.id
                    )))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |style| style.bg(g.hover))
                    .app_tooltip(move |_window, cx| {
                        cx.new(|_| crate::ui::TextTooltip::new(theme, tip.clone()))
                            .into()
                    })
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.show_error_toast(format!("Could not fetch {name}: {error}"), cx);
                        cx.stop_propagation();
                    }))
                    .child(glyph("alert-circle", 15.0, g.diverged.fg)),
            );
        }

        row
    }

    fn render_tile_footer(
        &self,
        theme: Theme,
        repo: &Repository,
        op: Option<RepoOp>,
        cx: &mut Context<Self>,
    ) -> Div {
        let g = theme.repoglance;
        let fetch_repo = repo.clone();
        let terminal_id = repo.id.clone();
        let remote_id = repo.id.clone();
        let drawer_id = repo.id.clone();
        let drawer_debug = format!("repo-tile-workspace-{}", repo.id);
        let fetching = op == Some(RepoOp::Fetch);
        let fetch_leading: AnyElement = if fetching {
            spinner_at(
                format!("repo-tile-fetch-{}", repo.id),
                "refresh-cw",
                16.0,
                g.muted,
            )
            .into_any_element()
        } else {
            glyph("refresh-cw", 16.0, g.muted).into_any_element()
        };

        let mut actions = div().flex().items_center().gap(px(2.0));
        actions = actions.child(
            icon_action_with(
                SharedString::from(format!("repo-tile-fetch-{}", repo.id)),
                fetch_leading,
                ACTION_HEIGHT,
                ACTION_HEIGHT,
                g.hover,
                cx,
                move |this, _e, _w, cx| {
                    cx.stop_propagation();
                    if this.repo_op(&fetch_repo.id).is_some() {
                        return;
                    }
                    this.fetch_repo(&fetch_repo, cx);
                },
            )
            .app_tooltip(label_tooltip(theme, "Fetch from remote")),
        );
        actions = actions.child(
            icon_action(
                SharedString::from(format!("repo-tile-terminal-{}", repo.id)),
                "terminal",
                16.0,
                g.muted,
                ACTION_HEIGHT,
                ACTION_HEIGHT,
                g.hover,
                cx,
                move |this, _e, _w, cx| {
                    this.open_repo_terminal(&terminal_id, cx);
                    cx.stop_propagation();
                },
            )
            .app_tooltip(label_tooltip(theme, "Open in Terminal")),
        );
        if repo.has_remote {
            actions = actions.child(
                icon_action(
                    SharedString::from(format!("repo-tile-remote-{}", repo.id)),
                    "external-link",
                    16.0,
                    g.muted,
                    ACTION_HEIGHT,
                    ACTION_HEIGHT,
                    g.hover,
                    cx,
                    move |this, _e, _w, cx| {
                        this.open_repo_remote(&remote_id, cx);
                        cx.stop_propagation();
                    },
                )
                .app_tooltip(label_tooltip(theme, "Open remote page")),
            );
        }
        actions = actions.child(
            icon_action(
                SharedString::from(format!("repo-tile-workspace-{}", repo.id)),
                "panel-right",
                16.0,
                g.muted,
                ACTION_HEIGHT,
                ACTION_HEIGHT,
                g.hover,
                cx,
                move |this, _e, _w, cx| {
                    this.open_repo_drawer(drawer_id.clone(), cx);
                    cx.stop_propagation();
                },
            )
            .debug_selector(move || drawer_debug)
            .app_tooltip(label_tooltip(theme, "Open details")),
        );

        let fetch_label = self
            .repo_fetch_age(&repo.id)
            .map(|age| format!("Fetched {age}"));
        let fetch_text: AnyElement = match fetch_label {
            Some(label) => sans(12.0, W_REGULAR, g.muted)
                .min_w(px(0.0))
                .truncate()
                .child(label.clone())
                .with_animation(
                    SharedString::from(format!("repo-fetch-{}-{}", repo.id, label)),
                    Animation::new(Duration::from_millis(if cfg!(test) { 1 } else { 160 }))
                        .with_easing(ease_out_quint()),
                    |el, delta| el.opacity(if cfg!(test) { 1.0 } else { delta }),
                )
                .into_any_element(),
            None => div().into_any_element(),
        };

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .mt_auto()
            .pt(px(FOOTER_PAD_TOP))
            .border_t_1()
            .border_color(g.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w(px(140.0))
                    .child(glyph("clock", 13.0, g.muted))
                    .child(fetch_text),
            )
            .child(actions)
    }

    // ---- Drawer shell ----------------------------------------------------

    /// Scrim plus the drawer card, flush against the window's right edge. The
    /// card's contents come from `render_repo_drawer`; this only provides the
    /// overlay, placement and dismissal surface.
    ///
    /// Both layers are interactive on purpose. The scrim dismisses on mouse
    /// down, which also stops the press from reaching the tile grid painted
    /// underneath it. The card catches presses so that no click inside it can
    /// fall through to the scrim, and only its own controls can dismiss it.
    fn render_repo_drawer_overlay(
        &mut self,
        theme: Theme,
        window_width: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let closing = !self.repo_drawer_open;
        let repo_id = if closing {
            self.repo_drawer_closing.clone()?
        } else {
            self.selected_repo_id.clone()?
        };
        let g = theme.repoglance;
        let width = DRAWER_MAX_WIDTH.min(window_width.max(0.0));
        let content = self.render_repo_drawer(&repo_id, cx);
        let shadow = BoxShadow {
            color: g.drawer_shadow.into(),
            offset: point(px(-8.0), px(0.0)),
            blur_radius: px(32.0),
            spread_radius: px(0.0),
            inset: false,
        };

        let duration = Duration::from_millis(DRAWER_ANIM_MS);
        let scrim_anim_id = if closing {
            "repo-drawer-scrim-close-anim"
        } else {
            "repo-drawer-scrim-anim"
        };
        let drawer_anim_id = if closing {
            "repo-drawer-close-anim"
        } else {
            "repo-drawer-anim"
        };

        let scrim = div()
            .id("repo-drawer-scrim")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .bg(g.scrim)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| {
                    this.close_repo_drawer(cx);
                    cx.stop_propagation();
                }),
            )
            .with_animation(
                scrim_anim_id,
                Animation::new(duration).with_easing(ease_out_quint()),
                move |scrim, delta| {
                    let delta = if cfg!(test) { 1.0 } else { delta };
                    let progress = if closing { 1.0 - delta } else { delta };
                    scrim.opacity(progress)
                },
            );

        let drawer = div()
            .id("repo-drawer")
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
            .w(px(width))
            .flex()
            .flex_col()
            .bg(g.tile)
            .border_l_1()
            .border_color(g.line)
            .rounded_l(px(12.0))
            .shadow(vec![shadow])
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
            )
            .child(content)
            .with_animation(
                drawer_anim_id,
                Animation::new(duration).with_easing(ease_out_quint()),
                move |drawer, delta| {
                    let delta = if cfg!(test) { 1.0 } else { delta };
                    let progress = if closing { 1.0 - delta } else { delta };
                    drawer.right(px(-(1.0 - progress) * width))
                },
            );

        Some(
            div()
                .debug_selector(|| "repo-drawer-overlay".to_string())
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full()
                .child(scrim)
                .child(drawer)
                .into_any_element(),
        )
    }
}

// ---- Building blocks -----------------------------------------------------

fn sans(size: f32, weight: FontWeight, color: Rgba) -> Div {
    div()
        .font_family(REPOGLANCE_FONT_SANS)
        .text_size(px(size))
        .line_height(px(size * 1.25))
        .font_weight(weight)
        .fg(color)
}

/// One square icon button in the header or a tile footer.
#[allow(clippy::too_many_arguments)]
fn icon_action(
    id: impl Into<ElementId>,
    icon_name: &'static str,
    icon_size: f32,
    icon_color: Rgba,
    width: f32,
    height: f32,
    hover_bg: Rgba,
    cx: &mut Context<VantageApp>,
    on_click: impl Fn(&mut VantageApp, &ClickEvent, &mut Window, &mut Context<VantageApp>) + 'static,
) -> Stateful<Div> {
    icon_action_with(
        id,
        glyph(icon_name, icon_size, icon_color).into_any_element(),
        width,
        height,
        hover_bg,
        cx,
        on_click,
    )
}

/// [`icon_action`] with a caller-supplied leading element, so an action can
/// swap its glyph for the in-flight spinner without changing the button box.
#[allow(clippy::too_many_arguments)]
fn icon_action_with(
    id: impl Into<ElementId>,
    leading: AnyElement,
    width: f32,
    height: f32,
    hover_bg: Rgba,
    cx: &mut Context<VantageApp>,
    on_click: impl Fn(&mut VantageApp, &ClickEvent, &mut Window, &mut Context<VantageApp>) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(width))
        .h(px(height))
        .rounded(px(8.0))
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
        .on_click(cx.listener(on_click))
        .child(leading)
}

fn live_indicator(app: &VantageApp, g: RepoglanceTokens) -> Option<Div> {
    let (label, color) = if app.is_refreshing {
        ("Refreshing", g.ci_run)
    } else if app.is_watching() {
        ("Live", g.live)
    } else {
        return None;
    };
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(div().w(px(8.0)).h(px(8.0)).rounded(px(999.0)).bg(color))
            .child(sans(12.5, W_MEDIUM, g.text2).child(label)),
    )
}

/// Left inset that keeps the header clear of the traffic lights.
fn header_pad_left(window: &Window) -> f32 {
    if cfg!(target_os = "macos") && !window.is_fullscreen() {
        MACOS_TRAFFIC_LIGHT_CLEARANCE
    } else {
        HEADER_PAD_X
    }
}

/// The mockup's `repeat(auto-fill, minmax(290px, 1fr))`, reduced to the column
/// count GPUI's fixed-track grid takes.
fn grid_cols_for(window_width: f32) -> u16 {
    let inner = (window_width - 2.0 * BODY_PAD_X).max(0.0);
    let fit = ((inner + GRID_GAP) / (MIN_TILE_WIDTH + GRID_GAP)).floor();
    fit.clamp(1.0, 6.0) as u16
}

/// Fit the repository name into the tile's name column.
///
/// GPUI measures nested truncated text at a width of zero first and caches
/// that ellipsized layout, shortening the text runs to the ellipsis for good,
/// so the name is fitted before it reaches the layout, like the old
/// repository row did. The width is the tile's content box minus the top-right
/// sync pill and the header gap.
fn tile_name(cx: &gpui::App, name: &str, tile_width: f32) -> SharedString {
    let available =
        (tile_width - 2.0 * TILE_PADDING - 2.0 * TILE_BORDER - TILE_HEADER_GAP - TILE_SYNC_SLOT)
            .max(0.0);
    crate::text::ellipsize(
        cx,
        name,
        REPOGLANCE_FONT_SANS,
        W_SEMIBOLD,
        TILE_NAME_SIZE,
        px(available),
    )
}

/// Child index of the caret inside the search row, mirroring the field's own
/// scrolling logic so the caret stays visible while editing.
fn search_caret_index(state: &FieldState) -> usize {
    if state.value.is_empty() {
        return 0;
    }
    match state.selection() {
        Some((start, _)) if state.caret == start => 0,
        Some(_) => 2,
        None => 1,
    }
}

fn needs_sync(repo: &Repository) -> bool {
    repo.ahead_count > 0
        || repo.behind_count > 0
        || !repo.has_upstream
        || repo.sync_state == RepoSyncState::Conflict
}

/// A repository with nothing to look at: no changes, nothing unpushed, not
/// behind, no conflict, and a remote to compare against.
fn is_clean(repo: &Repository) -> bool {
    repo.uncommitted_files.is_empty()
        && repo.ahead_count <= 0
        && repo.behind_count <= 0
        && repo.has_upstream
        && repo.sync_state != RepoSyncState::Conflict
}

/// The overview's "Needs action" definition: anything not fully clean and in
/// sync. Local-only repositories are not counted as needing action.
fn needs_action(repo: &Repository) -> bool {
    !repo.uncommitted_files.is_empty()
        || repo.behind_count > 0
        || repo.ahead_count > 0
        || repo.sync_state == RepoSyncState::Conflict
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct OverviewCounts {
    all: usize,
    attention: usize,
}

fn overview_counts(repos: &[Repository]) -> OverviewCounts {
    overview_counts_for(repos.iter())
}

fn overview_counts_for<'a>(repos: impl IntoIterator<Item = &'a Repository>) -> OverviewCounts {
    let mut counts = OverviewCounts::default();
    for repo in repos {
        counts.all += 1;
        if needs_action(repo) {
            counts.attention += 1;
        }
    }
    counts
}

fn overview_counts_in_group(repos: &[Repository], group: &str) -> OverviewCounts {
    if group == "All" {
        return overview_counts(repos);
    }
    overview_counts_for(repos.iter().filter(|repo| repo_in_group(repo, group)))
}

/// Groups offered in the overview filter strip: configured groups in their
/// stored order, then any workspace found on a repository that is not in the
/// list yet. A lone `Ungrouped` bucket is omitted because it is identical to
/// `All`.
fn filter_groups(groups: &[String], repos: &[Repository]) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for group in groups
        .iter()
        .chain(repos.iter().map(|repo| &repo.workspace))
    {
        if !group.is_empty() && !result.iter().any(|existing| existing == group) {
            result.push(group.clone());
        }
    }
    if result.len() == 1 && result[0] == "Ungrouped" {
        return Vec::new();
    }
    result
}

fn repo_in_group(repo: &Repository, active_group: &str) -> bool {
    active_group == "All" || repo.workspace == active_group
}

/// Repositories the overview grid shows: the active group, search query and
/// status filter all narrow the same list, then tiles are sorted for display.
fn visible_repos<'a>(
    repos: &'a [Repository],
    query: &str,
    filter: Option<SummaryFilter>,
    active_group: &str,
) -> Vec<&'a Repository> {
    let mut visible: Vec<&Repository> = repos
        .iter()
        .filter(|repo| repo_in_group(repo, active_group) && tile_matches(repo, query, filter))
        .collect();
    visible.sort_by(|a, b| compare_tiles(a, b));
    visible
}

/// Local tile filter: the search query narrows by name, path, branch,
/// workspace and HEAD, then the status filter narrows by repository state.
fn tile_matches(repo: &Repository, query: &str, filter: Option<SummaryFilter>) -> bool {
    if !query.is_empty() {
        let matches = repo.name.to_lowercase().contains(query)
            || repo.local_path.to_lowercase().contains(query)
            || repo.current_branch.to_lowercase().contains(query)
            || repo.workspace.to_lowercase().contains(query)
            || repo
                .head_sha
                .as_ref()
                .is_some_and(|sha| sha.to_lowercase().contains(query));
        if !matches {
            return false;
        }
    }
    match filter {
        None | Some(SummaryFilter::All) => true,
        Some(SummaryFilter::Uncommitted) => !repo.uncommitted_files.is_empty(),
        Some(SummaryFilter::Unpushed) => needs_sync(repo),
        Some(SummaryFilter::Clean) => is_clean(repo),
        Some(SummaryFilter::NeedsAction) => needs_action(repo),
        Some(SummaryFilter::Behind) => repo.behind_count > 0,
        Some(SummaryFilter::Ahead) => repo.ahead_count > 0,
    }
}

/// Mockup rank: diverged first, then behind, dirty, ahead and clean; ties by
/// name.
fn tile_rank(repo: &Repository) -> u8 {
    if repo.sync_state == RepoSyncState::Conflict {
        0
    } else if repo.ahead_count > 0 && repo.behind_count > 0 {
        1
    } else if repo.behind_count > 0 {
        2
    } else if !repo.uncommitted_files.is_empty() {
        3
    } else if repo.ahead_count > 0 {
        4
    } else if !repo.has_upstream {
        5
    } else {
        6
    }
}

fn compare_tiles(a: &Repository, b: &Repository) -> Ordering {
    tile_rank(a)
        .cmp(&tile_rank(b))
        .then_with(|| a.name.cmp(&b.name))
}

/// The number of changed files and their churn, used by "Most changes".
fn change_weight(repo: &Repository) -> (usize, u32) {
    let churn = repo
        .uncommitted_files
        .iter()
        .map(|file| file.additions.saturating_add(file.deletions))
        .sum();
    (repo.uncommitted_files.len(), churn)
}

/// Order visible tiles by the persisted repository sort, so the Settings
/// choice also drives the overview instead of only the legacy list.
fn sort_tiles(list: &mut [&Repository], sort: SortOrder) {
    match sort {
        SortOrder::Manual => {}
        SortOrder::Recent => list.sort_by(|a, b| {
            recent_key(a)
                .cmp(&recent_key(b))
                .then_with(|| a.name.cmp(&b.name))
        }),
        SortOrder::Name => list.sort_by(|a, b| a.name.cmp(&b.name)),
        SortOrder::Changes => list.sort_by(|a, b| {
            change_weight(b)
                .cmp(&change_weight(a))
                .then_with(|| a.name.cmp(&b.name))
        }),
        SortOrder::Attention => list.sort_by(|a, b| compare_tiles(a, b)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncKind {
    Synced,
    Behind,
    Ahead,
    Diverged,
    /// No upstream to compare against; nothing is claimed about being synced.
    Local,
}

fn sync_kind(repo: &Repository) -> SyncKind {
    if repo.ahead_count > 0 && repo.behind_count > 0 {
        SyncKind::Diverged
    } else if repo.behind_count > 0 {
        SyncKind::Behind
    } else if repo.ahead_count > 0 {
        SyncKind::Ahead
    } else if !repo.has_upstream {
        SyncKind::Local
    } else {
        SyncKind::Synced
    }
}

fn sync_pair(g: RepoglanceTokens, kind: SyncKind) -> crate::theme::StatusPair {
    match kind {
        SyncKind::Synced => g.ok,
        SyncKind::Behind => g.behind,
        SyncKind::Ahead => g.ahead,
        SyncKind::Diverged => g.diverged,
        SyncKind::Local => g.clean,
    }
}

fn sync_icon_word(kind: SyncKind) -> (&'static str, &'static str) {
    match kind {
        SyncKind::Synced => ("cloud-check", "Synced"),
        SyncKind::Behind => ("cloud-down", "Behind"),
        SyncKind::Ahead => ("cloud-up", "Ahead"),
        SyncKind::Diverged => ("cloud-x", "Diverged"),
        SyncKind::Local => ("cloud-x", "Local only"),
    }
}

/// `3 modified · 1 new · 1 deleted` from the real working-tree records.
fn change_summary(files: &[crate::model::ChangedFile]) -> String {
    let mut modified = 0usize;
    let mut added = 0usize;
    let mut deleted = 0usize;
    let mut conflicted = 0usize;
    for file in files {
        match file.status {
            FileChangeStatus::Modified => modified += 1,
            FileChangeStatus::Added | FileChangeStatus::Untracked => added += 1,
            FileChangeStatus::Deleted => deleted += 1,
            FileChangeStatus::Conflicted => conflicted += 1,
        }
    }
    let mut parts = Vec::new();
    if modified > 0 {
        parts.push(format!("{modified} modified"));
    }
    if added > 0 {
        parts.push(format!("{added} new"));
    }
    if deleted > 0 {
        parts.push(format!("{deleted} deleted"));
    }
    if conflicted > 0 {
        parts.push(format!("{conflicted} conflicted"));
    }
    parts.join(" · ")
}

fn plural_commits(n: i32, suffix: &str) -> String {
    let n = n.max(0);
    format!("{n} commit{} {suffix}", if n == 1 { "" } else { "s" })
}

/// The detail line, in the mockup's precedence: sync work first, then local
/// changes. Tile details come from the overview scan only, never from the
/// drawer's per-repository details load.
fn tile_detail(repo: &Repository) -> String {
    match sync_kind(repo) {
        SyncKind::Diverged => {
            return format!(
                "{} to pull · {} to push",
                repo.behind_count.max(0),
                repo.ahead_count.max(0)
            );
        }
        SyncKind::Behind => return plural_commits(repo.behind_count, "to pull"),
        _ => {}
    }
    if !repo.uncommitted_files.is_empty() {
        let summary = change_summary(&repo.uncommitted_files);
        if !summary.is_empty() {
            return summary;
        }
    }
    match sync_kind(repo) {
        SyncKind::Ahead => plural_commits(repo.ahead_count, "to push"),
        SyncKind::Local => "No remote configured".to_string(),
        _ => String::new(),
    }
}

fn render_overview_no_matches(theme: Theme, query: &str) -> Div {
    let g = theme.repoglance;
    let message = if query.trim().is_empty() {
        "No repositories match this filter. Try a different filter.".to_string()
    } else {
        format!(
            "No repositories match \"{}\". Try a different search or filter.",
            query.trim()
        )
    };
    div()
        .debug_selector(|| "repo-tiles-no-matches".to_string())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .w_full()
        .px(px(16.0))
        .py(px(48.0))
        .border_1()
        .border_dashed()
        .border_color(g.line)
        .rounded(px(14.0))
        .child(sans(14.0, W_REGULAR, g.muted).child(message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ChangedFile, CommitEntry};

    fn file(path: &str, status: FileChangeStatus) -> ChangedFile {
        ChangedFile {
            path: path.to_string(),
            status,
            additions: 1,
            deletions: 0,
            staged: false,
            orig_path: None,
            diff_preview: Vec::new(),
            preview_truncated: false,
            lfs: false,
            submodule: false,
        }
    }

    fn repo(name: &str, path: &str) -> Repository {
        Repository {
            id: name.to_string(),
            name: name.to_string(),
            alias: None,
            workspace: "Ungrouped".to_string(),
            local_path: path.to_string(),
            head_sha: Some("a4f9c12deadbeef".to_string()),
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
            local_only_commits: std::collections::HashSet::new(),
        }
    }

    fn commit(sha: &str, message: &str) -> CommitEntry {
        CommitEntry {
            sha: sha.to_string(),
            full_sha: format!("{sha}0000000000000000000000000000000000000000"),
            message: message.to_string(),
            body: String::new(),
            author: "Alex".to_string(),
            author_email: "alex@example.com".to_string(),
            relative_time: "1h ago".to_string(),
            is_merge: false,
            has_parent: true,
        }
    }

    /// The mockup's mix of states, expressed with Vantage fields: one diverged,
    /// two behind, three dirty, two ahead and four clean repositories.
    fn design_fixture() -> Vec<Repository> {
        let mut diverged = repo("auth-service", "/work/auth-service");
        diverged.behind_count = 2;
        diverged.ahead_count = 1;
        diverged.uncommitted_files = vec![file("src/lib.rs", FileChangeStatus::Modified)];

        let mut behind = repo("api-gateway", "/work/api-gateway");
        behind.behind_count = 3;

        let mut behind_dirty = repo("website", "/work/website");
        behind_dirty.behind_count = 1;
        behind_dirty.uncommitted_files = vec![file("index.html", FileChangeStatus::Modified)];

        let mut dirty = repo("mobile-app", "/work/mobile-app");
        dirty.uncommitted_files = vec![
            file("ios/App.swift", FileChangeStatus::Modified),
            file("src/Compose.tsx", FileChangeStatus::Modified),
            file("src/useSafeArea.ts", FileChangeStatus::Added),
        ];

        let mut ahead = repo("infra-terraform", "/work/infra-terraform");
        ahead.ahead_count = 2;

        let mut ahead_more = repo("ml-experiments", "/work/ml-experiments");
        ahead_more.ahead_count = 4;
        ahead_more.current_branch = "feature/embeddings".to_string();

        vec![
            diverged,
            behind,
            behind_dirty,
            dirty,
            ahead,
            ahead_more,
            repo("design-tokens", "/work/design-tokens"),
            repo("docs-site", "/work/docs-site"),
            repo("payments-service", "/work/payments-service"),
            repo("dotfiles", "/work/dotfiles"),
        ]
    }

    #[test]
    fn grid_columns_follow_the_minmax_track() {
        assert_eq!(grid_cols_for(1440.0), 4);
        assert_eq!(grid_cols_for(1000.0), 3);
        assert_eq!(grid_cols_for(700.0), 2);
        assert_eq!(grid_cols_for(400.0), 1);
    }

    #[gpui::test]
    fn tiles_have_fixed_height_and_scroll_when_they_overflow(cx: &mut gpui::TestAppContext) {
        use crate::root::RootView;

        let app = cx.new(VantageApp::new);
        let (_root, window) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));
        window.simulate_resize(gpui::size(px(1280.0), px(800.0)));
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repos = (0..20)
                    .map(|i| repo(&format!("repo-{i}"), &format!("/work/repo-{i}")))
                    .collect();
                app.selected_repo_id = None;
                cx.notify();
            });
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let scroll = window
            .debug_bounds("repo-tiles-scroll")
            .expect("the body is drawn");
        let grid = window
            .debug_bounds("repo-tile-grid")
            .expect("the grid is drawn");
        let first = window
            .debug_bounds("repo-tile-repo-0")
            .expect("the first tile is drawn");
        let second_row = window
            .debug_bounds("repo-tile-repo-4")
            .expect("the second row is drawn");

        assert!(
            second_row.origin.y > first.origin.y,
            "twenty repos in four columns make multiple rows"
        );
        assert!(
            (first.size.height - px(TILE_FIXED_HEIGHT)).abs() < px(0.5),
            "the tile has the fixed overview height"
        );
        assert!(
            (second_row.size.height - first.size.height).abs() < px(0.5),
            "every card has the same fixed height"
        );
        assert!(
            grid.origin.y + grid.size.height > scroll.origin.y + scroll.size.height,
            "overflowing rows extend past the viewport and scroll vertically"
        );
    }

    #[gpui::test]
    fn clean_tiles_have_no_clean_signal_chip(cx: &mut gpui::TestAppContext) {
        use crate::root::RootView;

        let app = cx.new(VantageApp::new);
        let (_root, window) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));
        window.simulate_resize(gpui::size(px(1280.0), px(800.0)));
        let mut dirty = repo("dirty", "/work/dirty");
        dirty.uncommitted_files = vec![file("a.rs", FileChangeStatus::Modified)];
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repos = vec![repo("clean", "/work/clean"), dirty];
                app.selected_repo_id = None;
                cx.notify();
            });
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        assert!(
            window.debug_bounds("repo-tile-signals-clean").is_none(),
            "a clean tile should not render a signal row with a Clean chip"
        );
        assert!(
            window.debug_bounds("repo-tile-signals-dirty").is_some(),
            "a dirty tile keeps its changes chip"
        );
    }

    #[gpui::test]
    fn tile_names_fit_the_name_column(cx: &mut gpui::TestAppContext) {
        let short = cx.update(|app| tile_name(app, "beta-ui", MIN_TILE_WIDTH));
        assert_eq!(short.as_ref(), "beta-ui", "a name that fits is untouched");

        // The zero-width first layout pass GPUI runs on nested truncated text
        // used to collapse every name to just the ellipsis. Fitting the name
        // up front must keep a readable prefix.
        let long = "a-really-long-repository-name-that-must-not-collapse";
        let fitted = cx.update(|app| tile_name(app, long, MIN_TILE_WIDTH));
        assert!(
            fitted.ends_with('…'),
            "a long name ends in an ellipsis: {fitted:?}"
        );
        assert!(
            fitted.chars().count() > 4,
            "a long name keeps a prefix instead of collapsing to the ellipsis: {fitted:?}"
        );
    }

    #[test]
    fn overview_counts_come_from_live_repository_state() {
        let counts = overview_counts(&design_fixture());
        assert_eq!(
            counts,
            OverviewCounts {
                all: 10,
                attention: 6,
            }
        );
        assert_eq!(overview_counts(&[]), OverviewCounts::default());
    }

    #[test]
    fn needs_action_means_not_clean_and_in_sync() {
        let clean = repo("clean", "/work/clean");
        assert!(!needs_action(&clean));

        let mut dirty = clean.clone();
        dirty.uncommitted_files = vec![file("a.rs", FileChangeStatus::Modified)];
        assert!(needs_action(&dirty));

        let mut ahead = clean.clone();
        ahead.ahead_count = 1;
        assert!(needs_action(&ahead));

        let mut behind = clean.clone();
        behind.behind_count = 1;
        assert!(needs_action(&behind));

        let mut conflict = clean.clone();
        conflict.sync_state = RepoSyncState::Conflict;
        assert!(needs_action(&conflict));

        let mut local = clean.clone();
        local.has_upstream = false;
        local.has_remote = false;
        assert!(
            !needs_action(&local),
            "a local-only repository is not out of sync with a remote it does not have"
        );
        assert_eq!(sync_kind(&local), SyncKind::Local);
    }

    #[test]
    fn sync_kind_prefers_diverged_then_behind_then_ahead() {
        let mut r = repo("r", "/work/r");
        assert_eq!(sync_kind(&r), SyncKind::Synced);
        r.behind_count = 2;
        assert_eq!(sync_kind(&r), SyncKind::Behind);
        r.ahead_count = 1;
        assert_eq!(sync_kind(&r), SyncKind::Diverged);
        r.behind_count = 0;
        assert_eq!(sync_kind(&r), SyncKind::Ahead);
        r.ahead_count = 0;
        r.has_upstream = false;
        assert_eq!(sync_kind(&r), SyncKind::Local);
    }

    #[test]
    fn the_detail_line_prioritises_sync_work_then_changes_then_history() {
        let mut r = repo("r", "/work/r");
        // A clean, synced card shows no fallback text or latest-commit detail.
        r.recent_commits = vec![commit("aaaaaaa", "feat: last thing")];
        assert_eq!(tile_detail(&r), "");

        r.uncommitted_files = vec![
            file("a.rs", FileChangeStatus::Modified),
            file("b.rs", FileChangeStatus::Added),
            file("c.rs", FileChangeStatus::Deleted),
        ];
        assert_eq!(tile_detail(&r), "1 modified · 1 new · 1 deleted");

        // Local changes outrank an ahead count, like the mockup's kind order.
        r.ahead_count = 2;
        assert_eq!(tile_detail(&r), "1 modified · 1 new · 1 deleted");

        r.uncommitted_files.clear();
        assert_eq!(tile_detail(&r), "2 commits to push");

        r.behind_count = 1;
        assert_eq!(tile_detail(&r), "1 to pull · 2 to push");

        r.ahead_count = 0;
        assert_eq!(tile_detail(&r), "1 commit to pull");
    }

    #[test]
    fn summary_filters_from_the_menu_still_narrow_the_tile_list() {
        let repos = design_fixture();
        let ids = |filter: Option<SummaryFilter>| {
            repos
                .iter()
                .filter(|repo| tile_matches(repo, "", filter))
                .map(|repo| repo.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(None).len(), 10);
        assert_eq!(ids(Some(SummaryFilter::All)).len(), 10);
        assert_eq!(
            ids(Some(SummaryFilter::NeedsAction)),
            vec![
                "auth-service",
                "api-gateway",
                "website",
                "mobile-app",
                "infra-terraform",
                "ml-experiments",
            ]
        );
        assert_eq!(ids(Some(SummaryFilter::Uncommitted)).len(), 3);
        assert_eq!(ids(Some(SummaryFilter::Unpushed)).len(), 5);
        assert_eq!(ids(Some(SummaryFilter::Clean)).len(), 4);
    }

    #[test]
    fn groups_filter_repositories_and_intersect_with_search_and_status_filters() {
        let mut repos = design_fixture();
        for (index, repo) in repos.iter_mut().enumerate() {
            repo.workspace = if index < 3 { "Platform" } else { "Personal" }.to_string();
        }

        assert_eq!(
            filter_groups(&["Personal".to_string(), "Platform".to_string()], &repos),
            vec!["Personal".to_string(), "Platform".to_string()],
            "configured group order is preserved"
        );

        let platform_dirty: Vec<&str> =
            visible_repos(&repos, "", Some(SummaryFilter::Uncommitted), "Platform")
                .into_iter()
                .map(|repo| repo.name.as_str())
                .collect();
        assert_eq!(platform_dirty, vec!["auth-service", "website"]);

        let names = |query: &str, group: &str| {
            visible_repos(&repos, query, None, group)
                .into_iter()
                .map(|repo| repo.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names("site", "All"), vec!["website", "docs-site"]);
        assert_eq!(
            names("site", "Platform"),
            vec!["website"],
            "the group keeps only its own search hits"
        );
        assert_eq!(
            names("site", "Personal"),
            vec!["docs-site"],
            "a search hit outside the group stays hidden"
        );

        let counts = overview_counts_in_group(&repos, "Platform");
        assert_eq!(
            counts,
            OverviewCounts {
                all: 3,
                attention: 3,
            }
        );
        assert_eq!(
            overview_counts_in_group(&repos, "All"),
            overview_counts(&repos)
        );
    }

    #[test]
    fn filter_groups_include_repo_workspaces_and_hide_a_lone_ungrouped_bucket() {
        let mut group_only = repo("one", "/work/one");
        group_only.workspace = "Work".to_string();
        assert_eq!(
            filter_groups(&[], &[group_only]),
            vec!["Work".to_string()],
            "a workspace present on a repo is still selectable"
        );

        let ungrouped = repo("two", "/work/two");
        assert!(
            filter_groups(&[], &[ungrouped]).is_empty(),
            "a lone Ungrouped bucket adds nothing over All"
        );
        assert_eq!(
            filter_groups(&["Ungrouped".to_string(), "Work".to_string()], &[]),
            vec!["Ungrouped".to_string(), "Work".to_string()],
            "Ungrouped appears once there is another group to distinguish it from"
        );
    }

    #[gpui::test]
    fn group_chips_filter_tiles_and_all_groups_clears_the_group(cx: &mut gpui::TestAppContext) {
        use crate::root::RootView;
        use gpui::Modifiers;

        let app = cx.new(VantageApp::new);
        let (_root, window) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));
        window.simulate_resize(gpui::size(px(1280.0), px(800.0)));
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                let mut work = repo("work-repo", "/work/repo");
                work.workspace = "Work".to_string();
                let mut personal = repo("personal-repo", "/work/personal");
                personal.workspace = "Personal".to_string();
                app.repos = vec![work, personal];
                app.groups = vec!["Work".to_string(), "Personal".to_string()];
                app.selected_repo_id = None;
                cx.notify();
            });
        });
        let draw = |window: &mut gpui::VisualTestContext| {
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        };
        draw(window);

        let work_chip = window
            .debug_bounds("tile-filter-group-Work")
            .expect("the Work group chip is drawn");
        window.simulate_click(work_chip.center(), Modifiers::none());
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).active_group.clone()),
            "Work"
        );
        assert!(
            window.debug_bounds("repo-tile-work-repo").is_some(),
            "the selected group's tile is visible"
        );

        // The inventory search narrows the same list as the group chips: a
        // query that only the other group's repository matches leaves the
        // active group with nothing to show.
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repo_search.set("personal");
                cx.notify();
            });
        });
        draw(window);
        assert!(
            window.debug_bounds("repo-tiles-no-matches").is_some(),
            "the group still excludes repositories the search alone would match"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repo_search.clear();
                cx.notify();
            });
        });
        draw(window);
        assert!(window.debug_bounds("repo-tile-work-repo").is_some());

        let all_groups = window
            .debug_bounds("tile-filter-all-groups")
            .expect("the All groups chip is drawn");
        window.simulate_click(all_groups.center(), Modifiers::none());
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).active_group.clone()),
            "All"
        );
        assert!(window.debug_bounds("repo-tile-work-repo").is_some());
        assert!(window.debug_bounds("repo-tile-personal-repo").is_some());
    }

    #[gpui::test]
    fn all_groups_filter_and_add_group_stay_available_without_groups(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::root::RootView;
        use gpui::Modifiers;

        let app = cx.new(VantageApp::new);
        let (_root, window) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));
        window.simulate_resize(gpui::size(px(1280.0), px(800.0)));
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                let mut work = repo("work-repo", "/work/repo");
                work.workspace = "Ungrouped".to_string();
                app.repos = vec![work];
                app.groups.clear();
                app.active_group = "All".to_string();
                app.selected_repo_id = None;
                cx.notify();
            });
        });
        let draw = |window: &mut gpui::VisualTestContext| {
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        };
        draw(window);

        assert!(
            window.debug_bounds("tile-filter-all-groups").is_some(),
            "the All groups chip is always shown"
        );
        let add = window
            .debug_bounds("tile-filter-add-group")
            .expect("the add group button is shown");
        window.simulate_click(add.center(), Modifiers::none());
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).is_adding_group),
            "clicking the plus starts creating a group"
        );
    }

    #[gpui::test]
    fn dragging_a_tile_onto_another_reorders_the_manual_list(cx: &mut gpui::TestAppContext) {
        use crate::root::RootView;
        use gpui::{Modifiers, MouseButton};

        let app = cx.new(VantageApp::new);
        let (_root, window) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));
        window.simulate_resize(gpui::size(px(1280.0), px(800.0)));
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repos = vec![repo("alpha", "/work/alpha"), repo("beta", "/work/beta")];
                app.settings.sort = SortOrder::Manual;
                app.selected_repo_id = None;
                cx.notify();
            });
        });
        let draw = |window: &mut gpui::VisualTestContext| {
            window.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        };
        draw(window);

        let alpha = window.debug_bounds("repo-tile-alpha").expect("alpha tile");
        let beta = window.debug_bounds("repo-tile-beta").expect("beta tile");
        window.simulate_mouse_down(alpha.center(), MouseButton::Left, Modifiers::none());
        window.simulate_mouse_move(beta.center(), MouseButton::Left, Modifiers::none());
        window.simulate_mouse_move(beta.center(), MouseButton::Left, Modifiers::none());
        window.simulate_mouse_up(beta.center(), MouseButton::Left, Modifiers::none());
        draw(window);

        let order: Vec<String> = window.update(|_window, cx| {
            app.read(cx)
                .repos
                .iter()
                .map(|repo| repo.id.clone())
                .collect()
        });
        assert_eq!(order, vec!["beta".to_string(), "alpha".to_string()]);
    }

    #[test]
    fn search_matches_name_path_branch_workspace_and_head() {
        let mut r = repo("alpha", "/work/alpha");
        r.current_branch = "feature/stream-diff".to_string();
        r.workspace = "Platform".to_string();
        assert!(tile_matches(&r, "alpha", None));
        assert!(tile_matches(&r, "/work/", None));
        assert!(tile_matches(&r, "stream", None));
        assert!(tile_matches(&r, "platform", None));
        assert!(tile_matches(&r, "a4f9", None));
        assert!(!tile_matches(&r, "zzz", None));
    }

    #[test]
    fn tiles_sort_by_state_rank_then_name() {
        let repos = design_fixture();
        let mut sorted = repos.clone();
        sorted.sort_by(compare_tiles);
        let names: Vec<&str> = sorted.iter().map(|repo| repo.name.as_str()).collect();
        assert_eq!(names[0], "auth-service", "diverged leads");
        assert_eq!(names[1], "api-gateway", "then behind");
        assert_eq!(names[2], "website");
        assert_eq!(names[3], "mobile-app", "then dirty");
        assert_eq!(names[4], "infra-terraform", "then ahead");
        assert_eq!(names[5], "ml-experiments");
        assert_eq!(
            names[6], "design-tokens",
            "clean repositories last, by name"
        );
    }

    #[test]
    fn tiles_follow_the_persisted_sort_choice() {
        let mut opened_recently = repo("zulu", "/work/zulu");
        opened_recently.last_opened_minutes = Some(1);
        let mut opened_long_ago = repo("alpha", "/work/alpha");
        opened_long_ago.last_opened_minutes = Some(500);
        let mut never_opened = repo("mike", "/work/mike");
        never_opened.last_activity_minutes = 3;

        let mut repos = [opened_long_ago, never_opened, opened_recently];
        {
            let mut visible: Vec<&Repository> = repos.iter().collect();
            sort_tiles(&mut visible, SortOrder::Recent);
            let names: Vec<&str> = visible.iter().map(|repo| repo.name.as_str()).collect();
            assert_eq!(
                names,
                ["zulu", "mike", "alpha"],
                "opened repositories lead by open time, then commit activity"
            );

            sort_tiles(&mut visible, SortOrder::Name);
            let names: Vec<&str> = visible.iter().map(|repo| repo.name.as_str()).collect();
            assert_eq!(names, ["alpha", "mike", "zulu"]);
        }

        repos[0].uncommitted_files = vec![
            file("a.rs", FileChangeStatus::Modified),
            file("b.rs", FileChangeStatus::Modified),
        ];
        let mut visible: Vec<&Repository> = repos.iter().collect();
        sort_tiles(&mut visible, SortOrder::Changes);
        let names: Vec<&str> = visible.iter().map(|repo| repo.name.as_str()).collect();
        assert_eq!(names[0], "alpha", "most changed files first");
    }

    #[test]
    fn the_search_caret_index_matches_the_rendered_spans() {
        let mut state = FieldState::new();
        assert_eq!(search_caret_index(&state), 0);

        state.set("main");
        state.home();
        assert_eq!(search_caret_index(&state), 1);

        // A selection with the caret at its end renders head, selected, caret.
        state.select_all();
        assert_eq!(search_caret_index(&state), 2);
    }

    #[test]
    fn card_detail_has_no_activity_or_commit_meta() {
        let mut r = repo("r", "/work/r");
        assert_eq!(tile_detail(&r), "");
        // A drawer details load must not change the card's detail line.
        r.recent_commits = vec![commit("f4d7b63", "latest")];
        assert_eq!(tile_detail(&r), "");
    }
}
