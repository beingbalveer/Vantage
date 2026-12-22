//! All Repositories / Needs Attention list: one bordered container of compact
//! two-line rows inside collapsible group headers.

use gpui::{
    div, prelude::*, px, relative, Context, Div, IntoElement, KeyDownEvent, Styled, Window,
};

use crate::app::{FieldId, SummaryFilter, VantageApp, REPO_LIST_KEY_CONTEXT};
use crate::model::RepoSyncState;
use crate::theme::{alpha, Theme};
use crate::ui::DelayedTooltip;
use crate::ui::focus::focus_ring;
use crate::ui::{
    hit_target, icon, label_tooltip, status_badges, BadgeDensity, FieldVariant, IconSize,
};
use crate::ui::{primary_button, secondary_button, Txt};

struct TableRow {
    id: String,
    name: String,
    workspace: String,
    branch: String,
    sync: RepoSyncState,
    uncommitted: usize,
    ahead: i32,
    behind: i32,
    activity: String,
}

struct TableSection {
    key: String,
    label: String,
    rows: Vec<TableRow>,
}

fn make_row(repo: &crate::model::Repository) -> TableRow {
    TableRow {
        id: repo.id.clone(),
        name: repo.name.clone(),
        workspace: repo.workspace.clone(),
        branch: repo.current_branch.clone(),
        sync: repo.sync_state,
        uncommitted: repo.uncommitted_files.len(),
        ahead: repo.ahead_count,
        behind: repo.behind_count,
        activity: repo.last_activity_label.clone(),
    }
}

impl VantageApp {
    pub fn render_repo_table(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let layout = self.dashboard_layout(window);
        let compact = layout.compact_list();
        let compact_summary = layout.compact_summary();
        // List navigation asked for the new selection to be revealed. The row
        // boxes were recorded during the previous prepaint, so this can compare
        // the real position against the viewport in the same frame.
        if std::mem::take(&mut self.repo_scroll_to_selection) {
            if let Some(row) = self
                .selected_repo_id
                .as_ref()
                .and_then(|id| self.repo_row_bounds.borrow().get(id).copied())
            {
                reveal_row(&self.repo_list_scroll, row);
            }
        }
        let search = self.render_repo_search(theme, window, cx);
        let query = self.repo_search.value.trim().to_string();
        let repos = self.filtered_repos();
        let rows: Vec<TableRow> = repos.iter().map(|r| make_row(r)).collect();
        drop(repos);

        let mut sections: Vec<TableSection> = Vec::new();
        let mut assigned = vec![false; rows.len()];
        for group in self.groups.clone() {
            let mut items = Vec::new();
            for (index, row) in rows.iter().enumerate() {
                if row.workspace == group {
                    assigned[index] = true;
                    items.push(clone_row(row));
                }
            }
            if items.is_empty() {
                continue;
            }
            sections.push(TableSection {
                key: group.clone(),
                label: group,
                rows: items,
            });
        }
        for (index, row) in rows.iter().enumerate() {
            if assigned[index] {
                continue;
            }
            if let Some(existing) = sections.iter_mut().find(|s| s.key == row.workspace) {
                existing.rows.push(clone_row(row));
            } else {
                sections.push(TableSection {
                    key: row.workspace.clone(),
                    label: row.workspace.clone(),
                    rows: vec![clone_row(row)],
                });
            }
        }

        let is_empty = sections.iter().all(|s| s.rows.is_empty());
        let list_focus = self.repo_list_focus();
        let list_focused = list_focus.is_focused(window);

        // Search and filter pills sit outside the list's key context: their
        // own arrows and Enter must never fall through to row navigation and
        // the list's Open action.
        let summary = self.render_summary_strip(theme, compact_summary, window, cx);
        let frame = move |body: gpui::Stateful<Div>| {
            div()
                .flex()
                .flex_col()
                .w_full()
                .min_w(px(0.0))
                .gap(px(10.0))
                .child(search)
                .child(summary)
                .child(body)
        };

        let mut table = div()
            .debug_selector(|| "repo-table".to_string())
            .id("repo-table")
            .flex()
            .flex_col()
            .w_full()
            .min_w(px(0.0))
            .gap(px(10.0))
            .track_focus(&list_focus)
            .key_context(REPO_LIST_KEY_CONTEXT);

        if self.is_refreshing {
            return frame(
                table.child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .bg(theme.panel)
                        .border_1()
                        .border_color(theme.divider)
                        .rounded(px(12.0))
                        .overflow_hidden()
                        .child(self.render_skeleton()),
                ),
            );
        }

