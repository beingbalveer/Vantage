//! Workspace rail — the repositories this app tracks, with their live working
//! tree state.
//!
//! The rail replaces the old navigation sidebar: destinations moved to the
//! activity rail, and this column answers "which workspace am I in?". Groups
//! stay available as a compact filter strip above the list.

use gpui::{div, prelude::*, px, rgba, Context, Div, IntoElement, MouseButton, Styled, Window};

use crate::app::{FieldId, VantageApp};
use crate::model::Repository;
use crate::theme::{TextArea, FONT_MONO, FONT_SANS, W_MEDIUM};
use crate::ui::{
    hit_target, icon, label_tooltip, FieldVariant, IconSize, TextTooltip, Txt, HIT_TARGET_MIN,
};

const RAIL_HEADER_HEIGHT: f32 = 40.0;

impl VantageApp {
    pub fn render_sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.sidebar_collapsed {
            // The activity rail remains; collapsing this column hides it
            // entirely instead of leaving an empty 56 px strip.
            return div().flex_shrink_0().into_any_element();
        }

        let theme = self.theme;

        div()
            .flex()
            .flex_col()
            .w(px(self.sidebar_width()))
            .h_full()
            .flex_shrink_0()
            .bg(theme.bg_app)
            .border_r_1()
            .border_color(theme.divider)
            .child(self.render_workspace_header(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .id("workspace-list-scroll")
                    .overflow_y_scroll()
                    .py(px(4.0))
                    .child(self.render_workspace_list(cx)),
            )
            .child(self.render_workspace_footer(cx))
            .into_any_element()
    }

    fn render_workspace_header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let count = self.filtered_repos().len();

