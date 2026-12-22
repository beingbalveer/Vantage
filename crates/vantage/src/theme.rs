//! Design tokens and palettes for the Vantage design system.
//!
//! The palette follows the GitPulse Stitch design (see
//! `screens/repo-tiles-dashboard` and `screens/repo-fullscreen-dialog`):
//! near-black primary, teal `#00668a` secondary, slate surfaces and borders,
//! emerald success and red error. Where the design's literal colour falls
//! below WCAG AA for text, a slightly deeper step of the same hue is used for
//! the text role while the design colour stays on the tinted surface.
//!
//! The legacy Tailwind v4 palette constants below are kept for compatibility;
//! the `DESIGN_*` block holds the new screen tokens.

// A design-token catalogue: several tokens and struct fields exist for
// upcoming screens and are read only by design references, not code.
// The palette deliberately keeps the whole design-token set even where a
// screen does not use a token yet; a newer compiler's dead-code analysis must
// not turn the design system into a warning.
#![allow(dead_code)]

use gpui::{px, rgb, FontWeight, Pixels, Rgba};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub const FONT_SANS: &str = "Public Sans";
/// The design uses Geist for sans, display, headline, title, body and label;
/// that maps onto the bundled Public Sans family.
#[allow(dead_code)]
pub const FONT_DISPLAY: &str = "Public Sans";
pub const FONT_MONO: &str = "JetBrains Mono";

/// RepoGlance v2 sans family. GPUI's special `.SystemUIFont` name maps to
/// `.AppleSystemUIFont` on macOS, matching the mockup's system font stack.
#[allow(dead_code)]
pub const REPOGLANCE_FONT_SANS: &str = ".SystemUIFont";
/// RepoGlance v2 monospace family.
#[allow(dead_code)]
pub const REPOGLANCE_FONT_MONO: &str = "Menlo";

// ---- GitPulse design tokens (Stitch screens) ----------------------------
pub const DESIGN_PRIMARY: u32 = 0x09090b;
pub const DESIGN_PRIMARY_HOVER: u32 = 0x0a0a0d;
pub const DESIGN_ON_PRIMARY: u32 = 0xffffff;
pub const DESIGN_SECONDARY: u32 = 0x00668a;
/// Hover step for the secondary fill (the design only names one step).
#[allow(dead_code)]
pub const DESIGN_SECONDARY_HOVER: u32 = 0x00536f;
#[allow(dead_code)]
pub const DESIGN_NEUTRAL: u32 = 0xfbf8ff;
#[allow(dead_code)]
pub const DESIGN_ACCENT: u32 = 0x10b981;
pub const DESIGN_SURFACE: u32 = 0xffffff;
pub const DESIGN_ON_SURFACE: u32 = 0x0f172a;
pub const DESIGN_ON_SURFACE_VARIANT: u32 = 0x475569;
pub const DESIGN_SURFACE_DIM: u32 = 0xf8fafc;
pub const DESIGN_SURFACE_CONTAINER: u32 = 0xf1f5f9;
pub const DESIGN_BORDER: u32 = 0xe2e8f0;
#[allow(dead_code)]
pub const DESIGN_BORDER_SUBTLE: u32 = 0xf1f5f9;
pub const DESIGN_TEXT_MUTED: u32 = 0x94a3b8;
pub const DESIGN_ERROR: u32 = 0xef4444;
#[allow(dead_code)]
pub const DESIGN_SUCCESS: u32 = 0x10b981;

/// Text-safe steps for the status hues: the design's `#ef4444` and `#10b981`
/// are used for 10-12% pill tints, while these deeper steps carry the words so
/// every status label clears WCAG AA on the light surfaces.
pub const DESIGN_ERROR_TEXT: u32 = 0xb91c1c;
pub const DESIGN_RED_TEXT: u32 = 0xdc2626;
pub const DESIGN_SUCCESS_TEXT: u32 = 0x047857;
/// Deep amber step (Tailwind amber-800) used for "modified" status text. The
/// design's `#b45309` falls below AA once it sits on its own 10% pill tint, so
/// this darker step keeps the working-tree state readable while staying amber.
pub const DESIGN_WARNING: u32 = 0x92400e;
/// Quiet metadata step between secondary text and the decorative muted tone.
/// Clears AA on `surface-container` while staying below `text_body`.
pub const DESIGN_MUTED_TEXT: u32 = 0x59636e;
pub const DESIGN_SLATE_300: u32 = 0xcbd5e1;
pub const DESIGN_SLATE_500: u32 = 0x64748b;
#[allow(dead_code)]
pub const DESIGN_SLATE_950: u32 = 0x09090b;
pub const DESIGN_ZINC_400: u32 = 0xa1a1aa;
pub const DESIGN_SKY_400: u32 = 0x38bdf8;

/// Design spacing scale: xs 4, sm 8, md 16, lg 24, xl 32.
#[allow(dead_code)]
pub const SPACE_XS: f32 = 4.0;
#[allow(dead_code)]
pub const SPACE_SM: f32 = 8.0;
#[allow(dead_code)]
pub const SPACE_MD: f32 = 16.0;
#[allow(dead_code)]
pub const SPACE_LG: f32 = 24.0;
#[allow(dead_code)]
pub const SPACE_XL: f32 = 32.0;

// ---- Tailwind v4 palette -------------------------------------------------
#[allow(dead_code)]
pub const WHITE: u32 = 0xffffff;
#[allow(dead_code)]
pub const SLATE_50: u32 = 0xf8fafc;
#[allow(dead_code)]
pub const SLATE_100: u32 = 0xf1f5f9;
#[allow(dead_code)]
pub const SLATE_200: u32 = 0xe2e8f0;
#[allow(dead_code)]
pub const SLATE_300: u32 = 0xcad5e2;
#[allow(dead_code)]
pub const SLATE_400: u32 = 0x90a1b9;
#[allow(dead_code)]
pub const SLATE_500: u32 = 0x62748e;
/// A Vantage-only step between `SLATE_500` and `SLATE_600`. Tailwind has no
/// value that is both visibly quieter than body text and comfortably above
/// 4.5:1 on the tinted surfaces metadata sits on: slate-500 falls to 4.35:1 on
/// slate-100. `SLATE_550` stays at 5.58:1 or better on every one of them.
#[allow(dead_code)]
pub const SLATE_550: u32 = 0x59636e;
#[allow(dead_code)]
pub const SLATE_600: u32 = 0x45556c;
#[allow(dead_code)]
pub const SLATE_700: u32 = 0x314158;
#[allow(dead_code)]
pub const SLATE_800: u32 = 0x1d293d;
#[allow(dead_code)]
pub const SLATE_900: u32 = 0x0f172b;
#[allow(dead_code)]
pub const SLATE_950: u32 = 0x020618;

