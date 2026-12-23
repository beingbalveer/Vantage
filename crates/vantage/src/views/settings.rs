//! Settings modal — v2 preferences only.

use gpui::{
    div, point, prelude::*, px, relative, BoxShadow, Context, Div, FontWeight, IntoElement, Rgba,
    Stateful, Styled, Window,
};

use vantage_core::git::identity::IdentityScope;
use vantage_core::git::refs::PullStrategy;

use crate::settings::CheckoutDefault;

use crate::app::{FieldId, VantageApp};
use crate::icons::icon;
use crate::settings::{
    format_update_check_time, DateFormat, DefaultView, SettingsSection, SortOrder, ThemeChoice,
};
use crate::theme::{
    alpha, Theme, REPOGLANCE_FONT_MONO, REPOGLANCE_FONT_SANS, W_MEDIUM, W_SEMIBOLD,
};
use crate::ui::{destructive_button, secondary_button, FieldVariant};
use crate::update_check::UpdateState;

impl VantageApp {
    pub fn render_settings_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let section = self.settings_section;
        if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.modal_focus, cx);
        }

        let backdrop = div()
            .debug_selector(|| "settings-backdrop".to_string())
            .id("settings-backdrop")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .w(relative(1.0))
            .h(relative(1.0))
            .bg(t.scrim)
            .on_click(cx.listener(|this, _e, _w, cx| this.close_settings(cx)));

        let shadow = BoxShadow {
            color: t.shadow.into(),
            offset: point(px(0.0), px(18.0)),
            blur_radius: px(48.0),
            spread_radius: px(0.0),
            inset: false,
        };

        let card = div()
            .debug_selector(|| "settings-card".to_string())
            .id("settings-card")
            .occlude()
            .relative()
            .flex()
            .flex_col()
            .w(px(760.0))
            .h(px(580.0))
            .max_h(relative(0.9))
            .bg(t.win)
            .text_color(t.text)
            .font_family(REPOGLANCE_FONT_SANS)
            .text_size(px(13.0))
            .border_1()
            .border_color(t.line)
            .rounded(px(13.0))
            .shadow(vec![shadow])
            .overflow_hidden()
            .track_focus(&self.modal_focus)
            .key_context(crate::app::MODAL_KEY_CONTEXT)
            .on_key_down(cx.listener(Self::handle_modal_key))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(20.0))
                    .py(px(14.0))
                    .bg(t.tool)
                    .border_b_1()
                    .border_color(t.line)
                    .child(sans(16.0, W_SEMIBOLD, t.text).child("Settings"))
                    .child(
                        div()
                            .id("settings-close")
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .w(px(30.0))
                            .h(px(30.0))
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .text_color(t.text2)
                            .hover(move |s| s.bg(t.hover))
                            .on_click(cx.listener(|this, _e, _w, cx| this.close_settings(cx)))
                            .child(icon("x", 16.0, t.text2)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(self.render_settings_nav(cx))
                    .child(
                        div()
                            .id("settings-content")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_y_scroll()
                            .track_scroll(&self.settings_scroll)
                            .gap(px(10.0))
                            .p(px(20.0))
                            .children(self.render_settings_section(section, window, cx)),
                    ),
            );

        div()
            .id("settings-overlay")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .w(relative(1.0))
            .h(relative(1.0))
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .child(backdrop)
            .child(card)
    }

    fn render_settings_nav(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let t = theme.repoglance;
        let current = self.settings_section;
        let mut nav = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(184.0))
            .px(px(10.0))
            .py(px(14.0))
            .gap(px(2.0))
            .border_r_1()
            .border_color(t.line)
            .bg(t.win);

        for section in SettingsSection::ALL {
            let selected = section == current;
            nav = nav.child(
                div()
                    .id(gpui::SharedString::from(format!(
                        "settings-nav-{}",
                        section.label()
                    )))
                    .flex()
                    .items_center()
                    .w_full()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(px(13.0))
                    .font_weight(W_MEDIUM)
                    .text_color(if selected { t.text } else { t.text2 })
                    .when(selected, move |d| d.bg(t.sel))
                    .when(!selected, move |d| {
                        d.hover(move |s| s.bg(t.hover).text_color(t.text))
                    })
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        if this.settings_section != section {
                            // A new section starts at its top, never at the
                            // previous section's scroll position.
                            this.settings_scroll.set_offset(point(px(0.0), px(0.0)));
                        }
                        this.settings_section = section;
                        cx.notify();
                    }))
                    .child(section.label()),
            );
        }
        nav
    }

    fn render_settings_section(
        &mut self,
        section: SettingsSection,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        match section {
            SettingsSection::General => self.render_general_settings(window, cx),
            SettingsSection::Appearance => self.render_appearance_settings(window, cx),
            SettingsSection::Git => self.render_git_settings(window, cx),
            SettingsSection::Data => self.render_data_settings(cx),
            SettingsSection::About => self.render_about_settings(cx),
        }
    }

    fn render_general_settings(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let theme = self.theme;
        let t = theme.repoglance;
        let current_view = self.settings.default_view;
        let mut view_choices = div().flex().flex_wrap().gap(px(8.0));
        for (index, (view, label)) in [
            (DefaultView::Overview, "All Repositories"),
            (DefaultView::Attention, "Needs Attention"),
            (DefaultView::Changes, "Pending Changes"),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = current_view == view;
            view_choices = view_choices.child(
                crate::ui::choice_button(&theme, label, selected, format!("settings-view-{index}"))
                    .on_click(cx.listener(move |this, _e, _w, cx| this.set_default_view(view, cx))),
            );
        }

        let current_sort = self.settings.sort;
        let mut sort_choices = div().flex().flex_wrap().gap(px(8.0));
        for (index, (sort, label)) in [
            (SortOrder::Manual, "Manual (drag cards)"),
            (SortOrder::Recent, "Recent activity"),
            (SortOrder::Attention, "Attention first"),
            (SortOrder::Name, "Name"),
            (SortOrder::Changes, "Most changes"),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = current_sort == sort;
            sort_choices = sort_choices.child(
                crate::ui::choice_button(&theme, label, selected, format!("settings-sort-{index}"))
                    .on_click(cx.listener(move |this, _e, _w, cx| this.set_sort(sort, cx))),
            );
        }

        let current_date = self.settings.date_format;
        let mut date_choices = div().flex().flex_wrap().gap(px(8.0));
        for (index, (format, label)) in [
            (DateFormat::Relative, "Relative"),
            (DateFormat::Absolute, "Absolute"),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = current_date == format;
            date_choices = date_choices.child(
                crate::ui::choice_button(&theme, label, selected, format!("settings-date-{index}"))
                    .on_click(
                        cx.listener(move |this, _e, _w, cx| this.set_date_format(format, cx)),
                    ),
            );
        }

        let remember_window = self.settings.remember_window;
        let window_control = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(sans(12.5, W_MEDIUM, t.muted).child(if remember_window {
                "Remember"
            } else {
                "Always center"
            }))
            .child(
                crate::ui::switch(&theme, remember_window)
                    .id("settings-remember-window")
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        let next = !this.settings.remember_window;
                        this.set_remember_window(next, cx);
                    })),
            );

        let editor = style_input(
            &theme,
            self.text_field(
                FieldId::SettingsEditor,
                "Automatic (VISUAL / EDITOR / code)",
                FieldVariant::Form,
                window,
                cx,
            ),
            self.field_focus(FieldId::SettingsEditor).is_focused(window),
        );
        let alternate_editor = style_input(
            &theme,
            self.text_field(
                FieldId::SettingsAlternateEditor,
                "None",
                FieldVariant::Form,
                window,
                cx,
            ),
            self.field_focus(FieldId::SettingsAlternateEditor)
                .is_focused(window),
        );

        let confirm_discard = switch_control(
            &theme,
            self.settings.confirm_discard,
            "settings-confirm-discard",
            |app, cx| {
                let next = !app.settings.confirm_discard;
                app.set_confirm_discard(next, cx);
            },
            cx,
        );
        let confirm_reset = switch_control(
            &theme,
            self.settings.confirm_reset,
            "settings-confirm-reset",
            |app, cx| {
                let next = !app.settings.confirm_reset;
                app.set_confirm_reset(next, cx);
            },
            cx,
        );
        let confirm_branch_delete = switch_control(
            &theme,
            self.settings.confirm_branch_delete,
            "settings-confirm-branch-delete",
            |app, cx| {
                let next = !app.settings.confirm_branch_delete;
                app.set_confirm_branch_delete(next, cx);
            },
            cx,
        );

        vec![
            setting_row(
                &theme,
                "Default view",
                "Which view opens when Vantage starts.",
                view_choices,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Repository sort",
                "Rows are sorted inside each group.",
                sort_choices,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Dates",
                "Relative keeps \"14m ago\"; Absolute shows the local date and time.",
                date_choices,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Discard prompt",
                "Ask before throwing away uncommitted changes.",
                confirm_discard,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Reset prompt",
                "Ask before moving a branch back to an older commit.",
                confirm_reset,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Branch delete prompt",
                "Ask before deleting a branch. A force delete always asks.",
                confirm_branch_delete,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Window memory",
                "Restore the last normal window size and position.",
                window_control,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Editor",
                "Command for Open in Editor. Leave empty to use VISUAL, EDITOR or a common \
                 editor; arguments such as `code --wait` are supported.",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(300.0)).child(editor))
                    .child(
                        secondary_button(&theme, "Save", None)
                            .id("settings-save-editor")
                            .on_click(
                                cx.listener(|this, _e, _w, cx| this.commit_settings_editor(cx)),
                            ),
                    ),
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Alternate editor",
                "A second editor offered as a one-off action on files. Leave empty to hide it.",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(300.0)).child(alternate_editor))
                    .child(
                        secondary_button(&theme, "Save", None)
                            .id("settings-save-alternate-editor")
                            .on_click(cx.listener(|this, _e, _w, cx| {
                                this.commit_settings_alternate_editor(cx)
                            })),
                    ),
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Sidebar",
                "The sidebar remembers its last state automatically.",
                sans(12.5, W_MEDIUM, t.muted).child("Use the header button or Mod+B to toggle it."),
            )
            .into_any_element(),
        ]
    }

    fn render_appearance_settings(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let theme = self.theme;
        let current = self.settings.theme;
        let mut choices = div().flex().flex_wrap().gap(px(8.0));
        for (index, (choice, label)) in [
            (ThemeChoice::System, "System"),
            (ThemeChoice::Light, "Light"),
            (ThemeChoice::Dark, "Dark"),
        ]
        .into_iter()
        .enumerate()
        {
            choices = choices.child(
                crate::ui::choice_button(
                    &theme,
                    label,
                    current == choice,
                    format!("settings-theme-{index}"),
                )
                .on_click(cx.listener(move |this, _e, window, cx| {
                    this.set_theme_choice(choice, window.appearance(), cx)
                })),
            );
        }

        let interface_sizes = font_size_choices(
            &theme,
            self.settings.interface_font_size,
            &[12.0, 13.0, 14.0, 15.0, 16.0, 18.0],
            "settings-font-interface",
            cx,
            VantageApp::set_interface_font_size,
        );
        let commit_sizes = font_size_choices(
            &theme,
            self.settings.commit_font_size,
            &[11.0, 12.0, 13.0, 14.0, 16.0],
            "settings-font-commit",
            cx,
            VantageApp::set_commit_font_size,
        );
        let code_sizes = font_size_choices(
            &theme,
            self.settings.code_font_size,
            &[11.0, 12.0, 13.0, 14.0, 16.0],
            "settings-font-code",
            cx,
            VantageApp::set_code_font_size,
        );

        let link_underlines = switch_control(
            &theme,
            self.settings.link_underlines,
            "settings-link-underlines",
            |app, cx| {
                let next = !app.settings.link_underlines;
                app.set_link_underlines(next, cx);
            },
            cx,
        );
        let appearance = window.appearance();
        let high_contrast = switch_control(
            &theme,
            self.settings.high_contrast,
            "settings-high-contrast",
            move |app, cx| {
                let next = !app.settings.high_contrast;
                app.set_high_contrast(next, appearance, cx);
            },
            cx,
        );
        let diff_markers = switch_control(
            &theme,
            self.settings.diff_markers,
            "settings-diff-markers",
            |app, cx| {
                let next = !app.settings.diff_markers;
                app.set_diff_markers(next, cx);
            },
            cx,
        );

        let current_sidebar = self.settings.sidebar_width;
        let mut sidebar_choices = div().flex().flex_wrap().gap(px(8.0));
        for (index, (width, label)) in [
            (220.0, "Compact"),
            (256.0, "Default"),
            (300.0, "Wide"),
            (340.0, "Extra wide"),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = (current_sidebar - width).abs() < 0.5;
            sidebar_choices = sidebar_choices.child(
                crate::ui::choice_button(
                    &theme,
                    label,
                    selected,
                    format!("settings-sidebar-{index}"),
                )
                .on_click(
                    cx.listener(move |this, _e, _w, cx| this.set_sidebar_width_setting(width, cx)),
                ),
            );
        }

        let current_pane = self.settings.right_panel_fraction;
        let mut pane_choices = div().flex().flex_wrap().gap(px(8.0));
        for (index, (fraction, label)) in [
            (0.4, "Narrow"),
            (0.5, "Half"),
            (0.67, "Wide"),
            (0.8, "Full"),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = (current_pane - fraction).abs() < 0.01;
            pane_choices = pane_choices.child(
                crate::ui::choice_button(&theme, label, selected, format!("settings-pane-{index}"))
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.set_right_panel_fraction(fraction, cx)
                    })),
            );
        }

        let current_tab_width = self.settings.diff_tab_width;
        let mut tab_choices = div().flex().flex_wrap().gap(px(8.0));
        for width in [2u32, 4, 8] {
            tab_choices = tab_choices.child(
                crate::ui::choice_button(
                    &theme,
                    format!("{width} spaces"),
                    current_tab_width == width,
                    format!("settings-tab-{width}"),
                )
                .on_click(cx.listener(move |this, _e, _w, cx| this.set_diff_tab_width(width, cx))),
            );
        }

        vec![
            setting_row(
                &theme,
                "Theme",
                "System follows the macOS appearance and updates live.",
                choices,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Link underlines",
                "Underline links at rest instead of only on hover.",
                link_underlines,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "High contrast",
                "Strengthen borders and secondary text without changing the palette.",
                high_contrast,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Diff markers",
                "Show the + / − marker beside each diff line.",
                diff_markers,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Interface text",
                "Navigation, lists, buttons and labels. Larger sizes scale every interface tier.",
                interface_sizes,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Commit list",
                "Commit subjects, authors and timestamps in the Commits tab.",
                commit_sizes,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Code & diff",
                "Monospaced patches, diffs and file previews.",
                code_sizes,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Diff tabs",
                "Spaces each tab expands to in the diff viewer.",
                tab_choices,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Sidebar width",
                "Width of the workspace sidebar while it is expanded.",
                sidebar_choices,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Detail pane width",
                "How much of the content area the repository detail pane takes.",
                pane_choices,
            )
            .into_any_element(),
        ]
    }

    fn render_git_settings(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let theme = self.theme;
        let t = theme.repoglance;
        let current = self.settings.auto_fetch_minutes;
        let mut intervals = div().flex().flex_wrap().gap(px(8.0));
        for (index, (minutes, label)) in [
            (0, "Off"),
            (1, "1 min"),
            (5, "5 min"),
            (15, "15 min"),
            (30, "30 min"),
            (60, "60 min"),
        ]
        .into_iter()
        .enumerate()
        {
            intervals = intervals.child(
                crate::ui::choice_button(
                    &theme,
                    label,
                    current == minutes,
                    format!("settings-fetch-{index}"),
                )
                .on_click(
                    cx.listener(move |this, _e, _w, cx| this.set_auto_fetch_minutes(minutes, cx)),
                ),
            );
        }

        let fetch_on_launch = self.settings.fetch_on_launch;
        let launch_control = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(sans(12.5, W_MEDIUM, t.muted).child(if fetch_on_launch {
                "Fetch on launch"
            } else {
                "Do not fetch"
            }))
            .child(
                crate::ui::switch(&theme, fetch_on_launch)
                    .id("settings-launch-fetch")
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        let next = !this.settings.fetch_on_launch;
                        this.set_fetch_on_launch(next, cx);
                    })),
            );

        let branch = style_input(
            &theme,
            self.text_field(
                FieldId::SettingsBranch,
                "main",
                FieldVariant::Form,
                window,
                cx,
            ),
            self.field_focus(FieldId::SettingsBranch).is_focused(window),
        );

        let skip_hooks = self.settings.skip_commit_hooks;
        let skip_hooks_control = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                sans(
                    12.5,
                    W_MEDIUM,
                    if skip_hooks { t.diverged.fg } else { t.muted },
                )
                .child(if skip_hooks {
                    "Skipping hooks"
                } else {
                    "Hooks enforced"
                }),
            )
            .child(
                crate::ui::switch(&theme, skip_hooks)
                    .id("settings-skip-hooks")
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        let next = !this.settings.skip_commit_hooks;
                        this.set_skip_commit_hooks(next, cx);
                    })),
            );

        let load_shell_env = self.settings.load_shell_env;
        let load_shell_env_control = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(sans(12.5, W_MEDIUM, t.muted).child(if load_shell_env {
                "Load from shell"
            } else {
                "Inherited only"
            }))
            .child(
                crate::ui::switch(&theme, load_shell_env)
                    .id("settings-load-shell-env")
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        let next = !this.settings.load_shell_env;
                        this.set_load_shell_env(next, cx);
                    })),
            );

        let shell_path = style_input(
            &theme,
            self.text_field(
                FieldId::SettingsShell,
                "Automatic ($SHELL)",
                FieldVariant::Form,
                window,
                cx,
            ),
            self.field_focus(FieldId::SettingsShell).is_focused(window),
        );

        let current_pull = self.settings.pull_strategy;
        let mut pull_choices = div().flex().flex_wrap().gap(px(8.0));
        for (index, (strategy, label)) in [
            (PullStrategy::FastForward, "Fast-forward only"),
            (PullStrategy::Merge, "Merge"),
            (PullStrategy::Rebase, "Rebase"),
        ]
        .into_iter()
        .enumerate()
        {
            pull_choices = pull_choices.child(
                crate::ui::choice_button(
                    &theme,
                    label,
                    current_pull == strategy,
                    format!("settings-pull-{index}"),
                )
                .on_click(
                    cx.listener(move |this, _e, _w, cx| this.set_pull_strategy(strategy, cx)),
                ),
            );
        }

        let current_checkout = self.settings.checkout_default;
        let mut checkout_choices = div().flex().flex_wrap().gap(px(8.0));
        for (index, choice) in [
            CheckoutDefault::Ask,
            CheckoutDefault::Leave,
            CheckoutDefault::Bring,
            CheckoutDefault::Stash,
        ]
        .into_iter()
        .enumerate()
        {
            checkout_choices = checkout_choices.child(
                crate::ui::choice_button(
                    &theme,
                    choice.label(),
                    current_checkout == choice,
                    format!("settings-checkout-{index}"),
                )
                .on_click(
                    cx.listener(move |this, _e, _w, cx| this.set_checkout_default(choice, cx)),
                ),
            );
        }

        let background_refresh = switch_control(
            &theme,
            self.settings.background_refresh,
            "settings-background-refresh",
            |app, cx| {
                let next = !app.settings.background_refresh;
                app.set_background_refresh(next, cx);
            },
            cx,
        );

        let proxy = style_input(
            &theme,
            self.text_field(
                FieldId::SettingsProxy,
                "http://proxy:8080 (empty = system)",
                FieldVariant::Form,
                window,
                cx,
            ),
            self.field_focus(FieldId::SettingsProxy).is_focused(window),
        );

        let use_gcm = self.settings.use_git_credential_manager;
        let credential_control = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(sans(12.5, W_MEDIUM, t.muted).child(if use_gcm {
                "Git Credential Manager"
            } else {
                "System helper"
            }))
            .child(
                crate::ui::switch(&theme, use_gcm)
                    .id("settings-credential-manager")
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        let next = !this.settings.use_git_credential_manager;
                        this.set_use_git_credential_manager(next, cx);
                    })),
            );

        let submodules_on_sync = self.settings.update_submodules_on_sync;
        let submodule_control = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(sans(12.5, W_MEDIUM, t.muted).child(if submodules_on_sync {
                "Update on fetch/pull"
            } else {
                "Manual only"
            }))
            .child(
                crate::ui::switch(&theme, submodules_on_sync)
                    .id("settings-update-submodules")
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        let next = !this.settings.update_submodules_on_sync;
                        this.set_update_submodules_on_sync(next, cx);
                    })),
            );

        // ---- Git author identity ----
        let has_repo = self.selected_repo().is_some();
        let scope = self.settings_identity_scope;
        let identity = self.settings_identity.clone();
        let name_input = style_input(
            &theme,
            self.text_field(
                FieldId::SettingsIdentityName,
                "Name",
                FieldVariant::Form,
                window,
                cx,
            ),
            self.field_focus(FieldId::SettingsIdentityName)
                .is_focused(window),
        );
        let email_input = style_input(
            &theme,
            self.text_field(
                FieldId::SettingsIdentityEmail,
                "you@example.com",
                FieldVariant::Form,
                window,
                cx,
            ),
            self.field_focus(FieldId::SettingsIdentityEmail)
                .is_focused(window),
        );

        let mut scope_choices = div().flex().flex_wrap().gap(px(6.0));
        for (index, (choice, label)) in [
            (IdentityScope::Global, "Global"),
            (IdentityScope::Repo, "This repository"),
        ]
        .into_iter()
        .enumerate()
        {
            if choice == IdentityScope::Repo && !has_repo {
                continue;
            }
            scope_choices =
                scope_choices.child(
                    crate::ui::choice_button(
                        &theme,
                        label,
                        scope == choice,
                        format!("settings-identity-scope-{index}"),
                    )
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.set_settings_identity_scope(choice, cx)
                    })),
                );
        }

        let identity_summary = identity
            .as_ref()
            .map(|identity| {
                let (name, email) = match scope {
                    IdentityScope::Global => (&identity.global_name, &identity.global_email),
                    IdentityScope::Repo => (&identity.local_name, &identity.local_email),
                };
                match (name, email) {
                    (Some(name), Some(email)) => format!("{name} <{email}>"),
                    (Some(name), None) => format!("{name} (no email)"),
                    (None, Some(email)) => format!("(no name) <{email}>"),
                    (None, None) if scope == IdentityScope::Repo => {
                        "Not set here — inherits the global identity".to_string()
                    }
                    (None, None) => "Not set".to_string(),
                }
            })
            .unwrap_or_else(|| "Not set".to_string());
        let has_local_override = identity.as_ref().is_some_and(|identity| {
            identity.local_name.is_some() || identity.local_email.is_some()
        });

        let mut identity_buttons = div().flex().items_center().gap(px(8.0)).child(
            secondary_button(&theme, "Save author", None)
                .id("settings-save-identity")
                .on_click(cx.listener(|this, _e, _w, cx| this.commit_settings_identity(cx))),
        );
        if scope == IdentityScope::Repo && has_local_override {
            identity_buttons = identity_buttons.child(
                secondary_button(&theme, "Use global", None)
                    .id("settings-clear-identity")
                    .on_click(
                        cx.listener(|this, _e, _w, cx| this.clear_settings_identity_override(cx)),
                    ),
            );
        }

        let identity_control = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w(px(340.0))
            .child(sans(11.5, W_MEDIUM, t.muted).child(identity_summary))
            .child(scope_choices)
            .child(name_input)
            .child(email_input)
            .child(identity_buttons);

        // ---- Primary remote ----
        let remote_control: gpui::AnyElement = if has_repo {
            let remote_input = style_input(
                &theme,
                self.text_field(
                    FieldId::SettingsRemoteUrl,
                    "https://github.com/owner/repo.git",
                    FieldVariant::Form,
                    window,
                    cx,
                ),
                self.field_focus(FieldId::SettingsRemoteUrl)
                    .is_focused(window),
            );
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().w(px(300.0)).child(remote_input))
                .child(
                    secondary_button(&theme, "Save remote", None)
                        .id("settings-save-remote")
                        .on_click(cx.listener(|this, _e, _w, cx| this.commit_settings_remote(cx))),
                )
                .into_any_element()
        } else {
            sans(12.5, W_MEDIUM, t.muted)
                .child("Select a repository to edit its origin URL.")
                .into_any_element()
        };

        vec![
            setting_row(
                &theme,
                "Auto-fetch",
                "Fetch every repository in the background on this interval, even while unfocused. \
                 Focus refreshes stale status quietly after a minute. Failures are reported \
                 quietly.",
                intervals,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "On launch",
                "Fetch all repositories once after the first scan. On by default so status starts \
                 current.",
                launch_control,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Background refresh",
                "Re-read working trees on focus and when files change. Auto-fetch has its own interval above.",
                background_refresh,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Pull",
                "Fast-forward never merges or rebases behind your back; it reports a diverged \
                 branch instead. Merge and Rebase apply to the branch each repository has \
                 checked out.",
                pull_choices,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Switching branches",
                "What happens to uncommitted changes when you switch branches or create one \
                 from another. Bring uses Git's native carry and stops if the target has \
                 conflicting files. Leave and Stash park the changes in the stash list so you \
                 can restore them later.",
                checkout_choices,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Default branch",
                "Shown for a repository with no commits and no origin HEAD.",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(220.0)).child(branch))
                    .child(
                        secondary_button(&theme, "Save", None)
                            .id("settings-save-branch")
                            .on_click(
                                cx.listener(|this, _e, _w, cx| this.commit_settings_branch(cx)),
                            ),
                    ),
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Git author",
                "user.name / user.email written on commits. Repository values override the global ones; an empty field unsets that key.",
                identity_control,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Skip commit hooks",
                "Runs git commit with --no-verify for every commit and amend, skipping \
                 pre-commit and commit-msg hooks. A warning stays visible in the commit bar. \
                 Use only for an exceptional commit and turn it off afterwards.",
                skip_hooks_control,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Primary remote",
                "The origin URL the repository fetches from and pushes to.",
                remote_control,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Shell environment",
                "Loads exported variables from your login shell once and passes them to Git so \
                 hooks find tools set up in .zshrc/.bashrc. Shell functions and aliases are not \
                 available; your shell startup files run once.",
                load_shell_env_control,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Proxy",
                "Passed to Git as http.proxy and https.proxy. Empty uses HTTP(S)_PROXY, \
                 ALL_PROXY or Git's own config.",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(220.0)).child(proxy))
                    .child(
                        secondary_button(&theme, "Save", None)
                            .id("settings-save-proxy")
                            .on_click(
                                cx.listener(|this, _e, _w, cx| this.commit_settings_proxy(cx)),
                            ),
                    ),
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Shell",
                "Shell used to read the login environment. Empty detects $SHELL (or /bin/zsh on \
                 macOS). A failure keeps Git's inherited environment.",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(220.0)).child(shell_path))
                    .child(
                        secondary_button(&theme, "Save", None)
                            .id("settings-save-shell")
                            .on_click(
                                cx.listener(|this, _e, _w, cx| this.commit_settings_shell(cx)),
                            ),
                    ),
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Credentials",
                "Use Git Credential Manager (`credential.helper=manager`) for HTTPS remotes, \
                 including non-GitHub hosts.",
                credential_control,
            )
            .into_any_element(),
            setting_row(
                &theme,
                "Submodules",
                "Run `git submodule update --init --recursive` after Fetch and Pull.",
                submodule_control,
            )
            .into_any_element(),
        ]
    }

    fn render_data_settings(&mut self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let theme = self.theme;
        let t = theme.repoglance;
        let path = self.state_path().display().to_string();
        let warning = self.state_warning.clone();
        let backups = self.state_backups.clone();
        let mut reset = div().flex().flex_col().gap(px(8.0)).w_full();
        if self.settings_reset_confirm {
            reset = reset
                .child(
                    body_text(
                        &theme,
                        "Reset theme, view, sort, sidebar, fetch and window preferences?",
                    )
                    .text_color(t.diverged.fg),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            secondary_button(&theme, "Cancel", None)
                                .id("settings-reset-cancel")
                                .on_click(cx.listener(|this, _e, _w, cx| {
                                    this.settings_reset_confirm = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            destructive_button(&theme, "Reset preferences")
                                .id("settings-reset-confirm")
                                .on_click(cx.listener(|this, _e, window, cx| {
                                    this.reset_settings(window.appearance(), cx)
                                })),
                        ),
                );
        } else {
            reset = reset.child(
                secondary_button(&theme, "Reset preferences…", None)
                    .id("settings-reset")
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        this.settings_reset_confirm = true;
                        cx.notify();
                    })),
            );
        }

        let mut backup_rows = div().flex().flex_col().gap(px(6.0)).w_full();
        if backups.is_empty() {
            backup_rows = backup_rows.child(
                body_text(&theme, "No state backups in the data folder.").text_color(t.muted),
            );
        } else {
            for (index, backup) in backups.iter().enumerate() {
                let backup_path = backup.path.clone();
                let file_name = backup
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| backup.path.display().to_string());
                backup_rows = backup_rows.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .w_full()
                        .min_w(px(0.0))
                        .px(px(12.0))
                        .py(px(9.0))
                        .rounded(px(9.0))
                        .border_1()
                        .border_color(t.line)
                        .bg(t.win)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .flex_1()
                                .min_w(px(0.0))
                                .child(mono(12.0, W_MEDIUM, t.text).truncate().child(file_name))
                                .child(sans(11.5, W_MEDIUM, t.muted).child(backup.kind.label())),
                        )
                        .child(
                            secondary_button(&theme, "Reveal", Some("external-link"))
                                .id(gpui::SharedString::from(format!("settings-backup-{index}")))
                                .on_click(cx.listener(move |this, _e, _w, cx| {
                                    this.reveal_state_backup(backup_path.clone(), cx)
                                })),
                        ),
                );
            }
        }

        let mut sections: Vec<gpui::AnyElement> = Vec::new();
        if let Some(warning) = warning {
            sections.push(
                div()
                    .debug_selector(|| "settings-state-warning".to_string())
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(alpha(t.diverged.fg, 0.35))
                    .bg(t.diverged.bg)
                    .child(
                        sans(12.5, W_SEMIBOLD, t.diverged.fg).child("Saved state needed recovery"),
                    )
                    .child(body_text(&theme, warning).text_color(t.text2))
                    .into_any_element(),
            );
        }

        sections.push(
            card_section(&theme)
                .child(section_title(&theme, "State file"))
                .child(
                    body_text(
                        &theme,
                        "Repositories, groups, notes and preferences live here.",
                    )
                    .text_color(t.muted),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .w_full()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(9.0))
                                .border_1()
                                .border_color(t.line)
                                .bg(t.field)
                                .child(mono(12.0, W_MEDIUM, t.text2).child(path)),
                        )
                        .child(
                            secondary_button(&theme, "Open folder", Some("folder-git-2"))
                                .id("settings-open-data-folder")
                                .on_click(
                                    cx.listener(|this, _e, _w, cx| this.open_state_data_folder(cx)),
                                ),
                        ),
                )
                .into_any_element(),
        );
        sections.push(
            card_section(&theme)
                .child(section_title(&theme, "Backups"))
                .child(
                    body_text(
                        &theme,
                        "Copies found next to the state file. To restore one, quit Vantage and \
                         copy it over state.json; Vantage never replaces the live state \
                         automatically.",
                    )
                    .text_color(t.muted),
                )
                .child(backup_rows)
                .into_any_element(),
        );
        sections.push(
            card_section(&theme)
                .child(section_title(&theme, "Reset"))
                .child(
                    body_text(
                        &theme,
                        "This never removes repositories, groups or legacy v1 data.",
                    )
                    .text_color(t.muted),
                )
                .child(reset)
                .into_any_element(),
        );
        sections
    }

    fn render_about_settings(&mut self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let theme = self.theme;
        let t = theme.repoglance;
        let diagnostics = self.diagnostics.clone().unwrap_or_default();
        let current_version = diagnostics.version.clone();
        let mut rows = div().flex().flex_col().gap(px(6.0));
        for (label, value) in [
            ("Vantage", diagnostics.version),
            ("Build", diagnostics.build),
            ("Git", diagnostics.git),
            ("System", diagnostics.os),
            ("Architecture", diagnostics.arch),
            ("State", diagnostics.state_path),
        ] {
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .w_full()
                    .min_w(px(0.0))
                    .child(sans(12.0, W_MEDIUM, t.muted).flex_shrink_0().child(label))
                    .child(
                        mono(12.0, W_MEDIUM, t.text2)
                            .min_w(px(0.0))
                            .truncate()
                            .child(value),
                    ),
            );
        }

        let mut links = div().flex().flex_wrap().items_center().gap(px(8.0));
        for (index, (label, url)) in [
            ("GitHub", "https://github.com/beingbalveer/Vantage"),
            (
                "License",
                "https://github.com/beingbalveer/Vantage/blob/main/LICENSE",
            ),
            (
                "Third-party notices",
                "https://github.com/beingbalveer/Vantage/blob/main/THIRD_PARTY_NOTICES.md",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let url = url.to_string();
            links = links.child(
                secondary_button(&theme, label, Some("external-link"))
                    .id(gpui::SharedString::from(format!("settings-link-{index}")))
                    .on_click(cx.listener(move |this, _e, _w, cx| this.open_url(&url, cx))),
            );
        }

        let update_state = self.update_state.clone();
        let checking = matches!(update_state, UpdateState::Checking);
        let update_status = match &update_state {
            UpdateState::Idle => "Check GitHub Releases for a newer version.".to_string(),
            UpdateState::Checking => "Checking GitHub Releases…".to_string(),
            UpdateState::UpToDate { latest_version } => {
                format!("You're up to date (latest release: v{latest_version}).")
            }
            UpdateState::Available(release) => {
                format!(
                    "Vantage v{} is available — you're on v{current_version}.",
                    release.version
                )
            }
            UpdateState::Downloading(release) => {
                format!("Downloading Vantage v{}…", release.version)
            }
            UpdateState::Verifying(release) => {
                format!("Verifying Vantage v{}…", release.version)
            }
            UpdateState::Installing(release) => {
                format!("Installing Vantage v{}…", release.version)
            }
            UpdateState::ReadyToRestart { release, .. } => {
                format!(
                    "Vantage v{} is installed — restart to finish updating.",
                    release.version
                )
            }
            UpdateState::InstallFailed { release, error } => {
                format!("Could not install Vantage v{}: {error}", release.version)
            }
            UpdateState::Failed(error) => format!("Last check failed: {error}"),
        };
        let last_checked = self
            .settings
            .last_update_check
            .as_deref()
            .map(format_update_check_time)
            .unwrap_or_else(|| "Never".to_string());
        let check_on_launch = self.settings.check_for_updates_on_launch;
        let update_row = div()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(12.0))
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        body_text(&theme, update_status)
                            .text_color(t.text2)
                            .debug_selector(|| "settings-update-status".to_string()),
                    )
                    .child(
                        sans(12.0, W_MEDIUM, t.muted)
                            .debug_selector(|| "settings-update-last-checked".to_string())
                            .child(format!("Last checked: {last_checked}")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .flex_shrink_0()
                    .when(update_state.release().is_some(), |row| {
                        row.child(
                            secondary_button(&theme, "View update", None)
                                .debug_selector(|| "settings-view-update".to_string())
                                .id("settings-view-update")
                                .on_click(
                                    cx.listener(|this, _e, _w, cx| this.open_update_dialog(cx)),
                                ),
                        )
                    })
                    .child(
                        secondary_button(
                            &theme,
                            if checking {
                                "Checking…"
                            } else {
                                "Check for Updates"
                            },
                            Some("refresh-cw"),
                        )
                        .debug_selector(|| "settings-check-updates".to_string())
                        .id("settings-check-updates")
                        .on_click(cx.listener(|this, _e, _w, cx| this.check_for_updates(cx))),
                    ),
            );
        let launch_control = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(10.0))
            .child(sans(12.5, W_MEDIUM, t.muted).child(if check_on_launch {
                "Check on launch"
            } else {
                "Do not check"
            }))
            .child(
                crate::ui::switch(&theme, check_on_launch)
                    .debug_selector(|| "settings-update-on-launch".to_string())
                    .id("settings-update-on-launch")
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        let next = !this.settings.check_for_updates_on_launch;
                        this.set_check_for_updates_on_launch(next, cx);
                    })),
            );

        vec![
            card_section(&theme)
                .debug_selector(|| "settings-updates".to_string())
                .child(section_title(&theme, "Updates"))
                .child(update_row)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .w_full()
                        .pt(px(2.0))
                        .child(
                            div().flex_1().min_w(px(0.0)).child(
                                body_text(
                                    &theme,
                                    "Check GitHub Releases once after launch. Only an outbound \
                                     request is made; updates are downloaded and installed only \
                                     when you choose Update Now.",
                                )
                                .text_color(t.muted),
                            ),
                        )
                        .child(launch_control),
                )
                .into_any_element(),
            card_section(&theme)
                .child(section_title(&theme, "Diagnostics"))
                .child(rows)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.0))
                        .pt(px(4.0))
                        .child(
                            secondary_button(&theme, "Copy diagnostics", Some("copy"))
                                .id("settings-copy-diagnostics")
                                .on_click(
                                    cx.listener(|this, _e, _w, cx| this.copy_diagnostics(cx)),
                                ),
                        )
                        .child(links),
                )
                .child(
                    body_text(
                        &theme,
                        "Bundled fonts: Public Sans, Plus Jakarta Sans and JetBrains Mono \
                         (SIL Open Font License 1.1).",
                    )
                    .text_color(t.muted),
                )
                .into_any_element(),
        ]
    }
}

