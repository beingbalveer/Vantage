//! Typography helpers. These cascade to children like CSS text classes.

use gpui::{div, px, Div, ParentElement, Pixels, Rgba, SharedString, Styled};

use crate::theme::{
    TextArea, Theme, HEADLINE_LG, HEADLINE_MD, HEADLINE_SM, LH_HEADLINE_LG, LH_HEADLINE_MD,
    LH_HEADLINE_SM, LH_LG, LH_SM, LH_XS, REPOGLANCE_FONT_MONO, REPOGLANCE_FONT_SANS, TEXT_LG,
    TEXT_SM, TEXT_XS, TITLE_LG, W_MEDIUM, W_SEMIBOLD,
};

pub trait Txt: Styled + Sized {
    fn fam(self, family: &'static str, size: f32, line_height: Pixels) -> Self {
        self.font_family(family)
            .text_size(px(size))
            .line_height(line_height)
    }
    fn scaled_fam(
        self,
        family: &'static str,
        size: f32,
        line_height: Pixels,
        area: TextArea,
    ) -> Self {
        let sizes = crate::theme::font_sizes();
        self.fam(
            family,
            sizes.size(size, area),
            sizes.line(line_height, area),
        )
    }
    /// label-sm (12 px / 18)
    fn xs(self) -> Self {
        self.scaled_fam(REPOGLANCE_FONT_SANS, TEXT_XS, LH_XS, TextArea::Interface)
    }
    /// body-sm (14 px / 21)
    fn sm(self) -> Self {
        self.scaled_fam(REPOGLANCE_FONT_SANS, TEXT_SM, LH_SM, TextArea::Interface)
    }
    /// font-display text-lg (title-lg, 20 px)
    fn display_lg(self) -> Self {
        self.scaled_fam(REPOGLANCE_FONT_SANS, TEXT_LG, LH_LG, TextArea::Interface)
    }
    /// font-headline text-title-lg (20 px / 26)
    #[allow(dead_code)]
    fn title_lg(self) -> Self {
        self.scaled_fam(REPOGLANCE_FONT_SANS, TITLE_LG, LH_LG, TextArea::Interface)
    }
    /// font-headline text-headline-sm (24 px / 31)
    #[allow(dead_code)]
    fn headline_sm(self) -> Self {
        self.scaled_fam(
            REPOGLANCE_FONT_SANS,
            HEADLINE_SM,
            LH_HEADLINE_SM,
            TextArea::Interface,
        )
    }
    /// font-headline text-headline-md (28 px / 35)
    #[allow(dead_code)]
    fn headline_md(self) -> Self {
        self.scaled_fam(
            REPOGLANCE_FONT_SANS,
            HEADLINE_MD,
            LH_HEADLINE_MD,
            TextArea::Interface,
        )
    }
    /// font-headline text-headline-lg (32 px / 40)
    #[allow(dead_code)]
    fn headline_lg(self) -> Self {
        self.scaled_fam(
            REPOGLANCE_FONT_SANS,
            HEADLINE_LG,
            LH_HEADLINE_LG,
            TextArea::Interface,
        )
    }
    /// font-display text-sm
    fn display_sm(self) -> Self {
        self.scaled_fam(REPOGLANCE_FONT_SANS, TEXT_SM, LH_SM, TextArea::Interface)
    }
    /// font-display text-xs
    fn display_xs(self) -> Self {
        self.scaled_fam(REPOGLANCE_FONT_SANS, TEXT_XS, LH_XS, TextArea::Interface)
    }
    /// font-mono text-xs
    fn mono_xs(self) -> Self {
        self.scaled_fam(REPOGLANCE_FONT_MONO, TEXT_XS, LH_XS, TextArea::Code)
    }
    /// Commit subject, one step above the row metadata.
    fn commit_subject(self) -> Self {
        self.scaled_fam(REPOGLANCE_FONT_SANS, TEXT_SM, LH_SM, TextArea::Commit)
    }
    /// Commit-history metadata on the interface font.
    fn commit_xs(self) -> Self {
        self.scaled_fam(REPOGLANCE_FONT_SANS, TEXT_XS, LH_XS, TextArea::Commit)
    }
    /// Commit-history text on the monospace font.
    fn commit_mono_xs(self) -> Self {
        self.scaled_fam(REPOGLANCE_FONT_MONO, TEXT_XS, LH_XS, TextArea::Commit)
    }
    /// font-mono text-[11px]
    fn medium(self) -> Self {
        self.font_weight(W_MEDIUM)
    }
    fn semibold(self) -> Self {
        self.font_weight(W_SEMIBOLD)
    }
    fn fg(self, color: Rgba) -> Self {
        self.text_color(color)
    }
}

impl<T: Styled> Txt for T {}

/// A visible label directly above a form field.
///
/// GPUI 0.2.2 has no `for`/`aria-labelledby` association, so placement and
/// contrast are the association. Keep this adjacent to the field it names.
pub fn field_label(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div()
        .mb(px(6.0))
        .xs()
        .medium()
        .fg(theme.repoglance.text2)
        .child(text.into())
}

/// A quiet line that explains what Enter and Escape will do in a dialog.
///
/// Only add one where the behaviour is actually wired up.
pub fn keyboard_hint(theme: &Theme, text: impl Into<SharedString>) -> Div {
    div().xs().fg(theme.repoglance.muted).child(text.into())
}