#[allow(dead_code)]
pub const BLUE_50: u32 = 0xeff6ff;
#[allow(dead_code)]
pub const BLUE_400: u32 = 0x51a2ff;
#[allow(dead_code)]
pub const BLUE_500: u32 = 0x2b7fff;
#[allow(dead_code)]
pub const BLUE_600: u32 = 0x155dfc;
#[allow(dead_code)]
pub const BLUE_700: u32 = 0x1447e6;
#[allow(dead_code)]
pub const BLUE_950: u32 = 0x162456;

#[allow(dead_code)]
pub const AMBER_400: u32 = 0xffb900;
#[allow(dead_code)]
pub const AMBER_700: u32 = 0xbb4d00;

#[allow(dead_code)]
pub const EMERALD_400: u32 = 0x00d492;
#[allow(dead_code)]
pub const EMERALD_700: u32 = 0x007a55;

#[allow(dead_code)]
pub const RED_50: u32 = 0xfef2f2;
#[allow(dead_code)]
pub const RED_200: u32 = 0xffc9c9;
#[allow(dead_code)]
pub const RED_400: u32 = 0xff6467;
#[allow(dead_code)]
pub const RED_700: u32 = 0xc10007;
#[allow(dead_code)]
pub const RED_900: u32 = 0x82181a;
#[allow(dead_code)]
pub const RED_950: u32 = 0x460809;

pub fn alpha(color: Rgba, a: f32) -> Rgba {
    Rgba { a, ..color }
}

// Type scale from the design: label-sm 12, body-sm 14, body-md 16,
// title-lg 20, headline-sm 24, headline-md 28, headline-lg 32, display-lg 48.
pub const TEXT_XS: f32 = 12.0; // label-sm
pub const TEXT_SM: f32 = 14.0; // body-sm
#[allow(dead_code)]
pub const TEXT_BASE: f32 = 16.0; // body-md
pub const TEXT_LG: f32 = 20.0; // title-lg
#[allow(dead_code)]
pub const TITLE_LG: f32 = 20.0;
#[allow(dead_code)]
pub const HEADLINE_SM: f32 = 24.0;
#[allow(dead_code)]
pub const HEADLINE_MD: f32 = 28.0;
#[allow(dead_code)]
pub const HEADLINE_LG: f32 = 32.0;
#[allow(dead_code)]
pub const DISPLAY_LG: f32 = 48.0;

pub const LH_XS: Pixels = px(18.0); // label-sm 12 × 1.5
pub const LH_SM: Pixels = px(21.0); // body-sm 14 × 1.5
pub const LH_LG: Pixels = px(26.0); // title-lg 20 × 1.3
#[allow(dead_code)]
pub const LH_HEADLINE_SM: Pixels = px(31.0); // headline-sm 24 × 1.3
#[allow(dead_code)]
pub const LH_HEADLINE_MD: Pixels = px(35.0); // headline-md 28 × 1.25
#[allow(dead_code)]
pub const LH_HEADLINE_LG: Pixels = px(40.0); // headline-lg 32 × 1.25
#[allow(dead_code)]
pub const LH_DISPLAY_LG: Pixels = px(58.0); // display-lg 48 × 1.2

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

static LINK_UNDERLINES: AtomicBool = AtomicBool::new(false);
static DIFF_MARKERS: AtomicBool = AtomicBool::new(true);

/// Install the display choices that every view reads while painting.
///
/// High contrast is not here: it changes the palette itself, so
/// [`Theme::with_high_contrast`] applies it when the theme is built.
pub fn set_display_preferences(link_underlines: bool, diff_markers: bool) {
    LINK_UNDERLINES.store(link_underlines, Ordering::Relaxed);
    DIFF_MARKERS.store(diff_markers, Ordering::Relaxed);
}

/// Whether link-like text is always underlined instead of only on hover.
pub fn link_underlines() -> bool {
    LINK_UNDERLINES.load(Ordering::Relaxed)
}

/// Whether diff rows paint their `+` / `-` gutter marker.
pub fn diff_markers() -> bool {
    DIFF_MARKERS.load(Ordering::Relaxed)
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
/// The new design draws a 48 px header; this stays at 40 until the window's
/// traffic-light position (set in `main.rs`) and the sidebar rail header move
/// together.
pub const HEADER_HEIGHT: Pixels = px(40.0);
/// Design target for the header (h-12) and the tiles' corner radius (rounded-xl).
#[allow(dead_code)]
pub const DESIGN_HEADER_HEIGHT: Pixels = px(48.0);

#[allow(dead_code)]
pub const W_REGULAR: FontWeight = FontWeight(400.0);
pub const W_MEDIUM: FontWeight = FontWeight(500.0);
pub const W_SEMIBOLD: FontWeight = FontWeight(600.0);
#[allow(dead_code)]
pub const W_BOLD: FontWeight = FontWeight(700.0);

/// Content colour that sits on a saturated fill (accent, checkbox, knob,
/// avatar palette): white in light mode, near-black primary in dark mode so
/// the dark theme's lighter pastel fills keep their glyph readable.
#[allow(dead_code)]
pub fn on_color(theme: &Theme) -> Rgba {
    if theme.is_dark {
        rgb(DESIGN_PRIMARY)
    } else {
        rgb(DESIGN_ON_PRIMARY)
    }
}

/// Colours for the repository tiles dashboard, lifted verbatim from the
/// desktop design (`Design.html`): near-black accents, cool grey surfaces and
/// the blue/emerald/amber status pairings it uses. Dark mode keeps the same
/// roles on the app's inverse surface ladder.
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub struct TilesTokens {
    pub bg: Rgba,
    pub border: Rgba,
    pub border_hover: Rgba,
    pub border_subtle: Rgba,
    pub strip_border: Rgba,
    pub control_border: Rgba,
    pub surface_muted: Rgba,
    pub icon_bg: Rgba,
    pub text: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub hover: Rgba,
    pub outlined_hover: Rgba,
    pub segment_hover: Rgba,
    pub primary: Rgba,
    pub primary_hover: Rgba,
    pub on_primary: Rgba,
    pub active_count: Rgba,
    pub modified_bg: Rgba,
    pub modified_text: Rgba,
    pub clean_bg: Rgba,
    pub clean_text: Rgba,
    pub add_text: Rgba,
    pub del_text: Rgba,
    pub amber: Rgba,
    pub chip_bg: Rgba,
    pub chip_text: Rgba,
    pub card_shadow: Rgba,
}

/// A foreground/background pair for a status pill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusPair {
    pub fg: Rgba,
    pub bg: Rgba,
}

