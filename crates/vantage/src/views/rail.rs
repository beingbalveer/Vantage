//! Activity rail — the 48 px icon column on the far left.
//!
//! It carries the primary destinations and the Settings entry. The workspace
//! rail beside it lists repositories, so this column stays icon-only at every
//! window width.

use gpui::{div, prelude::*, px, Context, IntoElement, Styled};

use crate::app::VantageApp;
use crate::theme::{scaled_px, TextArea};
use crate::ui::DelayedTooltip;
use crate::ui::{icon, label_tooltip, IconSize, Txt};

/// The menu shortcut that selects each destination. Mirrors the bindings in
/// `menu.rs`; keep them in sync when a section is added.
fn section_shortcut(section: crate::model::NavSection) -> &'static str {
    match section {
        crate::model::NavSection::Overview => "⌘1",
        crate::model::NavSection::Attention => "⌘2",
        crate::model::NavSection::Changes => "⌘3",
    }
}

/// Fixed width of the rail, in logical points.
pub const RAIL_WIDTH: f32 = 48.0;

impl VantageApp {
    pub fn render_activity_rail(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let items = self.nav_items();

        let mut nav = div().flex().flex_col().items_center().gap(px(4.0)).w_full();

        for item in items {
            let section = item.section;
            let active = item.active;
            let count = item.count;
            let label = format!(
                "{} ({count}) · {}",
                section.label(),
                section_shortcut(section)
            );
            // Attention and changes carry a numeric badge when they have
            // something to show; overview is a total, not an alert. A badge
            // says *what* the count is, where the old dot only said "something".
            let badge = (count > 0 && section != crate::model::NavSection::Overview).then(|| {
                if count > 99 {
                    "99+".to_string()
                } else {
                    count.to_string()
                }
            });

            nav = nav.child(
                div()
                    .id(gpui::SharedString::from(format!(
                        "activity-{}",
                        section.key()
                    )))
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .border_1()
                    .when(active, |d| {
                        d.bg(theme.panel)
                            .border_color(theme.border_strong)
                            .shadow_sm()
                    })
                    .when(!active, |d| {
                        d.border_color(gpui::rgba(0x00000000))
                            .hover(move |s| s.bg(theme.nav_hover_bg))
                    })
                    .app_tooltip(move |_window, cx| {
                        cx.new(|_| crate::ui::TextTooltip::new(theme, label.clone()))
                            .into()
                    })
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.select_section(section, cx);
                    }))
                    // A short accent bar on the rail edge makes the active
                    // destination readable even when the tile has no hover.
                    .when(active, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(-7.0))
                                .top(px(8.0))
                                .w(px(2.5))
                                .h(px(16.0))
                                .rounded(px(1.5))
                                .bg(theme.accent),
                        )
                    })
                    .child(icon(
                        section.icon(),
                        IconSize::Md,
                        if active {
                            theme.text_app
                        } else {
                            theme.icon_idle
                        },
                    ))
                    .when_some(badge, |d, badge| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(-4.0))
                                .right(px(-4.0))
                                .min_w(px(14.0))
                                .h(px(14.0))
                                .px(px(3.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(7.0))
                                .border_1()
                                .border_color(theme.bg_app)
                                .bg(theme.accent)
                                .child(
                                    div()
                                        .text_size(scaled_px(9.0, TextArea::Interface))
                                        .line_height(px(10.0))
                                        .semibold()
                                        .fg(theme.panel)
                                        .child(badge),
                                ),
                        )
                    }),
            );
        }

        div()
            .flex()
            .flex_col()
            .justify_between()
            .items_center()
            .w(px(RAIL_WIDTH))
            .h_full()
            .flex_shrink_0()
            .py(px(10.0))
            .bg(theme.bg_app)
            .border_r_1()
            .border_color(theme.divider)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .w_full()
                    // Wordmark: a small solid tile so the rail has an anchor.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(28.0))
                            .h(px(28.0))
                            .mb(px(4.0))
                            .rounded(px(8.0))
                            .bg(theme.text_app)
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .semibold()
                                    .fg(theme.panel)
                                    .child("V"),
                            ),
                    )
                    .child(nav),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .w_full()
                    .child(
                        div()
                            .id("activity-settings")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(theme.nav_hover_bg))
                            .app_tooltip(label_tooltip(theme, "Settings · ⌘,"))
                            .on_click(cx.listener(|this, _e, _w, cx| this.open_settings(cx)))
                            .child(icon("settings", IconSize::Md, theme.icon_idle)),
                    ),
            )
    }
}
