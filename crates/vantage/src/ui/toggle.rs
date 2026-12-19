//! Checkbox and switch controls.
//!
//! Both follow the design's flat control styling: a small rounded square or a
//! compact track, the accent fill for the checked/on state, and a content glyph
//! that stays readable on that fill in each appearance.

use gpui::{div, prelude::*, px, Div, Styled};

use crate::theme::Theme;

use super::icon::icon;
use super::tokens::{hit_target, IconSize, HIT_TARGET_MIN, RADIUS_SM};

/// Painted size of the checkbox square.
pub const CHECKBOX_SIZE: f32 = 16.0;

/// Corner radius of the painted checkbox square.
const CHECKBOX_RADIUS: f32 = 5.0;

/// A checkbox with a 16 px glyph inside a 32 px hit target.
///
/// The caller's id and click handler land on the outer box, so the whole
/// target is clickable while the row keeps its compact visual rhythm.
pub fn checkbox(theme: &Theme, checked: bool) -> Div {
    let g = theme.repoglance;
    let target = hit_target(CHECKBOX_SIZE);
    let base = div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(CHECKBOX_SIZE))
        .h(px(CHECKBOX_SIZE))
        .rounded(px(CHECKBOX_RADIUS))
        .border_1();

    let glyph = if checked {
        base.bg(g.accent)
            .border_color(g.accent)
            .child(icon("check", IconSize::Xxs, g.on_accent))
    } else {
        base.border_color(g.line).bg(g.tile)
    };

    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(target))
        .h(px(target))
        .flex_shrink_0()
        .rounded(px(RADIUS_SM))
        .cursor_pointer()
        .hover(move |s| s.bg(g.hover))
        .child(glyph)
}

/// Compact on/off switch. Callers add the id and click handler.
///
/// The 36 × 20 track sits inside a 44 × 32 target so it is easy to hit without
/// drawing a larger switch.
pub fn switch(theme: &Theme, on: bool) -> Div {
    let g = theme.repoglance;
    let track = div()
        .flex()
        .items_center()
        .w(px(36.0))
        .h(px(20.0))
        .rounded(px(10.0))
        .px(px(2.0))
        .bg(if on { g.accent } else { g.sel })
        .when(on, |d| d.justify_end())
        .when(!on, |d| d.justify_start())
        .child(div().w(px(16.0)).h(px(16.0)).rounded(px(8.0)).bg(if on {
            g.on_accent
        } else {
            g.tile
        }));

    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(44.0))
        .h(px(HIT_TARGET_MIN))
        .flex_shrink_0()
        .cursor_pointer()
        .child(track)
}