/// RepoGlance Overview v2 foundation tokens, lifted verbatim from the mockup's
/// CSS custom properties, status palettes, CI colours and chrome constants.
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub struct RepoglanceTokens {
    pub desk: Rgba,
    pub win: Rgba,
    pub tool: Rgba,
    pub tile: Rgba,
    pub text: Rgba,
    pub text2: Rgba,
    pub muted: Rgba,
    pub line: Rgba,
    pub sel: Rgba,
    pub hover: Rgba,
    pub field: Rgba,
    pub accent: Rgba,
    pub ok: StatusPair,
    pub behind: StatusPair,
    pub ahead: StatusPair,
    pub diverged: StatusPair,
    pub dirty: StatusPair,
    pub merged: StatusPair,
    pub review: StatusPair,
    pub clean: StatusPair,
    pub ci_pass: Rgba,
    pub ci_fail: Rgba,
    pub ci_run: Rgba,
    pub ci_none: Rgba,
    pub traffic_red: Rgba,
    pub traffic_yellow: Rgba,
    pub traffic_green: Rgba,
    pub toast_bg: Rgba,
    pub toast_fg: Rgba,
    pub shadow: Rgba,
    pub window_ring: Rgba,
    pub tile_hover_shadow: Rgba,
    pub drawer_shadow: Rgba,
    pub scrim: Rgba,
    pub on_accent: Rgba,
    pub live: Rgba,

    // Workbench palette from the UI/contrast review: a crisp cool-slate
    // elevation ladder where the diff canvas is the brightest surface, the
    // sidebar steps down to frame it and the borders stay visible.
    pub toolbar: Rgba,
    pub canvas: Rgba,
    pub sidebar: Rgba,
    pub composer: Rgba,
    pub input: Rgba,
    pub surface_subtle: Rgba,
    pub row_hover: Rgba,
    pub row_selected: Rgba,
    pub border_subtle: Rgba,
    pub border_default: Rgba,
    pub border_hover: Rgba,
    pub border_control: Rgba,
    pub border_focus: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub text_placeholder: Rgba,
    pub text_accent: Rgba,
    pub accent_primary: Rgba,
    pub accent_hover: Rgba,
    pub tab_active_bg: Rgba,
    pub tab_active_fg: Rgba,
    pub tab_active_badge: Rgba,
    pub tab_active_badge_fg: Rgba,
    pub chip_text: Rgba,
    pub diff_add_fg: Rgba,
    pub diff_add_bg: Rgba,
    pub diff_del_fg: Rgba,
    pub diff_del_bg: Rgba,
    pub syntax_keyword: Rgba,
    pub syntax_string: Rgba,
    pub syntax_number: Rgba,
    pub syntax_comment: Rgba,
    pub syntax_type: Rgba,
    pub status_mod_fg: Rgba,
    pub status_mod_bg: Rgba,
    pub status_add_fg: Rgba,
    pub status_add_bg: Rgba,
    pub status_del_fg: Rgba,
    pub status_del_bg: Rgba,
}

