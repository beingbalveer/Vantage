//! Shared measurements for interactive controls.
//!
//! Views should reach for these instead of repeating raw radii and control
//! heights, so the app keeps one geometry as it grows.

use gpui::Rgba;

/// Design radii: xs (Tailwind DEFAULT) 4, sm (md) 6, md (lg) 8, lg (xl) 12.
#[allow(dead_code)]
pub const RADIUS_XS: f32 = 4.0;
/// Compact radius for fields, kbd keys and small chips (design `rounded-md`).
pub const RADIUS_SM: f32 = 6.0;
/// Default control radius: buttons, tabs and segmented chips (design `rounded-lg`).
pub const RADIUS_MD: f32 = 8.0;
/// Cards, tiles and dialogs (design `rounded-xl`).
#[allow(dead_code)]
pub const RADIUS_LG: f32 = 12.0;
/// Full pill radius for status badges.
#[allow(dead_code)]
pub const RADIUS_PILL: f32 = 9999.0;

/// Radius for form fields and small controls (design `rounded-[9px]`).
pub const RADIUS_CONTROL: f32 = 9.0;
/// Full pill radius for chips and filter pills (design `rounded-full`).
pub const RADIUS_CHIP: f32 = 999.0;

/// Brighten a colour for hover fills, mirroring the mockup's `filter: brightness(1.08)`.
pub fn brighten(color: Rgba, factor: f32) -> Rgba {
    Rgba {
        r: (color.r * factor).min(1.0),
        g: (color.g * factor).min(1.0),
        b: (color.b * factor).min(1.0),
        ..color
    }
}

/// Minimum interactive target, independent of the painted glyph. A 16 px
/// checkbox still gets a 32 × 32 hit area so it is comfortable to click.
pub const HIT_TARGET_MIN: f32 = 32.0;

/// Primary actions get a larger target than the minimum.
pub const HIT_TARGET_PRIMARY: f32 = 40.0;

pub const CONTROL_MD: f32 = HIT_TARGET_MIN;

/// Height of a control that sits in a one-line row (the commit bar's message
/// field and its button). Pinning one height keeps them aligned, and means
/// focus styling can never change the field's height.
pub const ROW_CONTROL_HEIGHT: f32 = 36.0;

/// Grow a painted control's hit area to the minimum without growing the glyph.
/// Callers put the visual square inside this outer box.
pub const fn hit_target(visual_size: f32) -> f32 {
    if visual_size > HIT_TARGET_MIN {
        visual_size
    } else {
        HIT_TARGET_MIN
    }
}

/// Same idea for a primary action, which gets the larger target.
#[allow(dead_code)]
pub const fn primary_hit_target(visual_size: f32) -> f32 {
    if visual_size > HIT_TARGET_PRIMARY {
        visual_size
    } else {
        HIT_TARGET_PRIMARY
    }
}

// ---- Workbench colour quick reference -----------------------------------
//
// Light-mode hex values from the UI/contrast design review. The runtime
// source of truth is `Theme::repoglance`, which also carries the dark
// appearance; these mirror the review's reference sheet for quick lookups.
// They are `u32` hex like the rest of the project's colour constants.

// Surfaces
#[allow(dead_code)]
pub const BG_CANVAS: u32 = 0xffffff; // main diff pane
#[allow(dead_code)]
pub const BG_SIDEBAR: u32 = 0xf1f5f9; // left file list
#[allow(dead_code)]
pub const BG_COMPOSER: u32 = 0xf8fafc; // bottom-left commit panel
#[allow(dead_code)]
pub const BG_TOOLBAR: u32 = 0xffffff; // top header
#[allow(dead_code)]
pub const BG_INPUT: u32 = 0xffffff; // editable inputs
#[allow(dead_code)]
pub const BG_SURFACE_SUBTLE: u32 = 0xe2e8f0; // count pills, disabled buttons, hover
#[allow(dead_code)]
pub const BG_ROW_SELECTED: u32 = 0xdbeafe; // active file row

