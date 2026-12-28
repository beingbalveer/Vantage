//! Vantage v2 preferences.
//!
//! These live in `state.json` under `extra["vantage"]["settings"]`. The old
//! v1 `Settings` object at the top level is deliberately left alone: it still
//! contains terminal, viewer and commit settings that v2 does not expose.

use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};
use vantage_core::git::refs::{DirtyAction, PullStrategy};
use vantage_core::persist::PersistedState;
use vantage_core::state::{validate_branch_name, Theme as LegacyTheme, WindowBounds};

use crate::model::{DiffContext, DiffView, NavSection};

const SETTINGS_VERSION: u32 = 4;
const DEFAULT_AUTO_FETCH_MINUTES: u32 = 5;
const EXTRA_KEY: &str = "vantage";
const LEGACY_EXTRA_KEY: &str = "branchdeck";

/// How timestamps in the repository rows and commit lists read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DateFormat {
    /// "14m ago", "3h ago", matching the dashboard's time scale.
    #[default]
    Relative,
    /// A local date and time, e.g. "2026-11-16 10:00".
    Absolute,
}

impl DateFormat {
    /// The active format, read by the backend's time labels.
    ///
    /// Like the font sizes, this is process-wide display state: it is
    /// installed from [`UiSettings`] at startup and whenever the choice
    /// changes, so every label formatter agrees without threading the setting
    /// through every model call.
    pub fn active() -> Self {
        match DATE_FORMAT.load(Ordering::Relaxed) {
            1 => Self::Absolute,
            _ => Self::Relative,
        }
    }

    pub fn install(self) {
        DATE_FORMAT.store(
            match self {
                Self::Relative => 0,
                Self::Absolute => 1,
            },
            Ordering::Relaxed,
        );
    }
}

static DATE_FORMAT: AtomicU8 = AtomicU8::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DefaultView {
    #[default]
    Overview,
    Attention,
    Changes,
}