/// A compact row of numeric font-size choices.
fn font_size_choices(
    theme: &Theme,
    current: f32,
    choices: &[f32],
    id_prefix: &'static str,
    cx: &mut Context<VantageApp>,
    on_pick: impl Fn(&mut VantageApp, f32, &mut Context<VantageApp>) + Clone + 'static,
) -> Div {
    let mut row = div().flex().flex_wrap().gap(px(6.0));
    for (index, size) in choices.iter().copied().enumerate() {
        let selected = (current - size).abs() < 0.01;
        let on_pick = on_pick.clone();
        row = row.child(
            crate::ui::choice_button(
                theme,
                format!("{size:.0}"),
                selected,
                format!("{id_prefix}-{index}"),
            )
            .on_click(cx.listener(move |this, _e, _w, cx| on_pick(this, size, cx))),
        );
    }
    row
}

/// A switch wired to one preference setter, tagged so tests can click it.
fn switch_control(
    theme: &Theme,
    on: bool,
    id: &'static str,
    toggle: impl Fn(&mut VantageApp, &mut Context<VantageApp>) + 'static,
    cx: &mut Context<VantageApp>,
) -> Stateful<Div> {
    crate::ui::switch(theme, on)
        .debug_selector(move || id.to_string())
        .id(id)
        .on_click(cx.listener(move |this, _e, _w, cx| toggle(this, cx)))
}