impl RepoglanceTokens {
    pub fn light() -> Self {
        let pair = |fg: u32, bg: u32| StatusPair {
            fg: rgb(fg),
            bg: rgb(bg),
        };
        let ci_pass = rgb(0x1a6b2c);
        Self {
            desk: rgb(0xd9dbe1),
            win: rgb(0xf5f5f7),
            tool: rgb(0xfbfbfc),
            tile: rgb(0xffffff),
            text: rgb(0x1d1d1f),
            text2: rgb(0x4a4a50),
            muted: rgb(0x63636a),
            line: alpha(rgb(0x000000), 0.09),
            sel: alpha(rgb(0x000000), 0.08),
            hover: alpha(rgb(0x000000), 0.05),
            field: alpha(rgb(0x000000), 0.06),
            accent: rgb(0x0a58c4),
            ok: pair(0x1a6b2c, 0xe4f5e7),
            behind: pair(0x0a58c4, 0xe6f0ff),
            ahead: pair(0x0b6558, 0xe1f4f0),
            diverged: pair(0xb3261e, 0xfdeae8),
            dirty: pair(0x9a4400, 0xfff0dc),
            merged: pair(0x6a3fc0, 0xf0eaff),
            review: pair(0x8a5a00, 0xfff4d6),
            clean: pair(0x5a5a60, 0xf1f1f4),
            ci_pass,
            ci_fail: rgb(0xb3261e),
            ci_run: rgb(0x8a5a00),
            ci_none: rgb(0x6a6a70),
            traffic_red: rgb(0xff5f57),
            traffic_yellow: rgb(0xfebc2e),
            traffic_green: rgb(0x28c840),
            toast_bg: rgb(0x2a2a2d),
            toast_fg: rgb(0xf5f5f7),
            shadow: alpha(rgb(0x000000), 0.25),
            window_ring: alpha(rgb(0x000000), 0.3),
            tile_hover_shadow: alpha(rgb(0x000000), 0.14),
            drawer_shadow: alpha(rgb(0x000000), 0.18),
            scrim: alpha(rgb(0x000000), 0.18),
            on_accent: rgb(0xffffff),
            live: ci_pass,

            toolbar: rgb(0xffffff),
            canvas: rgb(0xffffff),
            sidebar: rgb(0xf1f5f9),
            composer: rgb(0xf8fafc),
            input: rgb(0xffffff),
            surface_subtle: rgb(0xe2e8f0),
            row_hover: alpha(rgb(0xe2e8f0), 0.65),
            row_selected: rgb(0xdbeafe),
            border_subtle: rgb(0xe2e8f0),
            border_default: rgb(0xcbd5e1),
            border_hover: rgb(0x94a3b8),
            border_control: rgb(0x7a899e),
            border_focus: rgb(0x2563eb),
            text_primary: rgb(0x0f172a),
            text_secondary: rgb(0x475569),
            text_muted: rgb(0x526071),
            text_placeholder: rgb(0x64748b),
            text_accent: rgb(0x1d4ed8),
            accent_primary: rgb(0x2563eb),
            accent_hover: rgb(0x1d4ed8),
            tab_active_bg: rgb(0x1e293b),
            tab_active_fg: rgb(0xffffff),
            tab_active_badge: rgb(0x334155),
            tab_active_badge_fg: rgb(0xf1f5f9),
            chip_text: rgb(0x334155),
            diff_add_fg: rgb(0x15803d),
            diff_add_bg: rgb(0xdcfce7),
            diff_del_fg: rgb(0xb91c1c),
            diff_del_bg: rgb(0xfee2e2),
            syntax_keyword: rgb(0x6d28d9),
            syntax_string: rgb(0x0f766e),
            syntax_number: rgb(0xb45309),
            syntax_comment: rgb(0x526071),
            syntax_type: rgb(0x1d4ed8),
            status_mod_fg: rgb(0x92400e),
            status_mod_bg: rgb(0xfef3c7),
            status_add_fg: rgb(0x166534),
            status_add_bg: rgb(0xdcfce7),
            status_del_fg: rgb(0x991b1b),
            status_del_bg: rgb(0xfee2e2),
        }
    }

    pub fn dark() -> Self {
        let pair = |fg: u32, bg: u32| StatusPair {
            fg: rgb(fg),
            bg: rgb(bg),
        };
        let ci_pass = rgb(0x7be08f);
        Self {
            desk: rgb(0x0b0b0c),
            win: rgb(0x1c1c1e),
            tool: rgb(0x2a2a2c),
            tile: rgb(0x2c2c2e),
            text: rgb(0xf5f5f7),
            text2: rgb(0xd1d1d6),
            muted: rgb(0xa1a1a6),
            line: alpha(rgb(0xffffff), 0.1),
            sel: alpha(rgb(0xffffff), 0.14),
            hover: alpha(rgb(0xffffff), 0.07),
            field: alpha(rgb(0xffffff), 0.09),
            accent: rgb(0x4f93ff),
            ok: pair(0x7be08f, 0x17301c),
            behind: pair(0x8dbcff, 0x1a2a44),
            ahead: pair(0x62d6c1, 0x12332e),
            diverged: pair(0xff9a90, 0x3e201e),
            dirty: pair(0xffb866, 0x3a2812),
            merged: pair(0xbda4ff, 0x2a2146),
            review: pair(0xffc766, 0x3a2f12),
            clean: pair(0xb8b8be, 0x363639),
            ci_pass,
            ci_fail: rgb(0xff9a90),
            ci_run: rgb(0xffc766),
            ci_none: rgb(0x8e8e93),
            traffic_red: rgb(0xff5f57),
            traffic_yellow: rgb(0xfebc2e),
            traffic_green: rgb(0x28c840),
            toast_bg: rgb(0x2a2a2d),
            toast_fg: rgb(0xf5f5f7),
            shadow: alpha(rgb(0x000000), 0.6),
            window_ring: alpha(rgb(0xffffff), 0.12),
            tile_hover_shadow: alpha(rgb(0x000000), 0.14),
            drawer_shadow: alpha(rgb(0x000000), 0.18),
            scrim: alpha(rgb(0x000000), 0.18),
            on_accent: rgb(0x101012),
            live: ci_pass,

            toolbar: rgb(0x2a2a2c),
            canvas: rgb(0x1c1c1e),
            sidebar: rgb(0x232325),
            composer: rgb(0x232325),
            input: rgb(0x2c2c2e),
            surface_subtle: rgb(0x2c2c2e),
            row_hover: alpha(rgb(0xffffff), 0.07),
            row_selected: rgb(0x1e3a5f),
            border_subtle: alpha(rgb(0xffffff), 0.12),
            border_default: alpha(rgb(0xffffff), 0.18),
            border_hover: alpha(rgb(0xffffff), 0.28),
            border_control: alpha(rgb(0xffffff), 0.35),
            border_focus: rgb(0x4f93ff),
            text_primary: rgb(0xf5f5f7),
            text_secondary: rgb(0xd1d1d6),
            text_muted: rgb(0xa1a1a6),
            text_placeholder: rgb(0xa1a1a6),
            text_accent: rgb(0x8ab4ff),
            accent_primary: rgb(0x4f93ff),
            accent_hover: rgb(0x8ab4ff),
            tab_active_bg: rgb(0x3a3a3c),
            tab_active_fg: rgb(0xf5f5f7),
            tab_active_badge: rgb(0x52525b),
            tab_active_badge_fg: rgb(0xf5f5f7),
            chip_text: rgb(0xd1d1d6),
            diff_add_fg: rgb(0x7be08f),
            diff_add_bg: rgb(0x17301c),
            diff_del_fg: rgb(0xff9a90),
            diff_del_bg: rgb(0x3e201e),
            syntax_keyword: rgb(0xc7a8ff),
            syntax_string: rgb(0xa5d6a7),
            syntax_number: rgb(0xf0b67f),
            syntax_comment: rgb(0x9aa0a6),
            syntax_type: rgb(0x8ab4ff),
            status_mod_fg: rgb(0xffc766),
            status_mod_bg: rgb(0x3a2f12),
            status_add_fg: rgb(0x7be08f),
            status_add_bg: rgb(0x17301c),
            status_del_fg: rgb(0xff9a90),
            status_del_bg: rgb(0x3e201e),
        }
    }

