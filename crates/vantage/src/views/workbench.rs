//! Repository workbench — the changes column and the diff canvas.
//!
//! Selecting a workspace swaps the inventory table for this view: a compact
//! index on the left and the selected file's patch on the canvas. Everything
//! here reads from state the inspector already uses, so the two panes always
//! agree about staging and previews.

use gpui::{div, prelude::*, px, AnyElement, Context, IntoElement, Styled, Window};

use crate::app::{FieldId, RepoOp, VantageApp};
use crate::model::{file_status_code, ChangedFile, FileChangeStatus, Repository};
use crate::theme::{alpha, TextArea, FONT_MONO};
use crate::ui::{checkbox, icon, label_tooltip, IconSize, Txt};
use crate::views::inspector::preview_row;

/// Width of the changes column.
const CHANGES_COLUMN_WIDTH: f32 = 288.0;

impl VantageApp {
    pub fn render_workbench(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(repo) = self.selected_repo().cloned() else {
            return div().into_any_element();
        };

        div()
            .debug_selector(|| "workbench".to_string())
            .flex()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .h_full()
            .child(self.render_changes_column(&repo, window, cx))
            .child(self.render_diff_canvas(&repo, cx))
            .into_any_element()
    }

    fn render_changes_column(
        &mut self,
        repo: &Repository,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let staged = repo
            .uncommitted_files
            .iter()
            .filter(|file| file.staged)
            .count();
        let total = repo.uncommitted_files.len();

        div()
            .debug_selector(|| "workbench-changes".to_string())
            .flex()
            .flex_col()
            .w(px(CHANGES_COLUMN_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(theme.panel)
            .border_r_1()
            .border_color(theme.divider)
            // Changes is the only tab this column owns; history and branches
            // stay in the details panel, which the header can open.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .p(px(6.0))
                    .border_b_1()
                    .border_color(theme.divider)
                    .bg(theme.bg_app)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .px(px(7.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .bg(theme.panel)
                            .border_1()
                            .border_color(theme.divider)
                            .shadow_sm()
                            .text_size(px(10.5))
                            .semibold()
                            .fg(theme.text_app)
                            .child("Changes")
                            .child(
                                div()
                                    .px(px(4.0))
                                    .py(px(0.0))
                                    .rounded(px(3.0))
                                    .bg(theme.text_app)
                                    .fg(theme.panel)
                                    .text_size(px(9.0))
                                    .child(total.to_string()),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_right()
                            .pr(px(2.0))
                            .text_size(px(9.0))
                            .fg(theme.text_dim)
                            .child(format!("{staged}/{total} staged")),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .id("workbench-file-list")
                    .overflow_y_scroll()
                    .when(total == 0, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(3.0))
                                .py(px(36.0))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .medium()
                                        .fg(theme.text_body)
                                        .child("Working tree is clean"),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .fg(theme.label_muted)
                                        .child(format!("on {}", repo.current_branch)),
                                ),
                        )
                    })
                    .when(total > 0, |d| {
                        d.child(self.render_file_section(repo, true, cx))
                            .child(self.render_file_section(repo, false, cx))
                    }),
            )
            .child(self.render_compact_commit(repo, window, cx))
    }

