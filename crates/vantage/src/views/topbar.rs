//! Merged app header — 40px, full window width.
//!
//! On macOS this row shares space with the native traffic lights, so it keeps
//! an ~84px left inset. The app name lives in the macOS menu bar, so the header
//! starts with the sidebar toggle and the active workspace pill, then the
//! global actions.

use gpui::{div, prelude::*, px, Context, IntoElement, MouseButton, Styled, Window};

use crate::app::VantageApp;
use crate::theme::{TextArea, FONT_MONO};
use crate::ui::DelayedTooltip;
use crate::ui::Txt;
use crate::ui::{icon_button, label_tooltip};

impl VantageApp {
    pub fn render_top_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let left_pad = if cfg!(target_os = "macos") && !window.is_fullscreen() {
            px(84.0)
        } else {
            px(12.0)
        };
        let selected = self.selected_repo().cloned();
        let sidebar_open = !self.sidebar_collapsed;
        let details_open = self.settings.right_panel_open;
        let initials = selected
            .as_ref()
            .and_then(|repo| repo.author.as_ref())
            .map(|author| initials(&author.name))
            .unwrap_or_else(|| "V".to_string());

        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(crate::theme::HEADER_HEIGHT)
            .flex_shrink_0()
            .pl(left_pad)
            .pr(px(10.0))
            .bg(theme.header_bg)
            .border_b_1()
            .border_color(theme.divider)
            // Drawn first so the buttons and pill sit above it; empty areas of
            // the bar fall through to this layer and move the window.
            .child(
                div()
                    .id("header-drag-region")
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
                // The fill stays on while the panel is open, so the button
                // reports state instead of only being a toggle.
                icon_button(
                    &theme,
                    "panel-left",
                    "sidebar-toggle",
                    "Toggle sidebar (⌘B)",
                )
                .when(sidebar_open, |b| b.bg(theme.nav_active_bg))
                .on_click(cx.listener(|this, _e, _w, cx| this.toggle_sidebar(cx))),
            )
            .child(
                // Active workspace and branch. This is a status pill, not a
                // menu: the workspace rail is where a repository is chosen.
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.divider)
                    .bg(theme.panel)
                    .shadow_sm()
                    .min_w(px(0.0))
                    .child(crate::ui::icon(
                        "folder-git-2",
                        crate::ui::IconSize::Sm,
                        theme.icon_idle,
                    ))
                    .child(
                        div()
                            .scaled_fam(FONT_MONO, 11.0, px(14.0), TextArea::Interface)
                            .medium()
                            .fg(theme.text_app)
                            .truncate()
                            .child(
                                selected
                                    .as_ref()
                                    .map(|repo| repo.name.clone())
                                    .unwrap_or_else(|| "No workspace".to_string()),
                            ),
                    )
                    .when_some(selected.as_ref(), |pill, repo| {
                        pill.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.0))
                                .fg(theme.text_dim)
                                .child("/"),
                        )
                        .child(
                            div()
                                .scaled_fam(FONT_MONO, 10.0, px(13.0), TextArea::Interface)
                                .fg(theme.label_muted)
                                .truncate()
                                .child(repo.current_branch.clone()),
                        )
                    }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .flex_shrink_0()
                    .child(
                        // This rescans the local working trees; it does not
                        // fetch from remotes (that is "Fetch Origin").
                        icon_button(
                            &theme,
                            "refresh-cw",
                            "refresh-status",
                            "Refresh repository status (⌘R)",
                        )
                        .on_click(cx.listener(|this, _e, _w, cx| this.refresh(cx))),
                    )
                    .child(
                        icon_button(
                            &theme,
                            "plus",
                            "add-repository",
                            "Add repository (⌘O) · Clone (⌘⇧O)",
                        )
                        .debug_selector(|| "add-repository".to_string())
                        .on_click(cx.listener(|this, _e, window, cx| {
                            this.open_add_modal(cx);
                            window.focus(&this.field_focus(crate::app::FieldId::ModalPath), cx);
                        })),
                    )
                    .child(
                        // No menu binding exists for this panel, so the label
                        // deliberately carries no shortcut hint.
                        icon_button(
                            &theme,
                            "panel-right",
                            "right-panel-toggle",
                            "Toggle details panel",
                        )
                        .when(details_open, |b| b.bg(theme.nav_active_bg))
                        .on_click(cx.listener(|this, _e, window, cx| {
                            this.toggle_right_panel(cx);
                            window.refresh();
                        })),
                    ),
            )
            .child(
                div()
                    .id("profile-avatar")
                    .flex()
                    .items_center()
                    .justify_center()
                    .ml(px(2.0))
                    .w(px(24.0))
                    .h(px(24.0))
                    .flex_shrink_0()
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(theme.border_strong)
                    .bg(theme.text_app)
                    .cursor_pointer()
                    .app_tooltip(label_tooltip(theme, "Settings (⌘,)"))
                    .text_size(px(9.5))
                    .medium()
                    .fg(theme.panel)
                    .hover(move |s| s.opacity(0.85))
                    .on_click(cx.listener(|this, _e, _w, cx| this.open_settings(cx)))
                    .child(initials),
            )
    }
}

/// Up to two initials from a person's name, for the avatar fallback.
fn initials(name: &str) -> String {
    let mut parts = name.split_whitespace().filter(|part| !part.is_empty());
    match (parts.next(), parts.next()) {
        (Some(first), Some(last)) => {
            let first = first.chars().next().unwrap_or(' ');
            let last = last.chars().next().unwrap_or(' ');
            format!("{first}{last}").to_uppercase()
        }
        (Some(only), None) => only.chars().take(2).collect::<String>().to_uppercase(),
        _ => "V".to_string(),
    }
}