    /// A stronger-edge palette for the High contrast switch: borders and
    /// secondary text move up the ladder while surfaces keep their identity,
    /// so layout and status hues still read the same.
    pub fn high_contrast(mut self, dark: bool) -> Self {
        if !dark {
            self.line = alpha(rgb(0x000000), 0.28);
            self.sel = alpha(rgb(0x000000), 0.16);
            self.hover = alpha(rgb(0x000000), 0.10);
            self.muted = rgb(0x3c3c42);
            self.text2 = rgb(0x26262a);
            self.border_subtle = rgb(0xb8c2cf);
            self.border_default = rgb(0x8fa0b3);
            self.border_hover = rgb(0x64748b);
            self.border_control = rgb(0x4b5a6e);
            self.text_muted = rgb(0x3b4757);
            self.text_secondary = rgb(0x334155);
            self.text_placeholder = rgb(0x475569);
        } else {
            self.line = alpha(rgb(0xffffff), 0.30);
            self.sel = alpha(rgb(0xffffff), 0.20);
            self.hover = alpha(rgb(0xffffff), 0.12);
            self.muted = rgb(0xc7c7cc);
            self.text2 = rgb(0xebebef);
            self.border_subtle = alpha(rgb(0xffffff), 0.30);
            self.border_default = alpha(rgb(0xffffff), 0.40);
            self.border_hover = alpha(rgb(0xffffff), 0.52);
            self.border_control = alpha(rgb(0xffffff), 0.62);
            self.text_muted = rgb(0xc7c7cc);
            self.text_secondary = rgb(0xebebef);
            self.text_placeholder = rgb(0xc7c7cc);
        }
        self
    }
}

/// Semantic colour roles resolved per appearance. Each one is the light-mode
/// class from the React source paired with its `dark:` counterpart.
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub struct Theme {
    pub is_dark: bool,

    /// Repository tiles dashboard palette.
    #[allow(dead_code)]
    pub tiles: TilesTokens,

    /// RepoGlance Overview v2 foundation tokens.
    #[allow(dead_code)]
    pub repoglance: RepoglanceTokens,

    // Surfaces / text
    pub bg_app: Rgba,        // bg-slate-50            / dark:bg-slate-950
    pub text_app: Rgba,      // text-slate-900         / dark:text-slate-100
    pub panel: Rgba,         // bg-white               / dark:bg-slate-900
    pub header_bg: Rgba,     // bg-white/95            / dark:bg-slate-900/95
    pub divider: Rgba,       // border-slate-200       / dark:border-slate-800
    pub border_strong: Rgba, // border-slate-300       / dark:border-slate-700

    // Sidebar navigation
    pub nav_active_bg: Rgba, // bg-slate-100        / dark:bg-slate-800
    #[allow(dead_code)]
    pub nav_active_text: Rgba, // text-slate-900      / dark:text-slate-100
    pub nav_idle_text: Rgba, // text-slate-550      / dark:text-slate-400
    pub nav_hover_bg: Rgba,  // hover:bg-slate-50   / dark:hover:bg-slate-800/50
    #[allow(dead_code)]
    pub nav_hover_text: Rgba, // hover:text-slate-900 / dark:hover:text-slate-100
    pub icon_idle: Rgba,     // text-slate-400      / dark:text-slate-500
    pub label_muted: Rgba,   // text-slate-550      / dark:text-slate-300
    pub subtle_bg: Rgba,     // bg-slate-50         / dark:bg-slate-800/70

    // Accent
    pub accent: Rgba,      // text-blue-600 / blue-400
    pub accent_text: Rgba, // text-blue-700 / blue-400
    pub accent_soft: Rgba, // bg-blue-50/60 / bg-blue-950/30

    // Buttons
    pub primary_bg: Rgba,       // bg-slate-900   / dark:bg-blue-600
    pub primary_bg_hover: Rgba, // bg-slate-800   / dark:bg-blue-500
    pub primary_text: Rgba,     // text-white
    #[allow(dead_code)]
    pub secondary_bg: Rgba, // bg-white       / dark:bg-slate-800
    #[allow(dead_code)]
    pub secondary_bg_hover: Rgba, // bg-slate-50    / dark:bg-slate-700
    #[allow(dead_code)]
    pub secondary_border: Rgba, // border-slate-200 / dark:border-slate-700
    pub secondary_text: Rgba,   // text-slate-700 / dark:text-slate-200
    /// Face and label of a button that cannot run. Disabled controls are exempt
    /// from WCAG 1.4.3, but a disabled button still shows its word, so the pair
    /// is measured: it clears AA in both appearances and reads as unavailable
    /// rather than merely faded.
    #[allow(dead_code)]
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
    #[allow(dead_code)]
    pub field_bg: Rgba, // bg-slate-50    / dark:bg-slate-950
    #[allow(dead_code)]
    pub field_border: Rgba, // border-slate-200 / dark:border-slate-700
    #[allow(dead_code)]
    pub field_text: Rgba, // text-slate-900 / dark:text-slate-100
    #[allow(dead_code)]
    pub placeholder: Rgba, // placeholder:text-slate-400

    // Diff block: background, gutter, and the three line kinds.
    pub diff_bg: Rgba,
    pub diff_meta: Rgba,
    pub diff_add: Rgba,
    pub diff_del: Rgba,
    pub diff_hunk: Rgba,

    // Overlays
    #[allow(dead_code)]
    pub overlay: Rgba, // bg-slate-950/35 … /40
    pub error_bg: Rgba,     // bg-red-50 / dark:bg-red-950/40
    pub error_border: Rgba, // border-red-200 / dark:border-red-900
    pub error_text: Rgba,   // text-red-700 / dark:text-red-400
    #[allow(dead_code)]
    pub selection_handle: Rgba,
    /// Visible keyboard-focus ring. Non-text UI needs 3:1; this pair is well
    /// above that in both appearances.
    pub focus_ring: Rgba,
}