    fn render_file_section(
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
        let title = if staged {
            format!("Staged ({count})")
        } else {
            format!("Changes ({count})")
        };
        let all_staged = staged && count == repo.uncommitted_files.len();
        let action_label = if all_staged {
            "Unstage all"
        } else {
            "Stage all"
        };
        let repo_id = repo.id.clone();

        let mut section = div().flex().flex_col().flex_shrink_0().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(10.0))
                .pt(px(8.0))
                .pb(px(3.0))
                .text_size(px(9.0))
                .semibold()
                .fg(theme.label_muted)
                .child(title.to_uppercase())
                .child(
                    div()
                        .id(gpui::SharedString::from(format!(
                            "stage-all-{staged}-{}",
                            repo.id
                        )))
                        .cursor_pointer()
                        .font_weight(gpui::FontWeight(400.0))
                        .hover(move |s| s.fg(theme.text_app).underline())
                        .on_click(cx.listener(move |this, _e, _w, cx| {
                            this.toggle_all_staged(&repo_id, cx);
                        }))
                        .child(action_label),
                ),
        );

        if count == 0 {
            return section.child(
                div()
                    .px(px(10.0))
                    .py(px(4.0))
                    .text_size(px(9.5))
                    .fg(theme.text_dim)
                    .child(if staged {
                        "Nothing staged yet"
                    } else {
                        "No unstaged files"
                    }),
            );
        }

        for file in files {
            section = section.child(self.render_file_row(repo, &file, cx));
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
            FileChangeStatus::Modified => theme.status_amber,
            FileChangeStatus::Added => theme.diff_add,
            FileChangeStatus::Deleted => theme.diff_del,
            FileChangeStatus::Untracked => theme.text_dim,
            FileChangeStatus::Conflicted => theme.status_red,
        };
        let (directory, name) = split_path(&file.path);
        let repo_id = repo.id.clone();
        let file_path = file.path.clone();
        let preview_repo = repo.id.clone();
        let preview_file = file.clone();
        let select_path = file.path.clone();
        let debug_path = file.path.clone();

        div()
            .id(gpui::SharedString::from(format!(
                "workbench-file-{}",
                file.path
            )))
            .debug_selector(move || format!("workbench-file-{debug_path}"))
            .flex()
            .flex_col()
            .flex_shrink_0()
            .mx(px(6.0))
            .px(px(6.0))
            .py(px(4.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .when(selected, |d| {
                d.bg(theme.nav_active_bg)
                    .border_1()
                    .border_color(theme.divider)
            })
            .when(!selected, |d| {
                d.border_1()
                    .border_color(alpha(theme.divider, 0.0))
                    .hover(move |s| s.bg(theme.row_hover_bg))
            })
            .on_click(cx.listener(move |this, _e, _w, cx| {
                let opening = this.expanded_file.as_deref() != Some(select_path.as_str());
                this.expanded_file = if opening {
                    Some(select_path.clone())
                } else {
                    None
                };
                if opening {
                    this.request_file_preview(preview_repo.clone(), &preview_file, cx);
                }
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .min_w(px(0.0))
                    .child(
                        div()
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |this, _e, _w, cx| {
                                    cx.stop_propagation();
                                    this.toggle_file_stage(&repo_id, &file_path, cx);
                                }),
                            )
                            .child(
                                checkbox(&theme, file.staged).id(gpui::SharedString::from(
                                    format!("wb-stage-{}", file.path),
                                )),
                            ),
                    )
                    .child(
                        div()
                            .w(px(11.0))
                            .flex_shrink_0()
                            .text_center()
                            .text_size(px(9.0))
                            .semibold()
                            .fg(status_color)
                            .child(file_status_code(file.status)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .scaled_fam(FONT_MONO, 10.5, px(14.0), TextArea::Interface)
                                    .when(selected, |d| d.medium())
                                    .fg(theme.text_app)
                                    .truncate()
                                    .child(name),
                            )
                            .when(!directory.is_empty(), |d| {
                                d.child(
                                    div()
                                        .scaled_fam(FONT_MONO, 8.5, px(11.0), TextArea::Interface)
                                        .fg(theme.text_dim)
                                        .truncate()
                                        .child(format!("{directory}/")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .scaled_fam(FONT_MONO, 8.5, px(11.0), TextArea::Interface)
                            .child(
                                div()
                                    .fg(theme.diff_add)
                                    .child(format!("+{}", file.additions)),
                            )
                            .child(
                                div()
                                    .fg(theme.diff_del)
                                    .child(format!("-{}", file.deletions)),
                            ),
                    ),
            )
    }

    fn render_compact_commit(
        &mut self,
        repo: &Repository,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let staged = self.ticked_count(repo);
        let running = self.repo_op(&repo.id);
        let busy = running.is_some();
        let committing = running == Some(RepoOp::Commit);
        let message_ready = !self.composer().message.value.trim().is_empty();
        let amending = self.composer().amending;
        let can_commit = !busy && message_ready && (amending || staged > 0);
        let label = if committing {
            RepoOp::Commit.in_progress_label().to_string()
        } else if amending {
            "Amend commit".to_string()
        } else if staged > 0 {
            format!("Commit ({staged})")
        } else {
            "Commit".to_string()
        };

        let button: AnyElement = if can_commit {
            crate::ui::accent_button(&theme, label)
                .id("workbench-commit")
                .on_click(cx.listener(|this, _e, _w, cx| this.commit_selected(cx)))
                .into_any_element()
        } else {
            crate::ui::disabled_button(&theme, label)
                .id("workbench-commit")
                .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .flex_shrink_0()
            .p(px(8.0))
            .border_t_1()
            .border_color(theme.divider)
            .bg(theme.bg_app)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(2.0))
                    .text_size(px(9.5))
                    .fg(theme.label_muted)
                    .child(icon("git-branch", IconSize::Xxs, theme.text_dim))
                    .child(
                        div()
                            .scaled_fam(FONT_MONO, 9.5, px(12.0), TextArea::Interface)
                            .medium()
                            .fg(theme.text_body)
                            .truncate()
                            .child(repo.current_branch.clone()),
                    )
                    .child(div().flex_1())
                    .when(amending, |d| {
                        d.child(div().fg(theme.status_amber).child("amending"))
                    }),
            )
            .child(div().w_full().child(self.text_field(
                FieldId::CommitMessage,
                "Commit message",
                crate::ui::FieldVariant::Row,
                window,
                cx,
            )))
            .child(div().w_full().child(self.text_field(
                FieldId::CommitBody,
                "Description (optional)",
                crate::ui::FieldVariant::Row,
                window,
                cx,
            )))
            .child(div().w_full().child(button))
    }

    fn render_diff_canvas(
        &mut self,
        repo: &Repository,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
                .min_w(px(0.0))
                .h_full()
                .bg(theme.panel)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .flex_1()
                        .gap(px(4.0))
                        .child(icon("file-diff", IconSize::Xl, theme.text_dim))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .medium()
                                .fg(theme.text_body)
                                .child("Select a file"),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .fg(theme.label_muted)
                                .child("Its patch appears here, line by line."),
                        ),
                );
        };

        let (directory, name) = split_path(&file.path);
        let mut canvas = div()
            .debug_selector(|| "workbench-canvas".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .bg(theme.panel)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .h(px(40.0))
                    .px(px(10.0))
                    .border_b_1()
                    .border_color(theme.divider)
                    .bg(theme.bg_app)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .min_w(px(0.0))
                            .child(icon("file-diff", IconSize::Sm, theme.text_dim))
                            .when(!directory.is_empty(), |d| {
                                d.child(
                                    div()
                                        .scaled_fam(FONT_MONO, 10.0, px(13.0), TextArea::Interface)
                                        .fg(theme.text_dim)
                                        .child(format!("{directory}/")),
                                )
                            })
                            .child(
                                div()
                                    .scaled_fam(FONT_MONO, 10.5, px(13.0), TextArea::Interface)
                                    .semibold()
                                    .fg(theme.text_app)
                                    .truncate()
                                    .child(name),
                            )
                            .child(
                                div()
                                    .ml(px(2.0))
                                    .px(px(4.0))
                                    .py(px(0.0))
                                    .rounded(px(3.0))
                                    .border_1()
                                    .border_color(alpha(theme.diff_add, 0.5))
                                    .text_size(px(9.0))
                                    .fg(theme.diff_add)
                                    .child(format!("+{}", file.additions)),
                            )
                            .child(
                                div()
                                    .px(px(4.0))
                                    .rounded(px(3.0))
                                    .border_1()
                                    .border_color(alpha(theme.diff_del, 0.5))
                                    .text_size(px(9.0))
                                    .fg(theme.diff_del)
                                    .child(format!("-{}", file.deletions)),
                            ),
                    )
                    .child(
                        div()
                            .id("workbench-toggle-stage")
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .flex_shrink_0()
                            .h(px(22.0))
                            .px(px(7.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .bg(if file.staged {
                                theme.text_app
                            } else {
                                theme.panel
                            })
                            .fg(if file.staged {
                                theme.panel
                            } else {
                                theme.text_body
                            })
                            .border_1()
                            .border_color(if file.staged {
                                theme.text_app
                            } else {
                                theme.divider
                            })
                            .text_size(px(9.5))
                            .medium()
                            .tooltip(label_tooltip(
                                theme,
                                if file.staged {
                                    "Unstage file"
                                } else {
                                    "Stage file"
                                },
                            ))
                            .on_click(cx.listener({
                                let repo_id = repo.id.clone();
                                let path = file.path.clone();
                                move |this, _e, _w, cx| {
                                    this.toggle_file_stage(&repo_id, &path, cx);
                                }
                            }))
                            .child(icon(
                                "check",
                                IconSize::Xxs,
                                if file.staged {
                                    theme.panel
                                } else {
                                    theme.text_body
                                },
                            ))
                            .child(if file.staged { "Staged" } else { "Stage" }),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .id("workbench-diff-scroll")
                    .overflow_y_scroll()
                    .overflow_x_scroll()
                    .py(px(4.0))
                    .mono_xs()
                    .child(self.render_preview_body(repo, &file, cx)),
            );

        canvas = canvas.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .flex_shrink_0()
                .h(px(22.0))
                .px(px(10.0))
                .border_t_1()
                .border_color(theme.divider)
                .bg(theme.bg_app)
                .text_size(px(9.0))
                .fg(theme.text_dim)
                .child(
                    div()
                        .scaled_fam(FONT_MONO, 9.0, px(12.0), TextArea::Interface)
                        .child(if file.staged {
                            "index → HEAD"
                        } else {
                            "working tree → index"
                        }),
                )
                .child(
                    div()
                        .scaled_fam(FONT_MONO, 9.0, px(12.0), TextArea::Interface)
                        .child(format!(
                            "{} line{}",
                            file.additions + file.deletions,
                            if file.additions + file.deletions == 1 {
                                ""
                            } else {
                                "s"
                            }
                        )),
                ),
        );

        canvas
    }

    /// The patch body, from the on-demand preview when it has landed and from
    /// the scan's own preview otherwise.
    fn render_preview_body(
        &mut self,
        repo: &Repository,
        file: &ChangedFile,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let empty = |message: &str| {
            div()
                .px(px(12.0))
                .py(px(8.0))
                .text_size(px(10.0))
                .fg(theme.text_meta)
                .child(message.to_string())
                .into_any_element()
        };

        if crate::views::inspector::is_image_path(&file.path) {
            let full = crate::app::expand_home(&repo.local_path).join(&file.path);
            return div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .p(px(12.0))
                .child(
                    gpui::img(full)
                        .max_h(px(360.0))
                        .max_w(px(560.0))
                        .object_fit(gpui::ObjectFit::Contain),
                )
                .child(
                    div()
                        .text_size(px(9.5))
                        .fg(theme.text_dim)
                        .child("Image changes have no line diff."),
                )
                .into_any_element();
        }

        if let Some(preview) = self.file_preview(&repo.id, file) {
            if preview.error.is_some() {
                return empty("Preview unavailable.");
            }
            if preview.lines.is_empty() {
                return empty("No textual changes.");
            }
            let mut body = div().flex().flex_col().w_full();
            for line in &preview.lines {
                body = body.child(preview_row(&theme, line));
            }
            if preview.truncated {
                body = body.child(
                    div()
                        .px(px(10.0))
                        .py(px(4.0))
                        .text_size(px(9.5))
                        .fg(theme.label_muted)
                        .child("Preview stops here — open the file for the rest."),
                );
            }
            return body.into_any_element();
        }

        if self.file_preview_pending(&repo.id, &file.path) {
            return empty("Loading preview…");
        }

        if file.diff_preview.is_empty() {
            return empty(match file.status {
                FileChangeStatus::Untracked => "New file — nothing to diff against yet.",
                FileChangeStatus::Conflicted => {
                    "Conflicted file — resolve it in your editor to see a diff."
                }
                _ => "No textual changes.",
            });
        }

        let mut body = div().flex().flex_col().w_full();
        for line in &file.diff_preview {
            body = body.child(preview_row(&theme, line));
        }
        if file.preview_truncated {
            body = body.child(
                div()
                    .px(px(10.0))
                    .py(px(4.0))
                    .text_size(px(9.5))
                    .fg(theme.label_muted)
                    .child("Preview stops here — open the file for the rest."),
            );
        }
        body.into_any_element()
    }
}

fn split_path(path: &str) -> (String, String) {
    match path.rsplit_once('/') {
        Some((directory, name)) => (directory.to_string(), name.to_string()),
        None => (String::new(), path.to_string()),
    }
}
