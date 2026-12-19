//! Labeled button variants, styled to the RepoGlance v2 palette.

use gpui::{div, prelude::*, px, Div, FontWeight, Rgba, Styled};

use crate::theme::{scaled_px, TextArea, Theme, REPOGLANCE_FONT_SANS, W_MEDIUM, W_SEMIBOLD};

use super::icon::icon;
use super::tokens::{brighten, IconSize, HIT_TARGET_MIN, RADIUS_MD, ROW_CONTROL_HEIGHT};

/// The design's control label: system sans at 13 px (scaled by the interface
/// text-size setting) with the given weight and colour.
fn label_style(div: Div, weight: FontWeight, color: Rgba) -> Div {
    div.font_family(REPOGLANCE_FONT_SANS)
        .text_size(scaled_px(13.0, TextArea::Interface))
        .font_weight(weight)
        .text_color(color)
}

/// Solid call-to-action: accent fill, on-accent label, 8 px radius and the
/// compact 32 px target. The label takes anything that is an element, so
/// a caller can put a count in it (`Commit 3 files`).
pub fn primary_button(
    theme: &Theme,
    label: impl IntoElement,
    icon_name: Option<&'static str>,
) -> Div {
    let g = theme.repoglance;
    let mut button = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(HIT_TARGET_MIN))
        .px(px(14.0))
        .rounded(px(RADIUS_MD))
        .bg(g.accent)
        .cursor_pointer()
        .whitespace_nowrap()
        .flex_shrink_0()
        .hover(move |s| s.bg(brighten(g.accent, 1.08)));

    if let Some(name) = icon_name {
        button = button.child(icon(name, IconSize::Sm, g.on_accent));
    }
    label_style(button, W_SEMIBOLD, g.on_accent).child(label)
}

pub fn secondary_button(
    theme: &Theme,
    label: impl IntoElement,
    icon_name: Option<&'static str>,
) -> Div {
    let g = theme.repoglance;
    let leading = icon_name.map(|name| icon(name, IconSize::Sm, g.text2).into_any_element());
    secondary_button_with(theme, label, leading)
}

/// [`secondary_button`] with a caller-supplied leading element.
///
/// Used where the glyph has to change with state rather than be a fixed icon —
/// `Fetch Origin` swaps its static icon for a spinner while a fetch runs.
/// Raised tile surface, 1 px line border, 8 px radius, 32 px height.
pub fn secondary_button_with(
    theme: &Theme,
    label: impl IntoElement,
    leading: Option<gpui::AnyElement>,
) -> Div {
    let g = theme.repoglance;
    let mut button = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(HIT_TARGET_MIN))
        .px(px(12.0))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(g.line)
        .bg(g.tile)
        .cursor_pointer()
        .whitespace_nowrap()
        .flex_shrink_0()
        .hover(move |s| s.bg(g.hover));

    if let Some(leading) = leading {
        button = button.child(leading);
    }
    label_style(button, W_MEDIUM, g.text2).child(label)
}

/// Accent-filled button sized to [`ROW_CONTROL_HEIGHT`].
///
/// The commit action uses the RepoGlance accent in both appearances, paired
/// with the matching on-accent label colour.
pub fn accent_button(theme: &Theme, label: impl IntoElement) -> Div {
    accent_button_with(theme, label, None)
}

/// [`accent_button`] with a caller-supplied leading element, so the commit
/// button can spin while git commits.
pub fn accent_button_with(
    theme: &Theme,
    label: impl IntoElement,
    leading: Option<gpui::AnyElement>,
) -> Div {
    let g = theme.repoglance;

    let mut button = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(ROW_CONTROL_HEIGHT))
        .px(px(14.0))
        .rounded(px(RADIUS_MD))
        .bg(g.accent)
        .cursor_pointer()
        .whitespace_nowrap()
        .flex_shrink_0()
        .hover(move |s| s.bg(brighten(g.accent, 1.08)));

    if let Some(leading) = leading {
        button = button.child(leading);
    }
    label_style(button, W_SEMIBOLD, g.on_accent).child(label)
}

/// Destructive counterpart to [`accent_button`]: the same footprint, filled
/// with the diverged status colour for discard/remove confirmations. Kept
/// separate because a second `.hover` on an existing button is a debug
/// assertion in GPUI.
pub fn destructive_button(theme: &Theme, label: impl IntoElement) -> Div {
    let g = theme.repoglance;
    let base = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(ROW_CONTROL_HEIGHT))
        .px(px(14.0))
        .rounded(px(RADIUS_MD))
        .bg(g.diverged.fg)
        .cursor_pointer()
        .whitespace_nowrap()
        .flex_shrink_0()
        .hover(move |s| s.bg(brighten(g.diverged.fg, 0.92)));

    label_style(base, W_SEMIBOLD, g.on_accent).child(label)
}

/// The disabled face of [`accent_button`]: same footprint, flat muted
/// field surface with quiet text, so a button that cannot run looks
/// unavailable instead of just faded.
pub fn disabled_button(theme: &Theme, label: impl IntoElement) -> Div {
    let g = theme.repoglance;
    let base = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(ROW_CONTROL_HEIGHT))
        .px(px(14.0))
        .rounded(px(RADIUS_MD))
        .bg(g.field)
        .whitespace_nowrap()
        .flex_shrink_0();

    label_style(base, W_MEDIUM, g.muted).child(label)
}