// Borders
#[allow(dead_code)]
pub const BORDER_SUBTLE: u32 = 0xe2e8f0; // internal dividers
#[allow(dead_code)]
pub const BORDER_DEFAULT: u32 = 0xcbd5e1; // pane dividers, cards, buttons, inputs
#[allow(dead_code)]
pub const BORDER_CONTROL: u32 = 0x7a899e; // checkboxes (>= 3:1 on #F1F5F9)
#[allow(dead_code)]
pub const BORDER_FOCUS: u32 = 0x2563eb; // focus ring

// Text
#[allow(dead_code)]
pub const TEXT_PRIMARY: u32 = 0x0f172a;
#[allow(dead_code)]
pub const TEXT_SECONDARY: u32 = 0x475569;
#[allow(dead_code)]
pub const TEXT_MUTED: u32 = 0x526071;
#[allow(dead_code)]
pub const TEXT_PLACEHOLDER: u32 = 0x64748b;

// Brand & semantic
#[allow(dead_code)]
pub const ACCENT_PRIMARY: u32 = 0x2563eb;
#[allow(dead_code)]
pub const ACCENT_HOVER: u32 = 0x1d4ed8;
#[allow(dead_code)]
pub const TAB_ACTIVE_BG: u32 = 0x1e293b;
#[allow(dead_code)]
pub const TAB_ACTIVE_BADGE: u32 = 0x334155;

#[allow(dead_code)]
pub const DIFF_ADD_FG: u32 = 0x15803d;
#[allow(dead_code)]
pub const DIFF_ADD_BG: u32 = 0xdcfce7;
#[allow(dead_code)]
pub const DIFF_DEL_FG: u32 = 0xb91c1c;
#[allow(dead_code)]
pub const DIFF_DEL_BG: u32 = 0xfee2e2;
#[allow(dead_code)]
pub const STATUS_MOD_FG: u32 = 0x92400e;
#[allow(dead_code)]
pub const STATUS_MOD_BG: u32 = 0xfef3c7;

/// The only icon sizes the app should use. Add a variant here when a new size
/// is genuinely needed rather than passing another raw float at a call site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconSize {
    Xxs,
    Xs,
    Sm,
    Md,
    Xl,
}

impl IconSize {
    pub fn px(self) -> f32 {
        match self {
            Self::Xxs => 10.0,
            Self::Xs => 12.0,
            Self::Sm => 14.0,
            Self::Md => 16.0,
            Self::Xl => 28.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_visuals_grow_to_the_minimum_hit_target() {
        assert_eq!(hit_target(16.0), HIT_TARGET_MIN);
        assert_eq!(hit_target(22.0), HIT_TARGET_MIN);
        assert_eq!(hit_target(HIT_TARGET_MIN), HIT_TARGET_MIN);
        assert_eq!(HIT_TARGET_MIN, 32.0);
    }

    #[test]
    fn larger_visuals_keep_their_own_size() {
        assert_eq!(hit_target(48.0), 48.0);
        assert_eq!(primary_hit_target(52.0), 52.0);
    }

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn radii_follow_the_design_scale() {
        assert_eq!(RADIUS_XS, 4.0);
        assert_eq!(RADIUS_SM, 6.0);
        assert_eq!(RADIUS_MD, 8.0);
        assert_eq!(RADIUS_LG, 12.0);
        assert!(RADIUS_PILL >= 9999.0);
    }

    #[test]
    fn primary_actions_get_a_larger_target() {
        assert_eq!(primary_hit_target(28.0), HIT_TARGET_PRIMARY);
        assert_eq!(primary_hit_target(36.0), HIT_TARGET_PRIMARY);
        assert_eq!(HIT_TARGET_PRIMARY, 40.0);
    }

    #[test]
    fn brighten_clamps_at_full_and_keeps_alpha() {
        let base = Rgba {
            r: 0.8,
            g: 0.7,
            b: 0.5,
            a: 0.4,
        };
        let bright = brighten(base, 1.5);
        assert_eq!(bright.r, 1.0);
        assert_eq!(bright.g, 1.0);
        assert_eq!(bright.b, 0.75);
        assert_eq!(bright.a, 0.4);
    }
}
