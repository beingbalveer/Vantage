//! Tabs and segmented choice chips.

use gpui::{div, prelude::*, px, rgba, ElementId, IntoElement, SharedString, Stateful, Styled};

use crate::theme::{scaled_px, TextArea, Theme, REPOGLANCE_FONT_SANS, W_MEDIUM};

use super::text::Txt;
use super::tokens::{HIT_TARGET_MIN, RADIUS_CHIP};

/// Underline tab used inside detail panels.
///
/// Active tabs take the primary text colour with an accent underline; inactive
/// tabs sit at muted weight and lift to the primary text colour on hover.
pub fn tab(
    theme: &Theme,
    label: impl IntoElement,
    active: bool,
    id: impl Into<ElementId>,
) -> Stateful<gpui::Div> {
    let g = theme.repoglance;
    let text = if active { g.text } else { g.muted };
    let underline = if active { g.accent } else { rgba(0x00000000) };

    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(HIT_TARGET_MIN))
        .pt(px(6.0))
        .pb(px(10.0))
        .border_b_2()
        .border_color(underline)
        .cursor_pointer()
        .whitespace_nowrap()
        .flex_shrink_0()
        .font_family(REPOGLANCE_FONT_SANS)
        .text_size(scaled_px(13.0, TextArea::Interface))
        .font_weight(W_MEDIUM)
        .fg(text)
        .when(!active, move |d| d.hover(move |s| s.fg(g.text)))
        .child(label)
}

/// Segmented option chip used for filters and settings choices.
///
/// Selected: solid text-colour pill with tile-coloured label. Unselected:
/// tile surface, 1 px line border, secondary text and a hover wash — the
/// design's filter pills.
pub fn choice_button(
    theme: &Theme,
    label: impl Into<gpui::SharedString>,
    selected: bool,
    id: String,
) -> Stateful<gpui::Div> {
    let g = theme.repoglance;
    let (bg, fg, border) = if selected {
        (g.text, g.tile, g.text)
    } else {
        (g.tile, g.text2, g.line)
    };
    let hover = if selected { g.text } else { g.hover };
    let label = label.into();

    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .justify_center()
        .h(px(HIT_TARGET_MIN))
        .px(px(12.0))
        .rounded(px(RADIUS_CHIP))
        .border_1()
        .border_color(border)
        .bg(bg)
        .fg(fg)
        .cursor_pointer()
        .whitespace_nowrap()
        .flex_shrink_0()
        .font_family(REPOGLANCE_FONT_SANS)
        .text_size(scaled_px(13.0, TextArea::Interface))
        .font_weight(W_MEDIUM)
        .hover(move |s| s.bg(hover))
        .child(label)
}