impl Theme {
    pub fn light() -> Self {
        Self {
            is_dark: false,
            tiles: TilesTokens {
                bg: rgb(0xf6f7f9),
                border: rgb(0xe3e6ec),
                border_hover: rgb(0xb4bcc9),
                border_subtle: rgb(0xeceef2),
                strip_border: rgb(0xe8ebf0),
                control_border: rgb(0xd5d9e0),
                surface_muted: rgb(0xf6f7f9),
                icon_bg: rgb(0xeef1f5),
                text: rgb(0x141820),
                text_secondary: rgb(0x3a4252),
                text_muted: rgb(0x5b6472),
                hover: rgb(0xeceef2),
                outlined_hover: rgb(0xf1f3f6),
                segment_hover: rgb(0xeef0f4),
                primary: rgb(0x141820),
                primary_hover: rgb(0x2a303b),
                on_primary: rgb(0xffffff),
                active_count: rgb(0xcfd4dc),
                modified_bg: rgb(0xe3eef9),
                modified_text: rgb(0x14527f),
                clean_bg: rgb(0xe4f3ea),
                clean_text: rgb(0x17603a),
                add_text: rgb(0x17603a),
                del_text: rgb(0xb42318),
                amber: rgb(0x8a4b00),
                chip_bg: rgb(0xf1f3f6),
                chip_text: rgb(0x3a4252),
                card_shadow: alpha(rgb(0x101828), 0.06),
            },
            repoglance: RepoglanceTokens::light(),
            bg_app: rgb(DESIGN_SURFACE_DIM),
            text_app: rgb(DESIGN_ON_SURFACE),
            panel: rgb(DESIGN_SURFACE),
            header_bg: alpha(rgb(DESIGN_SURFACE), 0.95),
            divider: rgb(DESIGN_BORDER),
            border_strong: rgb(DESIGN_SLATE_300),

            nav_active_bg: rgb(DESIGN_SURFACE_CONTAINER),
            nav_active_text: rgb(DESIGN_PRIMARY),
            nav_idle_text: rgb(DESIGN_ON_SURFACE_VARIANT),
            nav_hover_bg: rgb(DESIGN_SURFACE_DIM),
            nav_hover_text: rgb(DESIGN_ON_SURFACE),
            icon_idle: rgb(DESIGN_SLATE_500),
            label_muted: rgb(DESIGN_ON_SURFACE_VARIANT),
            subtle_bg: rgb(DESIGN_SURFACE_DIM),

            accent: rgb(DESIGN_SECONDARY),
            accent_text: rgb(DESIGN_SECONDARY),
            accent_soft: alpha(rgb(DESIGN_SECONDARY), 0.10),

            primary_bg: rgb(DESIGN_PRIMARY),
            primary_bg_hover: rgb(DESIGN_PRIMARY_HOVER),
            primary_text: rgb(DESIGN_ON_PRIMARY),
            secondary_bg: rgb(DESIGN_SURFACE),
            secondary_bg_hover: rgb(DESIGN_SURFACE_CONTAINER),
            secondary_border: rgb(DESIGN_BORDER),
            secondary_text: rgb(DESIGN_ON_SURFACE),
            disabled_bg: rgb(DESIGN_SURFACE_CONTAINER),
            disabled_text: rgb(DESIGN_MUTED_TEXT),

            table_head_bg: alpha(rgb(DESIGN_SURFACE_DIM), 0.7),
            group_head_bg: alpha(rgb(DESIGN_SURFACE_DIM), 0.9),
            row_hover_bg: rgb(DESIGN_SURFACE_DIM),
            row_border: rgb(DESIGN_BORDER),
            text_soft: rgb(DESIGN_ON_SURFACE),
            text_body: rgb(DESIGN_ON_SURFACE_VARIANT),
            text_meta: rgb(DESIGN_MUTED_TEXT),
            text_dim: rgb(DESIGN_TEXT_MUTED),

            status_amber: rgb(DESIGN_WARNING),
            status_red: rgb(DESIGN_ERROR_TEXT),
            status_blue: rgb(DESIGN_SECONDARY),
            status_green: rgb(DESIGN_SUCCESS_TEXT),
            add_text: rgb(DESIGN_SUCCESS_TEXT),
            del_text: rgb(DESIGN_RED_TEXT),

            field_bg: rgb(DESIGN_SURFACE_DIM),
            field_border: rgb(DESIGN_BORDER),
            field_text: rgb(DESIGN_ON_SURFACE),
            placeholder: rgb(DESIGN_ON_SURFACE_VARIANT),

            // The diff block follows the appearance: a near-white sheet with
            // dark-red/green text in light mode, the inverse in dark mode.
            diff_bg: rgb(DESIGN_SURFACE_DIM),
            diff_meta: rgb(DESIGN_ON_SURFACE_VARIANT),
            diff_add: rgb(DESIGN_SUCCESS_TEXT),
            diff_del: rgb(DESIGN_RED_TEXT),
            diff_hunk: rgb(DESIGN_SECONDARY),

            overlay: alpha(rgb(DESIGN_PRIMARY), 0.25),
            error_bg: alpha(rgb(DESIGN_ERROR), 0.10),
            error_border: alpha(rgb(DESIGN_ERROR), 0.30),
            error_text: rgb(DESIGN_ERROR_TEXT),
            selection_handle: rgb(DESIGN_PRIMARY),
            focus_ring: rgb(DESIGN_PRIMARY),
        }
    }