        if is_empty {
            let searched = !query.is_empty();
            let card = div()
                .debug_selector(|| "repo-table-empty".to_string())
                .flex()
                .flex_col()
                .w_full()
                .bg(theme.panel)
                .border_1()
                .border_color(theme.divider)
                .rounded(px(12.0))
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .py(px(48.0))
                        .px(px(24.0))
                        .child(div().xs().fg(theme.label_muted).child(if searched {
                            format!("No repositories match \"{query}\".")
                        } else {
                            "No matching repositories.".to_string()
                        }))
                        .child(div().mt(px(12.0)).child(if searched {
                            secondary_button(&theme, "Clear search", Some("x"))
                                .id("repo-search-empty-clear")
                                .on_click(cx.listener(|this, _e, _w, cx| {
                                    this.clear_repo_search(cx);
                                }))
                                .into_any_element()
                        } else {
                            primary_button(&theme, "Reset filters", None)
                                .id("reset-filters")
                                .on_click(cx.listener(|this, _e, _w, cx| {
                                    this.reset_filters(cx);
                                }))
                                .into_any_element()
                        })),
                );
            return frame(table.child(card));
        }

        for section in &sections {
            let row_ids: Vec<String> = section.rows.iter().map(|row| row.id.clone()).collect();
            let recorded = self.repo_row_bounds.clone();
            let mut card = div()
                .flex()
                .flex_col()
                .w_full()
                .min_w(px(0.0))
                .bg(theme.panel)
                .border_1()
                .border_color(theme.divider)
                .rounded(px(12.0))
                .overflow_hidden()
                .child(self.render_group_header(theme, section, cx))
                // Children are the header followed by the rows, so the row at
                // `index` owns child box `index + 1`.
                .on_children_prepainted(move |bounds, _window, _cx| {
                    let mut recorded = recorded.borrow_mut();
                    for (index, id) in row_ids.iter().enumerate() {
                        if let Some(row) = bounds.get(index + 1) {
                            recorded.insert(id.clone(), *row);
                        }
                    }
                });

            if !self.collapsed_groups.contains(&section.key) {
                let mut previous_selected = false;
                for row in &section.rows {
                    card = card.child(self.render_row(
                        theme,
                        row,
                        compact,
                        layout.list_width,
                        list_focused,
                        previous_selected,
                        cx,
                    ));
                    previous_selected = self.selected_repo_id.as_deref() == Some(row.id.as_str());
                }
            }

            table = table.child(card);
        }

        frame(table)
    }

    fn render_group_header(
        &self,
        theme: Theme,
        section: &TableSection,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let collapsed = self.collapsed_groups.contains(&section.key);
        let key = section.key.clone();
        let count = section.rows.len();

        // The whole header is one hit target: label, count and chevron all sit
        // inside the same clickable row.
        div()
            .debug_selector({
                let id = format!("repo-group-{}", section.key);
                move || id.clone()
            })
            .id(gpui::SharedString::from(format!("group-header-{key}")))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .w_full()
            .bg(theme.group_head_bg)
            .px(px(12.0))
            .py(px(9.0))
            .cursor_pointer()
            .hover(move |s| s.bg(theme.nav_hover_bg))
            .on_click(cx.listener(move |this, _e, _w, cx| {
                this.toggle_group_collapsed(key.clone(), cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .display_xs()
                            .semibold()
                            .fg(theme.text_soft)
                            .child(section.label.clone()),
                    )
                    .child(
                        div()
                            .mono_xs()
                            .fg(theme.label_muted)
                            .child(format!("({count})")),
                    ),
            )
            .child(icon(
                if collapsed {
                    "chevron-right"
                } else {
                    "chevron-down"
                },
                IconSize::Sm,
                theme.icon_idle,
            ))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_row(
        &self,
        theme: Theme,
        row: &TableRow,
        compact: bool,
        list_width: f32,
        list_focused: bool,
        after_selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.selected_repo_id.as_deref() == Some(row.id.as_str());
        // A selected row is a soft accent wash rather than a solid fill, so it
        // reads in both appearances without hiding the dividers or the name.
        let selected_bg = alpha(theme.accent, if theme.is_dark { 0.16 } else { 0.07 });
        let selected_hover_bg = alpha(theme.accent, if theme.is_dark { 0.22 } else { 0.11 });
        let selected_border = alpha(theme.row_border, 0.45);
        // GPUI clips nested text without a suffix on its first layout pass, so
        // fit the branch name up front. Reserve the icon, timestamp, gaps and
        // row padding; the full name is still available in the tooltip.
        let branch_text = crate::text::ellipsize(
            cx,
            &row.branch,
            crate::theme::FONT_MONO,
            gpui::FontWeight(400.0),
            crate::theme::scale_size(crate::theme::TEXT_XS, crate::theme::TextArea::Code),
            px((list_width - 160.0).max(90.0)),
        );
        let repo_id = row.id.clone();
        let density = if compact {
            BadgeDensity::Compact
        } else {
            BadgeDensity::Full
        };
        let badge_id = format!("repo-badges-{}", row.id);
        let top_id = format!("repo-row-top-{}", row.id);

        div()
            .debug_selector({
                let id = format!("repo-row-{}", row.id);
                move || id.clone()
            })
            .id(gpui::SharedString::from(format!("repo-row-{}", row.id)))
            .group("repo-row")
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .min_w(px(0.0))
            .gap(px(if compact { 4.0 } else { 5.0 }))
            .px(px(if compact { 10.0 } else { 12.0 }))
            .py(px(if compact { 8.0 } else { 10.0 }))
            .cursor_pointer()
            .border_t_1()
            .border_color(if selected || after_selected {
                selected_border
            } else {
                theme.row_border
            })
            .bg(if selected { selected_bg } else { theme.panel })
            .hover(move |s| {
                s.bg(if selected {
                    selected_hover_bg
                } else {
                    theme.row_hover_bg
                })
            })
            // The row the pointer or arrow keys landed on carries the focus
            // ring, so roving focus is visible even when the tint is subtle.
            .when(selected && list_focused, |d| d.shadow(focus_ring(&theme)))
            .when(selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .bottom(px(0.0))
                        .w(px(3.0))
                        .bg(theme.accent),
                )
            })
            .on_click(cx.listener(move |this, _e, window, cx| {
                this.select_repo(repo_id.clone(), cx);
                // A row click makes the list the active keyboard context, so
                // the following arrow keys belong to it.
                this.focus_repo_list(window, cx);
                window.refresh();
            }))
            // Name first: it is what the eye looks for. When the list is
            // narrow the badges shrink to icon + count before the name loses
            // all its room, and they wrap instead of overflowing the card.
            .child(
                div()
                    .debug_selector({
                        let id = format!("repo-row-top-{}", row.id);
                        move || id.clone()
                    })
                    .id(gpui::SharedString::from(top_id))
                    .flex()
                    .items_center()
                    .gap(px(if compact { 8.0 } else { 10.0 }))
                    .w_full()
                    .min_w(px(0.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .sm()
                            .medium()
                            .fg(theme.text_app)
                            .truncate()
                            .child(row.name.clone()),
                    )
                    .child(status_badges(
                        &theme,
                        row.uncommitted,
                        row.ahead,
                        row.behind,
                        row.sync == RepoSyncState::Conflict,
                        density,
                        &badge_id,
                    )),
            )
            // Branch, then how long ago it moved, then the row action.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .w_full()
                    .min_w(px(0.0))
                    .child(icon("git-branch", IconSize::Xxs, theme.text_dim))
                    .child({
                        let tip = row.branch.clone();
                        div()
                            .id(gpui::SharedString::from(format!("repo-branch-{}", row.id)))
                            .flex_1()
                            .min_w(px(0.0))
                            .mono_xs()
                            .fg(theme.text_meta)
                            .truncate()
                            .app_tooltip(move |_window, cx| {
                                cx.new(|_| crate::ui::TextTooltip::new(theme, tip.clone()))
                                    .into()
                            })
                            .child(branch_text)
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .xs()
                            .fg(theme.text_meta)
                            .whitespace_nowrap()
                            .child(row.activity.clone()),
                    ),
            )
    }

    fn render_skeleton(&self) -> impl IntoElement {
        let theme = self.theme;
        let mut list = div().flex().flex_col().w_full();

        for index in 0..6 {
            let mut row = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(24.0))
                .w_full()
                .px(px(20.0))
                .py(px(14.0));
            if index > 0 {
                row = row.border_t_1().border_color(theme.divider);
            }
            list = list.child(
                row.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .w(relative(0.33))
                        .child(
                            div()
                                .h(px(16.0))
                                .w(px(160.0))
                                .rounded(px(4.0))
                                .bg(theme.divider),
                        )
                        .child(
                            div()
                                .h(px(12.0))
                                .w(px(224.0))
                                .rounded(px(4.0))
                                .bg(crate::theme::alpha(theme.divider, 0.6)),
                        ),
                )
                .child(
                    div()
                        .h(px(16.0))
                        .w(px(128.0))
                        .rounded(px(4.0))
                        .bg(theme.divider),
                )
                .child(
                    div()
                        .h(px(16.0))
                        .w(px(96.0))
                        .rounded(px(4.0))
                        .bg(theme.divider),
                )
                .child(
                    div()
                        .h(px(16.0))
                        .w(px(80.0))
                        .rounded(px(4.0))
                        .bg(theme.divider),
                ),
            );
        }
        list
    }
}

