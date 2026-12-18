//! Tabs and segmented choice chips.

use gpui::{div, prelude::*, px, ElementId, IntoElement, SharedString, Stateful, Styled};

use crate::theme::Theme;

use super::text::Txt;
use super::tokens::{HIT_TARGET_MIN, RADIUS_MD};

/// Underline tab used inside detail panels.
///
/// Active tabs take the primary text colour with a matching underline;
/// inactive tabs sit at secondary text weight and darken on hover.
pub fn tab(
    theme: &Theme,
    label: impl IntoElement,
    active: bool,
    id: impl Into<ElementId>,
) -> Stateful<gpui::Div> {
    let active_color = theme.text_app;
    let text = if active {
        theme.text_app
    } else {
        theme.text_body
    };
    let hover_text = theme.text_app;

    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(HIT_TARGET_MIN))
        .pt(px(6.0))
        .pb(px(10.0))
        .border_b_2()
        .border_color(if active { active_color } else { theme.divider })
        .cursor_pointer()
        .whitespace_nowrap()
        .flex_shrink_0()
        .xs()
        .medium()
        .fg(text)
        .when(!active, move |d| d.hover(move |s| s.fg(hover_text)))
        .child(label)
}

/// Segmented option chip used for filters and settings choices.
///
/// Selected: solid near-black fill with white text, 8 px radius. Unselected:
/// white surface, 1 px border, secondary text and a surface-container hover —
/// the design's filter pills.
pub fn choice_button(
    theme: &Theme,
    label: impl Into<gpui::SharedString>,
    selected: bool,
    id: String,
) -> Stateful<gpui::Div> {
    let border = if selected {
        theme.primary_bg
    } else {
        theme.secondary_border
    };
    let bg = if selected {
        theme.primary_bg
    } else {
        theme.panel
    };
    let fg = if selected {
        theme.primary_text
    } else {
        theme.secondary_text
    };
    let hover = theme.secondary_bg_hover;
    let label = label.into();

    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .justify_center()
        .h(px(HIT_TARGET_MIN))
        .px(px(10.0))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border)
        .bg(bg)
        .fg(fg)
        .cursor_pointer()
        .whitespace_nowrap()
        .flex_shrink_0()
        .xs()
        .medium()
        .when(!selected, move |d| d.hover(move |s| s.bg(hover)))
        .child(label)
}
