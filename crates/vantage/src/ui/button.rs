//! Labeled button variants.

use gpui::{div, prelude::*, px, rgb, Div, Styled};

use crate::theme::{on_color, Theme, DESIGN_ON_PRIMARY, DESIGN_SECONDARY, DESIGN_SECONDARY_HOVER};

use super::icon::icon;
use super::text::Txt;
use super::tokens::{IconSize, HIT_TARGET_MIN, RADIUS_MD, ROW_CONTROL_HEIGHT};

/// Solid call-to-action: near-black fill, white label, 8 px radius and the
/// compact 36 px row height. The label takes anything that is an element, so
/// a caller can put a count in it (`Commit 3 files`).
pub fn primary_button(
    theme: &Theme,
    label: impl IntoElement,
    icon_name: Option<&'static str>,
) -> Div {
    let mut button = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(ROW_CONTROL_HEIGHT))
        .px(px(16.0))
        .rounded(px(RADIUS_MD))
        .bg(theme.primary_bg)
        .cursor_pointer()
        .whitespace_nowrap()
        .flex_shrink_0()
        .xs()
        .medium()
        .fg(theme.primary_text)
        .hover(move |s| s.bg(theme.primary_bg_hover));

    if let Some(name) = icon_name {
        button = button.child(icon(name, IconSize::Sm, theme.primary_text));
    }
    button.child(label)
}

pub fn secondary_button(
    theme: &Theme,
    label: impl IntoElement,
    icon_name: Option<&'static str>,
) -> Div {
    let leading =
        icon_name.map(|name| icon(name, IconSize::Sm, theme.secondary_text).into_any_element());
    secondary_button_with(theme, label, leading)
}

/// [`secondary_button`] with a caller-supplied leading element.
///
/// Used where the glyph has to change with state rather than be a fixed icon —
/// `Fetch Origin` swaps its static icon for a spinner while a fetch runs.
/// White surface, 1 px border, 8 px radius, 32 px height — the header's
/// `h-8 px-sm rounded-md border-border bg-surface` control.
pub fn secondary_button_with(
    theme: &Theme,
    label: impl IntoElement,
    leading: Option<gpui::AnyElement>,
) -> Div {
    let mut button = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(HIT_TARGET_MIN))
        .px(px(12.0))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(theme.secondary_border)
        .bg(theme.secondary_bg)
        .cursor_pointer()
        .whitespace_nowrap()
        .flex_shrink_0()
        .xs()
        .medium()
        .fg(theme.secondary_text)
        .hover(move |s| s.bg(theme.secondary_bg_hover));

    if let Some(leading) = leading {
        button = button.child(leading);
    }
    button.child(label)
}

/// Secondary-teal filled button sized to [`ROW_CONTROL_HEIGHT`].
///
/// The commit action uses the design's `secondary` teal (`#00668a`) with white
/// text in both appearances, so the white spinner/label callers pass stays
/// readable while the action sits beside the neutral controls.
pub fn accent_button(theme: &Theme, label: impl IntoElement) -> Div {
    accent_button_with(theme, label, None)
}

/// [`accent_button`] with a caller-supplied leading element, so the commit
/// button can spin while git commits.
pub fn accent_button_with(
    _theme: &Theme,
    label: impl IntoElement,
    leading: Option<gpui::AnyElement>,
) -> Div {
    let background = rgb(DESIGN_SECONDARY);
    let hover = rgb(DESIGN_SECONDARY_HOVER);

    let mut button = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(ROW_CONTROL_HEIGHT))
        .px(px(14.0))
        .rounded(px(RADIUS_MD))
        .bg(background)
        .cursor_pointer()
        .whitespace_nowrap()
        .flex_shrink_0()
        .xs()
        .medium()
        .fg(rgb(DESIGN_ON_PRIMARY))
        .hover(move |s| s.bg(hover));

    if let Some(leading) = leading {
        button = button.child(leading);
    }
    button.child(label)
}

/// Destructive counterpart to [`accent_button`]: the same footprint, filled
/// with the error red used by discard/remove confirmations. Kept separate
/// because a second `.hover` on an existing button is a debug assertion in
/// GPUI.
pub fn destructive_button(theme: &Theme, label: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(ROW_CONTROL_HEIGHT))
        .px(px(14.0))
        .rounded(px(RADIUS_MD))
        .bg(theme.status_red)
        .cursor_pointer()
        .whitespace_nowrap()
        .flex_shrink_0()
        .xs()
        .medium()
        .fg(on_color(theme))
        .hover(move |s| s.bg(theme.error_text))
        .child(label)
}

/// The disabled face of [`accent_button`]: same footprint, flat muted
/// surface-container face with quiet text, so a button that cannot run looks
/// unavailable instead of just faded. The label still clears WCAG AA on its
/// own fill, so it can be read at a glance while the button is unavailable.
pub fn disabled_button(theme: &Theme, label: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(ROW_CONTROL_HEIGHT))
        .px(px(14.0))
        .rounded(px(RADIUS_MD))
        .bg(theme.disabled_bg)
        .whitespace_nowrap()
        .flex_shrink_0()
        .xs()
        .medium()
        .fg(theme.disabled_text)
        .child(label)
}
