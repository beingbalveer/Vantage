//! Exact palettes lifted from the Vantage React app's Tailwind classes.
//!
//! Hex values are the Tailwind v4 `theme.css` tokens (the app pins
//! `tailwindcss@4.3.3`) converted from OKLCH to sRGB, so every value below is
//! the colour the browser actually paints. Each field maps to a class used in
//! `src/App.tsx` / `src/components/*.tsx`, with one documented exception:
//! `SLATE_550`, a Vantage-only step that keeps secondary metadata readable on
//! every surface.

use gpui::{px, rgb, FontWeight, Pixels, Rgba};
use std::sync::atomic::{AtomicU32, Ordering};

pub const FONT_SANS: &str = "Public Sans";
pub const FONT_DISPLAY: &str = "Plus Jakarta Sans";
pub const FONT_MONO: &str = "JetBrains Mono";

// ---- Tailwind v4 palette -------------------------------------------------
pub const WHITE: u32 = 0xffffff;
pub const SLATE_50: u32 = 0xf8fafc;
pub const SLATE_100: u32 = 0xf1f5f9;
pub const SLATE_200: u32 = 0xe2e8f0;
pub const SLATE_300: u32 = 0xcad5e2;
pub const SLATE_400: u32 = 0x90a1b9;
pub const SLATE_500: u32 = 0x62748e;
/// A Vantage-only step between `SLATE_500` and `SLATE_600`. Tailwind has no
/// value that is both visibly quieter than body text and comfortably above
/// 4.5:1 on the tinted surfaces metadata sits on: slate-500 falls to 4.35:1 on
/// slate-100. `SLATE_550` stays at 5.58:1 or better on every one of them.
pub const SLATE_550: u32 = 0x59636e;
pub const SLATE_600: u32 = 0x45556c;
pub const SLATE_700: u32 = 0x314158;
pub const SLATE_800: u32 = 0x1d293d;
pub const SLATE_900: u32 = 0x0f172b;
pub const SLATE_950: u32 = 0x020618;

pub const BLUE_50: u32 = 0xeff6ff;
pub const BLUE_400: u32 = 0x51a2ff;
pub const BLUE_500: u32 = 0x2b7fff;
pub const BLUE_600: u32 = 0x155dfc;
pub const BLUE_700: u32 = 0x1447e6;
pub const BLUE_950: u32 = 0x162456;

pub const AMBER_400: u32 = 0xffb900;
pub const AMBER_700: u32 = 0xbb4d00;

pub const EMERALD_400: u32 = 0x00d492;
pub const EMERALD_700: u32 = 0x007a55;

pub const RED_50: u32 = 0xfef2f2;
pub const RED_200: u32 = 0xffc9c9;
pub const RED_400: u32 = 0xff6467;
pub const RED_700: u32 = 0xc10007;
pub const RED_900: u32 = 0x82181a;
pub const RED_950: u32 = 0x460809;

pub fn alpha(color: Rgba, a: f32) -> Rgba {
    Rgba { a, ..color }
}

pub const TEXT_XS: f32 = 12.0;
pub const TEXT_SM: f32 = 14.0;
pub const TEXT_BASE: f32 = 16.0;
pub const TEXT_LG: f32 = 18.0;

pub const LH_XS: Pixels = px(18.0);
pub const LH_SM: Pixels = px(22.0);
pub const LH_BASE: Pixels = px(26.0);
pub const LH_LG: Pixels = px(30.0);

/// Default size of regular interface text (the `sm` scale).
pub const DEFAULT_INTERFACE_TEXT_SIZE: f32 = 16.0;
/// Default size of text in the commit history list.
pub const DEFAULT_COMMIT_TEXT_SIZE: f32 = 14.0;
/// Default size of monospace code and diff text.
pub const DEFAULT_CODE_TEXT_SIZE: f32 = 13.0;

/// Which block of text a size belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextArea {
    Interface,
    Commit,
    Code,
}

/// User-selected font sizes for the three independently scaled text areas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontSizes {
    pub interface: f32,
    pub commit: f32,
    pub code: f32,
}

impl Default for FontSizes {
    fn default() -> Self {
        Self {
            interface: DEFAULT_INTERFACE_TEXT_SIZE,
            commit: DEFAULT_COMMIT_TEXT_SIZE,
            code: DEFAULT_CODE_TEXT_SIZE,
        }
    }
}