    pub fn dark() -> Self {
        Self {
            is_dark: true,
            tiles: TilesTokens {
                bg: rgb(0x09090b),
                border: rgb(0x27272a),
                border_hover: rgb(0x52525b),
                border_subtle: rgb(0x27272a),
                strip_border: rgb(0x27272a),
                control_border: rgb(0x3f3f46),
                surface_muted: rgb(0x18181b),
                icon_bg: rgb(0x1c1c1f),
                text: rgb(0xfafafa),
                text_secondary: rgb(0xd4d4d8),
                text_muted: rgb(0xa1a1aa),
                hover: rgb(0x27272a),
                outlined_hover: rgb(0x27272a),
                segment_hover: rgb(0x27272a),
                primary: rgb(0x27272a),
                primary_hover: rgb(0x3f3f46),
                on_primary: rgb(0xffffff),
                active_count: rgb(0xa1a1aa),
                modified_bg: alpha(rgb(0x38bdf8), 0.14),
                modified_text: rgb(0x7dd3fc),
                clean_bg: alpha(rgb(0x34d399), 0.14),
                clean_text: rgb(0x6ee7b7),
                add_text: rgb(0x6ee7b7),
                del_text: rgb(0xfca5a5),
                amber: rgb(0xfbbf24),
                chip_bg: rgb(0x27272a),
                chip_text: rgb(0xd4d4d8),
                card_shadow: alpha(rgb(0x000000), 0.35),
            },
            repoglance: RepoglanceTokens::dark(),
            bg_app: rgb(0x09090b),
            text_app: rgb(0xfafafa),
            panel: rgb(0x111114),
            header_bg: alpha(rgb(0x111114), 0.95),
            divider: rgb(0x27272a),
            border_strong: rgb(0x3f3f46),

            nav_active_bg: rgb(0x1c1c1f),
            nav_active_text: rgb(0xfafafa),
            nav_idle_text: rgb(DESIGN_ZINC_400),
            nav_hover_bg: alpha(rgb(0x27272a), 0.6),
            nav_hover_text: rgb(0xfafafa),
            icon_idle: rgb(0x71717a),
            label_muted: rgb(DESIGN_ZINC_400),
            subtle_bg: alpha(rgb(0x27272a), 0.7),

            accent: rgb(DESIGN_SKY_400),
            accent_text: rgb(DESIGN_SKY_400),
            accent_soft: alpha(rgb(DESIGN_SKY_400), 0.12),

            // White text stays on-white in dark mode so shared "on primary"
            // consumers (icons, spinner, labels) need no appearance swap; the
            // dark primary fill is the most elevated neutral in the palette.
            primary_bg: rgb(0x27272a),
            primary_bg_hover: rgb(0x3f3f46),
            primary_text: rgb(DESIGN_ON_PRIMARY),
            secondary_bg: rgb(0x18181b),
            secondary_bg_hover: rgb(0x27272a),
            secondary_border: rgb(0x3f3f46),
            secondary_text: rgb(0xe4e4e7),
            disabled_bg: rgb(0x1c1c1f),
            disabled_text: rgb(0x8a8a93),

            table_head_bg: alpha(rgb(0x18181b), 0.6),
            group_head_bg: alpha(rgb(0x1c1c1f), 0.6),
            row_hover_bg: alpha(rgb(0x27272a), 0.5),
            row_border: rgb(0x27272a),
            text_soft: rgb(0xf4f4f5),
            text_body: rgb(0xd4d4d8),
            text_meta: rgb(DESIGN_ZINC_400),
            text_dim: rgb(0x52525b),

            status_amber: rgb(0xfbbf24),
            status_red: rgb(0xf87171),
            status_blue: rgb(DESIGN_SKY_400),
            status_green: rgb(0x34d399),
            add_text: rgb(0x34d399),
            del_text: rgb(0xf87171),

            field_bg: rgb(0x18181b),
            field_border: rgb(0x3f3f46),
            field_text: rgb(0xfafafa),
            placeholder: rgb(DESIGN_ZINC_400),

            diff_bg: rgb(0x0d0d0f),
            diff_meta: rgb(DESIGN_ZINC_400),
            diff_add: rgb(0x34d399),
            diff_del: rgb(0xf87171),
            diff_hunk: rgb(DESIGN_SKY_400),

            overlay: alpha(rgb(0x000000), 0.6),
            error_bg: alpha(rgb(DESIGN_ERROR), 0.12),
            error_border: alpha(rgb(DESIGN_ERROR), 0.35),
            error_text: rgb(0xfca5a5),
            selection_handle: rgb(DESIGN_SKY_400),
            focus_ring: rgb(DESIGN_SKY_400),
        }
    }