fn setting_row(
    theme: &Theme,
    title: &'static str,
    description: &'static str,
    control: impl IntoElement,
) -> Div {
    let t = theme.repoglance;
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(20.0))
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(10.0))
        .bg(t.tile)
        .border_1()
        .border_color(t.line)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .flex_1()
                .min_w(px(0.0))
                .child(sans(13.0, W_SEMIBOLD, t.text).child(title))
                .child(body_text(theme, description).text_color(t.muted)),
        )
        .child(div().flex_shrink_0().child(control))
}

/// Modal body copy at the design's 12 px secondary step.
fn body_text(theme: &Theme, text: impl Into<String>) -> Div {
    let t = theme.repoglance;
    div()
        .font_family(REPOGLANCE_FONT_SANS)
        .text_size(px(12.0))
        .line_height(px(17.0))
        .text_color(t.muted)
        .child(text.into())
}

/// Section heading inside the scrollable settings pane, matching the drawer's
/// uppercase section labels.
fn section_title(theme: &Theme, title: &'static str) -> Div {
    let t = theme.repoglance;
    div()
        .font_family(REPOGLANCE_FONT_SANS)
        .text_size(px(11.5))
        .line_height(px(15.0))
        .font_weight(W_SEMIBOLD)
        .text_color(t.muted)
        .child(title.to_uppercase())
}