impl FontSizes {
    fn base(self, area: TextArea) -> f32 {
        match area {
            TextArea::Interface => DEFAULT_INTERFACE_TEXT_SIZE,
            TextArea::Commit => DEFAULT_COMMIT_TEXT_SIZE,
            TextArea::Code => DEFAULT_CODE_TEXT_SIZE,
        }
    }

    fn chosen(self, area: TextArea) -> f32 {
        match area {
            TextArea::Interface => self.interface,
            TextArea::Commit => self.commit,
            TextArea::Code => self.code,
        }
    }

    /// Scale `base` by the selected size for `area`.
    pub fn size(self, base: f32, area: TextArea) -> f32 {
        base * (self.chosen(area) / self.base(area))
    }

    /// Scale a line height by the same factor as the text in `area`.
    pub fn line(self, base: Pixels, area: TextArea) -> Pixels {
        px(f32::from(base) * (self.chosen(area) / self.base(area)))
    }
}

fn milli(value: f32) -> u32 {
    (value * 1000.0).round() as u32
}

static INTERFACE_TEXT_MILLI: AtomicU32 = AtomicU32::new(16_000);
static COMMIT_TEXT_MILLI: AtomicU32 = AtomicU32::new(14_000);
static CODE_TEXT_MILLI: AtomicU32 = AtomicU32::new(13_000);

/// Install the user's typography choices for this process.
pub fn set_font_sizes(sizes: FontSizes) {
    INTERFACE_TEXT_MILLI.store(milli(sizes.interface), Ordering::Relaxed);
    COMMIT_TEXT_MILLI.store(milli(sizes.commit), Ordering::Relaxed);
    CODE_TEXT_MILLI.store(milli(sizes.code), Ordering::Relaxed);
}

/// The typography choices currently in effect.
pub fn font_sizes() -> FontSizes {
    FontSizes {
        interface: INTERFACE_TEXT_MILLI.load(Ordering::Relaxed) as f32 / 1000.0,
        commit: COMMIT_TEXT_MILLI.load(Ordering::Relaxed) as f32 / 1000.0,
        code: CODE_TEXT_MILLI.load(Ordering::Relaxed) as f32 / 1000.0,
    }
}

/// Scale a font size for one text area using the active settings.
pub fn scale_size(base: f32, area: TextArea) -> f32 {
    font_sizes().size(base, area)
}

/// A scaled size as `Pixels`, for direct `text_size` calls.
pub fn scaled_px(base: f32, area: TextArea) -> Pixels {
    px(scale_size(base, area))
}

/// Height of the merged app header. The macOS traffic lights are centered in
/// this band, so changing it also means changing `traffic_light_position`.
pub const HEADER_HEIGHT: Pixels = px(40.0);

pub const W_MEDIUM: FontWeight = FontWeight(500.0);
pub const W_SEMIBOLD: FontWeight = FontWeight(600.0);

/// Semantic colour roles resolved per appearance. Each one is the light-mode
/// class from the React source paired with its `dark:` counterpart.
#[derive(Clone, Copy)]
pub struct Theme {
    pub is_dark: bool,

    // Surfaces / text
    pub bg_app: Rgba,        // bg-slate-50            / dark:bg-slate-950
    pub text_app: Rgba,      // text-slate-900         / dark:text-slate-100
    pub panel: Rgba,         // bg-white               / dark:bg-slate-900
    pub header_bg: Rgba,     // bg-white/95            / dark:bg-slate-900/95
    pub divider: Rgba,       // border-slate-200       / dark:border-slate-800
    pub border_strong: Rgba, // border-slate-300       / dark:border-slate-700

    // Sidebar navigation
    pub nav_active_bg: Rgba,   // bg-slate-100        / dark:bg-slate-800
    pub nav_active_text: Rgba, // text-slate-900      / dark:text-slate-100
    pub nav_idle_text: Rgba,   // text-slate-550      / dark:text-slate-400
    pub nav_hover_bg: Rgba,    // hover:bg-slate-50   / dark:hover:bg-slate-800/50
    pub nav_hover_text: Rgba,  // hover:text-slate-900 / dark:hover:text-slate-100
    pub icon_idle: Rgba,       // text-slate-400      / dark:text-slate-500
    pub label_muted: Rgba,     // text-slate-550      / dark:text-slate-300
    pub subtle_bg: Rgba,       // bg-slate-50         / dark:bg-slate-800/70