/// The All item is the selected filter whenever no narrower filter is stored.
fn summary_item_selected(active: Option<SummaryFilter>, filter: SummaryFilter) -> bool {
    active == Some(filter) || (active.is_none() && filter == SummaryFilter::All)
}

/// The next pill in the strip, wrapping at both ends.
fn summary_neighbour(filter: SummaryFilter, step: isize) -> SummaryFilter {
    let all = SummaryFilter::ALL;
    let index = all.iter().position(|item| *item == filter).unwrap_or(0) as isize;
    all[(index + step).rem_euclid(all.len() as isize) as usize]
}

impl VantageApp {
    /// The inventory search sits above the summary strip and outside the
    /// list's key context, so typing never moves the row selection.
    fn render_repo_search(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> Div {
        let has_query = !self.repo_search.value.is_empty();
        let mut row = div()
            .debug_selector(|| "repo-search".to_string())
            .flex()
            .items_center()
            .gap(px(6.0))
            .w_full()
            .min_w(px(0.0));

        row = row.child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        // Escape clears and hands the keyboard back to the list
                        // in one step, even when the value carried a selection.
                        "escape" => {
                            this.clear_repo_search(cx);
                            this.focus_repo_list(window, cx);
                            cx.stop_propagation();
                        }
                        // Enter jumps into the results instead of submitting.
                        "enter" => {
                            this.focus_repo_list(window, cx);
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                }))
                .child(self.text_field(
                    FieldId::RepoSearch,
                    "Filter repos… (⌘K)",
                    FieldVariant::Search,
                    window,
                    cx,
                )),
        );

        if has_query {
            row = row.child(
                div()
                    .debug_selector(|| "repo-search-clear".to_string())
                    .id("repo-search-clear")
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .w(px(hit_target(24.0)))
                    .h(px(hit_target(24.0)))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.nav_hover_bg))
                    .app_tooltip(label_tooltip(theme, "Clear search"))
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        this.clear_repo_search(cx);
                    }))
                    .child(icon("x", IconSize::Sm, theme.label_muted)),
            );
        }

        row
    }
}