/// Card container for the stacked Data / About sections.
fn card_section(theme: &Theme) -> Div {
    let t = theme.repoglance;
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(14.0))
        .rounded(px(11.0))
        .bg(t.tile)
        .border_1()
        .border_color(t.line)
}

/// Apply the design's 32 px, 9 px-radius field chrome to a text field.
fn style_input(theme: &Theme, field: Stateful<Div>, focused: bool) -> Stateful<Div> {
    let t = theme.repoglance;
    field
        .h(px(32.0))
        .rounded(px(9.0))
        .bg(t.field)
        .border_color(if focused { t.text2 } else { t.line })
}

fn sans(size: f32, weight: FontWeight, color: Rgba) -> Div {
    div()
        .font_family(REPOGLANCE_FONT_SANS)
        .text_size(px(size))
        .line_height(px(size * 1.25))
        .font_weight(weight)
        .text_color(color)
}

fn mono(size: f32, weight: FontWeight, color: Rgba) -> Div {
    div()
        .font_family(REPOGLANCE_FONT_MONO)
        .text_size(px(size))
        .line_height(px(size * 1.3))
        .font_weight(weight)
        .text_color(color)
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, AppContext, Modifiers, TestAppContext};

    use crate::app::VantageApp;
    use crate::root::RootView;

    #[gpui::test]
    fn settings_modal_opens_and_closes(cx: &mut TestAppContext) {
        let app = cx.new(VantageApp::new);
        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));

        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.open_settings(cx));
            window.draw(cx).clear(cx);
        });
        assert!(cx.update(|_window, cx| app.read(cx).is_settings_open));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        assert!(
            cx.debug_bounds("settings-card").is_some(),
            "Settings should render a card"
        );

        let card = cx
            .debug_bounds("settings-card")
            .expect("settings card bounds");
        cx.simulate_click(
            point(card.origin.x + px(6.0), card.center().y),
            Modifiers::none(),
        );
        assert!(
            cx.update(|_window, cx| app.read(cx).is_settings_open),
            "a click on the card body must not dismiss Settings"
        );

        cx.simulate_click(point(px(2.0), px(2.0)), Modifiers::none());
        assert!(
            !cx.update(|_window, cx| app.read(cx).is_settings_open),
            "a click outside the card should dismiss Settings"
        );
    }

    #[gpui::test]
    fn settings_about_shows_update_controls_and_toggles_the_launch_check(cx: &mut TestAppContext) {
        use crate::backend::Backend;
        use crate::settings::SettingsSection;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "vantage_settings_about_update_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));
        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));

        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.open_settings(cx);
                app.settings_section = SettingsSection::About;
                app.settings.last_update_check = Some("2026-12-21T10:30:00Z".to_string());
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        assert!(
            cx.debug_bounds("settings-updates").is_some(),
            "About must render the Updates card"
        );
        assert!(cx.debug_bounds("settings-check-updates").is_some());
        assert!(cx.debug_bounds("settings-update-last-checked").is_some());

        let toggle = cx
            .debug_bounds("settings-update-on-launch")
            .expect("launch-check switch bounds");
        assert!(
            !cx.read(|cx| app.read(cx).settings.check_for_updates_on_launch),
            "checking on launch is opt-in"
        );
        cx.simulate_click(toggle.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            cx.read(|cx| app.read(cx).settings.check_for_updates_on_launch),
            "clicking the switch must update the launch-check preference"
        );
        cx.update(|_window, cx| {
            app.update(cx, |app, _cx| app.flush_state());
        });
        let saved = std::fs::read_to_string(dir.join("state.json"))
            .expect("the temp state file must receive the preference");
        let loaded: vantage_core::persist::PersistedState =
            serde_json::from_str(&saved).expect("the saved state must be valid JSON");
        assert!(
            crate::settings::UiSettings::from_state(&loaded).check_for_updates_on_launch,
            "clicking the switch must persist the launch-check preference"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
    #[gpui::test]
    fn settings_toggles_persist_their_choice(cx: &mut TestAppContext) {
        // A temporary state file keeps the test from touching real preferences.
        let dir = tempfile::tempdir().unwrap();
        let backend = crate::backend::Backend::with_state_path(dir.path().join("state.json"))
            .expect("backend with a temp state file");
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));
        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));

        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.open_settings(cx));
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        // Rows can be taller than the dialog, so scroll the row into view
        // before clicking it. `item` is its index in the section's row list.
        let click_row = |cx: &mut gpui::VisualTestContext, item: usize, selector: &'static str| {
            cx.update(|_window, cx| {
                app.update(cx, |app, _| app.settings_scroll.scroll_to_item(item));
            });
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            let bounds = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} should render"));
            cx.simulate_click(bounds.center(), Modifiers::none());
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        };

        click_row(cx, 3, "settings-confirm-discard");
        assert!(
            !cx.update(|_window, cx| app.read(cx).settings.confirm_discard),
            "clicking the discard prompt switch turns it off"
        );

        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.settings_section = crate::settings::SettingsSection::Appearance;
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });

        click_row(cx, 1, "settings-link-underlines");
        assert!(cx.update(|_window, cx| app.read(cx).settings.link_underlines));
        click_row(cx, 2, "settings-high-contrast");
        assert!(cx.update(|_window, cx| app.read(cx).settings.high_contrast));
        click_row(cx, 3, "settings-diff-markers");
        assert!(!cx.update(|_window, cx| app.read(cx).settings.diff_markers));

        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.settings_section = crate::settings::SettingsSection::Git;
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });

        click_row(cx, 2, "settings-background-refresh");
        assert!(!cx.update(|_window, cx| app.read(cx).settings.background_refresh));
    }
}