    // Accent
    pub accent: Rgba,      // text-blue-600 / blue-400
    pub accent_text: Rgba, // text-blue-700 / blue-400
    pub accent_soft: Rgba, // bg-blue-50/60 / bg-blue-950/30

    // Buttons
    pub primary_bg: Rgba,         // bg-slate-900   / dark:bg-blue-600
    pub primary_bg_hover: Rgba,   // bg-slate-800   / dark:bg-blue-500
    pub primary_text: Rgba,       // text-white
    pub secondary_bg: Rgba,       // bg-white       / dark:bg-slate-800
    pub secondary_bg_hover: Rgba, // bg-slate-50    / dark:bg-slate-700
    pub secondary_border: Rgba,   // border-slate-200 / dark:border-slate-700
    pub secondary_text: Rgba,     // text-slate-700 / dark:text-slate-200
    /// Face and label of a button that cannot run. Disabled controls are exempt
    /// from WCAG 1.4.3, but a disabled button still shows its word, so the pair
    /// is measured: it clears AA in both appearances and reads as unavailable
    /// rather than merely faded.
    pub disabled_bg: Rgba,
    pub disabled_text: Rgba,

    // Tables
    pub table_head_bg: Rgba, // bg-slate-50/70   / dark:bg-slate-900/50
    pub group_head_bg: Rgba, // bg-slate-50/90   / dark:bg-slate-800/50
    pub row_hover_bg: Rgba,  // bg-slate-50      / dark:bg-slate-800/50
    pub row_border: Rgba,    // divide-slate-200 / dark:divide-slate-800
    pub text_soft: Rgba,     // text-slate-800   / dark:text-slate-200
    pub text_body: Rgba,     // text-slate-600   / dark:text-slate-300
    /// Useful secondary text — timestamps, branches, paths, counts. It is a
    /// step quieter than [`Theme::text_body`] but stays at or above WCAG AA
    /// (4.5:1) on every surface it lands on. See the contrast tests at the
    /// bottom of this file.
    pub text_meta: Rgba, // text-slate-550 / dark:text-slate-400
    /// Decorative only: separators, disabled glyphs and the large empty-state
    /// icon. It measures below 4.5:1 in both themes, so it must not carry text.
    pub text_dim: Rgba, // text-slate-400 / dark:text-slate-600

    // Sync / status colours
    pub status_amber: Rgba, // text-amber-700   / dark:text-amber-400
    pub status_red: Rgba,   // text-red-700     / dark:text-red-400
    pub status_blue: Rgba,  // text-blue-700    / dark:text-blue-400
    pub status_green: Rgba, // text-emerald-700 / dark:text-emerald-400
    pub add_text: Rgba,     // text-emerald-700 / dark:text-emerald-400
    pub del_text: Rgba,     // text-red-700     / dark:text-red-400

    // Form fields
    pub field_bg: Rgba,     // bg-slate-50    / dark:bg-slate-950
    pub field_border: Rgba, // border-slate-200 / dark:border-slate-700
    pub field_text: Rgba,   // text-slate-900 / dark:text-slate-100
    pub placeholder: Rgba,  // placeholder:text-slate-400

    // Diff block: background, gutter, and the three line kinds.
    pub diff_bg: Rgba,
    pub diff_meta: Rgba,
    pub diff_add: Rgba,
    pub diff_del: Rgba,
    pub diff_hunk: Rgba,

    // Overlays
    pub overlay: Rgba,      // bg-slate-950/35 … /40
    pub toast_bg: Rgba,     // bg-slate-900 / dark:bg-slate-100
    pub toast_text: Rgba,   // text-white   / dark:text-slate-900
    pub toast_border: Rgba, // border-slate-800 / dark:border-slate-200
    pub error_bg: Rgba,     // bg-red-50 / dark:bg-red-950/40
    pub error_border: Rgba, // border-red-200 / dark:border-red-900
    pub error_text: Rgba,   // text-red-700 / dark:text-red-400
    pub selection_handle: Rgba,
    /// Visible keyboard-focus ring. Non-text UI needs 3:1; this pair is well
    /// above that in both appearances.
    pub focus_ring: Rgba,
}