/// One line of totals above the list. Each item is a real filter pill: border,
/// hover, a keyboard focus ring, and a selected state that never relies on
/// colour alone.
impl VantageApp {
    fn render_summary_strip(
        &self,
        theme: Theme,
        compact: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let summary = self.repo_summary();
        let active = self.summary_filter;
        let mut strip = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(if compact { 4.0 } else { 6.0 }))
            .w_full()
            .min_w(px(0.0));

        // Wide labels say what the numbers mean; the compact list swaps in one
        // word per filter. Every pill keeps an icon, so the category survives
        // even when the status colour does not.
        let items = [
            (
                SummaryFilter::All,
                summary.total,
                "repositories",
                "repos",
                "all",
                theme.text_meta,
                "layers",
            ),
            (
                SummaryFilter::Uncommitted,
                summary.uncommitted,
                "uncommitted",
                "uncommitted",
                "dirty",
                theme.status_amber,
                "alert-triangle",
            ),
            (
                SummaryFilter::Unpushed,
                summary.unpushed,
                "unpushed",
                "unpushed",
                "unpushed",
                theme.status_blue,
                "arrow-up",
            ),
            (
                SummaryFilter::Clean,
                summary.clean,
                "clean",
                "clean",
                "clean",
                theme.status_green,
                "circle-check-big",
            ),
        ];