impl ThemeChoice {
    /// Whether this choice paints dark for the current window appearance.
    pub fn is_dark(self, appearance: gpui::WindowAppearance) -> bool {
        match self {
            Self::System => matches!(
                appearance,
                gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
            ),
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

impl DefaultView {
    pub fn nav_section(self) -> NavSection {
        match self {
            Self::Overview => NavSection::Overview,
            Self::Attention => NavSection::Attention,
            Self::Changes => NavSection::Changes,
        }
    }
}

/// What switching branches with uncommitted changes does by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckoutDefault {
    /// Show the switch prompt so the user chooses each time.
    #[default]
    Ask,
    /// Park the changes on the current branch and switch.
    Leave,
    /// Let Git carry non-conflicting changes to the new branch.
    Bring,
    /// Stash the changes (including untracked files) and switch.
    Stash,
}

impl CheckoutDefault {
    /// The action to run without prompting, or `None` to ask every time.
    pub fn action(self) -> Option<DirtyAction> {
        match self {
            Self::Ask => None,
            Self::Leave => Some(DirtyAction::Leave),
            Self::Bring => Some(DirtyAction::Bring),
            Self::Stash => Some(DirtyAction::Stash),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ask => "Ask every time",
            Self::Leave => "Leave on current branch",
            Self::Bring => "Bring to new branch",
            Self::Stash => "Stash and switch",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SortOrder {
    /// The order the user arranged by dragging cards.
    #[default]
    Manual,
    Recent,
    Name,
    Changes,
    /// Repositories that need a decision first, then by activity.
    Attention,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSection {
    General,
    Appearance,
    Git,
    Data,
    About,
}

impl SettingsSection {
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::Appearance,
        Self::Git,
        Self::Data,
        Self::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Git => "Git",
            Self::Data => "Data",
            Self::About => "About",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Diagnostics {
    pub version: String,
    pub build: String,
    pub git: String,
    pub os: String,
    pub arch: String,
    pub state_path: String,
}

/// Installed Vantage version: the bundle's Info.plist when running from a
/// packaged app, otherwise the Cargo package version.
pub fn current_version() -> String {
    bundle_version().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// Human-readable local time for a persisted RFC 3339 update-check stamp.
pub fn format_update_check_time(timestamp: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(timestamp) {
        Ok(parsed) => parsed
            .with_timezone(&chrono::Local)
            .format("%b %d, %Y at %H:%M")
            .to_string(),
        Err(_) => timestamp.to_string(),
    }
}

impl Diagnostics {
    pub fn collect(state_path: &std::path::Path) -> Self {
        Self {
            version: current_version(),
            build: if cfg!(debug_assertions) {
                "debug".to_string()
            } else {
                "release".to_string()
            },
            git: command_version("git", &["--version"])
                .map(|line| line.trim_start_matches("git version ").to_string())
                .unwrap_or_else(|| "git not found".to_string()),
            os: os_version(),
            arch: std::env::consts::ARCH.to_string(),
            state_path: state_path.display().to_string(),
        }
    }

    pub fn text(&self) -> String {
        format!(
            "Vantage {}\nbuild: {}\ngit: {}\nOS: {}\narch: {}\nstate: {}",
            self.version, self.build, self.git, self.os, self.arch, self.state_path
        )
    }
}

#[cfg(target_os = "macos")]
fn bundle_version() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let app = exe
        .ancestors()
        .find(|path| path.extension().is_some_and(|ext| ext == "app"))?;
    let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).ok()?;
    plist_value(&plist, "CFBundleShortVersionString")
}

#[cfg(not(target_os = "macos"))]
fn bundle_version() -> Option<String> {
    None
}

#[cfg(target_os = "macos")]
fn plist_value(plist: &str, key: &str) -> Option<String> {
    let key_tag = format!("<key>{key}</key>");
    let rest = plist.split_once(&key_tag)?.1;
    let rest = rest.split_once("<string>")?.1;
    let value = rest.split_once("</string>")?.0;
    Some(value.trim().to_string())
}

fn command_version(command: &str, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(command)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(target_os = "macos")]
fn os_version() -> String {
    command_version("sw_vers", &["-productVersion"])
        .map(|version| format!("macOS {version}"))
        .unwrap_or_else(|| "macOS".to_string())
}

#[cfg(not(target_os = "macos"))]
fn os_version() -> String {
    std::env::consts::OS.to_string()
}

/// Read `diffContext` without letting an unknown value discard the whole
/// settings object: a file written by a newer build falls back to the default
/// context, and every other preference still loads.
fn diff_context_or_default<'de, D>(deserializer: D) -> Result<DiffContext, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// Same tolerant fallback for an unknown `diffView` value.
fn diff_view_or_default<'de, D>(deserializer: D) -> Result<DiffView, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// Same tolerant fallback for a malformed `diffTabWidth` value.
fn diff_tab_width_or_default<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or(4))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UiSettings {
    pub version: u32,
    pub theme: ThemeChoice,
    pub default_view: DefaultView,
    pub sort: SortOrder,
    /// Last sidebar state; toggling the rail persists this with the debounced
    /// settings writer.
    pub sidebar_collapsed: bool,
    /// Sidebar width in points while it is expanded.
    pub sidebar_width: f32,
    /// Off = 0. Otherwise one of 1, 5, 15, 30 or 60 minutes. Defaults to 5.
    pub auto_fetch_minutes: u32,
    /// Fetch all repositories once after the first scan. On by default.
    pub fetch_on_launch: bool,
    /// Check GitHub Releases for a newer Vantage once after launch.
    pub check_for_updates_on_launch: bool,
    /// RFC 3339 timestamp of the last completed update check, if any.
    pub last_update_check: Option<String>,
    /// Re-read working trees in the background: on window focus and when the
    /// filesystem watcher reports a change.
    pub background_refresh: bool,
    /// Ask before discarding uncommitted changes.
    pub confirm_discard: bool,
    /// Ask before resetting a branch to an older commit.
    pub confirm_reset: bool,
    /// Ask before deleting a branch. Force delete always asks.
    pub confirm_branch_delete: bool,
    /// Always underline link-like text, not only on hover.
    pub link_underlines: bool,
    /// Strengthen borders and secondary text beyond the standard palette.
    pub high_contrast: bool,
    /// Show the `+` / `-` marker in the diff gutter.
    pub diff_markers: bool,
    pub date_format: DateFormat,
    /// How `Pull` reconciles a branch that diverged from its upstream.
    pub pull_strategy: PullStrategy,
    /// What happens when switching branches with uncommitted changes.
    pub checkout_default: CheckoutDefault,
    /// Display fallback for a repository with no commits and no origin HEAD.
    pub default_branch: String,
    /// Command used by Open in Editor. Empty means automatic detection from
    /// `VISUAL`, `EDITOR`, or a common editor on `PATH`.
    pub editor_command: String,
    /// Optional second editor offered as "Open in alternate editor" on files.
    /// Empty hides that action.
    pub alternate_editor_command: String,
    /// Proxy passed to Git as `http.proxy` and `https.proxy`. Empty uses the
    /// detected system proxy (environment or Git config).
    pub git_proxy: String,
    /// Use Git Credential Manager (`credential.helper=manager`) for HTTPS
    /// remotes, including non-GitHub hosts.
    pub use_git_credential_manager: bool,
    /// Run `git submodule update --init --recursive` after Fetch and Pull.
    pub update_submodules_on_sync: bool,
    /// Skip pre-commit/commit-msg hooks for every commit (`--no-verify`).
    /// Off by default; the composer shows a warning while it is on.
    pub skip_commit_hooks: bool,
    /// Load exported variables from the user's login shell once and pass them
    /// to Git processes so hooks find tools installed by shell profile setup.
    pub load_shell_env: bool,
    /// Shell used to read the login environment. Empty means `$SHELL` / the
    /// platform default.
    pub shell_path: String,
    pub remember_window: bool,
    pub window_bounds: Option<WindowBounds>,
    /// Repository detail pane visibility and width as a fraction of the
    /// content area (sidebar excluded).
    pub right_panel_open: bool,
    pub right_panel_fraction: f32,
    /// Size of regular interface text in points. Line heights scale with it.
    pub interface_font_size: f32,
    /// Size of commit-history row text in points.
    pub commit_font_size: f32,
    /// Size of monospace code and diff text in points.
    pub code_font_size: f32,
    /// Diff viewer: hide whitespace-only changes (`git diff -w`).
    pub diff_ignore_whitespace: bool,
    /// Diff viewer: unchanged context kept around each hunk.
    #[serde(default, deserialize_with = "diff_context_or_default")]
    pub diff_context: DiffContext,
    /// Repositories that push automatically after a successful commit, by id.
    /// Empty by default: auto-push is opt-in per repository.
    pub auto_push_repos: std::collections::BTreeSet<String>,
    /// Diff viewer: unified column or side-by-side split pairs.
    #[serde(default, deserialize_with = "diff_view_or_default")]
    pub diff_view: DiffView,
    /// Diff viewer: spaces per tab stop. One of 2, 4 or 8.
    #[serde(default, deserialize_with = "diff_tab_width_or_default")]
    pub diff_tab_width: u32,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            theme: ThemeChoice::System,
            default_view: DefaultView::Overview,
            sort: SortOrder::Manual,
            sidebar_collapsed: false,
            sidebar_width: 256.0,
            auto_fetch_minutes: DEFAULT_AUTO_FETCH_MINUTES,
            fetch_on_launch: true,
            check_for_updates_on_launch: false,
            last_update_check: None,
            background_refresh: true,
            confirm_discard: true,
            confirm_reset: true,
            confirm_branch_delete: true,
            link_underlines: false,
            high_contrast: false,
            diff_markers: true,
            date_format: DateFormat::Relative,
            pull_strategy: PullStrategy::FastForward,
            checkout_default: CheckoutDefault::Ask,
            default_branch: "main".to_string(),
            editor_command: String::new(),
            alternate_editor_command: String::new(),
            git_proxy: String::new(),
            use_git_credential_manager: false,
            update_submodules_on_sync: false,
            skip_commit_hooks: false,
            load_shell_env: false,
            shell_path: String::new(),
            remember_window: true,
            window_bounds: None,
            right_panel_open: false,
            right_panel_fraction: 0.67,
            interface_font_size: crate::theme::DEFAULT_INTERFACE_TEXT_SIZE,
            commit_font_size: crate::theme::DEFAULT_COMMIT_TEXT_SIZE,
            code_font_size: crate::theme::DEFAULT_CODE_TEXT_SIZE,
            diff_ignore_whitespace: false,
            diff_context: DiffContext::Standard,
            auto_push_repos: std::collections::BTreeSet::new(),
            diff_view: DiffView::Unified,
            diff_tab_width: 4,
        }
    }
}

impl UiSettings {
    pub fn from_state(state: &PersistedState) -> Self {
        let section = state
            .extra
            .get(EXTRA_KEY)
            .or_else(|| state.extra.get(LEGACY_EXTRA_KEY))
            .and_then(|value| value.as_object());

        if let Some(settings) = section
            .and_then(|section| section.get("settings"))
            .and_then(|value| serde_json::from_value::<Self>(value.clone()).ok())
        {
            return settings.sanitized();
        }

        let mut settings = Self::default();
        settings.theme = match state.settings.theme {
            LegacyTheme::System => ThemeChoice::System,
            LegacyTheme::Light => ThemeChoice::Light,
            LegacyTheme::Dark => ThemeChoice::Dark,
        };
        settings.sanitized()
    }

    /// Clamp persisted values so a hand-edited state file cannot produce a
    /// giant window or an unsupported interval.
    pub fn sanitized(mut self) -> Self {
        let saved_version = self.version;
        // Version 2 raised the default type scale for readability. Existing
        // version-1 files carry the old defaults, so lift them once; a later
        // user choice is preserved because it is already version 2.
        if saved_version < 2 {
            self.interface_font_size = crate::theme::DEFAULT_INTERFACE_TEXT_SIZE;
            self.commit_font_size = crate::theme::DEFAULT_COMMIT_TEXT_SIZE;
            self.code_font_size = crate::theme::DEFAULT_CODE_TEXT_SIZE;
        }
        if !matches!(self.auto_fetch_minutes, 0 | 1 | 5 | 15 | 30 | 60) {
            self.auto_fetch_minutes = 0;
        }
        // Version 4 made live refresh the default. Lift older files once:
        // a zero interval becomes the 5-minute default and launch fetch is
        // enabled. A file saved as version 4 keeps explicit Off choices.
        if saved_version < 4 {
            if self.auto_fetch_minutes == 0 {
                self.auto_fetch_minutes = DEFAULT_AUTO_FETCH_MINUTES;
            }
            self.fetch_on_launch = true;
        }
        self.default_branch = self.default_branch.trim().to_string();
        if validate_branch_name(&self.default_branch).is_err() {
            self.default_branch = "main".to_string();
        }
        self.editor_command = self.editor_command.trim().to_string();
        self.alternate_editor_command = self.alternate_editor_command.trim().to_string();
        self.git_proxy = self
            .git_proxy
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>();
        self.git_proxy = self.git_proxy.trim().to_string();
        self.shell_path = self.shell_path.trim().to_string();
        if let Some(ref bounds) = self.window_bounds {
            let sane = bounds.width >= 1040
                && bounds.height >= 640
                && bounds.width <= 10_000
                && bounds.height <= 10_000;
            if !sane {
                self.window_bounds = None;
            }
        }
        if !self.right_panel_fraction.is_finite() {
            self.right_panel_fraction = 0.67;
        }
        // Version 2's 0.5 default moved to 0.67; migrate those files once.
        // Version 3 offers 0.5 as an explicit "Half" preset, so leave it alone
        // there.
        if saved_version < 3 && (self.right_panel_fraction - 0.5).abs() < f32::EPSILON {
            self.right_panel_fraction = 0.67;
        }
        self.right_panel_fraction = self.right_panel_fraction.clamp(0.3, 0.8);
        if !self.sidebar_width.is_finite() {
            self.sidebar_width = 256.0;
        }
        self.sidebar_width = self.sidebar_width.clamp(200.0, 360.0);
        self.interface_font_size = sane_font_size(
            self.interface_font_size,
            &[12.0, 13.0, 14.0, 15.0, 16.0, 18.0],
            crate::theme::DEFAULT_INTERFACE_TEXT_SIZE,
        );
        self.commit_font_size = sane_font_size(
            self.commit_font_size,
            &[11.0, 12.0, 13.0, 14.0, 16.0],
            crate::theme::DEFAULT_COMMIT_TEXT_SIZE,
        );
        self.code_font_size = sane_font_size(
            self.code_font_size,
            &[11.0, 12.0, 13.0, 14.0, 16.0],
            crate::theme::DEFAULT_CODE_TEXT_SIZE,
        );
        self.auto_push_repos
            .retain(|repo_id| !repo_id.trim().is_empty());
        if !matches!(self.diff_tab_width, 2 | 4 | 8) {
            self.diff_tab_width = 4;
        }
        self.version = SETTINGS_VERSION;
        self
    }

    /// The three font-size choices as the process-wide typography config.
    pub fn font_sizes(&self) -> crate::theme::FontSizes {
        crate::theme::FontSizes {
            interface: self.interface_font_size,
            commit: self.commit_font_size,
            code: self.code_font_size,
        }
    }
}

/// Accept only a size the Appearance choices actually offer.
fn sane_font_size(value: f32, choices: &[f32], default: f32) -> f32 {
    if value.is_finite() && choices.iter().any(|choice| (choice - value).abs() < 0.01) {
        value
    } else {
        default
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use vantage_core::state::Settings as LegacySettings;

    fn state_with_vantage(value: serde_json::Value) -> PersistedState {
        let mut state = PersistedState::default();
        state.extra.insert(EXTRA_KEY.to_string(), value);
        state
    }

    #[test]
    fn theme_choice_resolves_against_window_appearance() {
        use gpui::WindowAppearance;
        assert!(!ThemeChoice::Light.is_dark(WindowAppearance::Dark));
        assert!(ThemeChoice::Dark.is_dark(WindowAppearance::Light));
        assert!(ThemeChoice::System.is_dark(WindowAppearance::VibrantDark));
        assert!(!ThemeChoice::System.is_dark(WindowAppearance::VibrantLight));
    }

    #[test]
    fn defaults_are_v2_choices() {
        let settings = UiSettings::default();
        assert_eq!(settings.theme, ThemeChoice::System);
        assert_eq!(settings.default_view, DefaultView::Overview);
        assert_eq!(settings.sort, SortOrder::Manual);
        assert_eq!(settings.auto_fetch_minutes, 5);
        assert!(settings.fetch_on_launch);
        assert!(!settings.check_for_updates_on_launch);
        assert!(settings.last_update_check.is_none());
        assert!(settings.background_refresh);
        assert!(settings.confirm_discard);
        assert!(settings.confirm_reset);
        assert!(settings.confirm_branch_delete);
        assert!(!settings.link_underlines);
        assert!(!settings.high_contrast);
        assert!(settings.diff_markers);
        assert_eq!(settings.date_format, DateFormat::Relative);
        assert_eq!(settings.pull_strategy, PullStrategy::FastForward);
        assert_eq!(settings.checkout_default, CheckoutDefault::Ask);
        assert!(settings.editor_command.is_empty());
        assert!(settings.git_proxy.is_empty());
        assert!(!settings.use_git_credential_manager);
        assert!(!settings.update_submodules_on_sync);
        assert!(!settings.skip_commit_hooks);
        assert!(!settings.load_shell_env);
        assert!(settings.shell_path.is_empty());
        assert!(settings.remember_window);
        assert!(!settings.right_panel_open);
        assert_eq!(settings.right_panel_fraction, 0.67);
        assert_eq!(
            settings.interface_font_size,
            crate::theme::DEFAULT_INTERFACE_TEXT_SIZE
        );
        assert_eq!(
            settings.commit_font_size,
            crate::theme::DEFAULT_COMMIT_TEXT_SIZE
        );
        assert_eq!(
            settings.code_font_size,
            crate::theme::DEFAULT_CODE_TEXT_SIZE
        );
        assert!(!settings.diff_ignore_whitespace);
        assert_eq!(settings.diff_context, DiffContext::Standard);
        assert!(settings.auto_push_repos.is_empty());
        assert_eq!(settings.diff_view, DiffView::Unified);
        assert_eq!(settings.diff_tab_width, 4);
    }

    #[test]
    fn auto_push_repositories_round_trip_and_drop_blank_ids() {
        let mut settings = UiSettings::default();
        settings.auto_push_repos.insert("repo-1".to_string());
        settings.auto_push_repos.insert("   ".to_string());
        let settings = settings.sanitized();
        assert_eq!(
            settings.auto_push_repos,
            ["repo-1".to_string()].into_iter().collect()
        );

        let restored: UiSettings =
            serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
        assert!(restored.auto_push_repos.contains("repo-1"));

        // A state file written before this option existed still loads.
        let legacy: UiSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(legacy.auto_push_repos.is_empty());
    }

    #[test]
    fn version_one_settings_move_to_the_readable_defaults_once() {
        let settings = UiSettings {
            version: 1,
            interface_font_size: 14.0,
            commit_font_size: 12.0,
            code_font_size: 12.0,
            ..UiSettings::default()
        }
        .sanitized();
        assert_eq!(settings.version, 4);
        assert_eq!(
            settings.interface_font_size,
            crate::theme::DEFAULT_INTERFACE_TEXT_SIZE
        );
        assert_eq!(
            settings.commit_font_size,
            crate::theme::DEFAULT_COMMIT_TEXT_SIZE
        );
        assert_eq!(
            settings.code_font_size,
            crate::theme::DEFAULT_CODE_TEXT_SIZE
        );

        let kept = UiSettings {
            version: 2,
            interface_font_size: 13.0,
            ..settings
        }
        .sanitized();
        assert_eq!(kept.interface_font_size, 13.0);
    }

    #[test]
    fn unsupported_font_sizes_fall_back_to_defaults() {
        let settings = UiSettings {
            interface_font_size: 99.0,
            commit_font_size: f32::NAN,
            code_font_size: 14.0,
            ..UiSettings::default()
        }
        .sanitized();
        assert_eq!(
            settings.interface_font_size,
            crate::theme::DEFAULT_INTERFACE_TEXT_SIZE
        );
        assert_eq!(
            settings.commit_font_size,
            crate::theme::DEFAULT_COMMIT_TEXT_SIZE
        );
        assert_eq!(settings.code_font_size, 14.0);
    }

    #[test]
    fn the_old_half_width_pane_moves_to_two_thirds() {
        let settings = UiSettings {
            version: 2,
            right_panel_fraction: 0.5,
            ..UiSettings::default()
        }
        .sanitized();
        assert_eq!(settings.right_panel_fraction, 0.67);
    }

    #[test]
    fn half_width_preset_survives_a_current_version_reload() {
        let saved = UiSettings {
            right_panel_fraction: 0.5,
            ..UiSettings::default()
        };
        let loaded: UiSettings = serde_json::from_value(serde_json::to_value(&saved).unwrap())
            .expect("settings round trip");
        let settings = loaded.sanitized();
        assert_eq!(settings.right_panel_fraction, 0.5);
        assert_eq!(settings.version, 4);
    }

    #[test]
    fn version_three_settings_enable_live_fetch_defaults_once() {
        let migrated = UiSettings {
            version: 3,
            auto_fetch_minutes: 0,
            fetch_on_launch: false,
            ..UiSettings::default()
        }
        .sanitized();
        assert_eq!(migrated.version, 4);
        assert_eq!(migrated.auto_fetch_minutes, 5);
        assert!(migrated.fetch_on_launch);

        let kept_interval = UiSettings {
            version: 3,
            auto_fetch_minutes: 30,
            fetch_on_launch: false,
            ..UiSettings::default()
        }
        .sanitized();
        assert_eq!(kept_interval.auto_fetch_minutes, 30);
        assert!(kept_interval.fetch_on_launch);

        let opted_out = UiSettings {
            version: 4,
            auto_fetch_minutes: 0,
            fetch_on_launch: false,
            ..UiSettings::default()
        }
        .sanitized();
        assert_eq!(opted_out.auto_fetch_minutes, 0);
        assert!(!opted_out.fetch_on_launch);
    }

    #[test]
    fn missing_settings_imports_only_the_legacy_theme() {
        let state = PersistedState {
            settings: LegacySettings {
                theme: LegacyTheme::Dark,
                auto_fetch_minutes: 15,
                ..LegacySettings::default()
            },
            ..PersistedState::default()
        };
        let settings = UiSettings::from_state(&state);
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert_eq!(
            settings.auto_fetch_minutes, 5,
            "legacy auto-fetch is ignored; new settings use the live default"
        );
        assert!(settings.fetch_on_launch);
        assert_eq!(settings.default_view, DefaultView::Overview);
    }

    #[test]
    fn saved_settings_round_trip_and_ignore_legacy_theme() {
        let settings = UiSettings {
            theme: ThemeChoice::Light,
            default_view: DefaultView::Changes,
            sort: SortOrder::Name,
            sidebar_collapsed: true,
            auto_fetch_minutes: 15,
            fetch_on_launch: true,
            check_for_updates_on_launch: true,
            last_update_check: Some("2026-12-21T10:30:00Z".to_string()),
            background_refresh: false,
            confirm_discard: false,
            confirm_reset: false,
            confirm_branch_delete: false,
            link_underlines: true,
            high_contrast: true,
            diff_markers: false,
            date_format: DateFormat::Absolute,
            default_branch: "trunk".to_string(),
            editor_command: "code --wait".to_string(),
            alternate_editor_command: "zed".to_string(),
            git_proxy: " http://proxy.local:3128 ".to_string(),
            use_git_credential_manager: true,
            update_submodules_on_sync: true,
            skip_commit_hooks: true,
            load_shell_env: true,
            shell_path: "  /bin/zsh  ".to_string(),
            remember_window: false,
            pull_strategy: PullStrategy::Rebase,
            checkout_default: CheckoutDefault::Stash,
            interface_font_size: 16.0,
            commit_font_size: 13.0,
            code_font_size: 14.0,
            diff_ignore_whitespace: true,
            diff_context: DiffContext::WholeFile,
            diff_view: DiffView::Split,
            diff_tab_width: 8,
            ..UiSettings::default()
        };
        let value = serde_json::to_value(&settings).unwrap();
        let state = PersistedState {
            settings: LegacySettings {
                theme: LegacyTheme::Dark,
                ..LegacySettings::default()
            },
            ..state_with_vantage(serde_json::json!({
                "groups": ["Ungrouped"],
                "assignments": {},
                "settings": value,
            }))
        };

        let loaded = UiSettings::from_state(&state);
        assert_eq!(loaded.theme, ThemeChoice::Light);
        assert_eq!(loaded.default_view, DefaultView::Changes);
        assert_eq!(loaded.sort, SortOrder::Name);
        assert!(loaded.sidebar_collapsed);
        assert_eq!(loaded.auto_fetch_minutes, 15);
        assert!(loaded.fetch_on_launch);
        assert!(loaded.check_for_updates_on_launch);
        assert_eq!(
            loaded.last_update_check.as_deref(),
            Some("2026-12-21T10:30:00Z")
        );
        assert!(!loaded.background_refresh);
        assert!(!loaded.confirm_discard);
        assert!(!loaded.confirm_reset);
        assert!(!loaded.confirm_branch_delete);
        assert!(loaded.link_underlines);
        assert!(loaded.high_contrast);
        assert!(!loaded.diff_markers);
        assert_eq!(loaded.date_format, DateFormat::Absolute);
        assert_eq!(loaded.default_branch, "trunk");
        assert_eq!(loaded.editor_command, "code --wait");
        assert_eq!(loaded.alternate_editor_command, "zed");
        assert_eq!(loaded.git_proxy, "http://proxy.local:3128");
        assert!(loaded.use_git_credential_manager);
        assert!(loaded.update_submodules_on_sync);
        assert!(loaded.skip_commit_hooks);
        assert!(loaded.load_shell_env);
        assert_eq!(loaded.shell_path, "/bin/zsh", "shell path must be trimmed");
        assert!(!loaded.remember_window);
        assert_eq!(loaded.pull_strategy, PullStrategy::Rebase);
        assert_eq!(loaded.checkout_default, CheckoutDefault::Stash);
        assert_eq!(loaded.interface_font_size, 16.0);
        assert_eq!(loaded.commit_font_size, 13.0);
        assert_eq!(loaded.code_font_size, 14.0);
        assert!(loaded.diff_ignore_whitespace);
        assert_eq!(loaded.diff_context, DiffContext::WholeFile);
        assert_eq!(loaded.diff_view, DiffView::Split);
        assert_eq!(loaded.diff_tab_width, 8);
    }

    #[test]
    fn diff_view_and_tab_width_round_trip_through_json() {
        let settings = UiSettings {
            diff_view: DiffView::Split,
            diff_tab_width: 2,
            ..UiSettings::default()
        };
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["diffView"], serde_json::json!("split"));
        assert_eq!(value["diffTabWidth"], serde_json::json!(2));
        let loaded = serde_json::from_value::<UiSettings>(value)
            .unwrap()
            .sanitized();
        assert_eq!(loaded.diff_view, DiffView::Split);
        assert_eq!(loaded.diff_tab_width, 2);
    }

    #[test]
    fn unsupported_tab_widths_fall_back_and_valid_ones_are_kept() {
        for width in [2u32, 4, 8] {
            let settings = UiSettings {
                diff_tab_width: width,
                ..UiSettings::default()
            }
            .sanitized();
            assert_eq!(settings.diff_tab_width, width);
        }
        for width in [0u32, 1, 3, 5, 6, 7, 9, 16, u32::MAX] {
            let settings = UiSettings {
                diff_tab_width: width,
                ..UiSettings::default()
            }
            .sanitized();
            assert_eq!(settings.diff_tab_width, 4, "width {width} must clamp");
        }
    }

    #[test]
    fn an_unknown_diff_view_falls_back_without_discarding_other_settings() {
        let settings = UiSettings::from_state(&state_with_vantage(serde_json::json!({
            "settings": {
                "theme": "light",
                "diffView": "inlay",
                "diffTabWidth": 8
            }
        })));
        assert_eq!(settings.theme, ThemeChoice::Light);
        assert_eq!(settings.diff_view, DiffView::Unified);
        assert_eq!(settings.diff_tab_width, 8);
    }

    #[test]
    fn a_malformed_tab_width_falls_back_without_discarding_other_settings() {
        let settings = UiSettings::from_state(&state_with_vantage(serde_json::json!({
            "settings": {
                "theme": "light",
                "diffView": "split",
                "diffTabWidth": "wide"
            }
        })));
        assert_eq!(settings.theme, ThemeChoice::Light);
        assert_eq!(settings.diff_view, DiffView::Split);
        assert_eq!(settings.diff_tab_width, 4);
    }

    #[test]
    fn an_unknown_diff_context_falls_back_without_discarding_other_settings() {
        let settings = UiSettings::from_state(&state_with_vantage(serde_json::json!({
            "settings": {
                "theme": "dark",
                "diffIgnoreWhitespace": true,
                "diffContext": "sideBySide"
            }
        })));

        assert_eq!(
            settings.theme,
            ThemeChoice::Dark,
            "the rest of the object still loads"
        );
        assert!(settings.diff_ignore_whitespace);
        assert_eq!(settings.diff_context, DiffContext::Standard);
    }

    #[test]
    fn settings_without_diff_fields_use_the_defaults() {
        let settings = UiSettings::from_state(&state_with_vantage(serde_json::json!({
            "settings": { "theme": "light" }
        })));
        assert!(!settings.diff_ignore_whitespace);
        assert_eq!(settings.diff_context, DiffContext::Standard);
    }

    #[test]
    fn unknown_interval_and_bad_branch_fall_back() {
        let settings = UiSettings {
            auto_fetch_minutes: 7,
            default_branch: "bad..branch".to_string(),
            window_bounds: Some(WindowBounds {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            }),
            ..UiSettings::default()
        }
        .sanitized();
        assert_eq!(settings.auto_fetch_minutes, 0);
        assert_eq!(settings.default_branch, "main");
        assert!(settings.window_bounds.is_none());
    }

    #[test]
    fn checkout_default_maps_to_dirty_actions() {
        assert_eq!(CheckoutDefault::Ask.action(), None);
        assert_eq!(CheckoutDefault::Leave.action(), Some(DirtyAction::Leave));
        assert_eq!(CheckoutDefault::Bring.action(), Some(DirtyAction::Bring));
        assert_eq!(CheckoutDefault::Stash.action(), Some(DirtyAction::Stash));
        let json = serde_json::to_string(&CheckoutDefault::Bring).unwrap();
        assert_eq!(json, "\"bring\"");
        assert_eq!(
            serde_json::from_str::<CheckoutDefault>("\"stash\"").unwrap(),
            CheckoutDefault::Stash
        );
    }

    #[test]
    fn editor_command_is_trimmed_and_optional() {
        let settings = UiSettings {
            editor_command: "  code --wait  ".to_string(),
            alternate_editor_command: "  zed  ".to_string(),
            ..UiSettings::default()
        }
        .sanitized();
        assert_eq!(settings.editor_command, "code --wait");
        assert_eq!(settings.alternate_editor_command, "zed");

        let settings = UiSettings {
            editor_command: "   ".to_string(),
            alternate_editor_command: "   ".to_string(),
            ..UiSettings::default()
        }
        .sanitized();
        assert!(settings.editor_command.is_empty());
        assert!(settings.alternate_editor_command.is_empty());
    }

    #[test]
    fn proxy_is_trimmed_and_control_characters_are_dropped() {
        let settings = UiSettings {
            git_proxy: "  http://proxy:80\n ".to_string(),
            ..UiSettings::default()
        }
        .sanitized();
        assert_eq!(settings.git_proxy, "http://proxy:80");

        let settings = UiSettings {
            git_proxy: "   ".to_string(),
            ..UiSettings::default()
        }
        .sanitized();
        assert!(settings.git_proxy.is_empty());
    }

    #[test]
    fn settings_can_share_the_vantage_object_with_groups() {
        let state = state_with_vantage(serde_json::json!({
            "groups": ["Ungrouped", "SE"],
            "assignments": {"repo": "SE"},
            "settings": {
                "version": 1,
                "theme": "dark",
                "defaultView": "attention",
                "sort": "changes",
                "sidebarCollapsed": false,
                "autoFetchMinutes": 5,
                "fetchOnLaunch": false,
                "defaultBranch": "main",
                "rememberWindow": true,
                "windowBounds": null
            }
        }));
        let settings = UiSettings::from_state(&state);
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert_eq!(settings.default_view, DefaultView::Attention);
        assert_eq!(settings.sort, SortOrder::Changes);
        // Fields added after this file was written fall back to their
        // defaults instead of failing the whole load.
        assert!(settings.confirm_discard);
        assert!(settings.background_refresh);
        assert_eq!(settings.date_format, DateFormat::Relative);
        // The groups object itself is untouched by settings parsing.
        assert_eq!(
            state.extra[EXTRA_KEY]["groups"],
            serde_json::json!(["Ungrouped", "SE"])
        );
    }

    #[test]
    fn update_check_timestamp_formats_a_known_time_and_keeps_unknown_text() {
        let formatted = format_update_check_time("2026-12-21T10:30:00Z");
        assert!(formatted.contains(','), "{formatted}");
        assert!(formatted.contains(':'), "{formatted}");
        assert_ne!(formatted, "2026-12-21T10:30:00Z");
        assert_eq!(format_update_check_time("just now"), "just now");
    }

    #[test]
    fn display_preferences_survive_sanitize() {
        let settings = UiSettings {
            date_format: DateFormat::Absolute,
            high_contrast: true,
            link_underlines: true,
            diff_markers: false,
            confirm_discard: false,
            confirm_reset: false,
            confirm_branch_delete: false,
            background_refresh: false,
            ..UiSettings::default()
        }
        .sanitized();
        assert_eq!(settings.date_format, DateFormat::Absolute);
        assert!(settings.high_contrast);
        assert!(settings.link_underlines);
        assert!(!settings.diff_markers);
        assert!(!settings.confirm_discard);
        assert!(!settings.confirm_reset);
        assert!(!settings.confirm_branch_delete);
        assert!(!settings.background_refresh);
    }

    #[test]
    fn pane_sizes_are_clamped_to_their_ranges() {
        let too_small = UiSettings {
            sidebar_width: 10.0,
            right_panel_fraction: 0.95,
            ..UiSettings::default()
        }
        .sanitized();
        assert_eq!(too_small.sidebar_width, 200.0);
        assert_eq!(too_small.right_panel_fraction, 0.8);

        let too_large = UiSettings {
            sidebar_width: 9_000.0,
            right_panel_fraction: 0.1,
            ..UiSettings::default()
        }
        .sanitized();
        assert_eq!(too_large.sidebar_width, 360.0);
        assert_eq!(too_large.right_panel_fraction, 0.3);
    }

    #[test]
    fn date_format_round_trips_as_camel_case() {
        let settings: UiSettings = serde_json::from_value(serde_json::json!({
            "dateFormat": "absolute",
        }))
        .expect("a partial settings object loads with defaults");
        assert_eq!(settings.date_format, DateFormat::Absolute);

        let saved = serde_json::to_value(&settings).unwrap();
        assert_eq!(saved["dateFormat"], serde_json::json!("absolute"));

        let defaults = serde_json::to_value(UiSettings::default()).unwrap();
        assert_eq!(defaults["dateFormat"], serde_json::json!("relative"));
    }

    #[test]
    fn extra_unknown_fields_are_ignored() {
        let settings = UiSettings::from_state(&state_with_vantage(serde_json::json!({
            "settings": {
                "theme": "light",
                "futureSetting": true
            }
        })));
        assert_eq!(settings.theme, ThemeChoice::Light);
        let _: HashMap<String, serde_json::Value> = HashMap::new();
    }
}