impl Theme {
    pub fn light() -> Self {
        Self {
            is_dark: false,
            bg_app: rgb(SLATE_50),
            text_app: rgb(SLATE_900),
            panel: rgb(WHITE),
            header_bg: alpha(rgb(WHITE), 0.95),
            divider: rgb(SLATE_200),
            border_strong: rgb(SLATE_300),

            nav_active_bg: rgb(SLATE_100),
            nav_active_text: rgb(SLATE_900),
            nav_idle_text: rgb(SLATE_550),
            nav_hover_bg: rgb(SLATE_50),
            nav_hover_text: rgb(SLATE_900),
            icon_idle: rgb(SLATE_400),
            label_muted: rgb(SLATE_550),
            subtle_bg: rgb(SLATE_50),

            accent: rgb(BLUE_600),
            accent_text: rgb(BLUE_700),
            accent_soft: alpha(rgb(BLUE_50), 0.6),

            primary_bg: rgb(SLATE_900),
            primary_bg_hover: rgb(SLATE_800),
            primary_text: rgb(WHITE),
            secondary_bg: rgb(WHITE),
            secondary_bg_hover: rgb(SLATE_50),
            secondary_border: rgb(SLATE_200),
            secondary_text: rgb(SLATE_700),
            disabled_bg: rgb(SLATE_100),
            disabled_text: rgb(SLATE_550),

            table_head_bg: alpha(rgb(SLATE_50), 0.7),
            group_head_bg: alpha(rgb(SLATE_50), 0.9),
            row_hover_bg: rgb(SLATE_50),
            row_border: rgb(SLATE_200),
            text_soft: rgb(SLATE_800),
            text_body: rgb(SLATE_600),
            text_meta: rgb(SLATE_550),
            text_dim: rgb(SLATE_400),

            status_amber: rgb(AMBER_700),
            status_red: rgb(RED_700),
            status_blue: rgb(BLUE_700),
            status_green: rgb(EMERALD_700),
            add_text: rgb(EMERALD_700),
            del_text: rgb(RED_700),

            field_bg: rgb(SLATE_50),
            field_border: rgb(SLATE_200),
            field_text: rgb(SLATE_900),
            placeholder: rgb(SLATE_400),

            // The diff block follows the appearance: a near-white sheet with
            // dark-red/green text in light mode, the inverse in dark mode.
            diff_bg: rgb(SLATE_50),
            diff_meta: rgb(SLATE_500),
            diff_add: rgb(EMERALD_700),
            diff_del: rgb(RED_700),
            diff_hunk: rgb(BLUE_700),

            overlay: alpha(rgb(SLATE_950), 0.35),
            toast_bg: rgb(SLATE_900),
            toast_text: rgb(WHITE),
            toast_border: rgb(SLATE_800),
            error_bg: rgb(RED_50),
            error_border: rgb(RED_200),
            error_text: rgb(RED_700),
            selection_handle: rgb(BLUE_600),
            focus_ring: rgb(BLUE_600),
        }
    }

