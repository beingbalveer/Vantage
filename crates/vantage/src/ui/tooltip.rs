//! Hover card for an identity: who the avatar belongs to.

use std::time::Duration;

use gpui::{
    div, prelude::*, px, AnyView, App, Context, InteractiveElement, IntoElement, Render,
    StatefulInteractiveElement, Window,
};

use crate::theme::{
    scaled_px, TextArea, Theme, REPOGLANCE_FONT_MONO, REPOGLANCE_FONT_SANS, W_SEMIBOLD,
};
use crate::ui::Txt;

/// Hover labels wait a beat before appearing so sweeping the pointer across a
/// row of controls does not flash tooltips.
pub const TOOLTIP_SHOW_DELAY: Duration = Duration::from_millis(900);

/// GPUI's built-in `.tooltip(...)` shown with the app-wide delayed,
/// minimal presentation.
pub trait DelayedTooltip: InteractiveElement + StatefulInteractiveElement + Sized {
    fn app_tooltip(
        self,
        build_tooltip: impl Fn(&mut Window, &mut App) -> AnyView + 'static,
    ) -> Self {
        self.tooltip(build_tooltip)
            .tooltip_show_delay(TOOLTIP_SHOW_DELAY)
    }
}

impl<E: InteractiveElement + StatefulInteractiveElement> DelayedTooltip for E {}

/// Name and email shown when the pointer rests on an avatar.
///
/// Built on demand by the tooltip builder, so it owns its strings and never
/// borrows the row that spawned it.
pub struct IdentityTooltip {
    theme: Theme,
    name: String,
    email: String,
}

impl IdentityTooltip {
    pub fn new(theme: Theme, name: impl Into<String>, email: impl Into<String>) -> Self {
        Self {
            theme,
            name: name.into(),
            email: email.into(),
        }
    }
}

impl Render for IdentityTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let g = self.theme.repoglance;
        div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .px(px(9.0))
            .py(px(5.0))
            .rounded(px(7.0))
            .bg(g.tile)
            .border_1()
            .border_color(g.line)
            .shadow_sm()
            .child(
                div()
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(scaled_px(12.0, TextArea::Interface))
                    .font_weight(W_SEMIBOLD)
                    .fg(g.text)
                    .max_w(px(360.0))
                    .truncate()
                    .child(self.name.clone()),
            )
            .child(
                div()
                    .font_family(REPOGLANCE_FONT_MONO)
                    .text_size(scaled_px(11.0, TextArea::Code))
                    .fg(g.muted)
                    .max_w(px(360.0))
                    .truncate()
                    .child(self.email.clone()),
            )
    }
}

/// A single muted line, used where the full text does not fit in the row.
pub struct TextTooltip {
    theme: Theme,
    text: String,
}

impl TextTooltip {
    pub fn new(theme: Theme, text: impl Into<String>) -> Self {
        Self {
            theme,
            text: text.into(),
        }
    }
}

impl Render for TextTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let g = self.theme.repoglance;
        div()
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(6.0))
            .bg(g.tile)
            .border_1()
            .border_color(g.line)
            .shadow_sm()
            .font_family(REPOGLANCE_FONT_SANS)
            .text_size(scaled_px(12.0, TextArea::Interface))
            .fg(g.text)
            .max_w(px(360.0))
            .truncate()
            .child(self.text.clone())
    }
}

/// Build a [`TextTooltip`] for an icon-only control.
///
/// GPUI 0.2.2 exposes no accessibility tree, so this visible hover label is
/// the only accessible-name affordance the app can attach today. Give every
/// icon-only button one.
pub fn label_tooltip(
    theme: Theme,
    label: &'static str,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_window, cx| cx.new(|_| TextTooltip::new(theme, label)).into()
}

/// [`label_tooltip`] for labels that include runtime values, such as the
/// version in "Update available: v0.8.0".
pub fn text_tooltip(
    theme: Theme,
    label: impl Into<String>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label = label.into();
    move |_window, cx| cx.new(|_| TextTooltip::new(theme, label.clone())).into()
}