    /// Apply the High contrast preference to this palette.
    ///
    /// Only edges and secondary text are strengthened; surfaces, accents and
    /// status pairs keep their meaning, so every view keeps its hierarchy and
    /// only gains separation.
    pub fn with_high_contrast(mut self) -> Self {
        self.repoglance = self.repoglance.high_contrast(self.is_dark);
        if self.is_dark {
            self.divider = alpha(rgb(0xffffff), 0.30);
            self.border_strong = alpha(rgb(0xffffff), 0.45);
            self.row_border = alpha(rgb(0xffffff), 0.28);
            self.field_border = alpha(rgb(0xffffff), 0.40);
            self.secondary_border = alpha(rgb(0xffffff), 0.40);
            self.text_meta = rgb(0xd4d4d8);
            self.text_body = rgb(0xf4f4f5);
            self.placeholder = rgb(0xd4d4d8);
            self.label_muted = rgb(0xe4e4e7);
            self.icon_idle = rgb(0xa1a1aa);
            self.diff_meta = rgb(0xd4d4d8);
        } else {
            self.divider = rgb(0x94a3b8);
            self.border_strong = rgb(0x64748b);
            self.row_border = rgb(0xcbd5e1);
            self.field_border = rgb(0x94a3b8);
            self.secondary_border = rgb(0x94a3b8);
            self.text_meta = rgb(0x3b4757);
            self.text_body = rgb(0x334155);
            self.placeholder = rgb(0x475569);
            self.label_muted = rgb(0x334155);
            self.icon_idle = rgb(0x475569);
            self.diff_meta = rgb(0x334155);
        }
        self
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
    fn status_pill_text_clears_aa_on_its_own_tint() {
        for (appearance, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
            for (name, color) in [
                ("amber", theme.status_amber),
                ("blue", theme.status_blue),
                ("green", theme.status_green),
                ("red", theme.status_red),
            ] {
                let tint = over(alpha(color, 0.10), theme.panel);
                assert_text_contrast(
                    &format!("{appearance} {name} on its 10% pill tint"),
                    color,
                    tint,
                );
            }
        }
    }

    #[test]
    fn placeholder_text_meets_wcag_aa_on_the_field_background() {
        for (appearance, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
            assert_text_contrast(
                &format!("{appearance} placeholder on field background"),
                theme.placeholder,
                theme.field_bg,
            );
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
    fn high_contrast_strengthens_edges_without_losing_aa() {
        for (appearance, base) in [("light", Theme::light()), ("dark", Theme::dark())] {
            let strong = base.with_high_contrast();
            assert!(
                contrast(strong.text_meta, strong.panel) >= contrast(base.text_meta, base.panel),
                "{appearance} high contrast must not weaken secondary text"
            );
            assert_text_contrast(
                &format!("{appearance} high-contrast text_meta on panel"),
                strong.text_meta,
                strong.panel,
            );
            assert_text_contrast(
                &format!("{appearance} high-contrast repoglance muted on win"),
                strong.repoglance.muted,
                strong.repoglance.win,
            );
            let edge = |theme: Theme| contrast(theme.divider, theme.panel);
            assert!(
                edge(strong) >= edge(base),
                "{appearance} high contrast must strengthen dividers"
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

    #[test]
    fn light_palette_maps_the_design_tokens() {
        let theme = Theme::light();
        assert_eq!(theme.primary_bg, rgb(DESIGN_PRIMARY));
        assert_eq!(theme.primary_bg_hover, rgb(DESIGN_PRIMARY_HOVER));
        assert_eq!(theme.primary_text, rgb(DESIGN_ON_PRIMARY));
        assert_eq!(theme.accent, rgb(DESIGN_SECONDARY));
        assert_eq!(theme.panel, rgb(DESIGN_SURFACE));
        assert_eq!(theme.bg_app, rgb(DESIGN_SURFACE_DIM));
        assert_eq!(theme.nav_active_bg, rgb(DESIGN_SURFACE_CONTAINER));
        assert_eq!(theme.text_app, rgb(DESIGN_ON_SURFACE));
        assert_eq!(theme.text_body, rgb(DESIGN_ON_SURFACE_VARIANT));
        assert_eq!(theme.divider, rgb(DESIGN_BORDER));
        assert_eq!(theme.secondary_border, rgb(DESIGN_BORDER));
        assert_eq!(theme.focus_ring, rgb(DESIGN_PRIMARY));
    }

    #[test]
    fn dark_palette_inverts_the_surface_ladder() {
        let light = Theme::light();
        let dark = Theme::dark();
        assert!(dark.is_dark);
        assert!(
            luminance(dark.bg_app) < luminance(dark.panel),
            "dark panel should sit above the app background"
        );
        assert!(
            luminance(light.panel) > luminance(light.bg_app),
            "light panel should sit above the app background"
        );
        assert_eq!(dark.accent, rgb(DESIGN_SKY_400));
        assert_eq!(dark.focus_ring, rgb(DESIGN_SKY_400));
        assert_eq!(on_color(&light), rgb(DESIGN_ON_PRIMARY));
        assert_eq!(on_color(&dark), rgb(DESIGN_PRIMARY));
    }

    #[test]
    fn repoglance_tokens_match_the_v2_mockup() {
        let light = Theme::light().repoglance;
        assert_eq!(light.desk, rgb(0xd9dbe1));
        assert_eq!(light.win, rgb(0xf5f5f7));
        assert_eq!(light.accent, rgb(0x0a58c4));
        assert_eq!(light.line, alpha(rgb(0x000000), 0.09));
        assert_eq!(light.sel, alpha(rgb(0x000000), 0.08));
        assert_eq!(
            light.ok,
            StatusPair {
                fg: rgb(0x1a6b2c),
                bg: rgb(0xe4f5e7)
            }
        );
        assert_eq!(
            light.behind,
            StatusPair {
                fg: rgb(0x0a58c4),
                bg: rgb(0xe6f0ff)
            }
        );
        assert_eq!(light.ci_pass, rgb(0x1a6b2c));
        assert_eq!(light.ci_fail, rgb(0xb3261e));
        assert_eq!(light.live, light.ci_pass);
        assert_eq!(light.on_accent, rgb(0xffffff));

        let dark = Theme::dark().repoglance;
        assert_eq!(dark.desk, rgb(0x0b0b0c));
        assert_eq!(dark.win, rgb(0x1c1c1e));
        assert_eq!(dark.accent, rgb(0x4f93ff));
        assert_eq!(dark.line, alpha(rgb(0xffffff), 0.1));
        assert_eq!(dark.sel, alpha(rgb(0xffffff), 0.14));
        assert_eq!(
            dark.diverged,
            StatusPair {
                fg: rgb(0xff9a90),
                bg: rgb(0x3e201e)
            }
        );
        assert_eq!(
            dark.review,
            StatusPair {
                fg: rgb(0xffc766),
                bg: rgb(0x3a2f12)
            }
        );
        assert_eq!(dark.ci_none, rgb(0x8e8e93));
        assert_eq!(dark.on_accent, rgb(0x101012));
        assert_eq!(dark.window_ring, alpha(rgb(0xffffff), 0.12));
        assert_eq!(light.traffic_red, rgb(0xff5f57));
        assert_eq!(light.traffic_yellow, rgb(0xfebc2e));
        assert_eq!(light.traffic_green, rgb(0x28c840));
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
        assert!((f32::from(interface_line) - 23.625).abs() < 0.01);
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