        let mut header = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .min_h(px(RAIL_HEADER_HEIGHT))
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(theme.divider)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .scaled_fam(FONT_MONO, 10.0, px(13.0), TextArea::Interface)
                            .fg(theme.text_meta)
                            .child("WORKSPACES")
                            .child(div().text_size(px(9.5)).child(format!("· {count}"))),
                    )
                    .child(
                        div()
                            .id("workspace-add-repository")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(hit_target(22.0)))
                            .h(px(hit_target(22.0)))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.panel))
                            .tooltip(label_tooltip(theme, "Add repository"))
                            .on_click(cx.listener(|this, _e, _w, cx| {
                                this.open_add_modal(cx);
                            }))
                            .child(icon("plus", IconSize::Sm, theme.label_muted)),
                    ),
            );

        header = header.child(self.render_group_strip(cx));

        if self.is_adding_group {
            header = header.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(div().flex_1().min_w(px(0.0)).child(self.text_field(
                        FieldId::NewGroup,
                        "Group name…",
                        FieldVariant::Small,
                        window,
                        cx,
                    )))
                    .child(
                        div()
                            .id("workspace-new-group-submit")
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .h(px(HIT_TARGET_MIN))
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .bg(theme.primary_bg)
                            .cursor_pointer()
                            .fg(theme.primary_text)
                            .text_size(px(10.5))
                            .medium()
                            .hover(move |s| s.bg(theme.primary_bg_hover))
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

        header
    }

    /// Group filter chips: `All` plus every named group, with a small `+` to
    /// create one. Chips wrap so a long list still fits without a menu.
    fn render_group_strip(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let all_count = self.repos.len();
        let mut strip = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .child(self.render_group_chip("All", all_count, cx));

        for group in self.groups.clone() {
            let count = self.repos.iter().filter(|r| r.workspace == group).count();
            strip = strip.child(self.render_group_chip(&group, count, cx));
        }

        strip.child(
            div()
                .id("workspace-new-group")
                .flex()
                .items_center()
                .justify_center()
                .w(px(HIT_TARGET_MIN))
                .h(px(HIT_TARGET_MIN))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(theme.panel))
                .tooltip(label_tooltip(theme, "New group"))
                .on_click(cx.listener(|this, _e, _w, cx| this.toggle_new_group(cx)))
                .child(icon("plus", IconSize::Xxs, theme.icon_idle)),
        )
    }

    fn render_group_chip(
        &mut self,
        group: &str,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let active = self.active_group == group;
        let removable = group != "All" && group != "Ungrouped";
        let click_group = group.to_string();
        let remove_group = group.to_string();
        let remove_label = format!("Delete {remove_group} group");
        let tooltip_text = if group == "All" {
            "Show all workspaces".to_string()
        } else {
            format!("Show only {group} workspaces")
        };

        let mut chip = div()
            .id(gpui::SharedString::from(format!("group-chip-{group}")))
            .flex()
            .items_center()
            .gap(px(4.0))
            .h(px(HIT_TARGET_MIN))
            .px(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .cursor_pointer()
            .child(
                div()
                    .scaled_fam(FONT_SANS, 10.5, px(14.0), TextArea::Interface)
                    .child(group.to_string()),
            )
            .child(
                div()
                    .scaled_fam(FONT_MONO, 9.0, px(12.0), TextArea::Code)
                    .fg(theme.text_meta)
                    .child(format!("({count})")),
            )
            .when(active, |d| {
                d.bg(theme.nav_active_bg)
                    .border_color(theme.border_strong)
                    .fg(theme.text_app)
                    .medium()
            })
            .when(!active, |d| {
                d.border_color(rgba(0x00000000))
                    .fg(theme.text_meta)
                    .hover(move |s| s.bg(theme.panel).fg(theme.text_app))
            })
            .tooltip(move |_window, cx| {
                cx.new(|_| TextTooltip::new(theme, tooltip_text.clone()))
                    .into()
            })
            .on_click(cx.listener(move |this, _e, _w, cx| {
                this.select_group(click_group.clone(), cx);
            }));

        if removable {
            chip = chip.child(
                div()
                    .id(gpui::SharedString::from(format!(
                        "group-remove-{remove_group}"
                    )))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(20.0))
                    .h(px(20.0))
                    .rounded(px(3.0))
                    .cursor_pointer()
                    .opacity(0.55)
                    .hover(move |s| s.bg(theme.row_hover_bg).opacity(1.0))
                    .tooltip(move |_window, cx| {
                        cx.new(|_| TextTooltip::new(theme, remove_label.clone()))
                            .into()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            cx.stop_propagation();
                            this.delete_group(remove_group.clone(), cx);
                        }),
                    )
                    .child(icon("x", IconSize::Xxs, theme.label_muted)),
            );
        }

        chip
    }

    fn render_workspace_list(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let repos: Vec<Repository> = self.filtered_repos().into_iter().cloned().collect();

        if repos.is_empty() {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .px(px(12.0))
                .py(px(28.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .medium()
                        .fg(theme.text_body)
                        .child(if self.is_scanning {
                            "Scanning…"
                        } else {
                            "No workspaces"
                        }),
                )
                .child(div().text_size(px(10.0)).fg(theme.text_meta).child(
                    if self.active_group == "All" {
                        "Add a local Git repository to begin."
                    } else {
                        "This group has no repositories."
                    },
                ));
        }

        let mut list = div().flex().flex_col().gap(px(2.0)).px(px(6.0));

        for repo in repos {
            list = list.child(self.render_workspace_row(&repo, cx));
        }

        list
    }

    fn render_workspace_row(
        &mut self,
        repo: &Repository,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let active = self.selected_repo_id.as_deref() == Some(repo.id.as_str());
        let repo_id = repo.id.clone();
        let name = repo.name.clone();
        let branch = if repo.current_branch.is_empty() {
            "HEAD".to_string()
        } else {
            repo.current_branch.clone()
        };
        let changes = repo.uncommitted_files.len();
        let ahead = repo.ahead_count.max(0);
        let behind = repo.behind_count.max(0);
        let clean = changes == 0 && ahead == 0 && behind == 0;

        let mut row = div()
            .id(gpui::SharedString::from(format!("workspace-{}", repo.id)))
            .relative()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(7.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .border_1()
            .when(active, |d| {
                // A stronger tint plus the accent bar is the selection signal;
                // the border stays invisible so neighbouring group chrome does
                // not compete with it.
                d.bg(theme.nav_active_bg).border_color(rgba(0x00000000))
            })
            .when(!active, |d| {
                d.border_color(rgba(0x00000000))
                    .hover(move |s| s.bg(theme.panel))
            })
            .on_click(cx.listener(move |this, _e, _w, cx| {
                this.open_workspace(repo_id.clone(), cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .min_w(px(0.0))
                            .child(icon(
                                "folder-git-2",
                                IconSize::Sm,
                                if active {
                                    theme.text_app
                                } else {
                                    theme.icon_idle
                                },
                            ))
                            .child(
                                div()
                                    .scaled_fam(FONT_SANS, 11.5, px(15.0), TextArea::Interface)
                                    .when(active, |d| d.medium())
                                    .fg(theme.text_app)
                                    .truncate()
                                    .child(name),
                            ),
                    )
                    .child(if changes > 0 {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .flex_shrink_0()
                            .px(px(4.0))
                            .py(px(1.0))
                            .rounded(px(3.0))
                            .border_1()
                            .border_color(theme.error_border)
                            .bg(theme.error_bg)
                            .text_size(px(9.0))
                            .semibold()
                            .fg(theme.status_red)
                            .child(icon("file-diff", IconSize::Xxs, theme.status_red))
                            .child(format!("{changes} chg"))
                            .into_any_element()
                    } else if clean {
                        // The check carries the state without relying on the
                        // green colour alone.
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .flex_shrink_0()
                            .text_size(px(9.0))
                            .fg(theme.text_meta)
                            .child(icon("circle-check-big", IconSize::Xxs, theme.status_green))
                            .child("clean")
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .min_w(px(0.0))
                            .child(icon("git-branch", IconSize::Xxs, theme.icon_idle))
                            .child(
                                div()
                                    .scaled_fam(FONT_MONO, 9.5, px(12.0), TextArea::Code)
                                    .fg(theme.text_meta)
                                    .truncate()
                                    .child(branch),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .font_weight(W_MEDIUM)
                            .text_size(px(9.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(1.0))
                                    .fg(if ahead > 0 {
                                        theme.status_green
                                    } else {
                                        theme.text_meta
                                    })
                                    .child("↑")
                                    .child(ahead.to_string()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(1.0))
                                    .fg(if behind > 0 {
                                        theme.status_red
                                    } else {
                                        theme.text_meta
                                    })
                                    .child("↓")
                                    .child(behind.to_string()),
                            ),
                    ),
            );

        if active {
            row = row.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(6.0))
                    .bottom(px(6.0))
                    .w(px(3.0))
                    .rounded_r(px(2.0))
                    .bg(theme.accent),
            );
        }

        row
    }

    fn render_workspace_footer(&mut self, _cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let changed = self
            .repos
            .iter()
            .filter(|repo| !repo.uncommitted_files.is_empty())
            .count();

        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .flex_shrink_0()
            .px(px(10.0))
            .py(px(7.0))
            .border_t_1()
            .border_color(theme.divider)
            .bg(theme.panel)
            .text_size(px(9.5))
            .child(
                div()
                    .w(px(5.0))
                    .h(px(5.0))
                    .rounded(px(3.0))
                    .bg(if self.is_scanning {
                        theme.status_amber
                    } else {
                        theme.status_green
                    }),
            )
            .child(if self.is_scanning {
                div().fg(theme.text_meta).child("Scanning repositories…")
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        div()
                            .fg(theme.text_app)
                            .medium()
                            .child(self.repos.len().to_string()),
                    )
                    .child(div().fg(theme.text_meta).child("repos"))
                    .child(div().fg(theme.text_meta).child("·"))
                    .child(div().fg(theme.text_app).medium().child(changed.to_string()))
                    .child(div().fg(theme.text_meta).child("changed"))
            })
    }
}