    pub fn dark() -> Self {
        Self {
            is_dark: true,
            bg_app: rgb(SLATE_950),
            text_app: rgb(SLATE_100),
            panel: rgb(SLATE_900),
            header_bg: alpha(rgb(SLATE_900), 0.95),
            divider: rgb(SLATE_800),
            border_strong: rgb(SLATE_700),

            nav_active_bg: rgb(SLATE_800),
            nav_active_text: rgb(SLATE_100),
            nav_idle_text: rgb(SLATE_400),
            nav_hover_bg: alpha(rgb(SLATE_800), 0.5),
            nav_hover_text: rgb(SLATE_100),
            icon_idle: rgb(SLATE_500),
            label_muted: rgb(SLATE_300),
            subtle_bg: alpha(rgb(SLATE_800), 0.7),

            accent: rgb(BLUE_400),
            accent_text: rgb(BLUE_400),
            accent_soft: alpha(rgb(BLUE_950), 0.3),

            primary_bg: rgb(BLUE_600),
            primary_bg_hover: rgb(BLUE_500),
            primary_text: rgb(WHITE),
            secondary_bg: rgb(SLATE_800),
            secondary_bg_hover: rgb(SLATE_700),
            secondary_border: rgb(SLATE_700),
            secondary_text: rgb(SLATE_200),
            disabled_bg: rgb(SLATE_800),
            disabled_text: rgb(SLATE_400),

            table_head_bg: alpha(rgb(SLATE_900), 0.5),
            group_head_bg: alpha(rgb(SLATE_800), 0.5),
            row_hover_bg: alpha(rgb(SLATE_800), 0.5),
            row_border: rgb(SLATE_800),
            text_soft: rgb(SLATE_200),
            text_body: rgb(SLATE_300),
            text_meta: rgb(SLATE_400),
            text_dim: rgb(SLATE_600),

            status_amber: rgb(AMBER_400),
            status_red: rgb(RED_400),
            status_blue: rgb(BLUE_400),
            status_green: rgb(EMERALD_400),
            add_text: rgb(EMERALD_400),
            del_text: rgb(RED_400),

            field_bg: rgb(SLATE_950),
            field_border: rgb(SLATE_700),
            field_text: rgb(SLATE_100),
            placeholder: rgb(SLATE_400),

            diff_bg: rgb(SLATE_950),
            diff_meta: rgb(SLATE_300),
            diff_add: rgb(EMERALD_400),
            diff_del: rgb(RED_400),
            diff_hunk: rgb(BLUE_400),

            overlay: alpha(rgb(SLATE_950), 0.35),
            toast_bg: rgb(SLATE_100),
            toast_text: rgb(SLATE_900),
            toast_border: rgb(SLATE_200),
            error_bg: alpha(rgb(RED_950), 0.4),
            error_border: rgb(RED_900),
            error_text: rgb(RED_400),
            selection_handle: rgb(BLUE_400),
            focus_ring: rgb(BLUE_400),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG 2.1 relative luminance for an opaque colour.
    fn luminance(color: Rgba) -> f64 {
        fn channel(value: f32) -> f64 {
            let value = f64::from(value);
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
    }

    fn contrast(a: Rgba, b: Rgba) -> f64 {
        let (bright, dark) = {
            let (a, b) = (luminance(a), luminance(b));
            if a >= b {
                (a, b)
            } else {
                (b, a)
            }
        };
        (bright + 0.05) / (dark + 0.05)
    }

    fn assert_contrast(label: &str, foreground: Rgba, background: Rgba, minimum: f64) {
        let ratio = contrast(foreground, background);
        assert!(
            ratio >= minimum,
            "{label}: {ratio:.2}:1 is below the {minimum:.1}:1 minimum"
        );
    }

    fn assert_text_contrast(label: &str, foreground: Rgba, background: Rgba) {
        assert_contrast(label, foreground, background, 4.5);
    }

    /// Flatten a translucent colour over an opaque base so a measurement uses
    /// the colour the screen actually paints.
    fn over(foreground: Rgba, background: Rgba) -> Rgba {
        assert!(
            background.a >= 1.0,
            "the base colour must be opaque before flattening"
        );
        let alpha = foreground.a;
        let mix = |front: f32, back: f32| front * alpha + back * (1.0 - alpha);
        Rgba {
            r: mix(foreground.r, background.r),
            g: mix(foreground.g, background.g),
            b: mix(foreground.b, background.b),
            a: 1.0,
        }
    }

    /// The surfaces metadata is painted on, flattened to opaque colours.
    fn metadata_surfaces(theme: &Theme) -> Vec<(&'static str, Rgba)> {
        vec![
            ("panel", theme.panel),
            ("app", theme.bg_app),
            ("subtle", over(theme.subtle_bg, theme.panel)),
            ("nav active", theme.nav_active_bg),
            ("group head", over(theme.group_head_bg, theme.panel)),
            ("table head", over(theme.table_head_bg, theme.panel)),
            ("row hover", over(theme.row_hover_bg, theme.panel)),
        ]
    }

    #[test]
    fn metadata_text_meets_wcag_aa_in_both_themes() {
        for (appearance, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
            for (surface, background) in metadata_surfaces(&theme) {
                for (name, color) in [
                    ("text_meta", theme.text_meta),
                    ("label_muted", theme.label_muted),
                    ("nav_idle_text", theme.nav_idle_text),
                    ("text_body", theme.text_body),
                    ("text_soft", theme.text_soft),
                ] {
                    assert_text_contrast(
                        &format!("{appearance} {name} on {surface}"),
                        color,
                        background,
                    );
                }
            }
            assert_text_contrast(
                &format!("{appearance} text_app on panel"),
                theme.text_app,
                theme.panel,
            );
        }
    }

    #[test]
    fn metadata_stays_quieter_than_body_text() {
        for (appearance, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
            assert!(
                contrast(theme.text_meta, theme.panel) < contrast(theme.text_body, theme.panel),
                "{appearance} text_meta should sit below text_body in the hierarchy"
            );
        }
    }

    #[test]
    fn disabled_button_text_meets_wcag_aa_in_both_themes() {
        for (appearance, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
            assert_text_contrast(
                &format!("{appearance} disabled_text on disabled_bg"),
                theme.disabled_text,
                theme.disabled_bg,
            );
        }
    }

    #[test]
    fn status_and_accent_text_meet_wcag_aa_in_both_themes() {
        for (appearance, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
            for (name, color) in [
                ("status_amber", theme.status_amber),
                ("status_red", theme.status_red),
                ("status_blue", theme.status_blue),
                ("status_green", theme.status_green),
                ("add_text", theme.add_text),
                ("del_text", theme.del_text),
                ("accent_text", theme.accent_text),
                ("error_text", theme.error_text),
            ] {
                assert_text_contrast(&format!("{appearance} {name} on panel"), color, theme.panel);
            }
        }
    }

    #[test]
    fn diff_text_meets_wcag_aa_in_both_themes() {
        for (appearance, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
            for (name, color) in [
                ("diff_meta", theme.diff_meta),
                ("diff_add", theme.diff_add),
                ("diff_del", theme.diff_del),
                ("diff_hunk", theme.diff_hunk),
            ] {
                assert_text_contrast(&format!("{appearance} {name}"), color, theme.diff_bg);
            }
        }
    }

    #[test]
    fn focus_ring_meets_non_text_contrast() {
        for (appearance, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
            assert_contrast(
                &format!("{appearance} focus_ring on panel"),
                theme.focus_ring,
                theme.panel,
                3.0,
            );
        }
    }

    #[test]
    fn dim_text_stays_decorative() {
        for (appearance, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
            assert!(
                contrast(theme.text_dim, theme.panel) < 4.5,
                "{appearance} text_dim is no longer below 4.5:1; do not use it for text"
            );
        }
    }
}

#[cfg(test)]
mod typography_tests {
    use super::*;

    #[test]
    fn areas_scale_independently_and_preserve_line_ratios() {
        let sizes = FontSizes {
            interface: 18.0,
            commit: 16.0,
            code: 16.0,
        };

        assert!((sizes.size(TEXT_SM, TextArea::Interface) - 15.75).abs() < 0.01);
        assert!((sizes.size(TEXT_XS, TextArea::Interface) - 13.5).abs() < 0.01);
        assert!((sizes.size(TEXT_XS, TextArea::Commit) - 13.714).abs() < 0.01);
        assert!((sizes.size(TEXT_XS, TextArea::Code) - 14.769).abs() < 0.01);

        let interface_line = sizes.line(LH_SM, TextArea::Interface);
        assert!((f32::from(interface_line) - 24.75).abs() < 0.01);
        assert!((f32::from(sizes.line(LH_XS, TextArea::Commit)) - 20.571).abs() < 0.01);
        assert!((f32::from(sizes.line(LH_XS, TextArea::Code)) - 22.154).abs() < 0.01);
    }

    #[test]
    fn defaults_leave_the_existing_scale_unchanged() {
        let sizes = FontSizes::default();
        assert!((sizes.size(TEXT_XS, TextArea::Interface) - TEXT_XS).abs() < 0.01);
        assert!((sizes.size(TEXT_SM, TextArea::Interface) - TEXT_SM).abs() < 0.01);
        assert!((sizes.size(TEXT_XS, TextArea::Code) - TEXT_XS).abs() < 0.01);
        assert!((f32::from(sizes.line(LH_XS, TextArea::Commit)) - 18.0).abs() < 0.01);
    }
}