        for (filter, count, id_label, label, short_label, color, glyph) in items {
            let selected = summary_item_selected(active, filter);
            let muted = count == 0;
            let label = if compact { short_label } else { label };
            let focus = self.summary_filter_focus(filter);
            let focused = focus.is_focused(window);
            let selected_bg = theme.accent_soft;
            let hover_background = if selected {
                alpha(theme.accent, if theme.is_dark { 0.24 } else { 0.14 })
            } else {
                theme.nav_hover_bg
            };
            let hover_border = if selected {
                theme.accent
            } else {
                theme.border_strong
            };

            let item = div()
                .debug_selector({
                    let id = format!("summary-{id_label}");
                    move || id.clone()
                })
                .id(gpui::SharedString::from(format!("summary-{id_label}")))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(if compact { 4.0 } else { 6.0 }))
                .h(px(hit_target(28.0)))
                .px(px(if compact { 5.0 } else { 8.0 }))
                .rounded(px(7.0))
                .border_1()
                .border_color(if selected {
                    theme.accent
                } else {
                    theme.divider
                })
                .bg(if selected { selected_bg } else { theme.panel })
                .cursor_pointer()
                .whitespace_nowrap()
                .track_focus(&focus)
                .tab_stop(true)
                .hover(move |s| s.bg(hover_background).border_color(hover_border))
                .when(focused, move |d| d.shadow(focus_ring(&theme)))
                .on_click(cx.listener(move |this, _e, window, cx| {
                    window.focus(&this.summary_filter_focus(filter), cx);
                    this.toggle_summary_filter(filter, cx);
                }))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "enter" | "space" => {
                            this.toggle_summary_filter(filter, cx);
                            cx.stop_propagation();
                        }
                        "left" | "right" => {
                            let step = if event.keystroke.key == "left" { -1 } else { 1 };
                            let next = summary_neighbour(filter, step);
                            window.focus(&this.summary_filter_focus(next), cx);
                            cx.notify();
                            cx.stop_propagation();
                        }
                        "escape" => {
                            this.focus_repo_list(window, cx);
                            cx.stop_propagation();
                        }
                        // Leave the strip downwards into the rows it filters.
                        "down" => {
                            this.focus_repo_list(window, cx);
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                }))
                // The icon is the non-colour cue: a stack, a warning, an arrow
                // up and a check each read differently in grayscale.
                .child(icon(
                    glyph,
                    IconSize::Xs,
                    if muted && !selected {
                        theme.text_dim
                    } else {
                        color
                    },
                ))
                .child(
                    div()
                        .xs()
                        .medium()
                        .when(selected, |d| d.semibold())
                        .fg(if selected {
                            theme.text_app
                        } else if muted {
                            theme.label_muted
                        } else if compact {
                            color
                        } else {
                            theme.text_body
                        })
                        .child(count.to_string()),
                )
                .child(
                    div()
                        .xs()
                        .when(selected, |d| d.semibold())
                        .fg(if selected {
                            theme.text_app
                        } else if muted {
                            theme.label_muted
                        } else {
                            theme.text_body
                        })
                        .child(label),
                )
                .when(selected, |d| {
                    d.child(icon("check", IconSize::Xxs, theme.accent))
                });
            strip = strip.child(item);
        }

        if active.is_some() {
            strip = strip.child(
                div()
                    .debug_selector(|| "summary-clear".to_string())
                    .id("summary-clear")
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .h(px(hit_target(24.0)))
                    .px(px(if compact { 5.0 } else { 8.0 }))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.nav_hover_bg))
                    .child(icon("x", IconSize::Xs, theme.label_muted))
                    .child(div().xs().medium().fg(theme.text_soft).child("Clear"))
                    .on_click(cx.listener(|this, _e, _w, cx| this.clear_summary_filter(cx))),
            );
        }

        strip
    }
}

/// Scroll the viewport the least amount that brings `row` fully into view.
fn reveal_row(handle: &gpui::ScrollHandle, row: gpui::Bounds<gpui::Pixels>) {
    let viewport = handle.bounds();
    let mut offset = handle.offset();
    if row.top() + offset.y < viewport.top() {
        offset.y = viewport.top() - row.top();
    } else if row.bottom() + offset.y > viewport.bottom() {
        offset.y = viewport.bottom() - row.bottom();
    }
    handle.set_offset(offset);
}

fn clone_row(row: &TableRow) -> TableRow {
    TableRow {
        id: row.id.clone(),
        name: row.name.clone(),
        workspace: row.workspace.clone(),
        branch: row.branch.clone(),
        sync: row.sync,
        uncommitted: row.uncommitted,
        ahead: row.ahead,
        behind: row.behind,
        activity: row.activity.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::summary_item_selected;
    use crate::app::SummaryFilter;

    #[test]
    fn summary_item_selection_follows_the_filter_state() {
        assert!(
            summary_item_selected(None, SummaryFilter::All),
            "the unfiltered strip must show All as selected"
        );
        assert!(!summary_item_selected(None, SummaryFilter::Uncommitted));
        assert!(!summary_item_selected(
            Some(SummaryFilter::Uncommitted),
            SummaryFilter::All
        ));
        assert!(summary_item_selected(
            Some(SummaryFilter::Uncommitted),
            SummaryFilter::Uncommitted
        ));
        assert!(!summary_item_selected(
            Some(SummaryFilter::Unpushed),
            SummaryFilter::Clean
        ));
    }
}
